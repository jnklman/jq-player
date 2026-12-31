//! Media work that must not hold up the show thread: reading file lengths,
//! copying files into the media folder and searching for missing files.
//! Each runs on a thread of its own; the session collects the results.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use jq_i18n::Detail;
use jq_show::Show;
use jq_show::paths::{self, FileStamp, FoundOutside, NameCheck, Relinked};

/// A file's length as read by the [`Prober`].
pub struct Probed {
    /// Stored path, as requested.
    pub stored: String,
    pub version: u32,
    /// Taken before reading, so a change meanwhile is noticed.
    pub stamp: Option<FileStamp>,
    /// Seconds; `None` if the file is missing, broken or does not say.
    pub duration: Option<f64>,
    /// Why a file that is there cannot be read (not audio, broken).
    pub unreadable: Option<Detail>,
}

/// Reads file lengths from their headers, one after the other.
pub struct Prober {
    requests: Sender<(String, PathBuf, u32)>,
    results: Receiver<Probed>,
}

impl Prober {
    // Starts a thread, so no `Default`.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self::with(|path| jq_media::probe_duration(path).map_err(|e| e.reason()))
    }

    /// A prober that reads a file's length with `read`; one that makes it
    /// panic is unreadable like any other damaged one.
    fn with(read: impl Fn(&Path) -> Result<Option<f64>, Detail> + Send + 'static) -> Self {
        let (requests, jobs) = mpsc::channel::<(String, PathBuf, u32)>();
        let (done, results) = mpsc::channel();
        std::thread::Builder::new()
            .name("jq-probe".into())
            .spawn(move || {
                for (stored, path, version) in jobs {
                    let stamp = paths::stamp(&path);
                    let probed = catch_unwind(AssertUnwindSafe(|| read(&path)));
                    let (duration, unreadable) = match probed.unwrap_or(Err(Detail::MediaCorrupt)) {
                        Ok(duration) => (duration, None),
                        // A missing file is reported as such elsewhere.
                        Err(reason) => (None, stamp.is_some().then_some(reason)),
                    };
                    if done.send(Probed { stored, version, stamp, duration, unreadable }).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn probe thread");
        Self { requests, results }
    }

    /// Queues `path` (stored as `stored`); its result carries `version`.
    pub fn request(&self, stored: &str, path: PathBuf, version: u32) {
        let _ = self.requests.send((stored.to_owned(), path, version));
    }

    pub fn poll(&self) -> Vec<Probed> {
        self.results.try_iter().collect()
    }
}

/// A copy into the media folder, queued or under way.
pub struct Copy {
    /// Stored path the cues already use.
    pub stored: String,
    pub target: PathBuf,
    /// Bytes copied so far, written by the copy thread.
    pub done: Arc<AtomicU64>,
    pub total: u64,
}

impl Copy {
    /// 0…1.
    pub fn progress(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.done.load(Ordering::Relaxed) as f64 / self.total as f64) as f32
        }
    }
}

/// A finished copy: its target, and what it looks like there or why it failed.
pub type Copied = (PathBuf, Result<Option<FileStamp>, Detail>);

/// Copies files one after the other. Dropping it stops the copy under way
/// (nothing half-written is left) and skips the rest.
pub struct Copier {
    jobs: Sender<(PathBuf, PathBuf, Arc<AtomicU64>)>,
    results: Receiver<Copied>,
    stop: Arc<AtomicBool>,
}

impl Copier {
    // Starts a thread, so no `Default`.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let (jobs, queue) = mpsc::channel::<(PathBuf, PathBuf, Arc<AtomicU64>)>();
        let (done, results) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::Builder::new()
            .name("jq-copy".into())
            .spawn(move || {
                for (from, to, progress) in queue {
                    if stopped.load(Ordering::Relaxed) {
                        break;
                    }
                    let result = paths::copy_file(&from, &to, |bytes| {
                        progress.store(bytes, Ordering::Relaxed);
                        !stopped.load(Ordering::Relaxed)
                    });
                    let result = result
                        .map(|_| paths::stamp(&to))
                        .map_err(|e| paths::file_detail(from.display(), e.detail()));
                    if done.send((to, result)).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn copy thread");
        Self { jobs, results, stop }
    }

    /// Queues a copy of `from` to `to`; returns it for display.
    pub fn copy(&self, from: PathBuf, to: PathBuf, stored: String) -> Copy {
        let total = std::fs::metadata(&from).map_or(0, |m| m.len());
        let done = Arc::new(AtomicU64::new(0));
        let _ = self.jobs.send((from, to.clone(), done.clone()));
        Copy { stored, target: to, done, total }
    }

    pub fn poll(&self) -> Vec<Copied> {
        self.results.try_iter().collect()
    }
}

impl Drop for Copier {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Files that are copied into the media folder together, on a thread of their own: all of them or none. Dropped before
/// [`CopyAll::keep`], it takes back what it has copied.
pub struct CopyAll {
    /// In their order.
    pub files: Vec<Copy>,
    state: Arc<Mutex<Copying>>,
}

enum Copying {
    UnderWay,
    /// All are there, as they look like now, or why one is not.
    Done(Result<Vec<(PathBuf, Option<FileStamp>)>, Detail>),
    /// Nobody waits for them any more, or they are the show's.
    Over,
}

impl CopyAll {
    /// Copies `files` (source, target, stored path); `done` is called at the end, on that thread.
    pub fn start(files: Vec<(PathBuf, PathBuf, String)>, done: impl FnOnce() + Send + 'static) -> Self {
        let state = Arc::new(Mutex::new(Copying::UnderWay));
        let mut copies = Vec::new();
        let mut jobs = Vec::new();
        for (from, target, stored) in files {
            let total = std::fs::metadata(&from).map_or(0, |found| found.len());
            let progress = Arc::new(AtomicU64::new(0));
            jobs.push((from, target.clone(), progress.clone()));
            copies.push(Copy { stored, target, done: progress, total });
        }
        let shared = state.clone();
        let copy = move || {
            let result = copy_all(jobs, &shared);
            let mut state = lock(&shared);
            if let Copying::Over = *state {
                drop(state);
                result.iter().for_each(|copied| take_back(copied));
                return;
            }
            *state = Copying::Done(result);
            drop(state);
            done();
        };
        if let Err(e) = std::thread::Builder::new().name("jq-copy-all".into()).spawn(copy) {
            *lock(&state) = Copying::Done(Err(e.to_string().into()));
        }
        Self { files: copies, state }
    }

    /// `None` while they are still being copied.
    pub fn result(&self) -> Option<Result<(), Detail>> {
        match &*lock(&self.state) {
            Copying::Done(result) => Some(result.as_ref().map(|_| ()).map_err(Detail::clone)),
            Copying::UnderWay | Copying::Over => None,
        }
    }

    /// The files are the show's now.
    pub fn keep(self) {
        *lock(&self.state) = Copying::Over;
    }
}

impl Drop for CopyAll {
    fn drop(&mut self) {
        if let Copying::Done(Ok(copied)) = std::mem::replace(&mut *lock(&self.state), Copying::Over) {
            take_back(&copied);
        }
    }
}

/// (What is in there is right at any moment, also if a thread has panicked with it.)
fn lock(state: &Mutex<Copying>) -> std::sync::MutexGuard<'_, Copying> {
    state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Copies one after the other. What was copied before one that fails is gone again.
fn copy_all(
    jobs: Vec<(PathBuf, PathBuf, Arc<AtomicU64>)>,
    state: &Mutex<Copying>,
) -> Result<Vec<(PathBuf, Option<FileStamp>)>, Detail> {
    let mut copied = Vec::new();
    for (from, to, progress) in jobs {
        let result = paths::copy_file(&from, &to, |bytes| {
            progress.store(bytes, Ordering::Relaxed);
            !matches!(*lock(state), Copying::Over)
        });
        if let Err(e) = result {
            take_back(&copied);
            return Err(paths::file_detail(from.display(), e.detail()));
        }
        let stamp = paths::stamp(&to);
        copied.push((to, stamp));
    }
    Ok(copied)
}

/// Removes copies again, but none that somebody has changed since.
fn take_back(copied: &[(PathBuf, Option<FileStamp>)]) {
    for (path, _) in copied.iter().filter(|(path, stamp)| stamp.is_some() && paths::stamp(path) == *stamp) {
        let _ = std::fs::remove_file(path);
    }
}

/// What a search for missing files found.
pub struct Found {
    /// Found inside the media folder: relink right away.
    pub inside: Vec<Relinked>,
    /// Found outside it, and whether the media folder already holds the same
    /// file under its name.
    pub outside: Vec<(FoundOutside, bool)>,
}

/// Searches `dir` for the missing files of `show` on a thread of its own
/// (a big folder takes a while); the result arrives on the receiver.
pub fn search(show: Show, media_dir: PathBuf, dir: PathBuf) -> Receiver<Found> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut show = show;
        let (inside, outside) = paths::relink(&mut show, &media_dir, &dir);
        let files: Vec<PathBuf> = outside.iter().map(|(_, _, found)| found.clone()).collect();
        let checks = paths::name_clashes(&media_dir, &files).unwrap_or_default();
        let identical = |i: usize| checks.get(i).is_some_and(|c| *c == NameCheck::Identical);
        let outside = outside.into_iter().enumerate().map(|(i, found)| (found, identical(i))).collect();
        let _ = tx.send(Found { inside, outside });
    });
    rx
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::testing::tempdir;

    fn wait<T>(mut poll: impl FnMut() -> Vec<T>) -> Vec<T> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let found = poll();
            if !found.is_empty() || Instant::now() > deadline {
                return found;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn copies_in_the_background_and_reports_progress() {
        let dir = tempdir("copier");
        let from = dir.join("a.wav");
        std::fs::write(&from, vec![1u8; 3 << 20]).unwrap();
        let copier = Copier::new();
        let copy = copier.copy(from.clone(), dir.join("media/a.wav"), "a.wav".into());
        assert_eq!(copy.total, 3 << 20);
        let done = wait(|| copier.poll());
        assert_eq!(done.len(), 1);
        let target = dir.join("media/a.wav");
        let stamp = paths::stamp(&target);
        assert!(stamp.is_some());
        assert_eq!(done[0], (target, Ok(stamp)));
        assert_eq!(copy.progress(), 1.0);
        assert_eq!(std::fs::read(dir.join("media/a.wav")).unwrap().len(), 3 << 20);

        // An existing file is never overwritten.
        copier.copy(from, dir.join("media/a.wav"), "a.wav".into());
        assert!(wait(|| copier.poll())[0].1.is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dropped_copier_leaves_nothing_half_written() {
        let dir = tempdir("copier-drop");
        let from = dir.join("big.wav");
        std::fs::write(&from, vec![1u8; 64 << 20]).unwrap();
        let copier = Copier::new();
        for i in 0..3 {
            copier.copy(from.clone(), dir.join(format!("media/{i}.wav")), String::new());
        }
        drop(copier);
        std::thread::sleep(Duration::from_millis(300));
        let left: Vec<_> = std::fs::read_dir(dir.join("media")).map_or(Vec::new(), |d| d.flatten().collect());
        assert!(left.len() < 3, "the rest was skipped");
        for entry in &left {
            // Only a copy that finished before the stop may be there, complete.
            assert_eq!(entry.metadata().unwrap().len(), 64 << 20, "{:?}", entry.file_name());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prober_reads_lengths_and_missing_files() {
        let prober = Prober::new();
        prober.request("weg.wav", PathBuf::from("/does/not/exist.wav"), 3);
        let probed = wait(|| prober.poll());
        assert_eq!((probed[0].stored.as_str(), probed[0].version), ("weg.wav", 3));
        assert_eq!((probed[0].stamp, probed[0].duration), (None, None));
        // Missing is no reading error.
        assert_eq!(probed[0].unreadable, None);

        let dir = tempdir("probe");
        let text = dir.join("notes.wav");
        std::fs::write(&text, "no audio here").unwrap();
        prober.request("notes.wav", text, 1);
        let probed = wait(|| prober.poll());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(probed[0].stamp.is_some());
        assert_eq!(probed[0].unreadable, Some(Detail::MediaUnsupported));
    }

    #[test]
    fn a_file_that_breaks_the_decoder_does_not_end_the_prober() {
        let dir = tempdir("prober-panic");
        let (bad, good) = (dir.join("bad.wav"), dir.join("good.wav"));
        std::fs::write(&bad, b"x").unwrap();
        std::fs::write(&good, b"x").unwrap();
        let prober = Prober::with(|path| match path.ends_with("bad.wav") {
            true => panic!("bug in a decoder"),
            false => Ok(Some(2.0)),
        });
        prober.request("bad.wav", bad, 0);
        assert_eq!(wait(|| prober.poll())[0].unreadable, Some(Detail::MediaCorrupt));
        prober.request("good.wav", good, 0);
        assert_eq!(wait(|| prober.poll())[0].duration, Some(2.0));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
