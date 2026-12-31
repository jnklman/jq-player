//! Normalizing: the offsets cues need for the show's loudness target, by what was measured of their files.

use jq_show::{Cue, CueId, CueKind, Show, SoundCue, with_inner};

use super::Session;

/// True peak a normalized file stays at or below, dBTP.
pub(super) const NORMALIZE_CEILING: f64 = -1.0;
/// A stored offset this far (dB) from the current suggestion is stale.
const STALE_OFFSET: f64 = 0.5;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FileLoudness {
    /// Integrated loudness, LUFS; `None` for a silent file.
    pub lufs: Option<f64>,
    /// True peak, dBTP.
    pub peak_db: Option<f64>,
    /// Offset that brings it to the show's target; `None` for a silent file.
    pub suggested_db: Option<f64>,
}

impl Session {
    /// Normalizes the cues waiting for automatic normalization as far as
    /// their files are measured. The offsets come as if the cues had been
    /// added with them: in the undo and redo history too, never as a step of
    /// their own (that would clear redo, or an undo would bring the cue back
    /// without them). Not in show mode: levels stay as they are during a
    /// performance, the cues wait until it ends. Returns true if the show
    /// changed.
    pub(super) fn run_auto_normalize(&mut self) -> bool {
        if self.auto_normalize.is_empty() || self.settings.show_mode {
            return false;
        }
        let ids: Vec<CueId> = self.auto_normalize.iter().copied().collect();
        let revision = self.editor.revision();
        let (changes, _) = normalization(self.editor.show(), &ids, true, |f| self.file_offset(f));
        if !changes.is_empty() {
            self.editor.amend(|show| set_offsets(show, &changes, true));
        }
        self.unseen_offsets.extend(changes.iter().map(|(id, ..)| *id));
        // Done once none of its files is still to be read or measured; one that is not in the show may come back by an
        // undo or a redo.
        let (media, show) = (&self.media, self.editor.show());
        self.auto_normalize.retain(|&id| {
            show.cue(id).is_none_or(|c| {
                c.media_files().iter().any(|f| media.get(*f).is_none_or(|m| m.probing || m.measuring))
            })
        });
        self.editor.revision() != revision
    }

    /// Marks cues for automatic normalization if the show asks for it.
    pub(super) fn normalize_when_measured(&mut self, ids: impl IntoIterator<Item = CueId>) {
        if self.editor.show().normalize_on_import {
            self.auto_normalize.extend(ids);
        }
    }

    pub(super) fn file_loudness(&self, show: &Show, stored: &str) -> Option<FileLoudness> {
        let loudness = self.media.get(stored)?.loudness?;
        let suggested_db = loudness.offset(show.loudness_target, NORMALIZE_CEILING);
        Some(FileLoudness { lufs: loudness.lufs, peak_db: loudness.peak_db, suggested_db })
    }

    /// The stored offset of a sound cue (or playlist item) is off what its
    /// file needs now.
    pub(super) fn normalize_stale(&self, show: &Show, s: &SoundCue) -> bool {
        let suggested = self.file_loudness(show, &s.file).and_then(|l| l.suggested_db);
        matches!((s.normalize_db, suggested), (Some(stored), Some(now)) if (stored - now).abs() > STALE_OFFSET)
    }

    /// Normalizes the cues `ids` (and a group's cues) from their files'
    /// measurements; with `only_new`, only files without an offset. Returns
    /// the number of files left out because they are not measured yet.
    pub(super) fn normalize(&mut self, ids: &[CueId], only_new: bool) -> usize {
        let (changes, waiting) = normalization(self.editor.show(), ids, only_new, |f| self.file_offset(f));
        if !changes.is_empty() {
            self.editor.change(|show| set_offsets(show, &changes, only_new));
        }
        waiting
    }

    /// The offset normalizing a file needs (see [`normalization`]).
    pub(super) fn file_offset(&self, stored: &str) -> Option<Option<f64>> {
        let loudness = self.media.get(stored)?.loudness?;
        Some(loudness.offset(self.editor.show().loudness_target, NORMALIZE_CEILING))
    }
}

/// The offsets to set when normalizing the cues `ids` (and a group's
/// cues): (cue, stored file, dB) where it differs from the stored one, and
/// how many files are not measured yet. `offset` gives a file's offset;
/// `None` = not measured, `Some(None)` = silent (left as it is). With
/// `only_new`, files that have an offset are left as they are.
pub(super) fn normalization(
    show: &Show,
    ids: &[CueId],
    only_new: bool,
    offset: impl Fn(&str) -> Option<Option<f64>>,
) -> (Vec<(CueId, String, f64)>, usize) {
    let mut cues: Vec<&Cue> = Vec::new();
    for cue in with_inner(ids.iter().filter_map(|&id| show.cue(id))) {
        if !cues.iter().any(|known| known.id == cue.id) {
            cues.push(cue);
        }
    }
    let (mut changes, mut waiting) = (Vec::new(), 0);
    for cue in cues {
        let files: Vec<(&String, Option<f64>)> = match &cue.kind {
            CueKind::Sound(s) => vec![(&s.file, s.normalize_db)],
            CueKind::Playlist(p) => p.items.iter().map(|item| (&item.file, item.normalize_db)).collect(),
            _ => continue,
        };
        for (file, stored) in files {
            if only_new && stored.is_some() {
                continue;
            }
            match offset(file) {
                None => waiting += 1,
                Some(Some(db)) if Some(db) != stored => changes.push((cue.id, file.clone(), db)),
                Some(_) => {}
            }
        }
    }
    (changes, waiting)
}

/// Sets the offsets `changes` (from [`normalization`]) where the cue still
/// uses that file; with `only_new`, only where it has none yet. Linked
/// cues follow.
pub(super) fn set_offsets(show: &mut Show, changes: &[(CueId, String, f64)], only_new: bool) {
    for (id, file, db) in changes {
        if show.cue_mut(*id).is_some_and(|cue| set_cue_offset(cue, file, *db, only_new)) {
            show.spread_link(*id);
        }
    }
}

/// [`set_offsets`] of one cue. Returns whether it changed.
pub(super) fn set_cue_offset(cue: &mut Cue, file: &str, db: f64, only_new: bool) -> bool {
    let wanted = |stored: Option<f64>| !only_new || stored.is_none();
    match &mut cue.kind {
        CueKind::Sound(sound) if sound.file == file && wanted(sound.normalize_db) => {
            sound.normalize_db = Some(db);
            true
        }
        CueKind::Playlist(playlist) => {
            let mut changed = false;
            for item in &mut playlist.items {
                if item.file == file && wanted(item.normalize_db) {
                    item.normalize_db = Some(db);
                    changed = true;
                }
            }
            changed
        }
        _ => false,
    }
}
