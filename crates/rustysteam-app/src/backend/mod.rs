//! Everything that is not user interface.
//!
//! A single task, the [`Actor`], owns the state and processes [`Command`]s one after another.
//! It never waits for the network itself: long operations are tasks that report back.

mod community;
mod downloads;
mod play;
mod shop;
mod web;

pub use community::{Action, Answer, Query};
pub use downloads::{DownloadStatus, DownloadUpdate};
pub use web::WebPage;

use crate::settings::{self, Settings};
use crate::storage::{Inspector, Storage};
use anyhow::{Context as _, Result};
use downloads::{ContentContext, DownloadRequest, Downloads};
use play::{PlayRequest, Program, Sessions};
use rustysteam_auth::flow::Login;
use rustysteam_auth::store::default_store;
use rustysteam_auth::tokens;
use rustysteam_auth::{
    AuthError, AuthEvent, Authenticator, ExposeSecret, SecretString, SessionVault, StoredSession,
    WebApiTransport,
};
use rustysteam_cdn::{ContentClient, Platform};
use rustysteam_community::WebClient;
use rustysteam_friends::{
    ConnectionState, EndReason, FriendsCommand, FriendsEvent, PersonaState, SteamConnector,
    supervise,
};
use rustysteam_library::account::{self, AccountInfo, Achievement, Playtime, Progress};
use rustysteam_library::components::{self, Installer};
use rustysteam_library::launch::{self, Compatibility, LaunchOption};
use rustysteam_library::managed::{RemovalPlan, Removed};
use rustysteam_library::{
    AppMetadata, Libraries, Library, MetadataCache, desktop, find_steam_root, steam_client,
};
use rustysteam_proto::CmSession;
use rustysteam_proto::session::License;
use rustysteam_store::{
    AppPage, Artwork, Extras, Listing, NewsItem, Picture, StoreClient, StoreItem, Storefront, Tag,
};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, watch};
use tokio::task::spawn_blocking;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, trace, warn};

const KEYRING_SERVICE: &str = "rustysteam";
const LICENSE_SETTLE: Duration = Duration::from_secs(2);
const COMMAND_CAPACITY: usize = 64;
const EVENT_CAPACITY: usize = 1024;
const ARTWORK_CAPACITY: usize = 256;
/// Decoded pictures take up to 2 MB each, so few of them may wait.
const PICTURE_CAPACITY: usize = 8;
/// How often to look for games that Steam has installed or removed.
const RESCAN_INTERVAL: Duration = Duration::from_secs(45);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// From the user interface to the backend.
pub enum Command {
    /// With `remember`, the login is kept in the credential store of the system.
    LoginWithQr {
        remember: bool,
    },
    LoginWithPassword {
        account: String,
        password: SecretString,
        remember: bool,
    },
    GuardCode(SecretString),
    CancelLogin,
    SignOut,
    /// Connects again after Steam or the user ended the session.
    Reconnect,
    ScanLibrary,
    /// Fetches the metadata of all owned apps anew.
    RefreshOwned,
    /// Starts a game's own program.
    Play {
        app_id: u32,
        folder: PathBuf,
        option: LaunchOption,
        arguments: String,
        uses_vac: bool,
    },
    /// Starts a program that the user has added to the library.
    PlayOwn {
        id: u32,
        program: PathBuf,
        arguments: String,
    },
    /// Puts a shortcut on the desktop that starts a game through this program.
    CreateShortcut {
        app_id: u32,
        name: String,
        /// Where to take the icon from.
        icon: Option<PathBuf>,
    },
    /// Whether to start together with the computer.
    SetAutostart(bool),
    /// Ends a game that was started by RustySteam.
    StopGame(u32),
    /// Opens the official client.
    OpenSteam,
    /// Asks the official client to start a game.
    PlayInSteam(u32),
    /// Installs, updates, continues or repairs a game.
    Download {
        app_id: u32,
        name: String,
        /// Root of a RustySteam library.
        library: PathBuf,
        language: String,
        branch: Option<String>,
        without_dlc: BTreeSet<u32>,
        with_components: bool,
    },
    /// Lists installers of shared components in a game's folder.
    FindInstallers {
        app_id: u32,
        folder: PathBuf,
    },
    OpenInstaller {
        folder: PathBuf,
        installer: Installer,
    },
    Community(Query),
    CommunityAction(Action),
    /// Works out what uninstalling would delete.
    PlanRemoval(u32),
    /// Deletes a managed game, and with `include_extra` also files added to its folder.
    Uninstall {
        app_id: u32,
        include_extra: bool,
    },
    /// Changes the place of a waiting download.
    ShiftDownload {
        app_id: u32,
        earlier: bool,
    },
    OpenFolder(PathBuf),
    SetLibraryFolders(Vec<PathBuf>),
    /// Whether to list games of the official client as well.
    DetectSteam(bool),
    /// Whether to restart the official client so that it finds new games.
    RestartSteam(bool),
    /// Deletes cached pictures.
    ClearCache,
    PauseDownload {
        app_id: u32,
        paused: bool,
    },
    StopDownload {
        app_id: u32,
    },
    SetLimits {
        concurrency: usize,
        /// Bytes per second, 0 for no limit.
        bandwidth: u64,
    },
    SetPersona(PersonaState),
    Friends(FriendsCommand),
    LoadStorefront,
    SearchStore(String),
    LoadStorePage(u32),
    /// Reviews, players, DLC and similar apps.
    LoadExtras {
        app_id: u32,
        dlc: Vec<u32>,
    },
    LoadCategories,
    /// Best-selling apps, optionally with a tag or only discounted ones.
    Browse(Browse),
    LoadWishlist,
    /// Announcements of these apps.
    LoadNews(Vec<u32>),
    LoadAchievements(u32),
    /// Looks up artwork of apps the account does not own.
    LoadListings(Vec<u32>),
    /// Opens one of Steam's web pages in the user's browser.
    OpenWeb(WebPage),
    /// Opens an address that a page of Steam has led to in the user's browser.
    OpenAddress(String),
    /// Shows an address in the official client.
    OpenInSteam(String),
    /// Prepares one of Steam's web pages for display inside the window.
    PrepareWeb(WebPage),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Browse {
    pub tag: Option<u32>,
    pub discounted: bool,
}

/// From the backend to the user interface.
pub enum Event {
    /// The stored session, if any, has been looked up.
    Ready {
        remembers_login: bool,
    },
    Auth(AuthEvent),
    LoginFailed(String),
    SignedIn {
        account: String,
    },
    SignedOut,
    Connection(ConnectionState),
    Library(Library),
    Storage(Storage),
    Uninstalled {
        app_id: u32,
        removed: Removed,
    },
    RemovalPlan(RemovalPlan),
    Installers {
        app_id: u32,
        installers: Vec<Installer>,
    },
    Community {
        query: Query,
        result: Result<Answer, String>,
    },
    /// Show this address. With the token, the page recognizes the account.
    Web {
        url: String,
        login: Option<(u64, SecretString)>,
    },
    /// What installed games need in order to run.
    Compatibility(HashMap<u32, Compatibility>),
    /// A game was not started because the official client is closed or not signed in.
    SteamNotReady {
        app_id: u32,
    },
    /// Games started by RustySteam that are running.
    Running(BTreeSet<u32>),
    /// A game that was started here has ended.
    Played {
        app_id: u32,
        seconds: u64,
    },
    /// The order of the downloads.
    Queue(Vec<u32>),
    Owned(Vec<AppMetadata>),
    Friends(FriendsEvent),
    Download(DownloadUpdate),
    Storefront(Result<Storefront, String>),
    SearchResults {
        term: String,
        result: Result<Vec<StoreItem>, String>,
    },
    StorePage {
        app_id: u32,
        result: Result<Box<AppPage>, String>,
    },
    Extras {
        app_id: u32,
        extras: Box<Extras>,
    },
    Categories(Vec<Tag>),
    BrowseResults {
        query: Browse,
        result: Result<Vec<StoreItem>, String>,
    },
    Wishlist(Result<Vec<StoreItem>, String>),
    News(Vec<NewsItem>),
    Listings(Vec<Listing>),
    Account(AccountInfo),
    Playtimes(HashMap<u32, Playtime>),
    Progress(HashMap<u32, Progress>),
    Achievements {
        app_id: u32,
        achievements: Vec<Achievement>,
    },
    /// Something the user should read.
    Notice(String),
}

/// Called whenever something is waiting to be received. Must return quickly.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Delivers events and wakes the window up.
#[derive(Clone)]
struct UiSender {
    events: mpsc::Sender<Event>,
    wake: Waker,
}

impl UiSender {
    async fn send(&self, event: Event) {
        if self.events.send(event).await.is_ok() {
            (self.wake)();
        }
    }

    async fn notice(&self, text: impl Into<String>) {
        self.send(Event::Notice(text.into())).await;
    }
}

/// The user interface's end.
pub struct Backend {
    commands: mpsc::Sender<Command>,
    pub events: mpsc::Receiver<Event>,
    artwork: mpsc::Sender<Artwork>,
    /// `None` for artwork that does not exist.
    pub pictures: mpsc::Receiver<(Artwork, Option<Picture>)>,
    cancel: CancellationToken,
    runtime: Option<Runtime>,
}

impl Backend {
    /// With `resume`, signs in with the stored login and looks for installed games.
    pub fn start(settings: &Settings, wake: Waker, resume: bool) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rustysteam-worker")
            .enable_all()
            .build()
            .context("could not start the async runtime")?;
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (event_tx, events) = mpsc::channel(EVENT_CAPACITY);
        let cancel = CancellationToken::new();
        let ui = UiSender {
            events: event_tx,
            wake,
        };
        let auth = Authenticator::new(WebApiTransport::new()?);
        let store = StoreClient::new()?;
        let (artwork, artwork_rx) = mpsc::channel(ARTWORK_CAPACITY);
        let (picture_tx, pictures) = mpsc::channel(PICTURE_CAPACITY);
        runtime.spawn(shop::load_artwork(
            store.clone(),
            artwork_dir(),
            settings
                .detect_steam
                .then(|| find_steam_root().ok())
                .flatten(),
            artwork_rx,
            picture_tx,
            ui.clone(),
        ));
        let (internal, internal_rx) = mpsc::channel(8);
        let (content, content_rx) = watch::channel(None);
        let (libraries, errors) = Libraries::open(&settings.library_folders);
        for error in errors {
            warn!(%error, "could not open a library");
        }
        let installs = Arc::new(Mutex::new(libraries));
        let actor = Actor {
            auth,
            store,
            community: WebClient::new()?,
            vault: None,
            login: None,
            account: None,
            session: None,
            generation: 0,
            persona: watch::channel(settings.persona()).0,
            library: Arc::default(),
            downloads: Downloads::new(
                ui.clone(),
                content_rx,
                Arc::clone(&installs),
                internal.clone(),
                (settings.concurrency, settings.bandwidth),
                cancel.child_token(),
            ),
            sessions: Sessions::new(
                ui.clone(),
                Arc::clone(&installs),
                internal.clone(),
                cancel.child_token(),
            ),
            inspector: Arc::default(),
            detect_steam: settings.detect_steam,
            restart_steam: settings.restart_steam,
            registering: Arc::default(),
            told: Arc::default(),
            remembered: true,
            installs,
            content: Arc::new(content),
            internal,
            cancel: cancel.clone(),
            ui,
        };
        runtime.spawn(actor.run(command_rx, internal_rx, resume));
        Ok(Self {
            commands,
            events,
            artwork,
            pictures,
            cancel,
            runtime: Some(runtime),
        })
    }

    /// Returns `false` if the backend is overloaded or gone.
    pub fn send(&self, command: Command) -> bool {
        self.commands.try_send(command).is_ok()
    }

    /// Returns `false` if too many requests are waiting; ask again later.
    pub fn request_picture(&self, artwork: Artwork) -> bool {
        self.artwork.try_send(artwork).is_ok()
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(SHUTDOWN_TIMEOUT);
        }
    }
}

/// Shared by everything that installs or removes games, one at a time.
type Installs = Arc<Mutex<Libraries>>;

fn lock(installs: &Installs) -> MutexGuard<'_, Libraries> {
    installs.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Results of background tasks that change the actor's state.
enum Internal {
    Resumed(SessionVault, Result<Option<StoredSession>, AuthError>),
    LoginFinished {
        result: Result<Login, AuthError>,
        remember: bool,
    },
    /// The refresh token was replaced by a newer one.
    Renewed(StoredSession),
    /// The supervisor of this generation gave up.
    ConnectionEnded(u64, EndReason),
    /// This program has installed or removed a game.
    LibraryChanged,
}

struct LoginTask {
    cancel: CancellationToken,
    codes: mpsc::Sender<SecretString>,
}

struct AccountTask {
    cancel: CancellationToken,
    friends: mpsc::Sender<FriendsCommand>,
    session: watch::Receiver<Option<CmSession>>,
    /// Asks for the owned apps to be fetched again.
    refresh: mpsc::Sender<()>,
}

struct Actor {
    auth: Authenticator<WebApiTransport>,
    store: StoreClient,
    community: WebClient,
    /// `None` until the credential store has been opened.
    vault: Option<SessionVault>,
    login: Option<LoginTask>,
    account: Option<AccountTask>,
    session: Option<StoredSession>,
    /// Counts sign-ins, to recognize messages from an earlier one.
    generation: u64,
    persona: watch::Sender<PersonaState>,
    /// What was found by the last scan.
    library: Arc<Mutex<Option<(Library, Storage)>>>,
    installs: Installs,
    sessions: Sessions,
    inspector: Arc<Mutex<Inspector>>,
    detect_steam: bool,
    restart_steam: bool,
    /// Held while the official client is told about games.
    registering: Arc<tokio::sync::Mutex<()>>,
    /// Whether the user knows that the official client could not be restarted.
    told: Arc<AtomicBool>,
    /// Whether the current login may be stored.
    remembered: bool,
    downloads: Downloads,
    content: Arc<watch::Sender<Option<ContentContext>>>,
    internal: mpsc::Sender<Internal>,
    cancel: CancellationToken,
    ui: UiSender,
}

impl Actor {
    async fn run(
        mut self,
        mut commands: mpsc::Receiver<Command>,
        mut internal: mpsc::Receiver<Internal>,
        resume: bool,
    ) {
        if resume {
            self.resume_session();
        }
        // The first tick is immediate.
        let mut rescan = tokio::time::interval(RESCAN_INTERVAL);
        rescan.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let cancel = self.cancel.clone();
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = rescan.tick(), if resume => {
                    self.scan_library();
                    self.register_with_steam();
                }
                Some(message) = internal.recv() => self.handle_internal(message).await,
                command = commands.recv() => match command {
                    Some(command) => self.handle(command).await,
                    None => break,
                },
            }
        }
        self.disconnect().await;
    }

    async fn handle(&mut self, command: Command) {
        match command {
            Command::LoginWithQr { remember } => self.start_login(None, remember).await,
            Command::LoginWithPassword {
                account,
                password,
                remember,
            } => {
                self.start_login(Some((account, password)), remember).await;
            }
            Command::GuardCode(code) => {
                if let Some(login) = &self.login
                    && login.codes.try_send(code).is_err()
                {
                    self.ui
                        .notice("The previous code is still being checked")
                        .await;
                }
            }
            Command::CancelLogin => {
                if let Some(login) = self.login.take() {
                    login.cancel.cancel();
                }
            }
            Command::SignOut => {
                self.disconnect().await;
                self.forget().await;
                self.ui.send(Event::SignedOut).await;
            }
            Command::Reconnect => {
                if let Some(session) = self.session.clone() {
                    self.disconnect().await;
                    self.sign_in(session).await;
                }
            }
            Command::ScanLibrary => self.scan_library(),
            Command::RefreshOwned => {
                if let Some(account) = &self.account {
                    // A full queue means that a refresh is already due.
                    let _ = account.refresh.try_send(());
                }
            }
            Command::Play {
                app_id,
                folder,
                option,
                arguments,
                uses_vac,
            } => self.sessions.start(PlayRequest {
                app_id,
                program: Program::Game {
                    folder,
                    option,
                    uses_vac,
                },
                arguments,
            }),
            Command::PlayOwn {
                id,
                program,
                arguments,
            } => self.sessions.start(PlayRequest {
                app_id: id,
                program: Program::Own(program),
                arguments,
            }),
            Command::CreateShortcut { app_id, name, icon } => {
                self.with_own_path("The shortcut is on your desktop", move |path| {
                    let arguments = format!("--play {app_id}");
                    desktop::create_shortcut(&name, path, &arguments, icon.as_deref())
                });
            }
            Command::SetAutostart(on) => {
                let done = if on {
                    "RustySteam will start with your computer"
                } else {
                    "RustySteam no longer starts with your computer"
                };
                self.with_own_path(done, move |path| {
                    desktop::set_autostart(path, "--hidden", on)
                });
            }
            Command::StopGame(app_id) => self.sessions.stop(app_id),
            Command::PlayInSteam(app_id) => {
                self.in_background(move || launch::start_in_steam(app_id));
            }
            Command::OpenSteam => self.in_background(launch::open_steam),
            Command::OpenFolder(path) => {
                self.in_background(move || launch::open_folder(&path));
            }
            Command::PlanRemoval(app_id) => self.plan_removal(app_id),
            Command::ShiftDownload { app_id, earlier } => {
                let order = self.downloads.shift(app_id, earlier);
                self.ui.send(Event::Queue(order)).await;
            }
            Command::SetLibraryFolders(folders) => self.open_libraries(folders),
            Command::DetectSteam(detect) => {
                self.detect_steam = detect;
                self.scan_library();
            }
            Command::RestartSteam(restart) => {
                self.restart_steam = restart;
                self.told.store(false, Ordering::Relaxed);
            }
            Command::ClearCache => self.clear_cache(),
            Command::Download {
                app_id,
                name,
                library,
                language,
                branch,
                without_dlc,
                with_components,
            } => self.downloads.start(DownloadRequest {
                app_id,
                name,
                library,
                platform: Platform::current(language),
                branch,
                without_dlc,
                with_components,
            }),
            Command::Uninstall {
                app_id,
                include_extra,
            } => {
                if !self.downloads.uninstall(app_id, include_extra) {
                    self.ui.notice("Stop the download first").await;
                }
            }
            Command::PauseDownload { app_id, paused } => self.downloads.pause(app_id, paused),
            Command::StopDownload { app_id } => self.downloads.stop(app_id),
            Command::SetLimits {
                concurrency,
                bandwidth,
            } => self.downloads.set_limits(concurrency, bandwidth),
            Command::SetPersona(state) => {
                self.persona.send_replace(state);
            }
            Command::LoadStorefront => shop::storefront(self.store.clone(), self.ui.clone()),
            Command::SearchStore(term) => shop::search(self.store.clone(), term, self.ui.clone()),
            Command::LoadStorePage(app_id) => {
                shop::page(self.store.clone(), app_id, self.ui.clone());
            }
            Command::LoadExtras { app_id, dlc } => {
                shop::extras(self.store.clone(), app_id, dlc, self.ui.clone());
            }
            Command::OpenWeb(page) => {
                let steam_id = self.session.as_ref().map(StoredSession::steam_id);
                match page.url(steam_id) {
                    Some(url) => shop::open_page(url, self.ui.clone()),
                    None => self.ui.notice("Sign in to open this page").await,
                }
            }
            Command::OpenAddress(url) => shop::open_page(url, self.ui.clone()),
            Command::OpenInSteam(url) => {
                self.in_background(move || launch::open_page_in_steam(&url));
            }
            Command::PrepareWeb(page) => self.prepare_web(&page).await,
            Command::Community(query) => {
                community::look_up(self.asker(), query, self.ui.clone());
            }
            Command::CommunityAction(action) => {
                community::act(self.asker(), action, self.ui.clone());
            }
            Command::FindInstallers { app_id, folder } => {
                let ui = self.ui.clone();
                tokio::spawn(async move {
                    let find = move || components::installers(&folder);
                    if let Ok(installers) = spawn_blocking(find).await {
                        ui.send(Event::Installers { app_id, installers }).await;
                    }
                });
            }
            Command::OpenInstaller { folder, installer } => {
                self.in_background(move || components::open_installer(&folder, &installer));
            }
            Command::LoadCategories => shop::categories(self.store.clone(), self.ui.clone()),
            Command::Browse(query) => shop::browse(self.store.clone(), query, self.ui.clone()),
            Command::LoadWishlist => {
                if let Some(session) = &self.session {
                    shop::wishlist(self.store.clone(), session.steam_id(), self.ui.clone());
                }
            }
            Command::LoadNews(apps) => shop::news(self.store.clone(), apps, self.ui.clone()),
            Command::LoadListings(apps) => {
                shop::listings(self.store.clone(), apps, self.ui.clone());
            }
            Command::LoadAchievements(app_id) => self.load_achievements(app_id),
            Command::Friends(command) => {
                let sent = self
                    .account
                    .as_ref()
                    .is_some_and(|account| account.friends.try_send(command).is_ok());
                if !sent {
                    self.ui.notice("Not connected to Steam").await;
                }
            }
        }
    }

    async fn handle_internal(&mut self, message: Internal) {
        match message {
            Internal::Resumed(vault, result) => {
                let remembers_login = vault.is_persistent();
                self.vault = Some(vault);
                self.ui.send(Event::Ready { remembers_login }).await;
                match result {
                    Ok(Some(session)) if self.session.is_none() => self.sign_in(session).await,
                    Ok(_) => {}
                    Err(error) => {
                        warn!(%error, "could not load the stored session");
                        self.ui
                            .notice(format!("Could not load the saved login: {error}"))
                            .await;
                    }
                }
            }
            Internal::LoginFinished { result, remember } => {
                self.login = None;
                match result {
                    Ok(login) => {
                        self.remembered = remember;
                        if let Some(vault) = &self.vault
                            && let Err(error) = if remember {
                                vault.remember(&login).await
                            } else {
                                // An earlier login must not come back instead of this one.
                                vault.forget().await
                            }
                        {
                            warn!(%error, "could not store the session");
                            self.ui
                                .notice(format!("The login was not saved: {error}"))
                                .await;
                        }
                        self.disconnect().await;
                        self.sign_in(login.session).await;
                    }
                    Err(AuthError::Cancelled) => {}
                    Err(error) => {
                        warn!(%error, "login failed");
                        self.ui.send(Event::LoginFailed(error.to_string())).await;
                    }
                }
            }
            Internal::Renewed(session) => {
                // The user may have signed out or switched accounts in the meantime.
                let is_current = self
                    .session
                    .as_ref()
                    .is_some_and(|current| current.steam_id() == session.steam_id());
                if is_current {
                    info!("renewed the refresh token");
                    if self.remembered
                        && let Some(vault) = &self.vault
                        && let Err(error) = vault.replace(session.clone()).await
                    {
                        warn!(%error, "could not store the renewed session");
                    }
                    self.session = Some(session);
                }
            }
            Internal::ConnectionEnded(generation, reason) if generation == self.generation => {
                self.disconnect().await;
                if reason == EndReason::Rejected {
                    self.forget().await;
                    self.ui.send(Event::SignedOut).await;
                    self.ui
                        .notice("Steam rejected the login. Please sign in again")
                        .await;
                }
            }
            Internal::ConnectionEnded(..) => {}
            Internal::LibraryChanged => {
                self.scan_library();
                self.register_with_steam();
            }
        }
    }

    /// Opens the credential store and tries the session from last time.
    fn resume_session(&self) {
        let internal = self.internal.clone();
        tokio::spawn(async move {
            let store = match spawn_blocking(|| default_store(KEYRING_SERVICE)).await {
                Ok(store) => store,
                Err(error) => {
                    error!(%error, "could not open a credential store");
                    Arc::new(rustysteam_auth::MemoryStore::default())
                }
            };
            let vault = SessionVault::new(store);
            let result = vault.resume(SystemTime::now()).await;
            let _ = internal.send(Internal::Resumed(vault, result)).await;
        });
    }

    /// Starts a login, by password if given and by QR code otherwise.
    async fn start_login(&mut self, credentials: Option<(String, SecretString)>, remember: bool) {
        if let Some(previous) = self.login.take() {
            previous.cancel.cancel();
        }
        let cancel = self.cancel.child_token();
        let (codes, mut code_rx) = mpsc::channel(1);
        let (event_tx, mut event_rx) = mpsc::channel(8);
        self.login = Some(LoginTask {
            cancel: cancel.clone(),
            codes,
        });
        let ui = self.ui.clone();
        let forward_cancel = cancel.clone();
        tokio::spawn(async move {
            while let Some(event) = event_rx.recv().await
                && !forward_cancel.is_cancelled()
            {
                ui.send(Event::Auth(event)).await;
            }
        });
        let auth = self.auth.clone();
        let vault = self.vault.clone();
        let internal = self.internal.clone();
        tokio::spawn(async move {
            let result = match &credentials {
                None => auth.login_with_qr(&event_tx, &cancel).await,
                Some((account, password)) => {
                    let guard = match &vault {
                        // Without it, Steam simply asks for a code.
                        Some(vault) => vault.guard_data(account).await.ok().flatten(),
                        None => None,
                    };
                    auth.login_with_credentials(
                        account,
                        password,
                        guard.as_ref(),
                        &event_tx,
                        &mut code_rx,
                        &cancel,
                    )
                    .await
                }
            };
            // A cancelled login may have been replaced by another one already.
            if !matches!(result, Err(AuthError::Cancelled)) {
                let _ = internal
                    .send(Internal::LoginFinished { result, remember })
                    .await;
            }
        });
    }

    /// Connects with a refresh token and keeps the connection alive.
    async fn sign_in(&mut self, stored: StoredSession) {
        self.generation += 1;
        let generation = self.generation;
        let cancel = self.cancel.child_token();
        let (friends, friends_rx) = mpsc::channel(32);
        let (friend_events, mut friend_event_rx) = mpsc::channel(64);
        let (session_tx, session) = watch::channel(None);
        let (state_tx, mut state) = watch::channel(ConnectionState::default());
        let (refresh, refresh_rx) = mpsc::channel(1);

        let token = stored.refresh_token().clone();
        let connector = SteamConnector::new(
            stored.account().to_owned(),
            move || token.expose_secret().to_owned(),
            session_tx,
            self.persona.subscribe(),
            friends_rx,
            friend_events,
        );
        self.ui
            .send(Event::SignedIn {
                account: stored.account().to_owned(),
            })
            .await;
        tokio::spawn(supervise(connector, state_tx, cancel.clone()));

        let ui = self.ui.clone();
        tokio::spawn(async move {
            while let Some(event) = friend_event_rx.recv().await {
                ui.send(Event::Friends(event)).await;
            }
        });
        let ui = self.ui.clone();
        let internal = self.internal.clone();
        tokio::spawn(async move {
            while state.changed().await.is_ok() {
                let current = *state.borrow_and_update();
                ui.send(Event::Connection(current)).await;
                if let ConnectionState::Ended(reason) = current {
                    let message = Internal::ConnectionEnded(generation, reason);
                    let _ = internal.send(message).await;
                }
            }
        });
        if tokens::needs_renewal(&stored, SystemTime::now()) {
            let (stored, internal) = (stored.clone(), self.internal.clone());
            let mut session = session.clone();
            tokio::spawn(async move {
                let cm = match session.wait_for(Option::is_some).await {
                    Ok(cm) => cm.clone(),
                    Err(_) => return,
                };
                let Some(cm) = cm else { return };
                match tokens::renew(&cm, &stored).await {
                    Ok(Some(renewed)) => {
                        let _ = internal.send(Internal::Renewed(renewed)).await;
                    }
                    Ok(None) => {}
                    Err(error) => warn!(%error, "could not renew the refresh token"),
                }
            });
        }
        tokio::spawn(follow_session(
            session.clone(),
            Arc::clone(&self.content),
            self.store.clone(),
            Arc::clone(&self.installs),
            refresh_rx,
            self.ui.clone(),
            cancel.clone(),
        ));
        self.session = Some(stored);
        self.account = Some(AccountTask {
            cancel,
            friends,
            session,
            refresh,
        });
    }

    /// Runs something that blocks and only reports errors.
    fn in_background(
        &self,
        work: impl FnOnce() -> rustysteam_library::Result<()> + Send + 'static,
    ) {
        let ui = self.ui.clone();
        tokio::spawn(async move {
            match spawn_blocking(work).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => ui.notice(error.to_string()).await,
                Err(error) => error!(%error, "background work failed"),
            }
        });
    }

    /// Does something with the path of this program, and says so when it has worked.
    fn with_own_path(
        &self,
        done: &'static str,
        work: impl FnOnce(&std::path::Path) -> rustysteam_library::Result<()> + Send + 'static,
    ) {
        let ui = self.ui.clone();
        tokio::spawn(async move {
            let work = move || {
                let path = std::env::current_exe().map_err(|error| error.to_string())?;
                work(&path).map_err(|error| error.to_string())
            };
            match spawn_blocking(work).await {
                Ok(Ok(())) => ui.notice(done).await,
                Ok(Err(error)) => ui.notice(error).await,
                Err(error) => error!(%error, "background work failed"),
            }
        });
    }

    fn plan_removal(&self, app_id: u32) {
        let ui = self.ui.clone();
        let installs = Arc::clone(&self.installs);
        tokio::spawn(async move {
            let plan = move || lock(&installs).of(app_id)?.removal_plan(app_id);
            match spawn_blocking(plan).await {
                Ok(Ok(plan)) => ui.send(Event::RemovalPlan(plan)).await,
                Ok(Err(error)) => ui.notice(error.to_string()).await,
                Err(error) => error!(%error, "could not look at a game"),
            }
        });
    }

    fn open_libraries(&self, folders: Vec<PathBuf>) {
        let ui = self.ui.clone();
        let installs = Arc::clone(&self.installs);
        let internal = self.internal.clone();
        tokio::spawn(async move {
            let open = move || {
                // Locked first, so that nothing is changed between reading and replacing.
                let mut current = lock(&installs);
                let (libraries, errors) = Libraries::open(&folders);
                *current = libraries;
                errors
            };
            if let Ok(errors) = spawn_blocking(open).await {
                for error in errors {
                    ui.notice(format!("Could not open a library: {error}"))
                        .await;
                }
            }
            let _ = internal.send(Internal::LibraryChanged).await;
        });
    }

    fn clear_cache(&self) {
        let ui = self.ui.clone();
        tokio::spawn(async move {
            let clear = || match std::fs::remove_dir_all(artwork_dir()) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
            match spawn_blocking(clear).await {
                Ok(Ok(())) => ui.notice("The picture cache is empty now").await,
                Ok(Err(error)) => {
                    ui.notice(format!("Could not clear the cache: {error}"))
                        .await
                }
                Err(error) => error!(%error, "could not clear the cache"),
            }
        });
    }

    /// The session, while there is a connection.
    fn cm(&self) -> Option<CmSession> {
        let account = self.account.as_ref()?;
        account.session.borrow().clone()
    }

    fn asker(&self) -> community::Asker {
        community::Asker {
            session: self.cm(),
            stored: self.session.clone(),
            web: self.community.clone(),
        }
    }

    /// Signs the account in to a page inside the window. The token comes over the connection to
    /// Steam; the refresh token itself never leaves this program for that.
    async fn prepare_web(&self, page: &WebPage) {
        let steam_id = self.session.as_ref().map(StoredSession::steam_id);
        let Some(url) = page.url(steam_id) else {
            self.ui.notice("Sign in to open this page").await;
            return;
        };
        let (stored, cm, ui) = (self.session.clone(), self.cm(), self.ui.clone());
        tokio::spawn(async move {
            let mut login = None;
            if let (Some(stored), Some(cm)) = (stored, cm) {
                match tokens::web_token(&cm, &stored).await {
                    Ok(token) => login = Some((stored.steam_id(), token)),
                    // The page still works, the user just has to sign in on it.
                    Err(error) => warn!(%error, "could not sign in to Steam's web pages"),
                }
            }
            ui.send(Event::Web { url, login }).await;
        });
    }

    fn load_achievements(&self, app_id: u32) {
        let session = self
            .account
            .as_ref()
            .and_then(|account| account.session.borrow().clone());
        let Some(session) = session else { return };
        let ui = self.ui.clone();
        tokio::spawn(async move {
            match account::achievements(&session, app_id).await {
                Ok(achievements) => {
                    let unlocked = achievements.iter().filter(|entry| entry.unlocked.is_some());
                    let (unlocked, total) = (unlocked.count(), achievements.len());
                    debug!(app_id, unlocked, total, "achievements loaded");
                    ui.send(Event::Achievements {
                        app_id,
                        achievements,
                    })
                    .await;
                }
                Err(error) => warn!(app_id, %error, "could not load achievements"),
            }
        });
    }

    async fn disconnect(&mut self) {
        if let Some(account) = self.account.take() {
            let session = account.session.borrow().clone();
            if let Some(session) = session {
                let _ = tokio::time::timeout(Duration::from_secs(2), session.log_off()).await;
            }
            account.cancel.cancel();
        }
        self.content.send_replace(None);
    }

    async fn forget(&mut self) {
        self.session = None;
        self.store.set_country(None);
        if let Some(vault) = &self.vault
            && let Err(error) = vault.forget().await
        {
            warn!(%error, "could not delete the stored session");
            self.ui
                .notice(format!("The saved login could not be deleted: {error}"))
                .await;
        }
    }

    /// Tells the official client about games that were installed or removed in its library. It
    /// only looks for them when it starts, so it is restarted, but never while something is
    /// being downloaded or played. Until then the change is remembered in the library.
    fn register_with_steam(&self) {
        if !self.downloads.are_idle() || self.sessions.are_running() {
            return;
        }
        let Ok(guard) = Arc::clone(&self.registering).try_lock_owned() else {
            return;
        };
        let owner = self.session.as_ref().map(StoredSession::steam_id);
        let (ui, installs) = (self.ui.clone(), Arc::clone(&self.installs));
        let (restart, told) = (self.restart_steam, Arc::clone(&self.told));
        tokio::spawn(async move {
            let _guard = guard;
            let pending = Arc::clone(&installs);
            let plan = move || {
                lock(&pending)
                    .need_registration()
                    .then(|| registration_plan(restart))
            };
            let Ok(Some(plan)) = spawn_blocking(plan).await else {
                return;
            };
            let root = match plan {
                Registration::Now => None,
                Registration::Restart(root) => Some(root),
                Registration::Later => return,
                Registration::ByUser => {
                    if !told.swap(true, Ordering::Relaxed) {
                        ui.notice("Close Steam and start it again to see the change there")
                            .await;
                    }
                    return;
                }
            };
            if told.load(Ordering::Relaxed) && root.is_some() {
                return;
            }
            let restarts = root.is_some();
            if restarts {
                ui.notice("Restarting Steam, so that it sees the change")
                    .await;
            }
            let register = move || {
                if let Some(root) = &root {
                    steam_client::shut_down(root)?;
                }
                let registered = lock(&installs).register(owner);
                // Also after an error: Steam was running before.
                let started = root.as_deref().map_or(Ok(()), steam_client::start);
                registered.and(started)
            };
            match spawn_blocking(register).await {
                Ok(Ok(())) => {
                    info!(restarts, "told Steam about changed games");
                    told.store(false, Ordering::Relaxed);
                }
                Ok(Err(error)) => {
                    warn!(%error, "could not tell Steam about changed games");
                    if !told.swap(true, Ordering::Relaxed) {
                        ui.notice(format!("Steam does not know about the change yet: {error}"))
                            .await;
                    }
                }
                Err(error) => error!(%error, "telling Steam failed"),
            }
        });
    }

    /// Reports what is installed if it differs from the last scan.
    fn scan_library(&self) {
        let ui = self.ui.clone();
        let last = Arc::clone(&self.library);
        let installs = Arc::clone(&self.installs);
        let inspector = Arc::clone(&self.inspector);
        let detect_steam = self.detect_steam;
        tokio::spawn(async move {
            let scan = move || {
                let library = if detect_steam {
                    find_steam_root().and_then(|root| Library::scan(&root))
                } else {
                    Ok(Library::default())
                };
                let mut installs = lock(&installs);
                installs.refresh();
                (library, Storage::read(&installs))
            };
            let (library, storage) = match spawn_blocking(scan).await {
                Ok((Ok(library), storage)) => (library, storage),
                Ok((Err(error), storage)) => {
                    warn!(%error, "could not scan the Steam library");
                    ui.notice(format!("Could not read the Steam library: {error}"))
                        .await;
                    (Library::default(), storage)
                }
                Err(error) => {
                    error!(%error, "library scan failed");
                    return;
                }
            };
            let previous = {
                let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
                last.replace((library.clone(), storage.clone()))
            };
            let (old_library, old_storage) = previous.unzip();
            let new_storage = old_storage.as_ref() != Some(&storage);
            let new_library = old_library.as_ref() != Some(&library);
            if new_storage {
                ui.send(Event::Storage(storage.clone())).await;
            }
            if new_library {
                ui.send(Event::Library(library.clone())).await;
            }
            if new_storage || new_library {
                let inspect = move || {
                    let mut inspector = inspector.lock().unwrap_or_else(PoisonError::into_inner);
                    inspector.inspect(&storage, &library)
                };
                if let Ok(found) = spawn_blocking(inspect).await {
                    ui.send(Event::Compatibility(found)).await;
                }
            }
        });
    }
}

/// How the official client learns about games.
enum Registration {
    /// It is closed and will read the files when it starts.
    Now,
    Restart(PathBuf),
    /// A game is running.
    Later,
    /// It may not or cannot be restarted.
    ByUser,
}

fn registration_plan(restart: bool) -> Registration {
    match (steam_client::is_running(), find_steam_root()) {
        (Some(false), _) => Registration::Now,
        (Some(true), Ok(root)) if restart && steam_client::stays_signed_in(&root) => {
            if steam_client::is_playing() {
                Registration::Later
            } else {
                Registration::Restart(root)
            }
        }
        (Some(true), _) => Registration::ByUser,
        // Files that Steam does not know yet are left alone while it runs.
        (None, _) => Registration::Now,
    }
}

fn artwork_dir() -> PathBuf {
    settings::cache_dir().join("artwork")
}

/// Whenever a session opens, works out what the account owns and makes downloads possible.
async fn follow_session(
    mut session: watch::Receiver<Option<CmSession>>,
    content: Arc<watch::Sender<Option<ContentContext>>>,
    store: StoreClient,
    installs: Installs,
    mut refresh: mpsc::Receiver<()>,
    ui: UiSender,
    cancel: CancellationToken,
) {
    let mut refetch = false;
    let run = async {
        loop {
            let current = session.borrow_and_update().clone();
            let mut licenses = current.as_ref().map(|session| {
                let updates = session.license_updates();
                let known = updates.borrow().clone();
                (updates, known)
            });
            match current {
                Some(session) => {
                    load_details(&session, &store, &ui).await;
                    if let Err(error) =
                        load_account(&session, refetch, &installs, &content, &ui).await
                    {
                        let error = format!("{error:#}");
                        warn!(error, "could not load owned apps");
                        ui.notice(format!("Could not load your apps: {error}"))
                            .await;
                    }
                }
                None => {
                    content.send_replace(None);
                }
            }
            tokio::select! {
                changed = session.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    refetch = false;
                }
                Some(()) = refresh.recv() => refetch = true,
                () = license_change(&mut licenses) => {
                    info!("the licenses of the account have changed");
                    // Steam sends several updates in a row.
                    tokio::time::sleep(LICENSE_SETTLE).await;
                    refetch = false;
                }
            }
        }
    };
    tokio::select! {
        _ = cancel.cancelled() => {}
        () = run => {}
    }
}

type LicenseList = Option<Arc<[License]>>;

/// Waits for a license list that differs from the known one. Without a session, or once it is
/// gone, waits forever.
async fn license_change(licenses: &mut Option<(watch::Receiver<LicenseList>, LicenseList)>) {
    if let Some((updates, known)) = licenses {
        loop {
            let current = updates.borrow_and_update().clone();
            // The first list completes the login and is not a change.
            if known.is_none() {
                known.clone_from(&current);
            }
            if current != *known {
                return;
            }
            if updates.changed().await.is_err() {
                break;
            }
        }
    }
    std::future::pending().await
}

/// Country, wallet and playtime. Each is optional: the rest works without.
async fn load_details(session: &CmSession, store: &StoreClient, ui: &UiSender) {
    match account::account_info(session).await {
        Ok(info) => {
            store.set_country(info.country.clone());
            ui.send(Event::Account(info)).await;
        }
        Err(error) => warn!(%error, "could not load account details"),
    }
    let playtimes = match account::playtimes(session).await {
        Ok(playtimes) => playtimes,
        Err(error) => {
            warn!(%error, "could not load playtimes");
            return;
        }
    };
    let apps: Vec<_> = playtimes.keys().copied().collect();
    info!(count = apps.len(), "playtimes loaded");
    ui.send(Event::Playtimes(playtimes)).await;
    match account::achievement_progress(session, &apps).await {
        Ok(progress) => {
            for (app_id, found) in &progress {
                let (unlocked, total) = (found.unlocked, found.total);
                trace!(app_id, unlocked, total, "achievement progress");
            }
            ui.send(Event::Progress(progress)).await;
        }
        Err(error) => warn!(%error, "could not load achievement progress"),
    }
}

async fn load_account(
    session: &CmSession,
    refetch: bool,
    installs: &Installs,
    content: &watch::Sender<Option<ContentContext>>,
    ui: &UiSender,
) -> Result<()> {
    let owned = Arc::new(session.entitlements().await?);
    let client = ContentClient::connect(session.clone(), Arc::clone(&owned)).await?;
    /// Steamworks Common Redistributables: Visual C++, DirectX and so on.
    const COMPONENTS: u32 = 228980;
    debug!(licensed = owned.owns_app(COMPONENTS), "shared components");
    // Downloads can start now, they do not depend on the metadata.
    content.send_replace(Some(ContentContext {
        session: session.clone(),
        client,
        owned: Arc::clone(&owned),
    }));

    let steam_id = session.steam_id();
    let mut cache =
        spawn_blocking(move || MetadataCache::open(&settings::cache_dir(), steam_id)).await?;
    // Show what is known already; the first complete lookup takes a while.
    ui.send(Event::Owned(cache.apps().cloned().collect())).await;
    cache.sync(session, &owned, refetch).await?;
    if !refetch {
        // New builds of installed games.
        let installed: Vec<_> = {
            let libraries = lock(installs);
            let games = libraries.iter().flat_map(|library| library.games().keys());
            games.copied().filter(|id| owned.owns_app(*id)).collect()
        };
        cache.refresh(session, &installed).await?;
    }
    let apps: Vec<_> = cache.apps().cloned().collect();
    info!(count = apps.len(), "owned apps loaded");
    ui.send(Event::Owned(apps)).await;
    spawn_blocking(move || cache.save()).await??;
    Ok(())
}
