//! Decoded-buffer cache with a background loader, so the cues after the
//! playhead are in RAM before GO ("arm").

use jq_i18n::Detail;
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use jq_engine::AudioBuffer;
use jq_show::paths::{self, FileStamp};

use crate::watch::Stamps;

pub trait MediaLoader: Send + Sync + 'static {
    fn load(&self, path: &Path, sample_rate: u32, hold: Hold) -> Result<AudioBuffer, Detail>;
}

/// How much of a file is held in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hold {
    /// Where playback starts; the rest is read from disk while it plays.
    Start,
    /// All of it, but for long files, of which never more than the start is held.
    Whole,
}

/// A file to load in the background.
struct Job {
    path: PathBuf,
    hold: Hold,
    /// The lowest goes first.
    rank: usize,
    /// Frames it will be started from. Empty: a file needed soon, which is handed over as soon as it is open; the
    /// others only once these parts are loaded, so many streams do not all read at once.
    starts: Vec<usize>,
    /// The loader thread is at it.
    taken: bool,
}

/// Longest a GO waits for a file that is loaded on the spot. Behind it wait all others, STOP ALL as well, so a drive or
/// network folder that does not answer must not hold it up for ever.
const LOAD_NOW: Duration = Duration::from_secs(2);
/// The same while an earlier one still does not answer.
const LOAD_NOW_STUCK: Duration = Duration::from_millis(100);

/// Longest the loader thread waits for a stream's starts.
const STREAM_START: Duration = Duration::from_secs(3);

/// Silence of a streamed file is reported once no more came for this long,
/// as one stretch, not every few milliseconds while it lasts.
const UNDERRUN_QUIET: Duration = Duration::from_millis(500);
/// A stretch of silence that goes on is reported after this long anyway.
const UNDERRUN_LONGEST: Duration = Duration::from_secs(5);

/// Silence of one streamed file not reported yet.
struct Underruns {
    /// The stream's underrun count at the last look.
    seen: u64,
    /// Frames of the current stretch.
    pending: u64,
    first: Instant,
    last: Instant,
}

/// Decodes files from disk; long files are streamed.
pub struct FileLoader;

impl MediaLoader for FileLoader {
    fn load(&self, path: &Path, sample_rate: u32, hold: Hold) -> Result<AudioBuffer, Detail> {
        match hold {
            Hold::Start => jq_media::load_start(path, sample_rate),
            Hold::Whole => jq_media::load(path, sample_rate),
        }
        .map_err(|e| e.detail())
    }
}

/// A file that could not be loaded.
struct Failure {
    error: Detail,
    stamp: Option<FileStamp>,
    /// It left the files wanted since: wanted again, it is read again.
    retry: bool,
}

/// The file's stamp is taken before reading it, so a change during the load
/// shows up as a differing stamp afterwards; `None` if it changed while being
/// read.
type LoadResult = (PathBuf, Hold, Option<Option<FileStamp>>, Result<Arc<AudioBuffer>, Detail>);

/// A loaded file.
struct Ready {
    buffer: Arc<AudioBuffer>,
    stamp: Option<FileStamp>,
    hold: Hold,
}

pub(crate) struct BufferCache {
    loader: Arc<dyn MediaLoader>,
    sample_rate: u32,
    ready: HashMap<PathBuf, Ready>,
    /// Frames of the files loaded so far, also of those dropped since.
    frames: HashMap<PathBuf, usize>,
    /// Also while one is read again, so a GO never waits for it.
    failed: HashMap<PathBuf, Failure>,
    /// Files queued for the loader thread and still wanted, at most once
    /// each; results of others are dropped.
    pending: Arc<Mutex<Vec<Job>>>,
    /// Wakes the loader thread, once per job.
    requests: Sender<()>,
    results: Receiver<LoadResult>,
    /// Underruns of streamed buffers, by file.
    underruns: HashMap<PathBuf, Underruns>,
    /// The watcher's latest snapshot, to catch loads that read an old file.
    stamps: Stamps,
    /// Files read as something else than the watcher's snapshot says (or
    /// changing while read): the watcher may have missed a change. They are
    /// read again once its next snapshot comes, not over and over meanwhile.
    waiting: HashSet<PathBuf>,
    /// Of those, the ones the watcher has not been asked about yet.
    suspects: Vec<PathBuf>,
    /// A load on the spot that did not answer in time.
    stuck: Option<Receiver<LoadedNow>>,
}

/// A file loaded on the spot, with its stamp from before.
type LoadedNow = (Option<FileStamp>, Result<Arc<AudioBuffer>, Detail>);

impl BufferCache {
    pub fn new(loader: Arc<dyn MediaLoader>, sample_rate: u32) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<()>();
        let (res_tx, res_rx) = mpsc::channel();
        let worker = loader.clone();
        let pending = Arc::new(Mutex::new(Vec::<Job>::new()));
        let wanted = pending.clone();
        std::thread::Builder::new()
            .name("jq-loader".into())
            .spawn(move || {
                for () in req_rx {
                    let next =
                        lock(&wanted).iter_mut().filter(|job| !job.taken).min_by_key(|job| job.rank).map(
                            |job| {
                                job.taken = true;
                                (job.path.clone(), job.hold, job.starts.clone())
                            },
                        );
                    let Some((path, hold, starts)) = next else { continue };
                    let stamp = paths::stamp(&path);
                    let result = load(&*worker, &path, sample_rate, hold);
                    if let Ok(buffer) = &result {
                        // By a file needed soon, or because this one is by now.
                        let overtaken = || {
                            let jobs = lock(&wanted);
                            jobs.iter().any(|job| job.starts.is_empty() && (!job.taken || job.path == path))
                        };
                        wait_for_starts(buffer, starts, overtaken);
                    }
                    let stable = (paths::stamp(&path) == stamp).then_some(stamp);
                    if res_tx.send((path, hold, stable, result)).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn loader thread");
        Self {
            loader,
            sample_rate,
            ready: HashMap::new(),
            frames: HashMap::new(),
            failed: HashMap::new(),
            pending,
            requests: req_tx,
            results: res_rx,
            underruns: HashMap::new(),
            stamps: Stamps::default(),
            waiting: HashSet::new(),
            suspects: Vec::new(),
            stuck: None,
        }
    }

    /// Queues `path` for background decoding unless it is known already. Asked for again while it waits, it takes the
    /// new `rank` (the lowest is loaded first).
    pub fn request(&mut self, path: &Path, hold: Hold, rank: usize) {
        self.queue(path, hold, rank, Vec::new());
    }

    /// Like [`BufferCache::request`] for a file that is not needed soon, to be started from `starts` (frames).
    pub fn stand_by(&mut self, path: &Path, hold: Hold, rank: usize, starts: &[usize]) {
        self.queue(path, hold, rank, starts.to_vec());
    }

    fn queue(&mut self, path: &Path, hold: Hold, rank: usize, starts: Vec<usize>) {
        if self.ready.get(path).is_some_and(|r| self.holds(r, hold)) {
            // Held otherwise than it was still to be loaded.
            lock(&self.pending).retain(|job| job.path != path);
            return;
        }
        if self.waiting.contains(path) {
            return;
        }
        // A failed file is read again once each time it becomes wanted.
        if self.failed.get_mut(path).is_none_or(|f| std::mem::take(&mut f.retry)) {
            self.read(path, hold, rank, starts);
        } else if let Some(job) = lock(&self.pending).iter_mut().find(|job| job.path == path) {
            (job.rank, job.starts) = (rank, starts);
        }
    }

    /// Whether the file is held as `hold` says: all of it, or (wanted with its start only) not all of it without need.
    fn holds(&self, ready: &Ready, hold: Hold) -> bool {
        let whole = ready.buffer.stream().is_none();
        match hold {
            Hold::Whole => {
                whole || ready.hold == Hold::Whole || ready.buffer.frames() >= self.streamed_from()
            }
            Hold::Start => {
                !whole || ready.hold == Hold::Start || ready.buffer.frames() <= jq_media::START_FRAMES
            }
        }
    }

    /// Files of at least this many frames are never held whole.
    pub fn streamed_from(&self) -> usize {
        (jq_media::STREAM_AFTER * self.sample_rate as f64) as usize
    }

    /// The file's length in frames, if it was loaded before and has not changed since.
    pub fn frames(&self, path: &Path) -> Option<usize> {
        self.frames.get(path).copied()
    }

    /// Queues `path` for the loader thread; one it is at already only if it is to be held otherwise.
    fn read(&self, path: &Path, hold: Hold, rank: usize, starts: Vec<usize>) {
        let mut pending = lock(&self.pending);
        if let Some(job) = pending.iter_mut().find(|job| job.path == path) {
            // What it is doing already serves a file needed sooner as well.
            if job.hold == hold {
                (job.rank, job.starts) = (rank, starts);
                return;
            }
            if !job.taken {
                (job.hold, job.rank, job.starts) = (hold, rank, starts);
                return;
            }
            pending.retain(|job| job.path != path);
        }
        pending.push(Job { path: path.to_owned(), hold, rank, starts, taken: false });
        let _ = self.requests.send(());
    }

    /// Reads a file again that was wanted anyway.
    fn read_again(&self, path: &Path, hold: Hold) {
        if !self.is_pending(path) {
            self.read(path, hold, 0, Vec::new());
        }
    }

    fn is_pending(&self, path: &Path) -> bool {
        lock(&self.pending).iter().any(|job| job.path == path)
    }

    /// Collects finished background loads; true if any arrived.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok((path, hold, stamp, result)) = self.results.try_recv() {
            {
                // No longer wanted (or wanted otherwise, or loaded on the spot meanwhile).
                let mut pending = lock(&self.pending);
                let Some(i) =
                    pending.iter().position(|job| job.taken && job.path == path && job.hold == hold)
                else {
                    continue;
                };
                pending.swap_remove(i);
            }
            any = true;
            let Some(stamp) = stamp.filter(|s| !self.is_outdated(&path, *s)) else {
                if self.stamps.contains_key(&path) {
                    if self.waiting.insert(path.clone()) {
                        self.suspects.push(path);
                    }
                } else {
                    // Not watched: nobody to ask, so it is just read again.
                    self.read_again(&path, hold);
                }
                continue;
            };
            match result {
                Ok(buffer) => {
                    self.failed.remove(&path);
                    self.put(path, Ready { buffer, stamp, hold });
                }
                Err(error) => {
                    self.failed.insert(path, Failure { error, stamp, retry: false });
                }
            }
        }
        any
    }

    fn put(&mut self, path: PathBuf, ready: Ready) {
        self.frames.insert(path.clone(), ready.buffer.frames());
        if let Some(before) = self.ready.insert(path, ready) {
            let_go(before.buffer);
        }
    }

    /// Takes the watcher's snapshot: buffers and failures of files that
    /// changed since they were read are dropped, so the next request reads
    /// the file again, as do the files waiting for the snapshot. Voices keep
    /// the buffer they play. Returns the files.
    pub fn check(&mut self, stamps: Stamps) -> Vec<PathBuf> {
        self.stamps = stamps;
        let mut stale: Vec<PathBuf> = (self.ready.iter().map(|(p, r)| (p, r.stamp)))
            .chain(self.failed.iter().map(|(p, f)| (p, f.stamp)))
            .filter(|(p, s)| self.is_outdated(p, *s))
            .map(|(p, _)| p.clone())
            .collect();
        stale.extend(self.waiting.drain());
        self.suspects.clear();
        for path in &stale {
            if let Some(ready) = self.ready.remove(path) {
                let_go(ready.buffer);
            }
            self.frames.remove(path);
            self.failed.remove(path);
            self.underruns.remove(path);
        }
        stale
    }

    /// Files that were read as something else than the watcher saw since
    /// the last call: it should look at its files again ([`crate::MediaWatcher::rescan`]).
    pub fn take_suspects(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.suspects)
    }

    /// The watcher saw a different file than the one read with `stamp`.
    fn is_outdated(&self, path: &Path, stamp: Option<FileStamp>) -> bool {
        self.stamps.get(path).is_some_and(|now| *now != stamp)
    }

    pub fn buffer(&self, path: &Path) -> Option<&Arc<AudioBuffer>> {
        self.ready.get(path).map(|r| &r.buffer)
    }

    /// The loaded buffers, with their paths.
    pub fn buffers(&self) -> impl Iterator<Item = (&Path, &Arc<AudioBuffer>)> {
        self.ready.iter().map(|(p, r)| (p.as_path(), &r.buffer))
    }

    /// Streamed files that played silence (disk too slow), with the number of frames missed: one
    /// entry per stretch of silence, once it is over (or long).
    pub fn take_underruns(&mut self, now: Instant) -> Vec<(PathBuf, u64)> {
        let mut new = Vec::new();
        for (path, Ready { buffer, .. }) in &self.ready {
            let Some(stream) = buffer.stream() else { continue };
            let count = stream.underruns();
            let u = self.underruns.entry(path.clone()).or_insert(Underruns {
                seen: 0,
                pending: 0,
                first: now,
                last: now,
            });
            // A reloaded file has a new stream counting from zero again.
            u.seen = u.seen.min(count);
            if count > u.seen {
                if u.pending == 0 {
                    u.first = now;
                }
                u.pending += count - u.seen;
                u.seen = count;
                u.last = now;
            }
            let over = now.saturating_duration_since(u.last) >= UNDERRUN_QUIET;
            let long = now.saturating_duration_since(u.first) >= UNDERRUN_LONGEST;
            if u.pending > 0 && (over || long) {
                new.push((path.clone(), u.pending));
                u.pending = 0;
            }
        }
        new
    }

    /// Whether files are queued for the loader thread.
    pub fn is_loading(&self) -> bool {
        !lock(&self.pending).is_empty()
    }

    /// Why the file could not be loaded, as last read.
    pub fn error(&self, path: &Path) -> Option<&Detail> {
        self.failed.get(path).map(|f| &f.error)
    }

    /// Like [`BufferCache::error`], but `None` while the file is being read
    /// again.
    pub fn settled_error(&self, path: &Path) -> Option<&Detail> {
        self.error(path).filter(|_| !self.is_pending(path))
    }

    /// Returns the buffer; if it is not armed yet, the file is opened on the
    /// spot, to be read while it plays, so that a long one holds nothing up.
    /// The bool says whether it had to be loaded on the spot. A file known to
    /// fail is not tried here (a lost drive takes seconds to answer): its
    /// error is returned at once and the file read again in the background,
    /// so once repaired it plays the next time. So does one that does not
    /// answer within [`LOAD_NOW`].
    pub fn get_now(&mut self, path: &Path) -> Result<(Arc<AudioBuffer>, bool), Detail> {
        self.poll();
        if let Some(ready) = self.ready.get(path) {
            return Ok((ready.buffer.clone(), false));
        }
        if let Some(f) = self.failed.get(path) {
            let error = f.error.clone();
            self.read_again(path, Hold::Start);
            return Err(error);
        }
        // A background load of the file still under way is not needed.
        lock(&self.pending).retain(|job| job.path != path);
        self.waiting.remove(path);
        let Some((stamp, loaded)) = self.load_now(path) else {
            let failure = Failure { error: Detail::MediaNoAnswer, stamp: None, retry: false };
            self.failed.insert(path.to_owned(), failure);
            self.read_again(path, Hold::Start);
            return Err(Detail::MediaNoAnswer);
        };
        let buf = match loaded {
            Ok(buf) => buf,
            Err(error) => {
                let failure = Failure { error: error.clone(), stamp, retry: false };
                self.failed.insert(path.to_owned(), failure);
                return Err(error);
            }
        };
        self.put(path.to_owned(), Ready { buffer: buf.clone(), stamp, hold: Hold::Start });
        Ok((buf, true))
    }

    /// Loads `path` on a thread of its own; `None` if that takes too long.
    fn load_now(&mut self, path: &Path) -> Option<LoadedNow> {
        let (result, loaded) = mpsc::channel();
        let (loader, sample_rate, file) = (self.loader.clone(), self.sample_rate, path.to_owned());
        std::thread::Builder::new()
            .name("jq-load-now".into())
            .spawn(move || {
                let stamp = paths::stamp(&file);
                let _ = result.send((stamp, load(&*loader, &file, sample_rate, Hold::Start)));
            })
            .ok()?;
        let stuck = self.stuck.as_ref().is_some_and(|rx| matches!(rx.try_recv(), Err(TryRecvError::Empty)));
        match loaded.recv_timeout(if stuck { LOAD_NOW_STUCK } else { LOAD_NOW }) {
            Ok(loaded) => Some(loaded),
            Err(_) => {
                if !stuck {
                    self.stuck = Some(loaded);
                }
                None
            }
        }
    }

    /// Drops every buffer not in `keep`. Failures stay known, for a GO on
    /// such a file, but are read again once the file is wanted again; a
    /// failed file being read again still is.
    pub fn retain(&mut self, keep: &HashSet<PathBuf>) {
        let failed = &mut self.failed;
        lock(&self.pending).retain(|job| keep.contains(&job.path) || failed.contains_key(&job.path));
        for (_, ready) in self.ready.extract_if(|p, _| !keep.contains(p)) {
            let_go(ready.buffer);
        }
        for (_, f) in failed.iter_mut().filter(|(p, _)| !keep.contains(*p)) {
            f.retry = true;
        }
        self.underruns.retain(|p, _| keep.contains(p));
        self.waiting.retain(|p| keep.contains(p));
        self.suspects.retain(|p| keep.contains(p));
    }
}

/// Loads `path`; a file that makes the decoder panic is refused like any other
/// damaged one, so neither the loader thread nor a GO ends with it.
fn load(
    loader: &dyn MediaLoader,
    path: &Path,
    sample_rate: u32,
    hold: Hold,
) -> Result<Arc<AudioBuffer>, Detail> {
    catch_unwind(AssertUnwindSafe(|| loader.load(path, sample_rate, hold)))
        .unwrap_or(Err(Detail::MediaCorrupt))
        .map(Arc::new)
}

/// Drops the cache's hold on a buffer; if no voice plays it, its memory is given back to the system.
fn let_go(buffer: Arc<AudioBuffer>) {
    if Arc::into_inner(buffer).is_some() {
        crate::trim::soon();
    }
}

/// Waits until the parts of a stream at `starts` are loaded, not longer than [`STREAM_START`] or until `overtaken`.
fn wait_for_starts(buffer: &AudioBuffer, starts: Vec<usize>, overtaken: impl Fn() -> bool) {
    let Some(stream) = buffer.stream().filter(|_| !starts.is_empty()) else { return };
    stream.set_hints(starts.clone());
    let deadline = Instant::now() + STREAM_START;
    while !starts.iter().all(|&start| buffer.is_ready_at(start)) && Instant::now() < deadline && !overtaken()
    {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The lock never guards anything a panic could leave half-changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
