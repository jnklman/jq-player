//! Keeping ready what comes next: which files are held decoded, and from where.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use jq_engine::AudioBuffer;
use jq_show::{Cue, CueId, CueKind, FollowWhen, PositionTo, SoundCue, StartStopAction};

use super::active::{GroupFollow, TimerKind, item_file};
use super::shown::Shown;
use super::start::effective_at;
use super::targets::position_target;
use super::{Runner, frames_of};
use crate::loader::Hold;
use crate::order::{Order, step_file};
use crate::parts;
use crate::preload::{self, Length, PreloadState, Standby};

/// Sound cues after the playhead that are kept decoded.
const ARM_AHEAD: usize = 3;

impl Runner {
    /// True if the playhead cue's file is decoded and GO starts without disk access.
    /// A streamed file counts once the chunks at the start position are loaded (with parts, at every place of the
    /// file its first seconds read).
    pub fn is_armed(&self, id: CueId) -> bool {
        let ready = |file: &str, start: f64, sound: Option<&SoundCue>| {
            let path = self.media.resolve(file);
            let start = self.frame_at(start);
            self.cache.buffer(&path).is_some_and(|b| match sound {
                Some(s) => self.sound_places(s, &path, start).into_iter().all(|f| b.is_ready_at(f)),
                None => b.is_ready_at(start),
            })
        };
        match self.show.cue(id).map(|c| &c.kind) {
            Some(CueKind::Sound(s)) => s.is_placeholder() || ready(&s.file, s.start, Some(s)),
            Some(CueKind::Playlist(p)) => {
                // Shuffled: the file the order drawn for its next start begins with.
                let order = self.drawn.get(&id).filter(|order| order.fits(p));
                if !p.shuffle.is_off() && order.is_none() && !p.items.is_empty() {
                    return false;
                }
                step_file(order, 0, p.items.len())
                    .and_then(|file| p.item(file))
                    .is_none_or(|item| ready(&item.file, item.start, Some(&item)))
            }
            Some(CueKind::Group(g)) => g.cues.iter().all(|c| self.is_armed(c.id)),
            _ => true,
        }
    }

    pub(super) fn frame_at(&self, secs: f64) -> usize {
        frames_of(secs, f64::from(self.engine.config().sample_rate))
    }

    /// The frames of file `path` that sound cue `s` reads first when it starts at cue frame `start` (see
    /// [`parts::file_places`]): `start` itself without parts.
    pub(super) fn sound_places(&self, s: &SoundCue, path: &Path, start: usize) -> Vec<usize> {
        let frames = self.cache.buffer(path).map(|b| b.frames()).or_else(|| self.cache.frames(path));
        parts::file_places(s, start, frames, self.engine.config().sample_rate as f64)
    }

    /// Like [`Runner::sound_places`] for file `index` of cue `id` (a playlist's item; another kind of cue reads its
    /// file at `start`).
    fn cue_places(&self, id: CueId, index: usize, path: &Path, start: usize) -> Vec<usize> {
        match self.show.cue(id).map(|c| &c.kind) {
            Some(CueKind::Sound(s)) => self.sound_places(s, path, start),
            Some(CueKind::Playlist(p)) => match p.item(index % p.items.len().max(1)) {
                Some(item) => self.sound_places(&item, path, start),
                None => vec![start],
            },
            _ => vec![start],
        }
    }

    /// Streamed files keep loaded where the next cues start in them (and
    /// where position cues to come jump to); a file no longer wanted there
    /// (still playing, say) lets those parts go.
    pub(super) fn hint_streams(&self) {
        let preview = self.preview.as_ref().map(|p| (p.path.as_path(), &p.places));
        for (path, buffer) in self.cache.buffers() {
            let Some(stream) = buffer.stream() else { continue };
            let mut hints = self.starts.get(path).cloned().unwrap_or_default();
            hints.extend(preview.filter(|(p, _)| *p == path).into_iter().flat_map(|(_, places)| places));
            if stream.hints() != hints {
                stream.set_hints(hints);
            }
        }
    }

    /// Requests the files of the next sound cues and, within the memory limit, of the cues that can be started directly
    /// ([`Runner::standing_by`]); drops buffers no longer needed.
    pub(super) fn arm(&mut self) {
        if self.firing > 0 || self.forward.is_some() {
            return;
        }
        let show = &self.show;
        // A running playlist's step `from` and, past items whose file failed
        // to load (missing, no audio), the next one after them: that is the
        // one that plays.
        let (cache, orders) = (&self.cache, &self.orders);
        // Gives their files, and what the triggers of the last one start.
        let items_from = |id: CueId, from: usize| {
            let count = show.cue(id).map_or(0, |c| c.media_files().len());
            let (mut out, mut starts) = (Vec::new(), Vec::new());
            for step in from..from + count {
                let index = step_file(orders.get(&id), step, count);
                let Some((index, (path, places))) =
                    index.and_then(|index| Some((index, self.file_of(id, index)?)))
                else {
                    break;
                };
                let failed = cache.error(&path).is_some();
                out.extend(places.into_iter().map(|place| (path.clone(), place)));
                if !failed {
                    starts = triggered(show, id, Some(index));
                    break;
                }
            }
            (out, starts)
        };
        let mut wanted: Vec<(PathBuf, usize)> = Vec::new();
        // Cues whose (first) file is wanted: what the next GOs start.
        let mut cues = ahead(show, self.playhead_cue(), true);
        // Cues still to come from pre-waits, chains and playlists stay armed
        // even though the playhead has moved past them, together with the
        // cues they continue to in turn; a pause frees nothing.
        for t in &self.timers {
            match t.kind {
                TimerKind::Item { step, .. } => {
                    let (files, starts) = items_from(t.cue, step);
                    wanted.extend(files);
                    cues.extend(starts);
                }
                TimerKind::Fire { .. } | TimerKind::Follow | TimerKind::Trigger => {
                    cues.extend(ahead(show, Some(t.cue), false))
                }
            }
        }
        for a in &self.active {
            let waiting = a.follow.map(|next| next.cue).into_iter().chain(a.near_end.map(|(next, _)| next));
            for next in waiting.chain(a.on_exit.iter().map(|e| e.next)) {
                cues.extend(ahead(show, Some(next), false));
            }
            if !a.stopping {
                let item = a.item.filter(|item| !item.removed).map(|item| item.file);
                if a.item.is_some() == item.is_some() {
                    cues.extend(triggered(show, a.cue, item));
                }
            }
            if let Some(item) = a.item {
                let (files, starts) = items_from(a.cue, item.step + 1);
                wanted.extend(files);
                cues.extend(starts);
            }
        }
        for &GroupFollow { next, .. } in &self.group_follows {
            cues.extend(ahead(show, Some(next.cue), false));
        }
        self.add_triggered(&mut cues);
        wanted.extend(self.started_elsewhere(&mut cues));
        self.add_triggered(&mut cues);
        wanted.extend(self.repairs.awaited().map(|awaited| (awaited.path.clone(), awaited.frame)));
        for (path, cue, index, frame) in self.files_to_resume() {
            let places = self.cue_places(cue, index, &path, frame);
            wanted.extend(places.into_iter().map(|place| (path.clone(), place)));
        }
        let rate = self.engine.config().sample_rate as f64;
        // Where position cues to come move running cues: a far jump in a
        // streamed file lands on a loaded chunk. Only fixed targets (a time,
        // a numbered mark); the others move with playback.
        for id in &cues {
            let Some(CueKind::Position(c)) = self.show.cue(*id).map(|c| &c.kind) else { continue };
            if !matches!(c.to, PositionTo::Absolute { .. } | PositionTo::Mark { .. }) {
                continue;
            }
            let hit = self.hit(*id, &c.targets);
            for a in self.active.iter().filter(|a| hit.hits(a.cue, &a.busses)) {
                if let Some(Some(target)) = position_target(&self.show, a, c.to, rate)
                    && let Some((path, _)) = self.file_of(a.cue, item_file(a))
                {
                    let places = self.cue_places(a.cue, item_file(a), &path, target);
                    wanted.extend(places.into_iter().map(|place| (path.clone(), place)));
                }
            }
        }
        let mut direct = self.standing_by();
        let elsewhere = self.started_elsewhere(&mut direct);
        // Shuffled playlists to come are drawn the order they start in.
        self.drawn.retain(|id, _| cues.contains(id) || direct.contains(id));
        wanted.extend(self.first_files(&cues));
        let mut standby: Vec<Standby> = Vec::new();
        for (path, start) in self.first_files(&direct).into_iter().chain(elsewhere) {
            match standby.iter_mut().find(|file| file.path == path) {
                Some(file) if file.starts.contains(&start) => {}
                Some(file) => file.starts.push(start),
                None => {
                    let length = match self.cache.frames(&path) {
                        Some(frames) => Length::Frames(frames),
                        None if self.cache.error(&path).is_some() => Length::Failed,
                        None => Length::Unknown,
                    };
                    standby.push(Standby { path, starts: vec![start], length });
                }
            }
        }
        let mut starts: HashMap<PathBuf, Vec<usize>> = HashMap::new();
        for (rank, (path, start)) in wanted.into_iter().enumerate() {
            // In this order, not the map's: the loader thread takes one file
            // after the other, so the next cue's does not wait for later ones.
            if !self.importing.contains(&path) {
                self.cache.request(&path, Hold::Whole, rank);
            }
            let list = starts.entry(path).or_default();
            if !list.contains(&start) {
                list.push(start);
            }
        }
        // The list's next cues come first and do not count towards the limit.
        standby.retain(|file| !starts.contains_key(&file.path) && !self.importing.contains(&file.path));
        let limit = (self.settings.preload_memory_mb as usize) << 20;
        let (plan, state) = preload::plan(&standby, limit, self.cache.streamed_from());
        self.preload = state;
        let first_rank = starts.values().map(Vec::len).sum::<usize>();
        for (file, hold) in standby.into_iter().zip(plan) {
            let Some(hold) = hold else { continue };
            // All the starts before any whole file.
            let rank = first_rank + starts.len() + if hold == Hold::Whole { preload::WHOLE_RANK } else { 0 };
            self.cache.stand_by(&file.path, hold, rank, &file.starts);
            starts.insert(file.path, file.starts);
        }
        let mut keep: HashSet<PathBuf> = starts.keys().cloned().collect();
        if let Some(p) = &self.preview {
            keep.insert(p.path.clone());
        }
        for a in &self.active {
            keep.extend(self.file_of(a.cue, item_file(a)).map(|(path, _)| path));
        }
        self.cache.retain(&keep);
        self.starts = starts;
        self.hint_streams();
    }

    /// File `index` of a cue (a sound cue has one, a playlist several), with the frames it starts reading at (more
    /// than one where a sound cue's parts jump within its first seconds).
    fn file_of(&self, id: CueId, index: usize) -> Option<(PathBuf, Vec<usize>)> {
        let cue = self.show.cue(id)?;
        let files = cue.media_files();
        let path = files.get(index % files.len().max(1)).map(|f| self.media.resolve(f))?;
        let places = match &cue.kind {
            CueKind::Sound(s) => self.sound_places(s, &path, self.frame_at(s.start)),
            CueKind::Playlist(p) => match p.item(index % p.items.len().max(1)) {
                Some(item) => self.sound_places(&item, &path, self.frame_at(item.start)),
                None => vec![0],
            },
            _ => vec![0],
        };
        Some((path, places))
    }

    /// The cues that can be started at any time, whatever the playhead, each with what it starts in turn. The first are
    /// the last to go when memory is short: those marked to be kept loaded, the buttons of the soundboard's open page,
    /// what has a hotkey or MIDI trigger, the buttons played already (the latest first), all other buttons.
    fn standing_by(&mut self) -> Vec<CueId> {
        let show = &self.show;
        let open = self.page();
        let buttons = |open_page: bool| {
            let pages = show.soundboard.iter().filter(move |page| (Some(page.id) == open) == open_page);
            pages.flat_map(|page| &page.buttons).filter_map(|button| button.cue_id())
        };
        let kept = show.all().into_iter().filter(|cue| cue.keep_loaded).map(|cue| cue.id);
        let triggered = show.triggers().filter_map(|trigger| trigger.cue()).map(|cue| cue.id);
        let played = self.played.iter().copied().filter(|id| show.cue(*id).is_some());
        let direct: Vec<CueId> =
            kept.chain(buttons(true)).chain(triggered).chain(played).chain(buttons(false)).collect();
        let (mut all, mut seen) = (Vec::new(), HashSet::new());
        for id in direct {
            let show = &self.show;
            let mut started = ahead(show, Some(id), false);
            // Where a go-to cue only moves the playhead, the next GO starts.
            if let Some(CueKind::GoTo(goto)) = show.cue(id).filter(|cue| !cue.disarmed).map(|cue| &cue.kind)
                && !goto.start
                && let Some(target) = goto.target.filter(|target| show.index_of(*target).is_some())
            {
                started.extend(ahead(show, Some(target), false));
            }
            self.add_triggered(&mut started);
            all.extend(started.into_iter().filter(|id| seen.insert(*id)));
        }
        all
    }

    /// Adds to `cues`, which are to start, what is started by their triggers, and by the triggers of that in turn. Of a
    /// playlist it is what the item starts that it begins with; the others' files come once it is their turn.
    fn add_triggered(&mut self, cues: &mut Vec<CueId>) {
        let mut seen: HashSet<CueId> = cues.iter().copied().collect();
        let mut looked_at = 0;
        while let Some(&cue) = cues.get(looked_at) {
            // (Most cues have none, and no order is drawn for those here.)
            if self.show.cue(cue).is_some_and(|cue| cue.triggers().next().is_some()) {
                let item = self.first_item(cue);
                cues.extend(triggered(&self.show, cue, item).into_iter().filter(|cue| seen.insert(*cue)));
            }
            looked_at += 1;
        }
    }

    /// The item that playlist `id` begins with at its next start, whose order is drawn for that; `None` for other cues and
    /// an empty list.
    fn first_item(&mut self, id: CueId) -> Option<usize> {
        let Some(CueKind::Playlist(p)) = self.show.cue(id).map(|c| &c.kind) else { return None };
        if self.drawn.get(&id).is_none_or(|order| !order.fits(p)) {
            match self.mirror.told_next(id, p).or_else(|| Order::draw(p, &mut self.rng)) {
                Some(order) => drop(self.drawn.insert(id, order)),
                None => drop(self.drawn.remove(&id)),
            }
        }
        step_file(self.drawn.get(&id), 0, p.items.len())
    }

    /// Adds to `cues` what start cues among them start; returns the files started from a position of the start cue's
    /// instead, with that position.
    fn started_elsewhere(&self, cues: &mut Vec<CueId>) -> Vec<(PathBuf, usize)> {
        let (show, media) = (&self.show, &self.media);
        let rate = self.engine.config().sample_rate as f64;
        let mut wanted = Vec::new();
        // What start cues to come start, from where they start it.
        let starting: Vec<(CueId, Option<f64>)> = cues
            .iter()
            .filter_map(|id| match &show.cue(*id)?.kind {
                CueKind::StartStop(c) if c.action == StartStopAction::Start => {
                    let chosen = show.chosen_targets(*id, &c.targets);
                    let armed = |t: &CueId| show.cue(*t).is_some_and(|cue| !cue.disarmed);
                    Some(chosen.into_iter().filter(armed).map(move |t| (t, c.from)).collect::<Vec<_>>())
                }
                _ => None,
            })
            .flatten()
            .collect();
        for (target, from) in starting {
            let started = ahead(show, Some(target), false);
            if let (Some(from), Some(CueKind::Sound(s))) = (from, show.cue(target).map(|c| &c.kind))
                && !s.is_placeholder()
            {
                let path = media.resolve(&s.file);
                let start = frames_of(from.max(s.start), rate);
                let places = self.sound_places(s, &path, start);
                wanted.extend(places.into_iter().map(|place| (path.clone(), place)));
                cues.extend(started.into_iter().skip(1));
            } else {
                cues.extend(started);
            }
        }
        wanted
    }

    /// The files `cues` begin with, with the frames they start at; draws the orders of shuffled playlists.
    fn first_files(&mut self, cues: &[CueId]) -> Vec<(PathBuf, usize)> {
        let mut files = Vec::new();
        for &id in cues {
            match self.show.cue(id).map(|c| &c.kind) {
                Some(CueKind::Group(_)) => {}
                Some(CueKind::Playlist(_)) => {
                    let first = self.first_item(id);
                    files.extend(each_place(first.and_then(|index| self.file_of(id, index))));
                }
                _ => files.extend(each_place(self.file_of(id, 0))),
            }
        }
        files
    }

    /// How much of the cues that can be started directly is loaded.
    pub fn preload(&self) -> PreloadState {
        self.preload
    }
}

/// A file with the places it is read at, as one entry per place.
fn each_place(file: Option<(PathBuf, Vec<usize>)>) -> impl Iterator<Item = (PathBuf, usize)> {
    file.into_iter().flat_map(|(path, places)| places.into_iter().map(move |place| (path.clone(), place)))
}

/// What the triggers of `cue` start, of a playlist those of its item `item`, with what comes with that.
fn triggered(show: &Shown, cue: CueId, item: Option<usize>) -> Vec<CueId> {
    let triggers = show.cue(cue).into_iter().flat_map(Cue::triggers);
    let triggers = triggers.filter(|(place, _)| place.item == item).map(|(_, trigger)| trigger);
    let starts = triggers.filter_map(|trigger| show.started_by(trigger)).filter(|cue| !cue.disarmed);
    starts.flat_map(|cue| ahead(show, Some(cue.id), false)).collect()
}

/// Like [`AudioBuffer::is_ready_at`], but a frame past the end (nothing to
/// play) counts as ready too.
pub(super) fn ready_at(buffer: &AudioBuffer, frame: usize) -> bool {
    frame >= buffer.frames() || buffer.is_ready_at(frame)
}

/// `id` and the cues that start after it in the order they start (a group
/// with everything inside it), up to [`ARM_AHEAD`] steps with media. One
/// step is what starts at once: cues chained "with the start" count as one.
/// With `list`, the walk goes the way the GOs do (on to the next top-level
/// cue after a chain, to a go-to cue's target), else it ends with the
/// chain. Cues seen already end it too (a go-to back to the top of a loop).
fn ahead(show: &Shown, id: Option<CueId>, list: bool) -> Vec<CueId> {
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    let (mut steps, mut media) = (0, false);
    let mut next = id;
    while let Some(id) = next
        && seen.insert(id)
        && let Some(cue) = show.cue(id)
    {
        // A disarmed cue is passed over: nothing of it starts.
        if !cue.disarmed {
            out.push(id);
            out.extend(cue.descendants());
            media |= !cue.media_files().is_empty();
        }
        let top_level = |target: Option<CueId>| target.filter(|t| show.index_of(*t).is_some());
        let (to, together) = match &cue.kind {
            CueKind::GoTo(g) if (g.start || list) && !cue.disarmed => (top_level(g.target), g.start),
            _ if cue.follow.active => (show.next_after(id), effective_at(cue) == FollowWhen::Start),
            _ if list => (show.index_of(id).and_then(|i| show.cues.get(i + 1)).map(|c| c.id), false),
            _ => (None, false),
        };
        if !together && media {
            (steps, media) = (steps + 1, false);
            if steps == ARM_AHEAD {
                break;
            }
        }
        next = to;
    }
    out
}
