//! Copying and pasting cues, and where new cues go.

use std::collections::HashSet;

use jq_core::error::{AppError, Error};
use jq_show::{Cue, CueId, Show, ShowError, new_numbers, number_inside, with_inner};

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
        let Some(id) = after else { return self.paste_at(None, None, linked) };
        let (group, at) = self.listed_place(id)?;
        self.paste_at(group, Some(at + 1), linked)
    }

    /// The group (`None`: the main list) the cue is in and where. The own cue of a trigger is in no list.
    fn listed_place(&self, id: CueId) -> Result<(Option<CueId>, usize), ShowError> {
        let show = self.editor.show();
        let error =
            if show.own_place(id).is_some() { ShowError::OwnCueStays } else { ShowError::CueNotFound };
        show.place_of(id).ok_or(error)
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
        let place = self.listed_place(first);
        let removed = self.copies(ids)?;
        if let Some(done) = self.replace_on_board(first, ids) {
            done?;
            if swap {
                self.clipboard = removed;
            }
            return Ok(());
        }
        let (group, index) = place?;
        self.editor.delete(ids);
        if let Err(e) = self.paste_at(group, Some(index), false) {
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

    /// [`Session::paste_at`] of copies of `originals`, which are cues as they are or were in the show. Copies refer to
    /// each other where their originals do ([`Cue::copies`]), linked ones to what the originals refer to.
    pub(super) fn insert_copies(
        &mut self,
        originals: Vec<Cue>,
        group: Option<CueId>,
        index: Option<usize>,
        linked: bool,
    ) -> Result<(), Error> {
        let show = self.editor.show();
        if group.is_some() && originals.iter().any(Cue::is_scene) {
            return Err(AppError::SceneMainOnly.into());
        }
        let taken: std::collections::HashSet<&str> =
            show.all().into_iter().map(|c| c.number.as_str()).collect();
        // Originals that get a link for their copies.
        let mut linking = Vec::new();
        let mut new = Cue::copies(&originals, group.is_none() && self.board_place.is_none());
        for (cue, original) in new.iter_mut().zip(&originals) {
            cue.link = show.cue(original.id).filter(|_| linked).and_then(Cue::link_for_copy);
            linking.extend(cue.link.map(|link| (original.id, link)));
            if cue.link.is_some() {
                // An instance shares its settings with the original, the targets among them.
                cue.copy_shared(original);
            }
            if group.is_some() || taken.contains(cue.number.as_str()) {
                cue.number.clear();
            }
        }
        self.place_with(group, index, new, |s| {
            for (id, link) in linking {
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
        let (list, prefix) = show.numbered_list(group).ok_or(AppError::GroupNotFound)?;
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
            let Some(list) = s.list_of_mut(group) else { return };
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
