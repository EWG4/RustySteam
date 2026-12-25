//! The download queue. Apps are downloaded one at a time, each with many parallel transfers.

use super::{Event, Installs, Internal, UiSender, lock, unix_time};
use anyhow::{Context as _, Result, bail};
use rustysteam_cdn::depots::{DepotInfo, PUBLIC_BRANCH, shared};
use rustysteam_cdn::{
    CdnError, ContentClient, Controls, DownloadJob, Manifest, Phase, Platform, Progress, download,
};
use rustysteam_library::InstalledDepot;
use rustysteam_library::launch::{declares_vac, launch_options};
use rustysteam_library::managed::{GameState, ManagedGame, TrackedFile};
use rustysteam_library::metadata::build_of;
use rustysteam_proto::{AppInfo, CmSession, Entitlements, ProtoError};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::spawn_blocking;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// How often a download is started again after network errors.
const MAX_RETRIES: u32 = 5;

/// What downloads need from the signed-in account.
#[derive(Clone)]
pub struct ContentContext {
    pub session: CmSession,
    pub client: ContentClient,
    pub owned: Arc<Entitlements>,
}

pub struct DownloadRequest {
    pub app_id: u32,
    pub name: String,
    /// Root of the RustySteam library to install into.
    pub library: PathBuf,
    pub platform: Platform,
    /// A beta instead of the public branch.
    pub branch: Option<String>,
    /// DLC to leave out.
    pub without_dlc: BTreeSet<u32>,
    /// Also fetch installers of shared components, such as Visual C++.
    pub with_components: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadStatus {
    /// Behind another download, or until there is a connection.
    Waiting,
    /// Fetching manifests.
    Starting,
    Running,
    /// Waiting after a network error.
    Retrying {
        attempt: u32,
        delay: Duration,
    },
    Finished {
        path: PathBuf,
    },
    /// Stopped by the user. Starting it again continues where it stopped.
    Stopped,
    Failed(String),
}

impl DownloadStatus {
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Waiting | Self::Starting | Self::Running | Self::Retrying { .. }
        )
    }
}

#[derive(Debug, Clone)]
pub struct DownloadUpdate {
    pub app_id: u32,
    pub name: String,
    pub build_id: Option<u32>,
    /// The depot being downloaded.
    pub depot_id: Option<u32>,
    pub status: DownloadStatus,
    pub progress: Progress,
}

struct Handle {
    controls: watch::Sender<Controls>,
    cancel: CancellationToken,
}

pub struct Downloads {
    ui: UiSender,
    content: watch::Receiver<Option<ContentContext>>,
    handles: HashMap<u32, Handle>,
    queue: Queue,
    next_ticket: u64,
    installs: Installs,
    internal: mpsc::Sender<Internal>,
    concurrency: usize,
    bandwidth: u64,
    cancel: CancellationToken,
}

impl Downloads {
    pub fn new(
        ui: UiSender,
        content: watch::Receiver<Option<ContentContext>>,
        installs: Installs,
        internal: mpsc::Sender<Internal>,
        (concurrency, bandwidth): (usize, u64),
        cancel: CancellationToken,
    ) -> Self {
        Self {
            ui,
            content,
            handles: HashMap::new(),
            queue: Queue::new(),
            next_ticket: 0,
            installs,
            internal,
            concurrency,
            bandwidth,
            cancel,
        }
    }

    fn controls(&self) -> Controls {
        Controls {
            paused: false,
            concurrency: self.concurrency,
            bandwidth: self.bandwidth,
        }
    }

    pub fn start(&mut self, request: DownloadRequest) {
        // The receiver lives as long as the task.
        if let Some(handle) = self.handles.get(&request.app_id)
            && !handle.controls.is_closed()
            && !handle.cancel.is_cancelled()
        {
            return;
        }
        let (controls, controls_rx) = watch::channel(self.controls());
        let cancel = self.cancel.child_token();
        self.handles.insert(
            request.app_id,
            Handle {
                controls,
                cancel: cancel.clone(),
            },
        );
        self.next_ticket += 1;
        let place = self.queue.join(self.next_ticket, request.app_id);
        let task = Task {
            update: DownloadUpdate {
                app_id: request.app_id,
                name: request.name.clone(),
                build_id: None,
                depot_id: None,
                status: DownloadStatus::Waiting,
                progress: Progress::default(),
            },
            request,
            ui: self.ui.clone(),
            content: self.content.clone(),
            installs: Arc::clone(&self.installs),
            internal: self.internal.clone(),
            controls: controls_rx,
            cancel,
        };
        tokio::spawn(task.run(place));
    }

    /// Removes a game. Returns `false` while it is being downloaded.
    pub fn uninstall(&mut self, app_id: u32, include_extra: bool) -> bool {
        let busy = |handle: &Handle| !handle.controls.is_closed();
        if self.handles.get(&app_id).is_some_and(busy) {
            return false;
        }
        // Counts as a running download until it is done, so that none can start meanwhile.
        let (controls, running) = watch::channel(self.controls());
        let cancel = CancellationToken::new();
        self.handles.insert(app_id, Handle { controls, cancel });
        let installs = Arc::clone(&self.installs);
        let ui = self.ui.clone();
        let internal = self.internal.clone();
        tokio::spawn(async move {
            let remove = move || lock(&installs).of(app_id)?.uninstall(app_id, include_extra);
            let result = spawn_blocking(remove).await;
            drop(running);
            match result {
                Ok(Ok(removed)) => {
                    info!(app_id, ?removed, "uninstalled");
                    ui.send(Event::Uninstalled { app_id, removed }).await;
                }
                Ok(Err(error)) => {
                    warn!(app_id, %error, "could not uninstall");
                    ui.notice(format!("Could not uninstall: {error}")).await;
                }
                Err(error) => warn!(app_id, %error, "uninstalling failed"),
            }
            let _ = internal.send(Internal::LibraryChanged).await;
        });
        true
    }

    /// Whether nothing is being downloaded or waits for that.
    pub fn are_idle(&self) -> bool {
        self.queue.apps().is_empty()
    }

    pub fn pause(&self, app_id: u32, paused: bool) {
        if let Some(handle) = self.handles.get(&app_id) {
            handle
                .controls
                .send_modify(|controls| controls.paused = paused);
        }
    }

    pub fn stop(&self, app_id: u32) {
        if let Some(handle) = self.handles.get(&app_id) {
            handle.cancel.cancel();
        }
    }

    /// Lets a waiting download start earlier or later. Returns the new order.
    pub fn shift(&self, app_id: u32, earlier: bool) -> Vec<u32> {
        self.queue.shift(app_id, earlier);
        self.queue.apps()
    }

    pub fn set_limits(&mut self, concurrency: usize, bandwidth: u64) {
        self.concurrency = concurrency;
        self.bandwidth = bandwidth;
        for handle in self.handles.values() {
            handle.controls.send_modify(|controls| {
                controls.concurrency = concurrency;
                controls.bandwidth = bandwidth;
            });
        }
    }
}

struct Task {
    request: DownloadRequest,
    update: DownloadUpdate,
    ui: UiSender,
    content: watch::Receiver<Option<ContentContext>>,
    installs: Installs,
    internal: mpsc::Sender<Internal>,
    controls: watch::Receiver<Controls>,
    cancel: CancellationToken,
}

impl Task {
    /// The place is held until the task is done, also when it was stopped: a restarted download
    /// of the same app must not overlap with this one.
    async fn run(mut self, place: Place) {
        self.report(DownloadStatus::Waiting).await;
        let cancel = self.cancel.clone();
        let its_turn = tokio::select! {
            _ = cancel.cancelled() => false,
            () = place.wait_for_turn() => true,
        };
        let status = if its_turn {
            self.download_with_retries().await
        } else {
            DownloadStatus::Stopped
        };
        self.update.progress.speed = 0;
        self.update.progress.disk_speed = 0;
        self.update.progress.eta = None;
        self.update.progress.active = 0;
        drop(place);
        self.report(status).await;
        // Steam may be told about the game now that nothing is being downloaded.
        let _ = self.internal.send(Internal::LibraryChanged).await;
    }

    async fn download_with_retries(&mut self) -> DownloadStatus {
        let cancel = self.cancel.clone();
        let app_id = self.request.app_id;
        let mut attempt = 0;
        loop {
            // `download` watches the token itself for an orderly shutdown.
            let error = match self.download_app().await {
                Ok(path) => {
                    info!(app_id, "download finished");
                    return DownloadStatus::Finished { path };
                }
                Err(_) if cancel.is_cancelled() => return DownloadStatus::Stopped,
                Err(error) => error,
            };
            let reason = format!("{error:#}");
            warn!(app_id, attempt, error = reason, "download failed");
            if attempt == MAX_RETRIES || !is_transient(&error) {
                return DownloadStatus::Failed(reason);
            }
            let delay = retry_delay(attempt);
            attempt += 1;
            self.report(DownloadStatus::Retrying { attempt, delay })
                .await;
            tokio::select! {
                _ = cancel.cancelled() => return DownloadStatus::Stopped,
                () = tokio::time::sleep(delay) => {}
            }
        }
    }

    async fn report(&mut self, status: DownloadStatus) {
        self.update.status = status;
        self.ui.send(Event::Download(self.update.clone())).await;
    }

    /// Runs `work` unless the download is stopped first.
    async fn unless_stopped<T>(
        &self,
        work: impl Future<Output = Result<T, CdnError>>,
    ) -> Result<T, CdnError> {
        tokio::select! {
            _ = self.cancel.cancelled() => Err(CdnError::Cancelled),
            result = work => result,
        }
    }

    async fn download_app(&mut self) -> Result<PathBuf> {
        let app_id = self.request.app_id;
        let mut content = self.content.clone();
        let context = self
            .unless_stopped(async {
                match content.wait_for(Option::is_some).await {
                    Ok(context) => Ok(context.clone()),
                    Err(_) => Err(CdnError::Cancelled),
                }
            })
            .await?
            .context("not signed in")?;
        self.report(DownloadStatus::Starting).await;

        let apps = self
            .unless_stopped(async { Ok(context.session.app_info(&[app_id]).await?) })
            .await?;
        let app = apps
            .first()
            .context("Steam has no information about this app")?;
        let branch = self.request.branch.as_deref().unwrap_or(PUBLIC_BRANCH);
        let mut depots = self.request.platform.select(app, &context.owned, branch);
        let left_out = &self.request.without_dlc;
        depots.retain(|depot| depot.dlc_app.is_none_or(|dlc| !left_out.contains(&dlc)));
        if depots.is_empty() {
            bail!("there is nothing to download for this system, or your account does not own it");
        }
        let install_dir = folder_name(app)
            .context("Steam does not say which folder this app belongs in")?
            .to_owned();
        let build_id = build_of(app, branch).context("Steam does not know this version")?;
        if self.request.with_components {
            // Games start without them more often than not, so this is no reason to fail.
            match self
                .unless_stopped(async {
                    Ok(components(app, &self.request.platform, &context).await)
                })
                .await?
            {
                Ok(components) => depots.extend(components),
                Err(error) => warn!(app_id, %error, "could not look up shared components"),
            }
        }

        let mut contents = Vec::with_capacity(depots.len());
        for depot in &depots {
            let load = async {
                let client = &context.client;
                let manifest = client
                    .manifest(depot.source_app, depot.id, depot.manifest_id, &depot.branch)
                    .await?;
                let key = client.depot_key(depot.source_app, depot.id).await?;
                Ok((manifest, key))
            };
            let (manifest, key) = self
                .unless_stopped(load)
                .await
                .with_context(|| format!("depot {}", depot.id))?;
            contents.push((Arc::new(manifest), key));
        }

        let sizes = contents.iter().map(|(manifest, _)| manifest.total_size());
        let total: u64 = sizes.clone().sum();
        let installed: Vec<_> = depots
            .iter()
            .zip(sizes)
            .map(|(depot, size)| InstalledDepot {
                id: depot.id,
                manifest: depot.manifest_id,
                size,
                dlc_app: depot.dlc_app,
            })
            .collect();
        let game = ManagedGame {
            name: app
                .data
                .path(&["common"])
                .and_then(|common| common.text("name"))
                .unwrap_or(&self.request.name)
                .to_owned(),
            install_dir,
            state: GameState::Installed,
            build_id,
            size: total,
            depots: installed,
            language: self.request.platform.language.clone(),
            installed_at: unix_time(),
            last_played: 0,
            seconds_played: 0,
            launch: launch_options(
                app,
                &self.request.platform.os,
                &self.request.platform.architecture,
            ),
            uses_vac: declares_vac(app),
            branch: self.request.branch.clone(),
            shared_depots: depots
                .iter()
                .filter(|depot| depot.source_app != app_id)
                .map(|depot| depot.id)
                .collect(),
            without_dlc: self.request.without_dlc.clone(),
        };
        let files = tracked_files(contents.iter().map(|(manifest, _)| manifest.as_ref()));
        self.update.build_id = Some(build_id);
        let target = {
            let (game, files) = (game.clone(), files.clone());
            let library = self.request.library.clone();
            let installs = Arc::clone(&self.installs);
            let prepare = move || {
                let mut libraries = lock(&installs);
                let library = libraries.target(&library, app_id)?;
                library.begin(app_id, &game, &files)
            };
            spawn_blocking(prepare).await??
        };
        // The interface offers to continue or remove it from now on.
        let _ = self.internal.send(Internal::LibraryChanged).await;
        let mut finished = Progress {
            bytes_total: total,
            ..Progress::default()
        };
        self.update.status = DownloadStatus::Running;
        for (depot, (manifest, key)) in depots.iter().zip(contents) {
            let size = manifest.total_size();
            self.update.depot_id = Some(depot.id);
            let job = DownloadJob {
                manifest,
                key,
                target: target.clone(),
            };
            let source = Arc::new(context.client.chunks(depot.source_app, depot.id));
            let (progress, mut watcher) = watch::channel(Progress::default());
            let running = download(
                job,
                source,
                self.controls.clone(),
                progress,
                self.cancel.clone(),
            );
            let mut running = std::pin::pin!(running);
            let summary = loop {
                tokio::select! {
                    result = &mut running => {
                        break result.with_context(|| format!("depot {}", depot.id))?;
                    }
                    Ok(()) = watcher.changed() => {
                        let current = *watcher.borrow_and_update();
                        self.update.progress = combine(&finished, &current);
                        self.ui.send(Event::Download(self.update.clone())).await;
                    }
                }
            };
            finished.bytes_done += size;
            finished.bytes_received += summary.bytes_received;
        }
        // Every file has been compared with its checksum by now.
        let installs = Arc::clone(&self.installs);
        let finish = move || lock(&installs).of(app_id)?.finish(app_id, &game, &files);
        spawn_blocking(finish).await??;
        let _ = self.internal.send(Internal::LibraryChanged).await;
        finished.phase = Phase::Finished;
        self.update.progress = finished;
        Ok(target)
    }
}

/// The depots of components that the app shares with others.
async fn components(
    app: &AppInfo,
    platform: &Platform,
    context: &ContentContext,
) -> Result<Vec<DepotInfo>, ProtoError> {
    let wanted = shared(app);
    let mut sources: Vec<_> = wanted.iter().map(|(source, _)| *source).collect();
    sources.sort_unstable();
    sources.dedup();
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let apps = context.session.app_info(&sources).await?;
    let found = apps
        .iter()
        .flat_map(|source| platform.select(source, &context.owned, PUBLIC_BRANCH));
    Ok(found
        .filter(|depot| wanted.contains(&(depot.source_app, depot.id)))
        .collect())
}

/// Progress of the whole app, given the completed depots and the current one.
fn combine(finished: &Progress, current: &Progress) -> Progress {
    let left_in_depot = current.bytes_total.saturating_sub(current.bytes_done);
    let bytes_done = finished.bytes_done + current.bytes_done;
    let left = finished.bytes_total.saturating_sub(bytes_done);
    Progress {
        bytes_done,
        bytes_total: finished.bytes_total,
        bytes_received: finished.bytes_received + current.bytes_received,
        // Assumes that the remaining depots will be as fast as this one.
        eta: current.eta.filter(|_| left_in_depot > 0).map(|eta| {
            Duration::from_secs_f64(eta.as_secs_f64() * left as f64 / left_in_depot as f64)
        }),
        ..*current
    }
}

/// The install folder chosen by the publisher.
fn folder_name(app: &AppInfo) -> Option<&str> {
    app.data.object("config")?.text("installdir")
}

fn is_transient(error: &anyhow::Error) -> bool {
    let mut causes = error.chain();
    causes.any(|cause| {
        cause
            .downcast_ref::<CdnError>()
            .is_some_and(CdnError::is_transient)
    })
}

/// How long to wait before trying again.
fn retry_delay(attempt: u32) -> Duration {
    Duration::from_secs(5 << attempt.min(5))
}

/// The files of all depots. Later depots replace files of earlier ones.
fn tracked_files<'a>(manifests: impl Iterator<Item = &'a Manifest>) -> Vec<TrackedFile> {
    let mut files = BTreeMap::new();
    for file in manifests.flat_map(|manifest| &manifest.files) {
        let sha1 = file.sha.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = file.path.clone();
        let size = file.size;
        files.insert(path.clone(), TrackedFile { path, size, sha1 });
    }
    files.into_values().collect()
}

/// The order in which downloads run. Only the first one is active.
#[derive(Clone)]
struct Queue {
    entries: Arc<watch::Sender<Vec<(u64, u32)>>>,
}

impl Queue {
    fn new() -> Self {
        Self {
            entries: Arc::new(watch::channel(Vec::new()).0),
        }
    }

    fn join(&self, ticket: u64, app_id: u32) -> Place {
        self.entries
            .send_modify(|entries| entries.push((ticket, app_id)));
        Place {
            ticket,
            queue: self.clone(),
        }
    }

    fn apps(&self) -> Vec<u32> {
        self.entries.borrow().iter().map(|(_, app)| *app).collect()
    }

    /// Moves a waiting download by one place.
    fn shift(&self, app_id: u32, earlier: bool) {
        self.entries.send_modify(|entries| {
            let position = entries.iter().rposition(|(_, app)| *app == app_id);
            match position {
                Some(position) if earlier && position > 1 => entries.swap(position, position - 1),
                Some(position) if !earlier && position > 0 && position + 1 < entries.len() => {
                    entries.swap(position, position + 1);
                }
                _ => {}
            }
        });
    }
}

/// A place in the queue, given up when dropped.
struct Place {
    ticket: u64,
    queue: Queue,
}

impl Place {
    async fn wait_for_turn(&self) {
        let mut entries = self.queue.entries.subscribe();
        let first = |entries: &Vec<(u64, u32)>| {
            entries
                .first()
                .is_some_and(|(ticket, _)| *ticket == self.ticket)
        };
        let _ = entries.wait_for(first).await;
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.queue
            .entries
            .send_modify(|entries| entries.retain(|(ticket, _)| *ticket != self.ticket));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustysteam_library::Refusal;

    #[test]
    fn depots_add_up() {
        let finished = Progress {
            bytes_done: 100,
            bytes_total: 400,
            bytes_received: 50,
            ..Progress::default()
        };
        let current = Progress {
            phase: Phase::Downloading,
            bytes_done: 50,
            bytes_total: 100,
            bytes_received: 20,
            speed: 10,
            disk_speed: 30,
            eta: Some(Duration::from_secs(5)),
            active: 3,
        };
        let total = combine(&finished, &current);
        assert_eq!((total.bytes_done, total.bytes_total), (150, 400));
        assert_eq!(
            (total.bytes_received, total.speed, total.active),
            (70, 10, 3)
        );
        assert_eq!(total.eta, Some(Duration::from_secs(25)));
    }

    #[test]
    fn app_info_says_where_and_what() {
        let text = br#""appinfo" { "config" { "installdir" "Half-Life 2" }
            "depots" { "branches" { "public" { "buildid" "77" } } } }"#;
        let app = AppInfo::from_buffer(5, 0, text).unwrap();
        assert_eq!(folder_name(&app), Some("Half-Life 2"));
        assert_eq!(build_of(&app, PUBLIC_BRANCH), Some(77));
    }

    #[test]
    fn waiting_downloads_can_be_reordered() {
        let queue = Queue::new();
        let places: Vec<_> = (1..=4).map(|app| queue.join(app.into(), app)).collect();
        queue.shift(4, true);
        assert_eq!(queue.apps(), [1, 2, 4, 3]);
        queue.shift(4, true);
        queue.shift(4, true);
        assert_eq!(queue.apps(), [1, 4, 2, 3], "the active one stays first");
        queue.shift(1, false);
        queue.shift(3, false);
        queue.shift(4, false);
        assert_eq!(queue.apps(), [1, 2, 4, 3]);
        drop(places);
        assert!(queue.apps().is_empty());
    }

    #[tokio::test]
    async fn one_download_runs_at_a_time() {
        let queue = Queue::new();
        let (first, second) = (queue.join(1, 7), queue.join(2, 7));
        first.wait_for_turn().await;
        let waiting = second.wait_for_turn();
        let mut waiting = std::pin::pin!(waiting);
        assert!(futures_poll(waiting.as_mut()).await, "still waiting");
        drop(first);
        waiting.await;
    }

    /// Whether a future is not ready yet.
    async fn futures_poll(future: std::pin::Pin<&mut impl Future>) -> bool {
        tokio::time::timeout(Duration::from_millis(20), future)
            .await
            .is_err()
    }

    #[test]
    fn network_errors_are_retried_and_refusals_are_not() {
        let network = anyhow::Error::from(CdnError::Status(503)).context("depot 1");
        assert!(is_transient(&network));
        let refusal = rustysteam_library::LibraryError::from(Refusal::BadFolderName);
        assert!(!is_transient(&refusal.into()));
        assert_eq!(retry_delay(0), Duration::from_secs(5));
        assert_eq!(retry_delay(99), Duration::from_secs(160));
    }

    async fn anonymous() -> Result<(ContentContext, rustysteam_proto::SessionStreams)> {
        let servers = rustysteam_proto::session::discover_servers().await?;
        let logon = rustysteam_proto::Logon::Anonymous;
        let (session, streams) = CmSession::connect(&servers, logon).await?;
        let owned = Arc::new(session.entitlements().await?);
        let client = ContentClient::connect(session.clone(), Arc::clone(&owned)).await?;
        let context = ContentContext {
            session,
            client,
            owned,
        };
        Ok((context, streams))
    }

    /// Finds the component that a real game asks for. Its files need an account.
    #[tokio::test]
    #[ignore = "asks Steam"]
    async fn shared_components_of_a_game_are_found() -> Result<()> {
        const GAME: u32 = 928840;
        const DIRECTX: u32 = 228990;
        let (mut context, _streams) = anonymous().await?;
        let apps = context.session.app_info(&[GAME]).await?;
        let platform = Platform {
            os: "windows".into(),
            architecture: "64".into(),
            language: "english".into(),
        };
        let found = components(&apps[0], &platform, &context).await?;
        assert!(found.is_empty(), "there is no license");
        context.owned = Arc::new(Entitlements::from_packages(&[
            rustysteam_proto::PackageInfo {
                id: 0,
                apps: [228980].into(),
                depots: [DIRECTX].into(),
            },
        ]));
        let found = components(&apps[0], &platform, &context).await?;
        assert_eq!((found.len(), found[0].id), (1, DIRECTX));
        assert_eq!(found[0].source_app, 228980);
        Ok(())
    }

    /// Installs, damages, repairs and removes a free app that Steam hands out to everyone.
    #[tokio::test]
    #[ignore = "downloads from Steam"]
    async fn a_free_app_goes_through_its_whole_life() -> Result<()> {
        const APP: u32 = 1007;
        let dir = tempfile::tempdir()?;
        let (libraries, errors) = rustysteam_library::Libraries::open(&[dir.path().to_owned()]);
        assert!(errors.is_empty());
        let root = libraries.iter().next().unwrap().root().to_owned();
        let installs: Installs = Arc::new(std::sync::Mutex::new(libraries));

        let (context, _streams) = anonymous().await?;
        let (_content, content) = watch::channel(Some(context));
        let (events, mut received) = mpsc::channel(1024);
        let ui = UiSender {
            events,
            wake: Arc::new(|| {}),
        };
        let (internal, _changes) = mpsc::channel(64);
        let cancel = CancellationToken::new();
        let limits = (8, 0);
        let installs_too = Arc::clone(&installs);
        let mut downloads = Downloads::new(ui, content, installs_too, internal, limits, cancel);
        let request = || DownloadRequest {
            app_id: APP,
            name: "Test".into(),
            library: root.clone(),
            platform: Platform::current("english"),
            branch: None,
            without_dlc: BTreeSet::new(),
            with_components: false,
        };
        let mut finished = async || loop {
            if let Some(Event::Download(update)) = received.recv().await
                && !update.status.is_active()
            {
                return update;
            }
        };

        downloads.start(request());
        let update = finished().await;
        let DownloadStatus::Finished { path } = update.status else {
            panic!("{:?}", update.status);
        };
        let whole = update.progress.bytes_received;
        assert!(whole > 0);
        let (state, files) = {
            let mut libraries = lock(&installs);
            let library = libraries.of(APP)?;
            (library.games()[&APP].state, library.tracked_files(APP)?)
        };
        assert_eq!(state, GameState::Installed);
        let largest = files.iter().max_by_key(|file| file.size).unwrap();
        let victim = path.join(&largest.path);
        let mut data = std::fs::read(&victim)?;
        let original = data.clone();
        data[0] ^= 1;
        std::fs::write(&victim, data)?;

        // The previous task gives up its place right after reporting.
        tokio::time::sleep(Duration::from_millis(200)).await;
        downloads.start(request());
        let update = finished().await;
        assert!(matches!(update.status, DownloadStatus::Finished { .. }));
        let repaired = update.progress.bytes_received;
        println!(
            "{} files, {whole} bytes received, {repaired} to repair",
            files.len()
        );
        assert!(repaired > 0 && repaired < whole);
        assert!(std::fs::read(&victim)? == original);

        std::fs::write(path.join("save.dat"), b"mine")?;
        let removed = lock(&installs).of(APP)?.uninstall(APP, false)?;
        assert_eq!(removed.kept, 1);
        let left: Vec<_> = std::fs::read_dir(&path)?.collect();
        assert_eq!(left.len(), 1, "only the added file is left");
        Ok(())
    }
}
