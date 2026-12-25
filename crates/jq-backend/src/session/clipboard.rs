//! Copying and pasting cues, and where new cues go.

use std::collections::HashSet;

use jq_core::error::{AppError, Error};
use jq_show::{Cue, CueId, CueKind, Show, ShowError, new_numbers, number_inside, with_inner};

use super::Session;

impl Session {
    /// Copies of the cues, in list order, replace the clipboard.
    pub(super) fn copy(&mut self, ids: &[CueId]) -> Result<(), Error> {
        self.clipboard = self.copies(ids)?;
        Ok(())
    }

    /// Copies of the cues, in list order, as the clipboard holds them.
    pub(super) fn copies(&self, ids: &[CueId]) -> Result<Vec<Cue>, Error> {
        let cues: Vec<Cue> =
            self.editor.show().all().into_iter().filter(|c| ids.contains(&c.id)).cloned().collect();
        if cues.is_empty() {
            return Err(ShowError::CueNotFound.into());
        }
        Ok(cues)
    }

    pub(super) fn paste(&mut self, after: Option<CueId>, linked: bool) -> Result<(), Error> {
        if self.clipboard.is_empty() {
            return Ok(());
        }
        if let Some(done) = after.and_then(|id| self.paste_on_board(id, linked)) {
            return done;
        }
        let show = self.editor.show();
        let (group, index) = match after {
            None => (None, None),
            Some(id) => {
                let list = show.siblings(id).ok_or_else(|| Error::from(ShowError::CueNotFound))?;
                let at = list.iter().position(|c| c.id == id).map(|i| i + 1);
                (show.parent(id).map(|g| g.id), at)
            }
        };
        self.paste_at(group, index, linked)
    }

    /// Deletes `ids` and pastes at the place of the first of them, one undo
    /// step; `swap` puts the deleted cues on the clipboard.
    pub(super) fn paste_replace(&mut self, ids: &[CueId], swap: bool) -> Result<(), Error> {
        if self.clipboard.is_empty() || ids.is_empty() {
            return Ok(());
        }
        let show = self.editor.show();
        // The first in list order: a group comes before its cues, so the
        // place is never inside a group that goes too.
        let first = show
            .all()
            .into_iter()
            .find(|c| ids.contains(&c.id))
            .ok_or_else(|| Error::from(ShowError::CueNotFound))?
            .id;
        let index = show.siblings(first).and_then(|list| list.iter().position(|c| c.id == first));
        let group = show.parent(first).map(|g| g.id);
        let removed = self.copies(ids)?;
        if let Some(done) = self.replace_on_board(first, ids) {
            done?;
            if swap {
                self.clipboard = removed;
            }
            return Ok(());
        }
        self.editor.delete(ids);
        if let Err(e) = self.paste_at(group, index, false) {
            self.editor.revert();
            return Err(e);
        }
        self.editor.join_last();
        if swap {
            self.clipboard = removed;
        }
        Ok(())
    }

    /// Inserts the clipboard into the main list or `group`, at `index` (default: end).
    pub(super) fn paste_at(
        &mut self,
        group: Option<CueId>,
        index: Option<usize>,
        linked: bool,
    ) -> Result<(), Error> {
        if self.clipboard.is_empty() {
            return Ok(());
        }
        self.insert_copies(self.clipboard.clone(), group, index, linked)
    }

    /// [`Session::paste_at`] of `new`, which are cues as they are or were in the show.
    pub(super) fn insert_copies(
        &mut self,
        mut new: Vec<Cue>,
        group: Option<CueId>,
        index: Option<usize>,
        linked: bool,
    ) -> Result<(), Error> {
        let show = self.editor.show();
        if group.is_some() && new.iter().any(Cue::is_scene) {
            return Err(AppError::SceneMainOnly.into());
        }
        let taken: std::collections::HashSet<&str> =
            show.all().into_iter().map(|c| c.number.as_str()).collect();
        // Originals that get a link for their copies.
        let mut originals = Vec::new();
        for cue in &mut new {
            let original = show.cue(cue.id).filter(|o| linked && o.can_link());
            cue.renew_ids();
            cue.hotkey = None;
            cue.midi_trigger = None;
            if let Some(o) = original {
                let link = o.link.unwrap_or_default();
                cue.link = Some(link);
                originals.push((o.id, link));
            }
            if group.is_some() || taken.contains(cue.number.as_str()) {
                cue.number.clear();
            }
        }
        self.place_with(group, index, new, |s| {
            for (id, link) in originals {
                if let Some(c) = s.cue_mut(id) {
                    c.link = Some(link);
                }
            }
        })
    }

    /// Inserts new cues (one undo step) into the main list or a group, at
    /// `index` (default: end), numbering those without a number by
    /// [`new_numbers`] as the show's numbering reads them: between 2 and 3 as 2.5
    /// (decimal) or 2.1 (parts), at the end of group 7 as 7.3 … The numbered
    /// cues inside a group follow its new number, also if one of them has a
    /// number the show has already (see [`number_inside`]).
    pub(super) fn place(
        &mut self,
        group: Option<CueId>,
        index: Option<usize>,
        new: Vec<Cue>,
    ) -> Result<(), Error> {
        self.place_with(group, index, new, |_| {})
    }

    /// [`Session::place`], with `also` applied in the same undo step.
    pub(super) fn place_with(
        &mut self,
        group: Option<CueId>,
        index: Option<usize>,
        mut new: Vec<Cue>,
        also: impl FnOnce(&mut Show),
    ) -> Result<(), Error> {
        if let Some(place) = self.board_place.take() {
            return self.place_on_board(place, new, also);
        }
        let show = self.editor.show();
        if group.is_some() && new.iter().any(Cue::is_scene) {
            return Err(AppError::SceneMainOnly.into());
        }
        if !show.fits_in(group, &new) {
            return Err(AppError::NoGroupInGroup.into());
        }
        let (list, prefix) = match group {
            None => (&show.cues, String::new()),
            Some(g) => match show.cue(g) {
                Some(Cue { kind: CueKind::Group(gr), number, .. }) => {
                    (&gr.cues, if number.is_empty() { String::new() } else { format!("{number}.") })
                }
                _ => return Err(AppError::GroupNotFound.into()),
            },
        };
        let at = index.unwrap_or(list.len()).min(list.len());
        let mut taken: HashSet<&str> = show.all().into_iter().map(|c| c.number.as_str()).collect();
        taken.extend(new.iter().map(|c| c.number.as_str()));
        // Scene markers get no number.
        let unnumbered = |c: &Cue| c.number.is_empty() && !c.is_scene();
        let count = new.iter().filter(|c| unnumbered(c)).count();
        let numbers = new_numbers(list, &prefix, at, count, &taken, show.numbering);
        let mut renumbered = HashSet::new();
        for (cue, n) in new.iter_mut().filter(|c| unnumbered(c)).zip(numbers) {
            cue.number = n;
            renumbered.insert(cue.id);
        }
        let mut taken: HashSet<String> =
            show.all().into_iter().chain(&new).map(|c| c.number.clone()).filter(|n| !n.is_empty()).collect();
        for cue in &mut new {
            let inside = numbers_inside(cue);
            if renumbered.contains(&cue.id) || inside.iter().any(|n| taken.contains(n)) {
                number_inside(cue, list, at, &mut taken, show.numbering);
            } else {
                taken.extend(inside);
            }
        }
        self.editor.change(|s| {
            let list = match group {
                None => &mut s.cues,
                Some(g) => match s.cue_mut(g) {
                    Some(Cue { kind: CueKind::Group(gr), .. }) => &mut gr.cues,
                    _ => return,
                },
            };
            list.splice(at..at, new);
            also(s);
        });
        Ok(())
    }
}

/// The numbers of the cues inside group `cue` (none for any other cue).
fn numbers_inside(cue: &Cue) -> Vec<String> {
    with_inner([cue]).into_iter().skip(1).map(|c| c.number.clone()).filter(|n| !n.is_empty()).collect()
}
