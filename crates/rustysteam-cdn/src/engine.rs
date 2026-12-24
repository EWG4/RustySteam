//! Downloading a depot.
//!
//! One driver task owns all bookkeeping and spawns a task per chunk, which receives the data
//! and hands it to a blocking worker for decoding and writing. Pausing and changing the number
//! of parallel transfers take effect immediately for new chunks; transfers in progress finish.

use crate::chunk::{self, ChunkId};
use crate::crypto::DepotKey;
use crate::error::{CdnError, Result};
use crate::manifest::Manifest;
use crate::progress::{Phase, Progress, SpeedMeter, eta};
use crate::state::ChunkTracker;
use crate::storage::{FileStatus, Prepared, Storage};
use bytes::Bytes;
use rand::RngExt;
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Semaphore, watch};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, sleep_until};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

const MAX_ATTEMPTS: u32 = 8;
/// How often a file may fail its final checksum before giving up on it.
const MAX_FILE_REPAIRS: u32 = 2;
const BACKOFF_BASE: Duration = Duration::from_millis(500);
const BACKOFF_CAP: Duration = Duration::from_secs(30);
const REPORT_INTERVAL: Duration = Duration::from_millis(250);

pub const MAX_CONCURRENCY: usize = 64;

/// Where raw chunks come from.
pub trait ChunkSource: Send + Sync + 'static {
    fn fetch(&self, id: ChunkId) -> impl Future<Output = Result<Bytes>> + Send;
}

/// Settings that can be changed while a download is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Controls {
    pub paused: bool,
    /// Parallel transfers, clamped to `1..=`[`MAX_CONCURRENCY`].
    pub concurrency: usize,
    /// Bytes per second, 0 for no limit.
    pub bandwidth: u64,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            paused: false,
            concurrency: 8,
            bandwidth: 0,
        }
    }
}

impl Controls {
    fn limit(&self) -> usize {
        if self.paused {
            0
        } else {
            self.concurrency.clamp(1, MAX_CONCURRENCY)
        }
    }
}

#[derive(Debug, Clone)]
pub struct DownloadJob {
    pub manifest: Arc<Manifest>,
    pub key: Arc<DepotKey>,
    /// Install folder. Several depots of an app share one.
    pub target: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// Files that were already in place.
    pub files_unchanged: usize,
    pub files_written: usize,
    pub bytes_received: u64,
}

/// A distinct chunk. The same content can occur several times, even within a file.
struct ChunkWork {
    id: ChunkId,
    size: u32,
    packed_size: u32,
    /// File index and offset, sorted by file. Files that are complete are left out.
    places: Vec<(usize, u64)>,
}

impl ChunkWork {
    fn files(&self) -> Vec<usize> {
        let mut files: Vec<_> = self.places.iter().map(|(file, _)| *file).collect();
        files.dedup();
        files
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilePhase {
    /// Waiting for this many distinct chunks.
    Open(usize),
    Verifying,
    Complete,
}

struct FileWork {
    phase: FilePhase,
    chunks: Vec<usize>,
    repairs: u32,
}

enum Event {
    Stored { chunk: usize, received: u64 },
    ChunkFailed { chunk: usize, error: CdnError },
    RetryDue { chunk: usize },
    FileChecked { file: usize, intact: bool },
    Fatal(CdnError),
}

/// Spreads the starts of transfers so that their average stays below a bandwidth.
#[derive(Default)]
struct Pacer {
    next: Option<Instant>,
}

impl Pacer {
    /// When a transfer of `size` bytes may start.
    fn reserve(&mut self, now: Instant, size: u64, bandwidth: u64) -> Instant {
        if bandwidth == 0 {
            self.next = None;
            return now;
        }
        let start = self.next.map_or(now, |next| next.max(now));
        self.next = Some(start + Duration::from_secs_f64(size as f64 / bandwidth as f64));
        start
    }
}

/// Full jitter: a random delay up to an exponentially growing bound.
fn backoff(attempt: u32) -> Duration {
    let bound = BACKOFF_BASE
        .saturating_mul(1 << attempt.min(16))
        .min(BACKOFF_CAP);
    bound.mul_f64(rand::rng().random_range(0.5..=1.0))
}

/// Downloads everything in `job.manifest` that is not in place yet.
///
/// Cancelling keeps the staged data, and a later call continues where this one stopped.
pub async fn download<S: ChunkSource>(
    job: DownloadJob,
    source: Arc<S>,
    controls: watch::Receiver<Controls>,
    progress: watch::Sender<Progress>,
    cancel: CancellationToken,
) -> Result<Summary> {
    let total = job.manifest.total_size();
    progress.send_replace(Progress {
        bytes_total: total,
        ..Progress::default()
    });
    let prepared = {
        let (manifest, target, cancel) = (
            Arc::clone(&job.manifest),
            job.target.clone(),
            cancel.clone(),
        );
        spawn_blocking(move || Storage::prepare(&manifest, &target, &cancel)).await??
    };
    let mut driver = Driver::new(job, source, prepared, progress, cancel);
    driver.run(controls).await?;

    let Driver {
        storage,
        mut tasks,
        files_unchanged,
        files,
        progress,
        status,
        ..
    } = driver;
    // Finished tasks may still hold a reference to the storage.
    while tasks.join_next().await.is_some() {}
    if let Some(storage) = Arc::into_inner(storage) {
        spawn_blocking(move || storage.clean_up()).await??;
    }
    progress.send_replace(Progress {
        phase: Phase::Finished,
        bytes_done: status.bytes_total,
        speed: 0,
        disk_speed: 0,
        eta: None,
        active: 0,
        ..status
    });
    let summary = Summary {
        files_unchanged,
        files_written: files.len() - files_unchanged,
        bytes_received: status.bytes_received,
    };
    info!(?summary, "depot complete");
    Ok(summary)
}

struct Driver<S> {
    manifest: Arc<Manifest>,
    key: Arc<DepotKey>,
    source: Arc<S>,
    storage: Arc<Storage>,
    cancel: CancellationToken,
    /// Bounds CPU-heavy work, however many transfers are running.
    workers: Arc<Semaphore>,
    worker_count: u32,
    tasks: JoinSet<Event>,
    tracker: ChunkTracker,
    chunks: Vec<ChunkWork>,
    files: Vec<FileWork>,
    files_open: usize,
    files_unchanged: usize,
    progress: watch::Sender<Progress>,
    status: Progress,
    received: SpeedMeter,
    installed: SpeedMeter,
    pacer: Pacer,
}

impl<S: ChunkSource> Driver<S> {
    fn new(
        job: DownloadJob,
        source: Arc<S>,
        prepared: Prepared,
        progress: watch::Sender<Progress>,
        cancel: CancellationToken,
    ) -> Self {
        let manifest = job.manifest;
        let mut chunks: Vec<ChunkWork> = Vec::new();
        let mut stored: Vec<bool> = Vec::new();
        let mut index_of: HashMap<ChunkId, usize> = HashMap::new();
        let mut files = Vec::with_capacity(manifest.files.len());
        let mut files_unchanged = 0;
        let mut bytes_done = 0;

        for (file_index, (file, status)) in manifest.files.iter().zip(&prepared.files).enumerate() {
            if *status == FileStatus::Complete {
                files_unchanged += 1;
                bytes_done += file.size;
                files.push(FileWork {
                    phase: FilePhase::Complete,
                    chunks: Vec::new(),
                    repairs: 0,
                });
                continue;
            }
            let mut own = Vec::with_capacity(file.chunks.len());
            for chunk in &file.chunks {
                let index = *index_of.entry(chunk.id).or_insert_with(|| {
                    chunks.push(ChunkWork {
                        id: chunk.id,
                        size: chunk.size,
                        packed_size: chunk.packed_size,
                        places: Vec::new(),
                    });
                    stored.push(prepared.journal.contains(&chunk.id));
                    chunks.len() - 1
                });
                chunks[index].places.push((file_index, chunk.offset));
                // The journal is only valid for files that were staged back then.
                stored[index] &= *status == FileStatus::Resumable;
                own.push(index);
            }
            own.sort_unstable();
            own.dedup();
            files.push(FileWork {
                phase: FilePhase::Open(0),
                chunks: own,
                repairs: 0,
            });
        }
        for file in &mut files {
            if let FilePhase::Open(missing) = &mut file.phase {
                *missing = file.chunks.iter().filter(|chunk| !stored[**chunk]).count();
            }
        }
        for (chunk, stored) in chunks.iter().zip(&stored) {
            if *stored {
                bytes_done += u64::from(chunk.size) * chunk.places.len() as u64;
            }
        }
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        Self {
            key: job.key,
            source,
            storage: Arc::new(prepared.storage),
            cancel,
            workers: Arc::new(Semaphore::new(cores)),
            worker_count: u32::try_from(cores).unwrap_or(1),
            tasks: JoinSet::new(),
            tracker: ChunkTracker::new(stored, MAX_ATTEMPTS),
            chunks,
            files_open: files.len() - files_unchanged,
            files,
            files_unchanged,
            progress,
            status: Progress {
                bytes_done,
                bytes_total: manifest.total_size(),
                ..Progress::default()
            },
            received: SpeedMeter::default(),
            installed: SpeedMeter::default(),
            pacer: Pacer::default(),
            manifest,
        }
    }

    async fn run(&mut self, mut controls: watch::Receiver<Controls>) -> Result<()> {
        let cancel = self.cancel.clone();
        let mut controls_open = true;
        let mut ticker = interval(REPORT_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

        // Files that need no chunks: empty ones, or completely staged before an interruption.
        for file in 0..self.files.len() {
            if self.files[file].phase == FilePhase::Open(0) {
                self.check_file(file);
            }
        }
        while self.files_open > 0 {
            let current = *controls.borrow_and_update();
            while self.status.active < current.limit()
                && let Some(chunk) = self.tracker.start()?
            {
                self.fetch_chunk(chunk, current.bandwidth);
            }
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    self.shut_down().await;
                    return Err(CdnError::Cancelled);
                }
                changed = controls.changed(), if controls_open => {
                    controls_open = changed.is_ok();
                    self.report(controls.borrow().paused);
                }
                _ = ticker.tick() => self.report(current.paused),
                Some(event) = self.tasks.join_next() => {
                    if let Err(error) = self.handle(event?) {
                        // Keeps everything stored so far for the next attempt.
                        self.shut_down().await;
                        return Err(error);
                    }
                }
            }
        }
        Ok(())
    }

    /// Ends all transfers. Files are still being written by then, because blocking work cannot be
    /// interrupted; a later download must not start before that is over.
    async fn shut_down(&mut self) {
        self.tasks.shutdown().await;
        // Every blocking worker holds a permit until it is done.
        let _ = self.workers.acquire_many(self.worker_count).await;
    }

    fn fetch_chunk(&mut self, index: usize, bandwidth: u64) {
        let work = &self.chunks[index];
        let (id, size) = (work.id, work.size as usize);
        // Files that were completed in the meantime must not be touched again.
        let places: Vec<_> = work
            .places
            .iter()
            .copied()
            .filter(|(file, _)| matches!(self.files[*file].phase, FilePhase::Open(_)))
            .collect();
        let source = Arc::clone(&self.source);
        let storage = Arc::clone(&self.storage);
        let key = Arc::clone(&self.key);
        let workers = Arc::clone(&self.workers);
        let start = self
            .pacer
            .reserve(Instant::now(), work.packed_size.into(), bandwidth);
        self.status.active += 1;
        self.tasks.spawn(async move {
            let run = async {
                sleep_until(start).await;
                let raw = source.fetch(id).await?;
                let received = raw.len() as u64;
                let permit = workers
                    .acquire_owned()
                    .await
                    .map_err(|_| CdnError::Cancelled)?;
                spawn_blocking(move || {
                    let _permit = permit;
                    let data = chunk::decode(&raw, &key, id, size)?;
                    storage.store(id, &data, &places)
                })
                .await??;
                Ok(received)
            };
            match run.await {
                Ok(received) => Event::Stored {
                    chunk: index,
                    received,
                },
                Err(error) => Event::ChunkFailed {
                    chunk: index,
                    error,
                },
            }
        });
    }

    fn check_file(&mut self, index: usize) {
        self.files[index].phase = FilePhase::Verifying;
        let storage = Arc::clone(&self.storage);
        let manifest = Arc::clone(&self.manifest);
        let cancel = self.cancel.clone();
        let workers = Arc::clone(&self.workers);
        self.tasks.spawn(async move {
            let run = async {
                let permit = workers
                    .acquire_owned()
                    .await
                    .map_err(|_| CdnError::Cancelled)?;
                spawn_blocking(move || {
                    let _permit = permit;
                    storage.finish_file(index, &manifest.files[index], &cancel)
                })
                .await?
            };
            match run.await {
                Ok(intact) => Event::FileChecked {
                    file: index,
                    intact,
                },
                Err(error) => Event::Fatal(error),
            }
        });
    }

    fn handle(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Stored { chunk, received } => {
                self.status.active -= 1;
                self.tracker.complete(chunk)?;
                let now = Instant::now();
                self.status.bytes_received += received;
                self.received.record(now, received);
                let installed = self.installed_size(chunk);
                self.status.bytes_done += installed;
                self.installed.record(now, installed);
                for file in self.chunks[chunk].files() {
                    if let FilePhase::Open(missing) = &mut self.files[file].phase {
                        *missing -= 1;
                        if *missing == 0 {
                            self.check_file(file);
                        }
                    }
                }
            }
            Event::ChunkFailed { chunk, error } => {
                self.status.active -= 1;
                let id = self.chunks[chunk].id;
                if !error.is_transient() {
                    return Err(error);
                }
                let Some(attempt) = self.tracker.fail(chunk)? else {
                    warn!(%id, %error, "giving up on chunk");
                    return Err(error);
                };
                let delay = backoff(attempt);
                debug!(%id, %error, attempt, ?delay, "chunk failed, will retry");
                self.tasks.spawn(async move {
                    sleep(delay).await;
                    Event::RetryDue { chunk }
                });
            }
            Event::RetryDue { chunk } => self.tracker.wake(chunk)?,
            Event::FileChecked { file, intact: true } => {
                self.files[file].phase = FilePhase::Complete;
                self.files_open -= 1;
            }
            Event::FileChecked {
                file,
                intact: false,
            } => self.repair(file)?,
            Event::Fatal(error) => return Err(error),
        }
        Ok(())
    }

    /// Fetches all chunks of a damaged file again.
    fn repair(&mut self, index: usize) -> Result<()> {
        let path = &self.manifest.files[index].path;
        let file = &mut self.files[index];
        file.repairs += 1;
        let chunks = file.chunks.clone();
        self.storage
            .forget(chunks.iter().map(|chunk| self.chunks[*chunk].id))?;
        if file.repairs > MAX_FILE_REPAIRS || chunks.is_empty() {
            return Err(CdnError::FileCorrupt(path.clone()));
        }
        warn!(path = %path.display(), "file is damaged, downloading it again");
        // The file itself is counted by the loop below, like others sharing its chunks.
        file.phase = FilePhase::Open(0);
        for chunk in chunks {
            // Shared with another damaged file and already scheduled again.
            let reopened = self.tracker.reopen(chunk).is_ok();
            if reopened {
                self.status.bytes_done = self
                    .status
                    .bytes_done
                    .saturating_sub(self.installed_size(chunk));
            }
            for file in self.chunks[chunk].files() {
                if (reopened || file == index)
                    && let FilePhase::Open(missing) = &mut self.files[file].phase
                {
                    *missing += 1;
                }
            }
        }
        Ok(())
    }

    /// Bytes a chunk contributes to the files that still wait for it.
    fn installed_size(&self, chunk: usize) -> u64 {
        let work = &self.chunks[chunk];
        let places = work
            .places
            .iter()
            .filter(|(file, _)| matches!(self.files[*file].phase, FilePhase::Open(_)))
            .count();
        u64::from(work.size) * places as u64
    }

    fn report(&mut self, paused: bool) {
        if paused {
            // The average would otherwise start low after resuming.
            self.received.clear();
            self.installed.clear();
        }
        let now = Instant::now();
        let remaining = self
            .status
            .bytes_total
            .saturating_sub(self.status.bytes_done);
        self.status.phase = if self.tracker.is_finished() {
            Phase::Verifying
        } else if paused {
            Phase::Paused
        } else {
            Phase::Downloading
        };
        self.status.speed = self.received.rate(now);
        self.status.disk_speed = self.installed.rate(now);
        self.status.eta = eta(remaining, self.status.disk_speed);
        self.progress.send_replace(self.status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compression::tests::pack_vsz;
    use crate::crypto::tests::{encrypt, key};
    use crate::manifest::tests::{mapping, serialize};
    use std::fs;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const CHUNK: usize = 1000;

    /// Serves chunks from memory, with optional faults.
    #[derive(Default)]
    struct FakeCdn {
        chunks: HashMap<ChunkId, Bytes>,
        /// Fail this many requests first.
        failures: Mutex<usize>,
        requests: Mutex<Vec<ChunkId>>,
        in_flight: AtomicUsize,
        peak: AtomicUsize,
        /// Cancel after this many requests.
        cancel_after: Option<(usize, CancellationToken)>,
        delay: Duration,
    }

    impl ChunkSource for FakeCdn {
        async fn fetch(&self, id: ChunkId) -> Result<Bytes> {
            let running = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(running, Ordering::SeqCst);
            sleep(self.delay).await;
            self.in_flight.fetch_sub(1, Ordering::SeqCst);

            let count = {
                let mut requests = self.requests.lock().unwrap();
                requests.push(id);
                requests.len()
            };
            if let Some((limit, token)) = &self.cancel_after
                && count > *limit
            {
                token.cancel();
                std::future::pending::<()>().await;
            }
            let failures_left = {
                let mut left = self.failures.lock().unwrap();
                let current = *left;
                *left = current.saturating_sub(1);
                current
            };
            match failures_left {
                0 => self.chunks.get(&id).cloned().ok_or(CdnError::Status(404)),
                n if n % 2 == 0 => Err(CdnError::Status(503)),
                _ => Ok(Bytes::from_static(b"this is not a chunk")),
            }
        }
    }

    struct Fixture {
        dir: tempfile::TempDir,
        contents: Vec<(&'static str, Vec<u8>)>,
        manifest: Arc<Manifest>,
    }

    impl Fixture {
        fn new() -> Self {
            let bytes = |seed: usize, len: usize| -> Vec<u8> {
                (0..len)
                    .map(|i| (i * seed / 7 + i / 256 + seed) as u8)
                    .collect()
            };
            let shared = bytes(3, CHUNK);
            let contents = vec![
                ("game.exe", bytes(1, 10_500)),
                (r"data\one.pak", [shared.clone(), bytes(5, 2_300)].concat()),
                (
                    r"data\two.pak",
                    [shared.clone(), shared, bytes(9, 10)].concat(),
                ),
                ("empty.cfg", Vec::new()),
            ];
            let mappings = contents
                .iter()
                .map(|(name, data)| mapping(name, data, CHUNK))
                .collect();
            let manifest = Manifest::parse(&serialize(mappings, false), &key()).unwrap();
            Self {
                dir: tempfile::tempdir().unwrap(),
                contents,
                manifest: Arc::new(manifest),
            }
        }

        fn cdn(&self) -> FakeCdn {
            let chunks = self
                .contents
                .iter()
                .flat_map(|(_, data)| data.chunks(CHUNK))
                .map(|piece| (ChunkId::of(piece), encrypt(&pack_vsz(piece)).into()))
                .collect();
            FakeCdn {
                chunks,
                ..FakeCdn::default()
            }
        }

        fn distinct_chunks(&self) -> usize {
            self.cdn().chunks.len()
        }

        fn target(&self) -> &Path {
            self.dir.path()
        }

        async fn run(&self, cdn: &Arc<FakeCdn>, cancel: CancellationToken) -> Result<Summary> {
            let (_controls, controls) = watch::channel(Controls::default());
            let (progress, watcher) = watch::channel(Progress::default());
            let job = DownloadJob {
                manifest: Arc::clone(&self.manifest),
                key: Arc::new(key()),
                target: self.target().to_owned(),
            };
            let result = download(job, Arc::clone(cdn), controls, progress, cancel).await;
            if result.is_ok() {
                let last = *watcher.borrow();
                assert_eq!(last.phase, Phase::Finished);
                assert_eq!(last.bytes_done, last.bytes_total);
            }
            result
        }

        fn assert_installed(&self) {
            for (name, data) in &self.contents {
                let path = self.target().join(name.replace('\\', "/"));
                assert!(fs::read(path).unwrap() == *data, "{name} differs");
            }
            assert!(
                !self.target().join(".rustysteam").exists(),
                "staging folder is left over"
            );
        }

        fn staging(&self) -> PathBuf {
            self.target().join(".rustysteam").join("1006-99")
        }
    }

    #[tokio::test]
    async fn downloads_each_distinct_chunk_once() {
        let fixture = Fixture::new();
        let cdn = Arc::new(fixture.cdn());
        let summary = fixture.run(&cdn, CancellationToken::new()).await.unwrap();
        assert_eq!((summary.files_written, summary.files_unchanged), (4, 0));
        assert_eq!(
            cdn.requests.lock().unwrap().len(),
            fixture.distinct_chunks()
        );
        fixture.assert_installed();

        // A second run verifies the files and finds nothing to do.
        let cdn = Arc::new(fixture.cdn());
        let summary = fixture.run(&cdn, CancellationToken::new()).await.unwrap();
        assert_eq!((summary.files_written, summary.files_unchanged), (0, 4));
        assert!(cdn.requests.lock().unwrap().is_empty());
        fixture.assert_installed();
    }

    #[tokio::test]
    async fn damaged_files_are_replaced() {
        let fixture = Fixture::new();
        let cdn = Arc::new(fixture.cdn());
        fixture.run(&cdn, CancellationToken::new()).await.unwrap();
        let path = fixture.target().join("game.exe");
        let mut data = fs::read(&path).unwrap();
        data[5000] ^= 1;
        fs::write(&path, data).unwrap();

        let before = cdn.requests.lock().unwrap().len();
        let summary = fixture.run(&cdn, CancellationToken::new()).await.unwrap();
        assert_eq!((summary.files_written, summary.files_unchanged), (1, 3));
        let fetched = cdn.requests.lock().unwrap().len() - before;
        assert_eq!(fetched, 1, "intact chunks are reused");
        fixture.assert_installed();
    }

    #[tokio::test(start_paused = true)]
    async fn transient_failures_are_retried() {
        let fixture = Fixture::new();
        let cdn = Arc::new(FakeCdn {
            failures: 20.into(),
            ..fixture.cdn()
        });
        fixture.run(&cdn, CancellationToken::new()).await.unwrap();
        assert_eq!(
            cdn.requests.lock().unwrap().len(),
            fixture.distinct_chunks() + 20
        );
        fixture.assert_installed();
    }

    #[tokio::test(start_paused = true)]
    async fn permanent_failures_end_the_download() {
        let fixture = Fixture::new();
        let mut cdn = fixture.cdn();
        let missing = *cdn.chunks.keys().next().unwrap();
        cdn.chunks.remove(&missing);
        let error = fixture
            .run(&Arc::new(cdn), CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(error, CdnError::Status(404)));

        // What did arrive is reused.
        let cdn = Arc::new(fixture.cdn());
        fixture.run(&cdn, CancellationToken::new()).await.unwrap();
        assert_eq!(*cdn.requests.lock().unwrap(), [missing]);
        fixture.assert_installed();
    }

    #[tokio::test]
    async fn cancelled_downloads_resume() {
        let fixture = Fixture::new();
        let cancel = CancellationToken::new();
        let cdn = Arc::new(FakeCdn {
            cancel_after: Some((6, cancel.clone())),
            ..fixture.cdn()
        });
        assert!(matches!(
            fixture.run(&cdn, cancel).await,
            Err(CdnError::Cancelled)
        ));
        assert!(fixture.staging().exists());

        let cdn = Arc::new(fixture.cdn());
        fixture.run(&cdn, CancellationToken::new()).await.unwrap();
        assert!(cdn.requests.lock().unwrap().len() < fixture.distinct_chunks());
        fixture.assert_installed();
    }

    #[tokio::test]
    async fn a_lying_journal_is_repaired() {
        let fixture = Fixture::new();
        // Pretend that everything was stored although the staged files hold only zeros.
        fs::create_dir_all(fixture.staging()).unwrap();
        for (index, file) in fixture.manifest.files.iter().enumerate() {
            fs::write(
                fixture.staging().join(format!("{index}.part")),
                vec![0; file.size as usize],
            )
            .unwrap();
        }
        let journal: String = fixture
            .cdn()
            .chunks
            .keys()
            .map(|id| format!("{id}\n"))
            .collect();
        fs::write(fixture.staging().join("journal"), journal).unwrap();

        let cdn = Arc::new(fixture.cdn());
        fixture.run(&cdn, CancellationToken::new()).await.unwrap();
        fixture.assert_installed();
    }

    #[tokio::test(start_paused = true)]
    async fn pause_and_concurrency_are_respected() {
        let fixture = Fixture::new();
        let cdn = Arc::new(FakeCdn {
            delay: Duration::from_secs(1),
            ..fixture.cdn()
        });
        let (control, controls) = watch::channel(Controls {
            paused: true,
            concurrency: 3,
            bandwidth: 0,
        });
        let (progress, mut watcher) = watch::channel(Progress::default());
        let job = DownloadJob {
            manifest: Arc::clone(&fixture.manifest),
            key: Arc::new(key()),
            target: fixture.target().to_owned(),
        };
        let task = tokio::spawn(download(
            job,
            Arc::clone(&cdn),
            controls,
            progress,
            CancellationToken::new(),
        ));
        watcher
            .wait_for(|status| status.phase == Phase::Paused)
            .await
            .unwrap();
        sleep(Duration::from_secs(60)).await;
        assert!(cdn.requests.lock().unwrap().is_empty());

        control.send_modify(|controls| controls.paused = false);
        task.await.unwrap().unwrap();
        assert_eq!(cdn.peak.load(Ordering::SeqCst), 3);
        fixture.assert_installed();
    }

    #[test]
    fn transfers_are_spread_to_stay_below_the_limit() {
        let now = Instant::now();
        let mut pacer = Pacer::default();
        let mut wait = |bandwidth| pacer.reserve(now, 500, bandwidth) - now;
        assert_eq!([wait(0), wait(0)], [Duration::ZERO; 2]);
        let waits = [wait(1000), wait(1000), wait(1000)];
        assert_eq!(waits.map(|wait| wait.as_millis()), [0, 500, 1000]);
        assert_eq!(wait(0), Duration::ZERO, "lifting the limit helps at once");
    }

    #[test]
    fn backoff_grows_and_is_bounded() {
        for attempt in [1, 5, 40, u32::MAX] {
            let delay = backoff(attempt);
            assert!(delay >= BACKOFF_BASE && delay <= BACKOFF_CAP, "{delay:?}");
        }
    }
}
