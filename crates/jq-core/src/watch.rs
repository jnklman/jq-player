//! Notices media files changing on disk while a show is open. A thread of
//! its own looks at the files' stamps, so a slow or hanging drive never
//! holds up the show thread.
//!
//! By default it waits for the system's file events (inotify, FSEvents,
//! ReadDirectoryChangesW) on the folders holding the files and only then
//! stats the files: an idle show costs neither CPU nor disk. Only while a
//! folder is missing (a drive not plugged in, of which no event tells) it
//! looks for that folder at intervals. File events
//! miss changes made by other machines on a network share, so the files can
//! also be polled ([`WatchMode::Poll`]), and [`MediaWatcher::rescan`] looks
//! at them on request.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use jq_show::MediaPlace;
use jq_show::paths::{self, FileStamp, FileState};
use notify::event::ModifyKind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::notice::Notice;
use crate::settings::WatchMode;

/// Current stamp of every watched file; `None` = missing.
pub type Stamps = Arc<HashMap<PathBuf, Option<FileStamp>>>;

/// The watched folder and files as last looked at.
#[derive(Clone, Debug)]
pub struct Snapshot {
    /// When the look began: what is known from later is newer.
    pub at: Instant,
    pub media: MediaPlace,
    /// The media folder is there.
    pub dir_exists: bool,
    pub stamps: Stamps,
    /// How the files are found, by stored path.
    pub states: HashMap<String, FileState>,
}

/// File events come in bursts (a file being written); the files are looked
/// at once the burst is this quiet …
const SETTLE: Duration = Duration::from_millis(150);
/// … or has gone on for this long.
const SETTLE_LONGEST: Duration = Duration::from_secs(1);
/// How often the folders to watch are worked out again at most, while they
/// change as the watches begin.
const DIR_PASSES: usize = 10;

enum Msg {
    /// Where the files are and their stored paths.
    Files(MediaPlace, Vec<String>),
    Mode(WatchMode),
    Rescan,
    /// The watcher was dropped. The thread holds a sender itself (for the
    /// system's events), so the channel never closes by itself.
    Stop,
    /// From the system's file watcher.
    Event(notify::Result<notify::Event>),
}

pub struct MediaWatcher {
    msgs: Sender<Msg>,
    snapshots: Receiver<Snapshot>,
    warnings: Receiver<Notice>,
}

impl MediaWatcher {
    /// Watches in `mode`; polling looks at the files every `interval`.
    /// Dropping the watcher ends its thread.
    pub fn new(mode: WatchMode, interval: Duration) -> Self {
        let (msg_tx, msg_rx) = mpsc::channel();
        let (snap_tx, snap_rx) = mpsc::channel();
        let (warn_tx, warn_rx) = mpsc::channel();
        let events = msg_tx.clone();
        std::thread::Builder::new()
            .name("jq-watch".into())
            .spawn(move || {
                Thread {
                    msgs: msg_rx,
                    events,
                    snapshots: snap_tx,
                    warnings: warn_tx,
                    interval,
                    mode,
                    system: None,
                    media: None,
                    stored: Vec::new(),
                    files: Vec::new(),
                    dirs: HashMap::new(),
                    missing: Vec::new(),
                    last: None,
                }
                .run();
            })
            .expect("spawn watcher thread");
        let _ = msg_tx.send(Msg::Mode(mode));
        Self { msgs: msg_tx, snapshots: snap_rx, warnings: warn_rx }
    }

    /// Watches the files stored as `files` in `media`, and the folder
    /// itself, instead of those before; they are looked at right away.
    pub fn watch(&self, media: impl Into<MediaPlace>, files: Vec<String>) {
        let _ = self.msgs.send(Msg::Files(media.into(), files));
    }

    pub fn set_mode(&self, mode: WatchMode) {
        let _ = self.msgs.send(Msg::Mode(mode));
    }

    /// Looks at every file again; a snapshot follows even if nothing
    /// changed.
    pub fn rescan(&self) {
        let _ = self.msgs.send(Msg::Rescan);
    }

    /// The latest snapshot if anything changed since the last call (or the
    /// watched files were replaced, or a rescan was asked for).
    pub fn poll(&self) -> Option<Snapshot> {
        self.snapshots.try_iter().last()
    }

    /// Problems of the system's file watcher (it then polls instead).
    pub fn take_warnings(&self) -> Vec<Notice> {
        self.warnings.try_iter().collect()
    }
}

impl Drop for MediaWatcher {
    fn drop(&mut self) {
        let _ = self.msgs.send(Msg::Stop);
    }
}

/// What changed since the files were last looked at.
#[derive(Default)]
struct Pending {
    look: bool,
    /// Send a snapshot even if it is the same.
    force: bool,
    /// The folders to watch may have changed.
    dirs: bool,
    /// Errors of the system's watcher.
    errors: Vec<notify::Error>,
}

struct Thread {
    msgs: Receiver<Msg>,
    /// Handed to the system's watcher, which sends its events here.
    events: Sender<Msg>,
    snapshots: Sender<Snapshot>,
    warnings: Sender<Notice>,
    interval: Duration,
    mode: WatchMode,
    /// `None` while polling (by choice or because it failed).
    system: Option<RecommendedWatcher>,
    /// `None` until there is something to watch.
    media: Option<MediaPlace>,
    /// The files as stored, and where they are.
    stored: Vec<String>,
    files: Vec<PathBuf>,
    /// Watched folders and what they were when the watch began; a folder
    /// replaced since must be watched anew.
    dirs: HashMap<PathBuf, DirId>,
    /// Folders of files that are not there: looked for every `interval`, as
    /// a drive or share coming back raises no event.
    missing: Vec<PathBuf>,
    /// The stamps last seen, and whether the media folder was there.
    last: Option<(Stamps, bool)>,
}

impl Thread {
    fn run(&mut self) {
        loop {
            let first = match self.system {
                Some(_) if self.missing.is_empty() => {
                    self.msgs.recv().map_err(|_| RecvTimeoutError::Disconnected)
                }
                _ => self.msgs.recv_timeout(self.interval),
            };
            let mut pending = Pending::default();
            match first {
                Ok(Msg::Stop) => return,
                Ok(msg) => self.take(msg, &mut pending),
                Err(RecvTimeoutError::Timeout) if self.system.is_some() => {
                    let back = self.missing.iter().any(|dir| dir.is_dir());
                    (pending.look, pending.dirs) = (back, back);
                }
                // Polling.
                Err(RecvTimeoutError::Timeout) => pending.look = true,
                Err(RecvTimeoutError::Disconnected) => return,
            }
            // Let a burst of events settle; later messages join this look.
            let start = Instant::now();
            while pending.look && start.elapsed() < SETTLE_LONGEST {
                match self.msgs.recv_timeout(SETTLE) {
                    Ok(Msg::Stop) => return,
                    Ok(msg) => self.take(msg, &mut pending),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            if let Some(e) = pending.errors.iter().find(|e| !self.only_folders_gone(e)) {
                self.fail(e);
            }
            if pending.dirs {
                self.update_dirs();
            }
            if pending.look && !self.look(pending.force) {
                return;
            }
        }
    }

    fn take(&mut self, msg: Msg, pending: &mut Pending) {
        match msg {
            Msg::Files(media, stored) => {
                self.files = stored.iter().map(|file| media.resolve(file)).collect();
                self.files.sort();
                self.files.dedup();
                (self.media, self.stored) = (Some(media), stored);
                self.last = None;
                (pending.look, pending.force, pending.dirs) = (true, true, true);
            }
            Msg::Mode(mode) => {
                self.mode = mode;
                self.set_system();
                (pending.look, pending.dirs) = (true, true);
                // Of the watcher before.
                pending.errors.clear();
            }
            Msg::Rescan => {
                // A folder may have been replaced without an event.
                (pending.look, pending.force, pending.dirs) = (true, true, true);
            }
            // Ends the thread (see `run`).
            Msg::Stop => {}
            Msg::Event(Ok(event)) => {
                if self.system.is_some() && self.concerns(&event) {
                    pending.look = true;
                    if matches!(event.kind, EventKind::Remove(_)) {
                        // A folder's watch ends with it, also if one of the
                        // same name is there again.
                        event.paths.iter().for_each(|path| self.unwatch(path));
                    }
                    // A folder appearing, going away or renamed moves the watches.
                    pending.dirs |= event.need_rescan()
                        || !matches!(
                            event.kind,
                            EventKind::Access(_)
                                | EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Metadata(_))
                        );
                }
            }
            Msg::Event(Err(e)) => {
                if self.system.is_some() {
                    (pending.look, pending.dirs) = (true, true);
                    pending.errors.push(e);
                }
            }
        }
    }

    fn dir(&self) -> Option<&PathBuf> {
        self.media.as_ref().map(|media| &media.dir)
    }

    /// Whether `event` may change a watched file or the folders to watch:
    /// it names a file or a folder above one. Events of other files in the
    /// media folder are ignored.
    fn concerns(&self, event: &notify::Event) -> bool {
        event.need_rescan()
            || event.paths.is_empty()
            || event.paths.iter().any(|p| self.files.iter().chain(self.dir()).any(|f| f.starts_with(p)))
    }

    /// Starts or stops the system's watcher to match the mode.
    fn set_system(&mut self) {
        self.dirs.clear();
        self.system = None;
        if self.mode == WatchMode::Events {
            let events = self.events.clone();
            match notify::recommended_watcher(move |e| {
                let _ = events.send(Msg::Event(e));
            }) {
                Ok(w) => self.system = Some(w),
                Err(e) => self.fail(&e),
            }
        }
    }

    /// The system's watcher cannot be used: the files are polled instead
    /// until the mode is set again.
    fn fail(&mut self, e: &notify::Error) {
        self.system = None;
        self.dirs.clear();
        let _ = self.warnings.send(Notice::WatcherUnavailable { error: e.to_string().into() });
    }

    /// Whether `e` says no more than that watched folders are gone or
    /// replaced: deleting one can end its watch with an error ("access
    /// denied" on Windows). Their watches are over. An error of a folder that
    /// is still there is one of the watcher.
    fn only_folders_gone(&mut self, e: &notify::Error) -> bool {
        !e.paths.is_empty()
            && e.paths.iter().all(|dir| {
                let gone = self.dirs.get(dir).is_none_or(|id| dir_id(dir) != Some(*id));
                if gone {
                    self.unwatch(dir);
                }
                gone
            })
    }

    /// Ends the watch of `dir`, if there is one.
    fn unwatch(&mut self, dir: &Path) {
        if self.dirs.remove(dir).is_some()
            && let Some(system) = self.system.as_mut()
        {
            let _ = system.unwatch(dir);
        }
    }

    /// Watches the media folder and those holding the files (or, while one is missing, the
    /// nearest folder above it, to notice it coming back). A folder, not
    /// the file itself: a file replaced by renaming keeps no watch.
    fn update_dirs(&mut self) {
        // A folder can appear, go away or be replaced before its watch has
        // begun, which no event tells: checked again until all is as found.
        for _ in 0..DIR_PASSES {
            match self.update_dirs_once() {
                Ok(true) => {}
                Ok(false) => return,
                Err(e) => return self.fail(&e),
            }
        }
    }

    /// One pass of [`Self::update_dirs`]; whether it changed anything.
    fn update_dirs_once(&mut self) -> notify::Result<bool> {
        let parents: HashSet<&Path> = self
            .files
            .iter()
            .filter_map(|f| f.parent())
            .chain(self.media.as_ref().map(|media| media.dir.as_path()))
            .collect();
        self.missing.clear();
        let mut wanted: HashMap<PathBuf, DirId> = HashMap::new();
        for dir in parents {
            let found = existing_dir(dir);
            if found.as_ref().is_none_or(|(found, _)| found != dir) {
                self.missing.push(dir.to_owned());
            }
            wanted.extend(found);
        }
        let over: Vec<PathBuf> = self
            .dirs
            .iter()
            .filter(|(dir, id)| wanted.get(*dir) != Some(id))
            .map(|(d, _)| d.clone())
            .collect();
        over.iter().for_each(|dir| self.unwatch(dir));
        let mut changed = !over.is_empty();
        let Some(system) = self.system.as_mut() else { return Ok(false) };
        for (dir, id) in wanted {
            if self.dirs.contains_key(&dir) {
                continue;
            }
            changed = true;
            match system.watch(&dir, RecursiveMode::NonRecursive) {
                Ok(()) => {
                    self.dirs.insert(dir, id);
                }
                // Gone meanwhile: the next pass finds the folder above it.
                Err(_) if dir_id(&dir) != Some(id) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(changed)
    }

    /// Stats the files and the media folder and sends a snapshot if anything
    /// differs from the last one (or `force`). False once nobody listens any
    /// more.
    fn look(&mut self, force: bool) -> bool {
        let Some(media) = self.media.clone() else { return true };
        let (at, dir_exists) = (Instant::now(), media.dir.is_dir());
        let now: HashMap<_, _> = self.files.iter().map(|p| (p.clone(), paths::stamp(p))).collect();
        if !force && self.last.as_ref().is_some_and(|(last, there)| **last == now && *there == dir_exists) {
            return true;
        }
        let stamps = Arc::new(now);
        self.last = Some((stamps.clone(), dir_exists));
        // Also a folder that is gone without an event (one above it was renamed) is looked for from now on.
        if !dir_exists || stamps.values().any(Option::is_none) {
            self.update_dirs();
        }
        let states = paths::check_files(&media, self.stored.iter().map(String::as_str));
        self.snapshots.send(Snapshot { at, media, dir_exists, stamps, states }).is_ok()
    }
}

/// `dir`, or while it is missing the nearest existing folder above it.
fn existing_dir(dir: &Path) -> Option<(PathBuf, DirId)> {
    dir.ancestors().find_map(|d| Some((d.to_path_buf(), dir_id(d)?)))
}

/// Identifies a folder (its drive and its number there), so one deleted and
/// made again is told apart.
type DirId = (u64, u64);

/// `None` if there is no folder `dir`.
#[cfg(unix)]
fn dir_id(dir: &Path) -> Option<DirId> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(dir).ok().filter(|meta| meta.is_dir())?;
    Some((meta.dev(), meta.ino()))
}

/// `None` if there is no folder `dir`, or it is being deleted.
#[cfg(windows)]
fn dir_id(dir: &Path) -> Option<DirId> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
    };
    // No access is asked for (only what it is), and folders open only with the flag.
    let folder = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(dir)
        .ok()
        .filter(|folder| folder.metadata().is_ok_and(|meta| meta.is_dir()))?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open for as long as `folder` lives, and `info` is written only during the call. On
    // failure (a drive without such numbers) it stays zero: the folder counts as the same one then.
    unsafe { GetFileInformationByHandle(folder.as_raw_handle(), &mut info) };
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some((u64::from(info.dwVolumeSerialNumber), index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::tempdir;

    fn next(w: &MediaWatcher) -> Stamps {
        next_snapshot(w).stamps
    }

    /// Watches the one file `path` in its folder.
    fn watch(w: &MediaWatcher, path: &Path) {
        let file = path.file_name().unwrap().to_str().unwrap();
        w.watch(path.parent().unwrap().to_owned(), vec![file.to_owned()]);
    }

    fn next_snapshot(w: &MediaWatcher) -> Snapshot {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(s) = w.poll() {
                return s;
            }
            assert!(Instant::now() < deadline, "no snapshot in time");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Files appearing, being replaced by renaming and written in place.
    fn reports_changes(mode: WatchMode, name: &str) {
        let dir = tempdir(name);
        let path = dir.join("a.wav");
        // Never polls by accident while watching events.
        let w = MediaWatcher::new(mode, Duration::from_millis(10));
        watch(&w, &path);
        assert_eq!(next(&w)[&path], None);

        std::fs::write(&path, b"one").unwrap();
        let first = next(&w)[&path].expect("file seen");
        // Unchanged: no new snapshot, also not for other files of the folder.
        std::fs::write(dir.join("other.wav"), b"x").unwrap();
        std::thread::sleep(SETTLE * 3);
        assert!(w.poll().is_none());

        let tmp = dir.join("a.tmp");
        std::fs::write(&tmp, b"two").unwrap();
        std::fs::rename(&tmp, &path).unwrap();
        let second = next(&w)[&path].expect("replaced file seen");
        assert_ne!(second, first);

        std::fs::write(&path, b"three!").unwrap();
        assert_ne!(next(&w)[&path], Some(second), "written in place");

        std::fs::remove_file(&path).unwrap();
        assert_eq!(next(&w)[&path], None);
        // Rescan: a snapshot even though nothing changed.
        w.rescan();
        assert_eq!(next(&w)[&path], None);
        assert!(w.take_warnings().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn events_report_changes() {
        reports_changes(WatchMode::Events, "events");
    }

    #[test]
    fn polling_reports_changes() {
        reports_changes(WatchMode::Poll, "poll");
    }

    #[test]
    fn dropping_the_watcher_ends_its_thread() {
        for mode in [WatchMode::Events, WatchMode::Poll] {
            let w = MediaWatcher::new(mode, Duration::from_millis(10));
            watch(&w, Path::new("a.wav"));
            next(&w);
            let msgs = w.msgs.clone();
            drop(w);
            // Any message would make it look and find nobody listening, so it
            // gets none before this one.
            std::thread::sleep(Duration::from_secs(1));
            assert!(msgs.send(Msg::Rescan).is_err(), "still running: {mode:?}");
        }
    }

    #[test]
    fn folder_coming_back_is_watched_again() {
        let dir = tempdir("folder");
        let sub = dir.join("sub");
        let path = sub.join("a.wav");
        let w = MediaWatcher::new(WatchMode::Events, Duration::from_secs(3600));
        watch(&w, &path);
        assert_eq!(next(&w)[&path], None, "folder missing");

        std::fs::create_dir(&sub).unwrap();
        std::fs::write(&path, b"one").unwrap();
        assert!(next(&w)[&path].is_some(), "seen through the folder above");

        std::fs::remove_dir_all(&sub).unwrap();
        assert_eq!(next(&w)[&path], None);
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(&path, b"two").unwrap();
        assert!(next(&w)[&path].is_some(), "new folder of the same name");
        std::fs::write(&path, b"three").unwrap();
        assert!(next(&w).get(&path).is_some(), "and it is watched");
        assert!(w.take_warnings().is_empty(), "a deleted folder is no failure");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_drive_that_comes_back_is_noticed() {
        // Like a path on a missing drive: nothing above it exists either.
        let dir = PathBuf::from(format!("jq-core-watch-drive-{}", std::process::id()));
        let path = dir.join("media").join("a.wav");
        assert!(existing_dir(&path).is_none());
        let w = MediaWatcher::new(WatchMode::Events, Duration::from_millis(10));
        watch(&w, &path);
        assert_eq!(next(&w)[&path], None);

        std::fs::create_dir_all(dir.join("media")).unwrap();
        std::fs::write(&path, b"one").unwrap();
        let seen = loop {
            if let Some(stamp) = next(&w)[&path] {
                break stamp;
            }
        };
        // From here on by file events.
        std::fs::write(&path, b"three").unwrap();
        assert_ne!(next(&w)[&path], Some(seen));
        assert!(w.take_warnings().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tells_how_files_are_spelled_and_whether_the_media_folder_is_there() {
        let dir = tempdir("states");
        let media = dir.join("media");
        std::fs::create_dir(&media).unwrap();
        std::fs::write(media.join("Wind.wav"), b"x").unwrap();
        let w = MediaWatcher::new(WatchMode::Events, Duration::from_millis(10));
        w.watch(media.clone(), ["Wind.wav", "wind.wav", "gone.wav"].map(String::from).to_vec());
        let seen = next_snapshot(&w);
        assert_eq!((seen.dir_exists, &seen.media.dir), (true, &media));
        assert_eq!(seen.states["Wind.wav"], FileState::Found);
        assert_eq!(seen.states["wind.wav"], FileState::CaseMismatch("Wind.wav".into()));
        assert_eq!(seen.states["gone.wav"], FileState::Missing);

        // The folder itself counts, also without files.
        w.watch(media.clone(), Vec::new());
        assert!(next_snapshot(&w).dir_exists);
        std::fs::remove_dir_all(&media).unwrap();
        assert!(!next_snapshot(&w).dir_exists);
        std::fs::create_dir(&media).unwrap();
        assert!(next_snapshot(&w).dir_exists);
        assert!(w.take_warnings().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_replaced_at_once_is_watched_again() {
        let dir = tempdir("replaced");
        let sub = dir.join("sub");
        let path = sub.join("a.wav");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(&path, b"one").unwrap();
        let w = MediaWatcher::new(WatchMode::Events, Duration::from_secs(3600));
        watch(&w, &path);
        assert!(next(&w)[&path].is_some());

        // Deleted and made again before the watcher looks.
        std::fs::remove_dir_all(&sub).unwrap();
        std::fs::create_dir(&sub).unwrap();
        std::thread::sleep(SETTLE * 4);
        while w.poll().is_some() {}
        std::fs::write(&path, b"two").unwrap();
        assert!(next(&w)[&path].is_some(), "the new folder is watched");
        assert!(w.take_warnings().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_replaced_by_renaming_is_watched_after_a_rescan() {
        let dir = tempdir("renamed");
        let sub = dir.join("sub");
        let path = sub.join("a.wav");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(&path, b"one").unwrap();
        let w = MediaWatcher::new(WatchMode::Events, Duration::from_secs(3600));
        watch(&w, &path);
        assert!(next(&w)[&path].is_some());

        std::fs::rename(&sub, dir.join("old")).unwrap();
        std::fs::create_dir(&sub).unwrap();
        w.rescan();
        std::thread::sleep(SETTLE * 4);
        while w.poll().is_some() {}
        std::fs::write(&path, b"two").unwrap();
        assert!(next(&w)[&path].is_some(), "the new folder is watched");
        assert!(w.take_warnings().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_watcher_that_fails_warns_and_the_files_are_polled() {
        let dir = tempdir("failed");
        let path = dir.join("a.wav");
        let fail = |paths: &[&Path]| {
            let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
            let error = paths.iter().fold(notify::Error::io(denied), |e, path| e.add_path((*path).into()));
            Msg::Event(Err(error))
        };
        // Of the watcher as a whole, and of a folder that is still there.
        for (n, paths) in [&[][..], &[dir.as_path()][..]].into_iter().enumerate() {
            let w = MediaWatcher::new(WatchMode::Events, Duration::from_millis(10));
            watch(&w, &path);
            next(&w);
            w.msgs.send(fail(paths)).unwrap();
            std::thread::sleep(SETTLE * 4);
            assert_eq!(w.take_warnings().len(), 1, "{paths:?}");
            while w.poll().is_some() {}
            std::fs::write(&path, vec![b'x'; n + 1]).unwrap();
            assert!(next(&w)[&path].is_some(), "polled after {paths:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn switching_mode_keeps_watching() {
        let dir = tempdir("mode");
        let path = dir.join("a.wav");
        let w = MediaWatcher::new(WatchMode::Poll, Duration::from_millis(10));
        watch(&w, &path);
        assert_eq!(next(&w)[&path], None);
        w.set_mode(WatchMode::Events);
        std::thread::sleep(SETTLE * 3);
        while w.poll().is_some() {}
        std::fs::write(&path, b"one").unwrap();
        assert!(next(&w)[&path].is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Renaming a folder above the watched ones is no event of theirs; it shows when something else has the files looked
    /// at. That they are back is noticed all the same.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_above_renamed_and_back_is_noticed() {
        let dir = tempdir("above");
        let (above, away) = (dir.join("above"), dir.join("away"));
        let path = above.join("media").join("a.wav");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"one").unwrap();
        let w = MediaWatcher::new(WatchMode::Events, Duration::from_millis(10));
        watch(&w, &path);
        assert!(next(&w)[&path].is_some());

        std::thread::sleep(SETTLE * 3);
        std::fs::rename(&above, &away).unwrap();
        std::fs::write(away.join("media").join("a.wav"), b"two").unwrap();
        assert_eq!(next(&w)[&path], None);
        std::fs::rename(&away, &above).unwrap();
        assert!(next(&w)[&path].is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
