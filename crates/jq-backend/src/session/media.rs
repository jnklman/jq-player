//! The files the cues of the show and of the working copy play: which are missing, unreadable or changed, how long and how loud they are, which wait for
//! a copy into the media folder, and the search for missing ones. The reading itself is done in the background.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

use jq_core::error::{AppError, Error};
use jq_core::{CueName, Notice, Snapshot};
use jq_i18n::Detail;
use jq_media::loudness::Loudness;
use jq_show::paths::{FileStamp, MediaIssue};
use jq_show::{Cue, CueId, CueKind, PlaylistItem, Show, SoundCue, TimingIssue, check_timing, with_inner};

use super::Session;
use super::bringing::Bringing;
use super::import::{Import, OnClash};
use super::working::WorkingCopy;
use crate::media_lock::MediaLock;

/// Shortest time between two views sent for loudness measured.
const MEASURED_INTERVAL: Duration = Duration::from_secs(1);
/// Longest a load at a time waits for lengths not read yet; everything else waits behind it, STOP ALL as well.
const LENGTHS_WAIT: Duration = Duration::from_secs(2);

/// See `Session::used_media`.
#[derive(Debug)]
pub struct UsedMedia {
    /// The media folder, resolved.
    pub media_dir: PathBuf,
    pub show_file: PathBuf,
    /// The stored paths the show may still need.
    pub files: Vec<String>,
}

/// A media file as last read from disk; reading happens in the background.
pub(super) struct MediaFile {
    /// What the file looked like when last seen (`Some(None)`: it was
    /// missing), so a change is noticed; `None` until it has been looked at.
    pub(super) stamp: Option<Option<FileStamp>>,
    /// The stamp is known since then: older looks say nothing about it.
    pub(super) since: Option<Instant>,
    /// Back in the show after a while unwatched: what changed meanwhile is
    /// read again, but is no news.
    pub(super) returned: bool,
    /// Seconds.
    pub(super) duration: Option<f64>,
    /// Why the file cannot be read, though it is there.
    pub(super) unreadable: Option<Detail>,
    pub(super) version: u32,
    /// Version the latest read under way brings; older results are dropped.
    pub(super) requested: u32,
    pub(super) probing: bool,
    /// Report timing issues once the read is done.
    pub(super) report: bool,
    /// As last measured; `None` until then (or if it could not be read).
    pub(super) loudness: Option<Loudness>,
    /// Peaks and loudness are being built (or checked) in the background.
    pub(super) measuring: bool,
}

impl MediaFile {
    /// A file seen for the first time; its length is about to be read.
    pub(super) fn new(report: bool) -> Self {
        Self {
            stamp: None,
            since: None,
            returned: false,
            duration: None,
            unreadable: None,
            version: 0,
            requested: 0,
            probing: true,
            report,
            loudness: None,
            measuring: false,
        }
    }

    /// The file changed: it is read again. Returns the version to request.
    pub(super) fn reread(&mut self, stamp: Option<FileStamp>) -> u32 {
        self.stamp = Some(stamp);
        self.probing = true;
        self.requested += 1;
        self.requested
    }
}

impl Session {
    /// Collects the background work on media files (lengths read, copies
    /// done, missing files found) and takes changes of files on disk: the
    /// runner reads them again, durations and waveforms follow, and what now
    /// fails or no longer fits is reported. Returns true if the show view
    /// changed.
    pub fn media_tick(&mut self, notices: &mut Vec<Notice>) -> bool {
        let mut changed = self.collect_probes(notices);
        changed |= self.collect_measured();
        changed |= self.collect_copies(notices);
        changed |= self.collect_search(notices);
        // A file read as something the watcher did not see: it may have
        // missed a change, so it looks again.
        if !self.runner.take_suspect_files().is_empty() {
            self.watcher.rescan();
        }
        notices.extend(self.watcher.take_warnings());
        if let Some(snapshot) = self.watcher.poll() {
            changed |= self.files_changed(snapshot, notices);
        }
        changed
    }

    /// Looks at the media files again (for changes the watcher may have
    /// missed, e.g. on a network share): missing files are searched anew,
    /// changed ones read again. The result comes in with [`Self::media_tick`].
    pub fn rescan_media(&mut self) {
        self.refresh_media(false);
    }

    /// The files are in another folder: nothing is known of them yet.
    pub(super) fn media_dir_changed(&mut self) {
        self.runner.set_media_place(self.file.media_place());
        self.media.clear();
        self.states.clear();
    }

    /// Lets background reading (peaks) know whether it must wait. Cheap;
    /// meant for every tick, so a GO stops the reading at once.
    pub fn update_busy(&self) {
        self.prewarmer.set_busy(self.busy());
    }

    /// Whether background reading (peaks) must wait: something plays or
    /// waits, or the next GO's files are still being loaded. Show mode
    /// alone does not count: a GO then cancels the reading at once.
    fn busy(&self) -> bool {
        !self.runner.is_quiet() || self.runner.playhead_cue().is_some_and(|id| !self.runner.is_armed(id))
    }

    /// Takes what the watcher saw. Returns true if the show view changed.
    fn files_changed(&mut self, snapshot: Snapshot, notices: &mut Vec<Notice>) -> bool {
        // Of the media folder before; one of the new folder follows.
        if snapshot.media != self.file.media_place() {
            return false;
        }
        let playing = self.runner.media_changed(snapshot.stamps.clone());
        let changed = self.reread_changed(&snapshot);
        let mut states = snapshot.states;
        // What was found out after this look stays.
        for (stored, _) in self.media.iter().filter(|(_, f)| f.since.is_some_and(|since| since > snapshot.at))
        {
            if let Some(state) = self.states.remove(stored) {
                states.insert(stored.clone(), state);
            }
        }
        self.states = states;
        let before = std::mem::take(&mut self.issues);
        // (Those of the working copy are only shown there.)
        let copy_changed = self.find_issues();
        self.media_news += u64::from(!changed.is_empty() || before != self.issues);
        let dir_changed = self.media_dir_exists != snapshot.dir_exists;
        self.media_dir_exists = snapshot.dir_exists;
        if changed.is_empty() {
            return dir_changed || copy_changed || before != self.issues;
        }
        let show = self.editor.show();
        for id in playing {
            if let Some(cue) = show.cue(id) {
                notices.push(Notice::ChangedWhilePlaying { cue: CueName::of(show, cue) });
            }
        }
        // (Those of a copy come and go with the other computer's.)
        for file in changed.iter().filter(|_| !self.is_copy) {
            let missing = |issues: &[MediaIssue]| {
                issues.iter().any(|i| matches!(i, MediaIssue::Missing { stored, .. } if stored == file))
            };
            let file = file.clone();
            notices.push(match (missing(&before), missing(&self.issues)) {
                (false, true) => Notice::FileNowMissing { file },
                (true, false) => Notice::FileBack { file },
                _ => Notice::FileChanged { file },
            });
        }
        true
    }

    /// Has the files read again whose stamp in `snapshot` differs from the one
    /// last seen; returns their stored paths, except of those back in the
    /// show. Timing issues are reported once they are read.
    fn reread_changed(&mut self, snapshot: &Snapshot) -> Vec<String> {
        let media = self.file.media_place();
        let mut changed = Vec::new();
        for (stored, file) in &mut self.media {
            let path = media.resolve(stored);
            let Some(&now) = snapshot.stamps.get(&path) else { continue };
            if file.since.is_some_and(|since| since > snapshot.at) {
                continue;
            }
            let returned = std::mem::take(&mut file.returned);
            match file.stamp {
                // Seen for the first time; it is being read already.
                None => file.stamp = Some(now),
                Some(before) if before == now => {}
                Some(_) => {
                    let version = file.reread(now);
                    self.prober.request(stored, path, version);
                    if !returned {
                        file.report = true;
                        changed.push(stored.clone());
                    }
                }
            }
        }
        changed.sort();
        changed
    }

    /// Takes the file lengths read meanwhile. Returns true if any arrived.
    fn collect_probes(&mut self, notices: &mut Vec<Notice>) -> bool {
        let mut report = Vec::new();
        let mut any = false;
        let media = self.file.media_place();
        for p in self.prober.poll() {
            let Some(file) = self.media.get_mut(&p.stored).filter(|f| f.requested == p.version) else {
                continue;
            };
            // New, changed or copied in: its peaks and loudness are built (or
            // checked) next.
            if p.stamp.is_some() {
                self.prewarmer.request(media.resolve(&p.stored));
                file.measuring = true;
            }
            // Changed between the look and the reading: another look says
            // what it is now.
            if file.stamp.is_some_and(|stamp| stamp != p.stamp) {
                self.watcher.rescan();
            }
            (file.stamp, file.duration, file.unreadable, file.version, file.probing) =
                (Some(p.stamp), p.duration, p.unreadable, p.version, false);
            if std::mem::take(&mut file.report) {
                report.push(p.stored);
            }
            any = true;
        }
        self.timing_notices(|f| report.contains(f), notices);
        any
    }

    /// Takes the loudness measured meanwhile; cues added with automatic
    /// normalization get their offsets. Returns true if the view is to be
    /// sent: something arrived, at most every [`MEASURED_INTERVAL`].
    fn collect_measured(&mut self) -> bool {
        let measured = self.prewarmer.poll();
        if measured.is_empty() {
            let (pending, sent) = self.measured;
            if pending && sent.elapsed() >= MEASURED_INTERVAL {
                self.measured = (false, Instant::now());
                self.offsets_seen();
                return true;
            }
            return false;
        }
        let media = self.file.media_place();
        for (path, loudness) in measured {
            for (stored, file) in &mut self.media {
                if media.resolve(stored) == path {
                    (file.loudness, file.measuring) = (loudness, false);
                }
            }
        }
        if self.run_auto_normalize() {
            self.runner.set_show(self.editor.show().clone());
        }
        self.normalize_working();
        if self.measured.1.elapsed() < MEASURED_INTERVAL {
            self.measured.0 = true;
            return false;
        }
        self.measured = (false, Instant::now());
        self.offsets_seen();
        true
    }

    /// The view that shows the offsets set so far goes out.
    fn offsets_seen(&mut self) {
        self.unseen_offsets.clear();
        self.working.iter_mut().for_each(|copy| copy.unseen_offsets.clear());
    }

    /// Takes the result of a search for missing files. Returns true if the
    /// show view changed.
    fn collect_search(&mut self, notices: &mut Vec<Notice>) -> bool {
        let Some((results, copy_outside)) = &self.search else { return false };
        match results.try_recv() {
            Ok(found) => self.found = Some((found, *copy_outside)),
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                self.search = None;
                notices.push(Notice::SearchAborted);
                return true;
            }
        }
        self.search = None;
        self.take_found(notices)
    }

    /// Repairs the missing files a search found, all in one undo step, and
    /// reports what is still missing. Not in show mode: the result waits
    /// until it ends. Returns true if the show view changed.
    pub(super) fn take_found(&mut self, notices: &mut Vec<Notice>) -> bool {
        if self.settings.show_mode {
            return false;
        }
        let Some((found, copy_outside)) = self.found.take() else { return false };
        self.planned.clear();
        let mut changes = found.inside;
        let on_clash = found
            .outside
            .iter()
            .filter(|(_, identical)| *identical)
            .map(|((_, _, path), _)| (path.clone(), OnClash::UseExisting))
            .collect();
        let import = Import { copy_outside, on_clash };
        for ((id, old, path), _) in found.outside {
            match self.store_media(&path, &import, notices) {
                Ok(Some(stored)) => changes.push((id, old, stored)),
                Ok(None) => {}
                Err(error) => notices.push(Notice::ImportFailed { error }),
            }
        }
        let mut relinked = 0;
        if !changes.is_empty() {
            // Applied to the show as it is now, which may have changed meanwhile.
            self.editor.change(|show| {
                for (id, old, new) in &changes {
                    let Some(cue) = show.cue_mut(*id) else { continue };
                    for file in cue.media_files_mut().into_iter().filter(|f| *f == old) {
                        *file = new.clone();
                        relinked += 1;
                    }
                }
            });
        }
        self.start_copies();
        self.show_changed();
        let importing = self.importing_paths();
        let media = self.file.media_place();
        let missing = self
            .issues
            .iter()
            .filter(|i| {
                matches!(i, MediaIssue::Missing { stored, .. } if !importing.contains(&media.resolve(stored)))
            })
            .count();
        if missing > 0 {
            notices.push(Notice::RelinkedSome { relinked, missing });
        }
        true
    }

    /// The media folder and the stored paths the show may still need: as
    /// edited and as saved (leaving without saving brings that back), in
    /// its undo and redo history (undo brings a deleted cue back), on the
    /// clipboard, in the working copy, in a dialog's draft and in an undecided recovery. Copies under way are hidden
    /// files and their cues exist already. Refused in show mode.
    pub fn used_media(&self) -> Result<UsedMedia, Error> {
        if self.settings.show_mode {
            return Err(AppError::ShowModeLocked.into());
        }
        let shows = self
            .editor
            .history()
            .chain(std::iter::once(&self.file.show))
            .chain(self.recovery.as_ref().map(|(s, _)| s));
        let place = self.file.media_place();
        // (The cue whose files are copied together only comes once the last is there.)
        let coming = self.bringing.iter().flat_map(Bringing::files).map(|copy| copy.stored.clone());
        let drafted = self.drafts.values().flatten().cloned();
        let files = media_in(shows, &self.cues_apart()).into_iter().chain(coming).chain(drafted);
        Ok(UsedMedia {
            files: files.map(|stored| place.inside(&stored).unwrap_or(stored)).collect(),
            media_dir: self.file.media_dir(),
            show_file: self.file.path.clone(),
        })
    }

    /// Cues that are not in the show but may come into it: on the clipboard and in the working copy.
    pub(super) fn cues_apart(&self) -> Vec<Cue> {
        self.clipboard.iter().chain(self.working_cues()).cloned().collect()
    }

    /// A search for missing files is under way.
    pub fn searching(&self) -> bool {
        self.search.is_some()
    }

    /// Reports the timing issues of sound cues and playlist items whose
    /// file passes `files`.
    fn timing_notices(&self, files: impl Fn(&String) -> bool, notices: &mut Vec<Notice>) {
        let show = self.editor.show();
        for cue in show.all() {
            match &cue.kind {
                CueKind::Sound(s) if files(&s.file) => {
                    for issue in self.timing(s) {
                        notices.push(Notice::Timing { cue: CueName::of(show, cue), item: None, issue });
                    }
                }
                CueKind::Playlist(p) => {
                    for (i, item) in (0..p.items.len()).filter_map(|i| Some((i, p.item(i)?))) {
                        if !files(&item.file) {
                            continue;
                        }
                        for issue in self.timing(&item) {
                            notices.push(Notice::Timing {
                                cue: CueName::of(show, cue),
                                item: Some(i + 1),
                                issue,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Timing issues of `s` against its file; none while its length is unknown.
    pub(super) fn timing(&self, s: &SoundCue) -> Vec<TimingIssue> {
        let duration = self.media.get(&s.file).and_then(|f| f.duration);
        duration.map(|d| check_timing(s, d)).unwrap_or_default()
    }

    /// In show mode, locks the media files against changes (where the
    /// platform can); outside of it releases them.
    pub(super) fn update_lock(&mut self, notices: &mut Vec<Notice>) {
        let before = std::mem::take(&mut self.locks);
        if self.settings.show_mode {
            self.lock_files(self.watched.clone(), notices);
        }
        // Released only now: no file is open to changes in between.
        drop(before);
    }

    /// Locks `files` until show mode ends.
    pub(super) fn lock_files(&mut self, files: impl IntoIterator<Item = PathBuf>, notices: &mut Vec<Notice>) {
        if !MediaLock::SUPPORTED {
            return;
        }
        let (lock, failed) = MediaLock::new(files);
        self.locks.push(lock);
        if let Some((path, e)) = failed.first() {
            notices.push(Notice::LockFailed {
                count: failed.len(),
                file: path.display().to_string(),
                error: e.to_string().into(),
            });
        }
    }

    /// The seconds of the show's files, by path. A file whose length is still being read in the background is read now
    /// (only its header), so it does not count as missing, unless its drive or folder does not answer in time.
    pub(super) fn file_lengths(&self) -> HashMap<PathBuf, f64> {
        let media = self.file.media_place();
        let mut lengths = HashMap::new();
        let mut unread = Vec::new();
        for (stored, file) in &self.media {
            let path = media.resolve(stored);
            match file.duration {
                Some(duration) => drop(lengths.insert(path, duration)),
                None if file.probing => unread.push(path),
                None => {}
            }
        }
        if unread.is_empty() {
            return lengths;
        }
        let (tx, read) = mpsc::channel();
        // (Without a thread the sender is dropped, which ends the waiting.)
        let _ = std::thread::Builder::new().name("jq-lengths".into()).spawn(move || {
            for path in unread {
                let duration = jq_media::probe_duration(&path).ok().flatten();
                if tx.send((path, duration)).is_err() {
                    break;
                }
            }
        });
        let deadline = Instant::now() + LENGTHS_WAIT;
        while let Ok((path, duration)) = read.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            lengths.extend(duration.map(|duration| (path, duration)));
        }
        lengths
    }

    /// Has the lengths of files not seen yet read (with `report`, their timing
    /// issues reported then) and the watcher look at the show's files, all in
    /// the background: what is missing or changed comes in with
    /// [`Self::media_tick`].
    pub(super) fn refresh_media(&mut self, report: bool) {
        let media = self.file.media_place();
        self.follow_show();
        self.find_issues();
        let (mut files, mut watched) = (Vec::new(), Vec::new());
        let copy = self.working.as_ref().map(WorkingCopy::show);
        let shows = std::iter::once(self.editor.show()).chain(copy);
        for file in shows.flat_map(Show::roots).flat_map(Cue::media_files) {
            let path = media.resolve(file);
            match self.media.get_mut(file) {
                None => {
                    self.media.insert(file.clone(), MediaFile::new(report));
                    self.prober.request(file, path.clone(), 0);
                }
                Some(m) if self.watched.binary_search(&path).is_err() => m.returned = true,
                Some(_) => {}
            }
            files.push(file.clone());
            watched.push(path);
        }
        watched.sort();
        watched.dedup();
        files.sort();
        files.dedup();
        if watched != self.watched || files != self.watched_names || media != self.watched_place {
            self.media_news += 1;
            self.watcher.watch(media.clone(), files.clone());
            (self.watched, self.watched_names, self.watched_place) = (watched, files, media);
        } else {
            self.watcher.rescan();
        }
    }
}

/// The stored paths the cues of `shows` and `clipboard` with the own cues of their triggers use, each once and
/// sorted (the undo history holds many copies of the same show).
pub(super) fn media_in<'a>(shows: impl Iterator<Item = &'a Show>, clipboard: &'a [Cue]) -> Vec<String> {
    let copied = clipboard.iter().flat_map(|cue| std::iter::once(cue).chain(cue.own_cues()));
    let cues = shows.flat_map(Show::roots).chain(copied);
    let files: std::collections::BTreeSet<&String> = cues.flat_map(Cue::media_files).collect();
    files.into_iter().cloned().collect()
}

/// The sound and playlist cues among `cues` and inside them that play the file stored as `path`.
pub(super) fn media_users<'a>(cues: impl IntoIterator<Item = &'a Cue>, path: &str) -> Vec<CueId> {
    let plays = |cue: &&Cue| !cue.is_group() && cue.media_files().iter().any(|file| *file == path);
    with_inner(cues).into_iter().filter(plays).map(|cue| cue.id).collect()
}

/// Gives a sound cue another file. With automatic normalization the new one gets its own offset; without, the old
/// one's stays, as any other setting does.
pub(super) fn set_sound_file(sound: &mut SoundCue, file: String, auto_normalize: bool) {
    sound.file = file;
    if auto_normalize {
        sound.normalize_db = None;
    }
}

/// Gives a playlist item another file; it keeps its overrides. Its offset like [`set_sound_file`]'s.
pub(super) fn set_item_file(item: &mut PlaylistItem, file: String, auto_normalize: bool) {
    item.file = file;
    if auto_normalize {
        item.normalize_db = None;
    }
}

pub(super) fn replace_media_path(cue: &mut Cue, old: &str, new: &str, auto_normalize: bool) {
    match &mut cue.kind {
        CueKind::Sound(sound) if sound.file == old => {
            set_sound_file(sound, new.to_owned(), auto_normalize);
        }
        CueKind::Playlist(playlist) => {
            for item in playlist.items.iter_mut().filter(|item| item.file == old) {
                set_item_file(item, new.to_owned(), auto_normalize);
            }
        }
        CueKind::Group(group) => {
            for child in &mut group.cues {
                replace_media_path(child, old, new, auto_normalize);
            }
        }
        _ => {}
    }
}
