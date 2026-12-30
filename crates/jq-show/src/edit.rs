//! Editing operations on the cue list with undo/redo. Shows are small, so
//! every edit snapshots the whole show.

use std::collections::HashSet;

use jq_i18n::t;

use crate::board::ButtonContent;
use crate::error::ShowError;
use crate::model::{
    Cue, CueId, CueKind, CueStart, Follow, FollowWhen, GroupCue, GroupMode, LinkId, SecondTrigger, Show,
    Targets,
};
use crate::number::{new_numbers, number_inside};

const UNDO_LIMIT: usize = 200;

pub struct Editor {
    show: Show,
    undo: Vec<Show>,
    redo: Vec<Show>,
    /// The show as last saved (or loaded); undoing back to it is not dirty.
    saved: Show,
    /// `saved` is not what the show file holds, so the show is unsaved whatever it is (see [`Editor::mark_converted`]).
    converted: bool,
    revision: u64,
}

impl Editor {
    pub fn new(show: Show) -> Self {
        Self { saved: show.clone(), show, undo: Vec::new(), redo: Vec::new(), converted: false, revision: 0 }
    }

    pub fn show(&self) -> &Show {
        &self.show
    }

    /// True if the show is not in its file as it is now: edited since the last [`Editor::mark_saved`], or converted
    /// on opening and not saved yet.
    pub fn is_dirty(&self) -> bool {
        self.converted || self.is_edited()
    }

    /// True if the show differs from [`Editor::saved`].
    pub fn is_edited(&self) -> bool {
        self.show != self.saved
    }

    /// The show was converted from an older file format on opening: it stays unsaved until it is saved, also when every
    /// edit is undone.
    pub fn mark_converted(&mut self) {
        self.converted = true;
    }

    /// Counts every change, undo and redo; tells whether an autosave is current.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The show, as saved and in the undo and redo history.
    pub fn history(&self) -> impl Iterator<Item = &Show> {
        [&self.show, &self.saved].into_iter().chain(&self.undo).chain(&self.redo)
    }

    /// Changes the show and its whole history alike, so undo never brings
    /// the old value back (e.g. the media folder after saving elsewhere).
    /// Not an edit: neither dirty nor a step of its own.
    pub fn change_history(&mut self, f: impl Fn(&mut Show)) {
        f(&mut self.show);
        f(&mut self.saved);
        self.undo.iter_mut().chain(&mut self.redo).for_each(f);
    }

    /// Changes the show and its undo and redo history alike, but not the
    /// show as saved: an edit (dirty, a new revision) without a step of its
    /// own, so undo never takes it back and redo is kept. For what a cue
    /// gets once as if it had come with it, e.g. the offset of automatic
    /// normalization once its file is measured.
    pub fn amend(&mut self, f: impl Fn(&mut Show)) {
        f(&mut self.show);
        self.undo.iter_mut().chain(&mut self.redo).for_each(f);
        self.revision += 1;
    }

    /// The show as last saved (or loaded).
    pub fn saved(&self) -> &Show {
        &self.saved
    }

    /// `saved` was written to the show file (the show may have changed since
    /// it was taken from here).
    pub fn mark_saved(&mut self, saved: Show) {
        self.saved = saved;
        self.converted = false;
    }

    /// Applies an arbitrary change as one undo step. Linked cues follow
    /// the one that changed ([`Show::sync_links`]), the own cues of triggers keep to what they can be
    /// ([`Cue::settle_own_cues`]) and control cues to the targets they can have (no fader of a bus where none can be
    /// moved), and no cue has the id of another. What refers to an own cue that went with its trigger does so no longer, as
    /// when it is deleted.
    pub fn change<R>(&mut self, f: impl FnOnce(&mut Show) -> R) -> R {
        self.undo.push(self.show.clone());
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.revision += 1;
        let result = f(&mut self.show);
        let before = self.undo.last();
        self.show.settle_own_cues();
        self.show.separate_ids(before);
        self.show.sync_links(before);
        self.show.settle_targets();
        let own = before.map(Show::own_ids).unwrap_or_default();
        let gone: HashSet<CueId> = own.into_iter().filter(|id| self.show.cue(*id).is_none()).collect();
        if !gone.is_empty() {
            self.show.change_roots(|cue| forget(cue, &gone));
        }
        result
    }

    /// Puts `show` in the place of the one here, as the show as saved and without a history: it was edited elsewhere.
    pub fn receive(&mut self, show: Show) {
        *self = Self { revision: self.revision + 1, ..Self::new(show) };
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else { return false };
        self.redo.push(std::mem::replace(&mut self.show, prev));
        self.revision += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(std::mem::replace(&mut self.show, next));
        self.revision += 1;
        true
    }

    /// Merges the last change into the one before, so one undo takes back both.
    pub fn join_last(&mut self) {
        if self.undo.len() >= 2 {
            self.undo.pop();
        }
    }

    /// Takes back the last change without a redo step, e.g. the first half
    /// of a combined edit whose second half failed.
    pub fn revert(&mut self) {
        if let Some(prev) = self.undo.pop() {
            self.show = prev;
            self.revision += 1;
        }
    }

    /// Inserts `cue` at `index` (clamped), e.g. at the playhead.
    pub fn insert(&mut self, index: usize, cue: Cue) -> CueId {
        let id = cue.id;
        self.change(|s| s.cues.insert(index.min(s.cues.len()), cue));
        id
    }

    /// Replaces the cue with the same id, wherever it is; its link stays
    /// (see [`Editor::link`]) and linked cues follow.
    pub fn update(&mut self, cue: Cue) -> bool {
        self.update_all(vec![cue])
    }

    /// Replaces several cues (each wherever it is) as one undo step; changes
    /// nothing unless all of them exist. Each still goes to a bus, and to none
    /// twice ([`Cue::mend_busses`]), has effects as they can be ([`Cue::mend_effects`]) and
    /// triggers that can be told apart ([`Cue::mend_marks`]).
    pub fn update_all(&mut self, mut cues: Vec<Cue>) -> bool {
        if cues.iter().any(|c| self.show.cue(c.id).is_none()) {
            return false;
        }
        // An own cue of a trigger after the cue that has it, which brings it as it was.
        let own = self.show.own_ids();
        cues.sort_by_key(|cue| own.contains(&cue.id));
        self.change(|s| {
            for mut cue in cues {
                if let Some(c) = s.cue_mut(cue.id) {
                    cue.link = c.link;
                    cue.mend_busses();
                    cue.mend_effects();
                    cue.mend_marks();
                    *c = cue;
                }
            }
        });
        true
    }

    /// Links `ids` with `source`, which they take their shared part from.
    /// Cues already linked bring the cues linked with them along.
    pub fn link(&mut self, source: CueId, ids: &[CueId]) -> Result<(), ShowError> {
        let show = &self.show;
        let template = show.cue(source).ok_or(ShowError::CueNotFound)?;
        let mut cues = vec![template];
        for id in ids.iter().filter(|id| **id != source) {
            cues.push(show.cue(*id).ok_or(ShowError::CueNotFound)?);
        }
        if cues.len() < 2 {
            return Err(ShowError::LinkNeedsTwo);
        }
        if cues.iter().any(|c| !c.can_link()) {
            return Err(ShowError::LinkNotGroups);
        }
        let own = show.own_ids();
        if cues.iter().any(|c| own.contains(&c.id)) {
            return Err(ShowError::OwnCueStays);
        }
        if cues.iter().any(|c| c.kind.type_name() != template.kind.type_name()) {
            return Err(ShowError::LinkSameType);
        }
        let joined: Vec<LinkId> = cues.iter().filter_map(|c| c.link).collect();
        let link = template.link.unwrap_or_default();
        let members: Vec<CueId> = show
            .all()
            .into_iter()
            .filter(|c| cues.iter().any(|k| k.id == c.id) || c.link.is_some_and(|l| joined.contains(&l)))
            .map(|c| c.id)
            .collect();
        let template = template.clone();
        self.change(|s| {
            for id in members {
                if let Some(c) = s.cue_mut(id) {
                    c.link = Some(link);
                    c.copy_shared(&template);
                }
            }
        });
        Ok(())
    }

    /// Takes cues out of their links; they keep their settings.
    pub fn unlink(&mut self, ids: &[CueId]) {
        self.change(|s| {
            for id in ids {
                if let Some(c) = s.cue_mut(*id) {
                    c.link = None;
                }
            }
        });
    }

    /// Deletes cues (also inside groups, with what they contain); control
    /// cues and the loop exits cues wait for to follow lose references to them. A
    /// go-to cue, a button and a trigger that start the cue keep their target, which then
    /// counts as missing; the button a deleted cue belongs to goes with it. A trigger whose own cue is deleted stays and
    /// starts nothing; the own cues of a deleted cue go with it.
    pub fn delete(&mut self, ids: &[CueId]) {
        let gone = ids.iter().filter_map(|id| self.show.cue(*id)).flat_map(Cue::with_own).map(|cue| cue.id);
        let gone: HashSet<CueId> = ids.iter().copied().chain(gone).collect();
        self.change(|s| {
            s.cues.retain(|c| !gone.contains(&c.id));
            for page in &mut s.soundboard {
                page.buttons.retain(|button| button.own_cue().is_none_or(|cue| !gone.contains(&cue.id)));
            }
            s.change_roots(|cue| {
                cue.change_triggers(&mut |trigger| {
                    if trigger.own_cue().is_some_and(|cue| gone.contains(&cue.id)) {
                        trigger.starts = None;
                    }
                });
                cue.visit_mut(&mut |cue| {
                    if let CueKind::Group(group) = &mut cue.kind {
                        group.cues.retain(|cue| !gone.contains(&cue.id));
                    }
                });
                forget(cue, &gone);
            });
        });
    }

    /// Duplicates a cue right after itself (also inside a group; `None` for one that is in no list), with new
    /// ids and no hotkey or MIDI trigger (they would start them along with
    /// the original). A `linked` copy is an instance of the original (not for
    /// groups). A group's cues are numbered after the copy (see
    /// [`number_inside`]).
    pub fn duplicate(&mut self, id: CueId, linked: bool) -> Option<CueId> {
        let (group, index) = self.show.place_of(id)?;
        let list = self.show.list_of(group)?;
        let prefix = self.show.parent(id).map(Cue::number_prefix).unwrap_or_default();
        let taken = self.show.all().into_iter().map(|c| c.number.as_str()).collect();
        let mut copy = list[index].copy();
        // The copy gets a number between the original and the next cue.
        if !copy.number.is_empty() {
            copy.number = new_numbers(list, &prefix, index + 1, 1, &taken, self.show.numbering).remove(0);
        }
        let mut taken = taken.into_iter().map(str::to_owned).chain([copy.number.clone()]).collect();
        number_inside(&mut copy, list, index + 1, &mut taken, self.show.numbering);
        let link = list[index].link_for_copy().filter(|_| linked);
        copy.link = link;
        let new = copy.id;
        self.change(|s| {
            if let Some(list) = s.siblings_mut(id) {
                list[index].link = link.or(list[index].link);
                list.insert(index + 1, copy);
            }
        });
        Some(new)
    }

    /// Moves cues as a block to `to` within their list (index among the cues
    /// that stay), for drag & drop. They keep their order in the list; ids
    /// that aren't siblings of the first one are left where they are.
    pub fn move_to(&mut self, ids: &[CueId], to: usize) -> bool {
        let Some(&first) = ids.first() else { return false };
        if self.show.place_of(first).is_none() {
            return false;
        }
        self.change(|s| {
            if let Some(list) = s.siblings_mut(first) {
                let (moving, mut rest): (Vec<Cue>, Vec<Cue>) =
                    std::mem::take(list).into_iter().partition(|c| ids.contains(&c.id));
                let at = to.min(rest.len());
                rest.splice(at..at, moving);
                *list = rest;
            }
        });
        true
    }

    /// Moves cues of the main list or of groups (also a soundboard button's
    /// own group and the groups inside it) as a block into the main list
    /// (`group` `None`) or the group `group`, at `to` among the cues that stay
    /// there; cues of other lists leave theirs. The own cue of a button or a
    /// trigger stays there, and what is in a trigger's own group in that. They keep their
    /// order in the show; a cue inside a group that moves goes with its group.
    /// Scene markers go into no group, a group not into itself, and groups
    /// nest at most [`MAX_GROUP_DEPTH`](crate::MAX_GROUP_DEPTH) deep. Returns
    /// whether anything moved.
    pub fn move_into(&mut self, ids: &[CueId], group: Option<CueId>, to: usize) -> Result<bool, ShowError> {
        fn walk<'a>(cues: &'a [Cue], ids: &[CueId], out: &mut Vec<&'a Cue>) {
            for c in cues {
                if ids.contains(&c.id) {
                    out.push(c);
                } else if let CueKind::Group(g) = &c.kind {
                    walk(&g.cues, ids, out);
                }
            }
        }
        /// The lists cues move between: the main list and the lists of the own groups of buttons and triggers.
        fn lists(show: &Show) -> impl Iterator<Item = &[Cue]> {
            let own = show.board_cues().chain(show.own_cues()).filter_map(|c| match &c.kind {
                CueKind::Group(g) => Some(g.cues.as_slice()),
                _ => None,
            });
            std::iter::once(show.cues.as_slice()).chain(own)
        }
        let mut moving = Vec::new();
        for list in lists(&self.show) {
            walk(list, ids, &mut moving);
        }
        if moving.is_empty() {
            return Ok(false);
        }
        // Nothing goes into or out of a trigger's own group.
        let own_group = |id: CueId| self.show.own_place(id).map(|place| place.trigger.id);
        let to_own = group.and_then(own_group);
        if moving.iter().any(|cue| own_group(cue.id) != to_own) {
            return Err(ShowError::OwnCueStays);
        }
        if let Some(group) = group {
            let inside_moving = moving.iter().any(|cue| cue.holds(group));
            if self.show.list_of(Some(group)).is_none() || inside_moving {
                return Err(ShowError::CueNotFound);
            }
            if moving.iter().any(|c| c.is_scene()) {
                return Err(ShowError::GroupNotScenes);
            }
            if !self.show.fits_in(Some(group), moving.iter().copied()) {
                return Err(ShowError::GroupNotNested);
            }
        }
        let moving: Vec<CueId> = moving.iter().map(|c| c.id).collect();
        fn take(cues: &mut Vec<Cue>, ids: &[CueId], out: &mut Vec<Cue>) {
            let (gone, rest): (Vec<Cue>, Vec<Cue>) =
                std::mem::take(cues).into_iter().partition(|c| ids.contains(&c.id));
            *cues = rest;
            out.extend(gone);
            for c in cues.iter_mut() {
                if let CueKind::Group(g) = &mut c.kind {
                    take(&mut g.cues, ids, out);
                }
            }
        }
        self.change(|s| {
            let mut taken = Vec::new();
            take(&mut s.cues, &moving, &mut taken);
            // (Those of the main list have nothing any more that is to go.)
            s.change_roots(|root| {
                if let CueKind::Group(g) = &mut root.kind {
                    take(&mut g.cues, &moving, &mut taken);
                }
            });
            // In the show's order, whichever list each came from.
            taken.sort_by_key(|c| moving.iter().position(|id| *id == c.id));
            if let Some(list) = s.list_of_mut(group) {
                let at = to.min(list.len());
                list.splice(at..at, taken);
            }
        });
        Ok(true)
    }

    /// Dissolves groups: each one's cues take its place in its list, and it
    /// plays as before as far as possible. The group's follow setting and pre-wait
    /// go to its cues (an all-at-once group's cues chain at their start; the
    /// pre-waits stay exact while they don't decrease), its hotkey, MIDI
    /// trigger, passes and second trigger to the first one (main list only). Control cues
    /// aiming at the group (also as the entry before them) aim at its cues, a
    /// go-to cue and a trigger at the first. Ids that aren't groups are left alone. Returns
    /// the cues that came out, in list order.
    pub fn ungroup(&mut self, ids: &[CueId]) -> Vec<CueId> {
        let groups: Vec<CueId> = ids
            .iter()
            .copied()
            .filter(|id| matches!(self.show.cue(*id).map(|c| &c.kind), Some(CueKind::Group(_))))
            .collect();
        if groups.is_empty() {
            return Vec::new();
        }
        self.change(|s| {
            let freed: Vec<CueId> = groups.iter().flat_map(|id| ungroup(s, *id)).collect();
            // A group dissolved after the one around it came out of that one.
            s.all().into_iter().map(|c| c.id).filter(|id| freed.contains(id)).collect()
        })
    }

    /// Puts cues of one list (the main list or a group's) into a new group in
    /// sequence, at the place of the first, in list order; the reverse of
    /// [`Editor::ungroup`]. Groups nest at most
    /// [`MAX_GROUP_DEPTH`](crate::MAX_GROUP_DEPTH) deep. It
    /// plays as before: the group continues like the last cue and takes the
    /// first one's hotkey, MIDI trigger and passes (the others' are dropped,
    /// inside a group they would do nothing), and its second trigger with the
    /// release; only "next item" stays with its playlist. Control cues acting on the entry
    /// before them that would now hit another one keep their target by name; a
    /// go-to cue to the first cue goes to the group (one to another of the
    /// cues loses its target, which must be in the main list), and a trigger
    /// outside the group that starts the first cue starts the group. The group gets
    /// a number if any of the cues has one, a free one before the first.
    pub fn group(&mut self, ids: &[CueId]) -> Result<CueId, ShowError> {
        if ids.is_empty() {
            return Err(ShowError::NothingSelected);
        }
        // The list of the first cue: the main list or a group's (not a button's or a trigger's own cue, which is in none).
        let (parent, _) = self.show.place_of(ids[0]).ok_or(ShowError::GroupMainOnly)?;
        let (list, prefix) = self.show.numbered_list(parent).ok_or(ShowError::GroupMainOnly)?;
        if ids.iter().any(|id| !list.iter().any(|c| c.id == *id)) {
            return Err(ShowError::GroupMainOnly);
        }
        let picked = || list.iter().filter(|c| ids.contains(&c.id));
        if picked().any(Cue::is_scene) {
            return Err(ShowError::GroupNotScenes);
        }
        if !self.show.can_group(ids) {
            return Err(ShowError::GroupNotNested);
        }
        let at = list.iter().take_while(|c| !ids.contains(&c.id)).count();
        let number = picked().any(|c| !c.number.is_empty()).then(|| {
            let taken = self.show.all().into_iter().map(|c| c.number.as_str()).collect();
            // Before the first cue, which keeps its number.
            new_numbers(list, &prefix, at, 1, &taken, self.show.numbering).remove(0)
        });
        // What control cues acting on the entry before them hit now.
        let previous: Vec<(CueId, CueId)> = list
            .iter()
            .filter(|c| matches!(c.kind.targets(), Some(Targets::Previous(_))))
            .filter_map(|c| Some((c.id, self.show.previous_control_target_before(c.id)?)))
            .collect();

        let mut group = Cue::new(CueKind::Group(GroupCue { mode: GroupMode::Sequence, cues: Vec::new() }));
        group.title = t!("edit.group_title");
        group.number = number.unwrap_or_default();
        let id = group.id;
        self.change(|s| {
            let Some(list) = s.list_of_mut(parent) else { return };
            let (mut cues, rest): (Vec<Cue>, Vec<Cue>) =
                std::mem::take(list).into_iter().partition(|c| ids.contains(&c.id));
            *list = rest;
            if let Some(last) = cues.last() {
                group.follow = last.follow;
            }
            if let Some(first) = cues.first() {
                group.repeat = first.repeat;
                group.hotkey = first.hotkey.clone();
                group.midi_trigger = first.midi_trigger;
            }
            if let Some(first) = cues.first_mut()
                && first.second_trigger != SecondTrigger::NextItem
            {
                group.second_trigger = std::mem::take(&mut first.second_trigger);
                group.release_trigger = std::mem::take(&mut first.release_trigger);
            }
            for c in &mut cues {
                c.hotkey = None;
                c.midi_trigger = None;
                c.repeat = Default::default();
            }
            let first = cues.first().map(|c| c.id);
            let CueKind::Group(g) = &mut group.kind else { return };
            g.cues = cues;
            list.insert(at, group);
            s.change_roots(|c| aim_go_to(c, first, id));
            s.hosts_mut().for_each(|c| aim_triggers(c, first, id));
            aim_buttons(s, first, id);
            for (cue, target) in previous {
                if s.previous_control_target_before(cue) != Some(target)
                    && let Some(t) = s.cue_mut(cue).and_then(|c| c.kind.targets_mut())
                {
                    *t = Targets::Cues(vec![target]);
                }
            }
        });
        Ok(id)
    }

    /// Numbers all cues 1, 2, 3, …; a group's cues get the group's number as
    /// prefix (2.1, 2.2, …, nested 2.1.1). Scene markers get none.
    pub fn renumber(&mut self) {
        fn walk(cues: &mut [Cue], prefix: &str) {
            let mut n = 0;
            for c in cues {
                // Scene markers have no number.
                if c.is_scene() {
                    c.number.clear();
                    continue;
                }
                n += 1;
                c.number = format!("{prefix}{n}");
                let inside = c.number_prefix();
                if let CueKind::Group(g) = &mut c.kind {
                    walk(&mut g.cues, &inside);
                }
            }
        }
        self.change(|s| walk(&mut s.cues, ""));
    }
}

/// Has the control cues in `cue` (itself or inside), and the loop exits cues there wait for to follow, refer to none of
/// the cues `gone` any more.
fn forget(cue: &mut Cue, gone: &HashSet<CueId>) {
    if let FollowWhen::LoopExit { of } = &mut cue.follow.when
        && of.is_some_and(|id| gone.contains(&id))
    {
        *of = None;
    }
    if let Some(Targets::Cues(targets)) = cue.kind.targets_mut() {
        targets.retain(|id| !gone.contains(id));
    }
    if let CueKind::Group(group) = &mut cue.kind {
        group.cues.iter_mut().for_each(|cue| forget(cue, gone));
    }
}

/// Points the go-to cues in `cue` (itself or inside) that go to `from` at `to`.
fn aim_go_to(cue: &mut Cue, from: Option<CueId>, to: CueId) {
    match &mut cue.kind {
        CueKind::GoTo(goto) if goto.target.is_some() && goto.target == from => goto.target = Some(to),
        CueKind::Group(g) => g.cues.iter_mut().for_each(|c| aim_go_to(c, from, to)),
        _ => {}
    }
}

/// Points the triggers in `cue` (itself or inside, and of own cues) that start `from` at `to`; those of `to` and inside
/// it stay.
fn aim_triggers(cue: &mut Cue, from: Option<CueId>, to: CueId) {
    if cue.id == to {
        return;
    }
    if let CueKind::Group(group) = &mut cue.kind {
        group.cues.iter_mut().for_each(|cue| aim_triggers(cue, from, to));
        return;
    }
    cue.change_triggers(&mut |trigger| {
        if let Some(CueStart::Link(started)) = &mut trigger.starts
            && Some(*started) == from
        {
            *started = to;
        }
    });
}

/// Points the buttons that start or load cue `from` at `to`.
fn aim_buttons(show: &mut Show, from: Option<CueId>, to: CueId) {
    for button in show.soundboard.iter_mut().flat_map(|page| &mut page.buttons) {
        match &mut button.content {
            ButtonContent::Link(link) if Some(link.cue) == from => link.cue = to,
            ButtonContent::Action(own) => {
                if let crate::BoardAction::LoadAt { cue, .. } = &mut own.action
                    && Some(*cue) == from
                {
                    *cue = to;
                }
            }
            _ => {}
        }
    }
}

/// Dissolves group `id` (see [`Editor::ungroup`]); the ids of its cues.
fn ungroup(show: &mut Show, id: CueId) -> Vec<CueId> {
    let main_list = show.index_of(id).is_some();
    // Control cues acting on the entry before them, which is the group.
    let previous: Vec<CueId> = show
        .siblings(id)
        .into_iter()
        .flatten()
        .filter(|c| matches!(c.kind.targets(), Some(Targets::Previous(_))))
        .filter(|c| show.previous_control_target_before(c.id) == Some(id))
        .map(|c| c.id)
        .collect();
    let Some(list) = show.siblings_mut(id) else { return Vec::new() };
    let Some(at) = list.iter().position(|c| c.id == id && c.is_group()) else {
        return Vec::new();
    };
    let group = list.remove(at);
    let CueKind::Group(g) = group.kind else { return Vec::new() };
    let mut cues = g.cues;
    match g.mode {
        GroupMode::All => {
            // Each cue started with the group after its own pre-wait; now
            // each starts with the one before, so pre-waits count from there.
            let mut fired = 0.0;
            for c in &mut cues {
                c.pre_wait = (group.pre_wait + c.pre_wait - fired).max(0.0);
                fired += c.pre_wait;
                c.follow = Follow::new(FollowWhen::Start);
            }
        }
        GroupMode::Sequence => {
            if let Some(first) = cues.first_mut() {
                first.pre_wait += group.pre_wait;
            }
        }
    }
    if let Some(last) = cues.last_mut() {
        last.follow = group.follow;
    }
    if main_list && let Some(first) = cues.first_mut() {
        first.repeat = group.repeat;
        first.hotkey = group.hotkey;
        first.midi_trigger = group.midi_trigger;
        // Without one of the group's, the cue's own counts again.
        let given = group.second_trigger != SecondTrigger::Ignore;
        if given || first.second_trigger != SecondTrigger::NextItem {
            first.release_trigger = group.release_trigger;
        }
        if given {
            first.second_trigger = group.second_trigger;
        }
    }
    let freed: Vec<CueId> = cues.iter().map(|c| c.id).collect();
    list.splice(at..at, cues);

    fn retarget(c: &mut Cue, group: CueId, freed: &[CueId], previous: &[CueId]) {
        if previous.contains(&c.id)
            && let Some(t) = c.kind.targets_mut()
        {
            *t = Targets::Cues(freed.to_vec());
        }
        if let Some(Targets::Cues(t)) = c.kind.targets_mut()
            && let Some(i) = t.iter().position(|t| *t == group)
        {
            t.splice(i..=i, freed.iter().copied());
            let mut seen = std::collections::HashSet::new();
            t.retain(|id| seen.insert(*id));
        }
        match &mut c.kind {
            CueKind::GoTo(goto) if goto.target == Some(group) => {
                goto.target = freed.first().copied().or(goto.target);
            }
            CueKind::Group(g) => g.cues.iter_mut().for_each(|c| retarget(c, group, freed, previous)),
            _ => {}
        }
    }
    show.change_roots(|cue| retarget(cue, id, &freed, &previous));
    if let Some(first) = freed.first() {
        aim_buttons(show, Some(id), *first);
        show.hosts_mut().for_each(|cue| aim_triggers(cue, Some(id), *first));
    }
    freed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::FadeCurve;
    use crate::model::{
        ControlKind, ExitLoop, ExitLoopCue, ExitMode, Follow, GoToCue, GroupCue, GroupMode, LinkId,
        LoopLevel, Numbering, PlaylistCue, PreviousKeyword, SoundCue, VolumeAction, VolumeCue,
    };

    impl Editor {
        /// Inserts `cue` into group `group` at `index` (default: end).
        /// Returns `None` if there is no such group.
        fn insert_into(&mut self, group: CueId, index: Option<usize>, cue: Cue) -> Option<CueId> {
            let id = cue.id;
            if !matches!(self.show.cue(group).map(|c| &c.kind), Some(CueKind::Group(_))) {
                return None;
            }
            self.change(|s| {
                if let Some(Cue { kind: CueKind::Group(g), .. }) = s.cue_mut(group) {
                    g.cues.insert(index.unwrap_or(g.cues.len()).min(g.cues.len()), cue);
                }
            });
            Some(id)
        }
    }

    fn sound(n: &str) -> Cue {
        let mut c = Cue::new(CueKind::Sound(SoundCue::new(format!("{n}.wav"))));
        c.title = n.into();
        c
    }

    fn titles(e: &Editor) -> Vec<&str> {
        e.show().cues.iter().map(|c| c.title.as_str()).collect()
    }

    #[test]
    fn cues_are_grouped_inside_a_buttons_group_too() {
        let wait = || Cue::new(CueKind::Wait(crate::WaitCue { duration: 1.0 }));
        let (a, b) = (wait(), wait());
        let (first, second) = (a.id, b.id);
        let own = Cue::new(CueKind::Group(GroupCue { mode: GroupMode::All, cues: vec![a, b] }));
        let button = own.id;
        let mut page = crate::BoardPage::new("P".into());
        page.buttons.push(crate::BoardButton::own(crate::Cell::new(0, 0), own));
        let mut e = Editor::new(Show { soundboard: vec![page], ..Show::default() });
        let made = e.group(&[first, second]).unwrap();
        assert_eq!(e.show().groups_around(first), [button, made]);
        assert_eq!(e.group(&[button]), Err(ShowError::GroupMainOnly), "the button's own cue");
    }

    #[test]
    fn history_changes_without_an_undo_step() {
        let mut e = Editor::new(Show::default());
        e.insert(0, sound("a"));
        e.insert(1, sound("b"));
        e.undo();
        let revision = e.revision();
        e.change_history(|s| s.media_root = "../Alt/media".into());
        assert_eq!((e.revision(), e.is_dirty()), (revision, true), "no step of its own");
        assert!(e.history().all(|s| s.media_root == "../Alt/media"));
        e.undo();
        assert_eq!(e.show().media_root, "../Alt/media");
        e.redo();
        e.redo();
        assert_eq!((titles(&e), e.show().media_root.as_str()), (vec!["a", "b"], "../Alt/media"));
    }

    #[test]
    fn joined_and_reverted_changes() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        e.insert(1, sound("b"));
        e.delete(&[a]);
        e.insert(0, sound("c"));
        e.join_last();
        assert_eq!(titles(&e), ["c", "b"]);
        assert!(e.undo());
        assert_eq!(titles(&e), ["a", "b"], "one step");

        e.delete(&[a]);
        e.revert();
        assert_eq!(titles(&e), ["a", "b"]);
        assert!(!e.can_redo(), "no redo step");
        assert!(e.undo());
        assert_eq!(titles(&e), ["a"]);
    }

    #[test]
    fn move_several_cues_as_a_block() {
        let mut e = Editor::new(Show::default());
        let ids: Vec<_> =
            ["a", "b", "c", "d", "e"].iter().enumerate().map(|(i, n)| e.insert(i, sound(n))).collect();
        // Selection order doesn't matter, list order is kept.
        assert!(e.move_to(&[ids[3], ids[1]], 0));
        assert_eq!(titles(&e), ["b", "d", "a", "c", "e"]);
        assert!(e.move_to(&[ids[1], ids[3]], 3));
        assert_eq!(titles(&e), ["a", "c", "e", "b", "d"]);
        assert!(e.move_to(&[ids[0], ids[2]], 1));
        assert_eq!(titles(&e), ["e", "a", "c", "b", "d"]);
        assert!(e.undo());
        assert_eq!(titles(&e), ["a", "c", "e", "b", "d"]);
        assert!(!e.move_to(&[], 0));
    }

    #[test]
    fn insert_move_duplicate_undo_redo() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        e.insert(1, sound("b"));
        e.insert(1, sound("c"));
        assert_eq!(titles(&e), ["a", "c", "b"]);
        e.move_to(&[a], 2);
        assert_eq!(titles(&e), ["c", "b", "a"]);
        let copy = e.duplicate(a, false).unwrap();
        assert_ne!(copy, a);
        assert_eq!(titles(&e), ["c", "b", "a", "a"]);

        assert!(e.undo());
        assert!(e.undo());
        assert_eq!(titles(&e), ["a", "c", "b"]);
        assert!(e.redo());
        assert_eq!(titles(&e), ["c", "b", "a"]);
        e.renumber();
        assert!(!e.redo(), "a new edit clears redo");
        let numbers: Vec<_> = e.show().cues.iter().map(|c| c.number.as_str()).collect();
        assert_eq!(numbers, ["1", "2", "3"]);
        assert!(e.is_dirty());
        assert_eq!(e.revision(), 9, "6 edits, 2 undos, 1 redo");
    }

    #[test]
    fn update_all_is_one_undo_step_and_all_or_nothing() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        let b = e.insert(1, sound("b"));
        let rename = |e: &Editor, id: CueId, title: &str| {
            let mut c = e.show().cue(id).unwrap().clone();
            c.title = title.into();
            c
        };
        let changed = vec![rename(&e, a, "x"), rename(&e, b, "y")];
        assert!(e.update_all(changed));
        assert_eq!(titles(&e), ["x", "y"]);
        e.undo();
        assert_eq!(titles(&e), ["a", "b"]);

        let missing = vec![rename(&e, a, "x"), sound("gone")];
        assert!(!e.update_all(missing));
        assert_eq!(titles(&e), ["a", "b"], "nothing changed");
    }

    #[test]
    fn an_updated_cue_still_goes_to_a_bus() {
        use crate::{Bus, BusSend};
        let mut e = Editor::new(Show { cues: vec![sound("1")], ..Show::default() });
        let mut cue = e.show().cues[0].clone();
        for (set, kept) in [(vec![], Bus::MAIN), (vec![BusSend::new("a"), BusSend::new("a")], "a")] {
            *cue.kind.busses_mut().unwrap() = set;
            assert!(e.update(cue.clone()));
            assert_eq!(e.show().cues[0].kind.busses().unwrap(), [BusSend::new(kept)]);
        }
    }

    #[test]
    fn undoing_back_to_the_saved_show_is_not_dirty() {
        let mut e = Editor::new(Show::default());
        e.insert(0, sound("a"));
        assert!(e.is_dirty());
        e.undo();
        assert!(!e.is_dirty(), "back to the loaded show");
        e.redo();
        e.mark_saved(e.show().clone());
        assert!(!e.is_dirty());
        e.renumber();
        assert!(e.is_dirty());
        e.undo();
        assert!(!e.is_dirty(), "back to the saved show");
        e.undo();
        assert!(e.is_dirty(), "before the save");
    }

    #[test]
    fn a_converted_show_is_dirty_until_it_is_saved() {
        let mut e = Editor::new(Show::default());
        e.mark_converted();
        assert!(e.is_dirty() && !e.is_edited());
        e.insert(0, sound("a"));
        e.undo();
        assert!(e.is_dirty() && !e.is_edited(), "back to the opened show, which is not in the file");
        e.mark_saved(e.show().clone());
        assert!(!e.is_dirty());
        e.redo();
        e.undo();
        assert!(!e.is_dirty(), "now it is");
    }

    #[test]
    fn changing_a_cue_back_by_hand_is_not_dirty() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        e.mark_saved(e.show().clone());
        let original = e.show().cue(a).unwrap().clone();
        let mut renamed = original.clone();
        renamed.title = "b".into();
        e.update(renamed);
        assert!(e.is_dirty());
        e.update(original);
        assert!(!e.is_dirty(), "same as saved, though two edits are on the undo stack");
    }

    #[test]
    fn delete_removes_fade_references() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        let b = e.insert(1, sound("b"));
        e.insert(
            2,
            Cue::new(CueKind::Volume(VolumeCue {
                targets: Targets::Cues(vec![a, b]),
                action: VolumeAction::FadeOut,
                volume_db: None,
                duration: None,
                curve: FadeCurve::LINEAR,
                sends: Vec::new(),
                keep_level: false,
            })),
        );
        e.insert(
            3,
            Cue::new(CueKind::ExitLoop(ExitLoopCue {
                targets: Targets::Cues(vec![a]),
                exit: ExitLoop { mode: ExitMode::Immediate, ..Default::default() },
            })),
        );
        e.insert(4, Cue::new(CueKind::control(ControlKind::Pan, Targets::Cues(vec![b, a]))));
        e.delete(&[a]);
        let CueKind::Volume(f) = &e.show().cues[1].kind else { panic!() };
        assert_eq!(f.targets, Targets::Cues(vec![b]));
        let CueKind::ExitLoop(d) = &e.show().cues[2].kind else { panic!() };
        assert_eq!(d.targets, Targets::Cues(vec![]));
        assert_eq!(e.show().cues[3].kind.targets(), Some(&Targets::Cues(vec![b])));
        e.undo();
        assert_eq!(e.show().cues[4].kind.targets(), Some(&Targets::Cues(vec![b, a])), "undo brings it back");
    }

    #[test]
    fn delete_keeps_go_to_targets_and_clears_loop_exits() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        let mut exit = Cue::new(CueKind::ExitLoop(ExitLoopCue {
            targets: Targets::Cues(vec![a]),
            exit: ExitLoop::default(),
        }));
        exit.follow = Follow::new(FollowWhen::LoopExit { of: Some(a) });
        e.insert(1, exit);
        e.insert(2, Cue::new(CueKind::GoTo(GoToCue { target: Some(a), start: false })));
        e.delete(&[a]);
        assert_eq!(e.show().cues[0].follow.when, FollowWhen::LoopExit { of: None });
        let CueKind::GoTo(g) = &e.show().cues[1].kind else { panic!() };
        assert_eq!(g.target, Some(a), "a missing target, not none");
    }

    fn group(mode: GroupMode) -> Cue {
        Cue::new(CueKind::Group(GroupCue { mode, cues: Vec::new() }))
    }

    fn children(e: &Editor, id: CueId) -> Vec<&str> {
        let Some(CueKind::Group(g)) = e.show().cue(id).map(|c| &c.kind) else { panic!() };
        g.cues.iter().map(|c| c.title.as_str()).collect()
    }

    #[test]
    fn cues_move_into_a_group_and_out_again() {
        let mut e = Editor::new(Show::default());
        let mut g = group(GroupMode::Sequence);
        g.title = "G".into();
        let CueKind::Group(inner) = &mut g.kind else { panic!() };
        inner.cues = vec![sound("x"), sound("y")];
        let (x, y) = (inner.cues[0].id, inner.cues[1].id);
        let a = e.insert(0, sound("a"));
        let g = e.insert(1, g);
        let b = e.insert(2, sound("b"));
        let scene = e.insert(3, Cue::new(CueKind::Scene(Default::default())));

        // Out of the group and in from the main list at once, in show order.
        assert_eq!(e.move_into(&[b, a], Some(g), 1), Ok(true));
        assert_eq!(titles(&e), ["G", ""]);
        assert_eq!(children(&e, g), ["x", "a", "b", "y"]);
        assert_eq!(e.move_into(&[y, x], None, 0), Ok(true));
        assert_eq!(titles(&e), ["x", "y", "G", ""]);
        assert_eq!(children(&e, g), ["a", "b"]);
        assert!(e.undo());
        assert_eq!(children(&e, g), ["x", "a", "b", "y"]);

        // A cue goes with its group; scene markers go into no group.
        assert_eq!(e.move_into(&[x, g], None, 9), Ok(true));
        assert_eq!(titles(&e), ["", "G"]);
        let revision = e.revision();
        assert_eq!(e.move_into(&[scene], Some(g), 0), Err(ShowError::GroupNotScenes));
        assert_eq!(e.move_into(&[g], Some(g), 0), Err(ShowError::CueNotFound));
        assert_eq!(e.move_into(&[a], Some(b), 0), Err(ShowError::CueNotFound), "no group");
        assert_eq!(e.move_into(&[], None, 0), Ok(false));
        assert_eq!(e.revision(), revision, "nothing changed");

        // Into a button's own group and out of it.
        let mut own = group(GroupMode::Sequence);
        let CueKind::Group(inner) = &mut own.kind else { panic!() };
        inner.cues = vec![sound("z")];
        let (own_id, z) = (own.id, inner.cues[0].id);
        e.change(|s| {
            s.soundboard = vec![crate::BoardPage::new("P".into())];
            s.soundboard[0].buttons.push(crate::BoardButton::own(crate::Cell::new(0, 0), own));
        });
        assert_eq!(e.move_into(&[a], Some(own_id), 1), Ok(true));
        assert_eq!(children(&e, own_id), ["z", "a"]);
        assert_eq!(e.move_into(&[z], None, 0), Ok(true));
        assert_eq!(children(&e, own_id), ["a"]);
        assert_eq!(e.move_into(&[own_id], None, 0), Ok(false), "a button's own cue stays");

        // Groups go into groups, three deep at most.
        let outer = e.insert(0, group(GroupMode::Sequence));
        let middle = e.insert(0, group(GroupMode::Sequence));
        assert_eq!(e.move_into(&[g], Some(middle), 0), Ok(true));
        assert_eq!(e.move_into(&[middle], Some(outer), 0), Ok(true));
        assert_eq!(e.show().groups_around(g).len(), 2);
        let fourth = e.show().cue(g).unwrap().clone();
        assert!(!e.show().fits_in(Some(g), [&fourth]));
        let extra = e.insert(0, group(GroupMode::Sequence));
        let revision = e.revision();
        assert_eq!(e.move_into(&[extra], Some(g), 0), Err(ShowError::GroupNotNested));
        assert_eq!(e.move_into(&[outer], Some(extra), 0), Err(ShowError::GroupNotNested));
        assert_eq!(e.revision(), revision, "nothing changed");
    }

    #[test]
    fn groups_hold_cues_that_are_edited_in_place() {
        let mut e = Editor::new(Show::default());
        let g = e.insert(0, group(GroupMode::Sequence));
        let a = e.insert_into(g, None, sound("a")).unwrap();
        let b = e.insert_into(g, None, sound("b")).unwrap();
        e.insert_into(g, Some(0), sound("c")).unwrap();
        assert_eq!(children(&e, g), ["c", "a", "b"]);
        assert!(e.insert_into(a, None, sound("x")).is_none(), "only groups take cues");

        assert_eq!(e.show().next_after(a), Some(b), "sequence: siblings chain");
        assert_eq!(e.show().next_after(b), None);
        e.move_to(&[b], 0);
        assert_eq!(children(&e, g), ["b", "c", "a"]);

        let mut renamed = e.show().cue(a).unwrap().clone();
        renamed.title = "A".into();
        assert!(e.update(renamed));
        assert_eq!(children(&e, g), ["b", "c", "A"]);
        e.delete(&[b]);
        assert_eq!(children(&e, g), ["c", "A"]);
        assert!(e.undo());
        assert_eq!(children(&e, g), ["b", "c", "A"]);
    }

    #[test]
    fn all_at_once_groups_do_not_chain() {
        let mut e = Editor::new(Show::default());
        let g = e.insert(0, group(GroupMode::All));
        let a = e.insert_into(g, None, sound("a")).unwrap();
        e.insert_into(g, None, sound("b")).unwrap();
        assert_eq!(e.show().next_after(a), None);
        assert_eq!(e.show().next_after(g), None, "last top-level cue");
    }

    fn with_pre_wait(mut c: Cue, secs: f64) -> Cue {
        c.pre_wait = secs;
        c
    }

    #[test]
    fn ungrouping_puts_the_cues_in_the_groups_place() {
        let mut e = Editor::new(Show::default());
        e.insert(0, sound("a"));
        let mut seq = group(GroupMode::Sequence);
        seq.pre_wait = 1.0;
        seq.follow = Follow::new(FollowWhen::After { secs: 2.0 });
        seq.hotkey = Some(crate::Chord::new("KeyG", "g"));
        let g = e.insert(1, seq);
        let b = e.insert_into(g, None, with_pre_wait(sound("b"), 0.5)).unwrap();
        let c = e.insert_into(g, None, sound("c")).unwrap();
        e.insert(2, sound("d"));
        let volume = |targets| Cue::new(CueKind::control(ControlKind::Volume, targets));
        let fade = e.insert(3, volume(Targets::Cues(vec![g, b])));
        let after = e.insert(2, volume(Targets::Previous(PreviousKeyword::Previous)));
        let goto = e.insert(5, Cue::new(CueKind::GoTo(GoToCue { target: Some(g), start: true })));

        assert_eq!(e.ungroup(&[g]), [b, c]);
        assert_eq!(titles(&e), ["a", "b", "c", "", "d", "", ""]);
        let cue = |id| e.show().cue(id).unwrap();
        assert_eq!((cue(b).pre_wait, cue(c).pre_wait), (1.5, 0.0), "the group's pre-wait comes first");
        assert_eq!(cue(c).follow, Follow::new(FollowWhen::After { secs: 2.0 }), "the last continues");
        assert_eq!(cue(b).hotkey.as_ref().map(|k| k.code.as_str()), Some("KeyG"));
        assert_eq!(cue(fade).kind.targets(), Some(&Targets::Cues(vec![b, c])), "no target twice");
        assert_eq!(cue(after).kind.targets(), Some(&Targets::Cues(vec![b, c])), "not only the last");
        let CueKind::GoTo(target) = &cue(goto).kind else { panic!() };
        assert_eq!(target.target, Some(b));

        assert!(e.ungroup(&[b]).is_empty(), "only groups");
        e.undo();
        assert_eq!(titles(&e), ["a", "", "", "d", "", ""]);
    }

    #[test]
    fn ungrouping_an_all_at_once_group_chains_its_cues_at_their_start() {
        let mut e = Editor::new(Show::default());
        let mut all = group(GroupMode::All);
        all.pre_wait = 1.0;
        let g = e.insert(0, all);
        let inner = e.insert_into(g, None, group(GroupMode::Sequence)).unwrap();
        let a = e.insert_into(inner, None, sound("a")).unwrap();
        let b = e.insert_into(g, None, with_pre_wait(sound("b"), 2.0)).unwrap();
        let c = e.insert_into(g, None, with_pre_wait(sound("c"), 0.5)).unwrap();
        e.insert(1, sound("d"));

        // The inner group comes out of the outer one, then dissolves too.
        assert_eq!(e.ungroup(&[g, inner]), [a, b, c]);
        assert_eq!(titles(&e), ["a", "b", "c", "d"]);
        let cue = |id| e.show().cue(id).unwrap();
        let start = Follow::new(FollowWhen::Start);
        assert_eq!([a, b].map(|id| cue(id).follow), [start, start]);
        assert_eq!(cue(c).follow, Follow::default(), "the group's");
        // From GO: a at 1 s, b at 3 s, c as soon as possible after b.
        assert_eq!([a, b, c].map(|id| cue(id).pre_wait), [1.0, 2.0, 0.0]);
        assert!(e.undo());
        assert_eq!(children(&e, g), ["", "b", "c"], "one undo step");
    }

    #[test]
    fn grouping_puts_the_cues_in_sequence_where_the_first_was() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        let b = e.insert(1, sound("b"));
        e.insert(2, sound("c"));
        let d = e.insert(3, sound("d"));
        e.renumber();
        let mut first = e.show().cue(b).unwrap().clone();
        first.hotkey = Some(crate::Chord::new("KeyB", "b"));
        let mut last = e.show().cue(d).unwrap().clone();
        last.hotkey = Some(crate::Chord::new("KeyD", "d"));
        last.follow = Follow::new(FollowWhen::After { secs: 2.0 });
        e.update_all(vec![first, last]);
        let previous =
            || Cue::new(CueKind::control(ControlKind::Volume, Targets::Previous(PreviousKeyword::Previous)));
        let fade_b = e.insert(2, previous());
        let fade_d = e.insert(5, previous());

        let g = e.group(&[d, b, fade_b]).unwrap();
        assert_eq!(titles(&e), ["a", "Group", "c", ""]);
        assert_eq!(children(&e, g), ["b", "", "d"], "in list order");
        let cue = |id| e.show().cue(id).unwrap();
        let CueKind::Group(group) = &cue(g).kind else { panic!() };
        assert_eq!(group.mode, GroupMode::Sequence);
        assert_eq!(cue(g).number, "1.5", "between a and b");
        assert_eq!(cue(g).follow, Follow::new(FollowWhen::After { secs: 2.0 }), "continues like the last");
        assert_eq!(cue(g).hotkey.as_ref().map(|k| k.code.as_str()), Some("KeyB"));
        assert_eq!((cue(b).hotkey.as_ref(), cue(d).hotkey.as_ref()), (None, None));
        assert_eq!(
            cue(fade_b).kind.targets(),
            Some(&Targets::Previous(PreviousKeyword::Previous)),
            "still b"
        );
        assert_eq!(cue(fade_d).kind.targets(), Some(&Targets::Cues(vec![d])), "not the whole group");

        // The cues grouped are of one list; groups nest, three deep at most.
        let revision = e.revision();
        assert_eq!(e.group(&[a, b]), Err(ShowError::GroupMainOnly), "of two lists");
        assert_eq!(e.revision(), revision, "nothing changed");
        let inner = e.group(&[b]).unwrap();
        assert_eq!(e.show().parent(inner).map(|c| c.id), Some(g));
        let innermost = e.group(&[b]).unwrap();
        assert_eq!(e.show().groups_around(b).len(), 3);
        let revision = e.revision();
        assert_eq!(e.group(&[b]), Err(ShowError::GroupNotNested), "a fourth level");
        assert_eq!(e.group(&[a, g]), Err(ShowError::GroupNotNested), "a fourth level around");
        assert_eq!(e.revision(), revision, "nothing changed");
        e.ungroup(&[innermost, inner]);
        assert_eq!(children(&e, g), ["b", "", "d"]);

        // Dissolving brings back what grouping took.
        e.ungroup(&[g]);
        assert_eq!(titles(&e), ["a", "b", "", "d", "c", ""]);
        assert_eq!(e.show().cue(b).unwrap().hotkey.as_ref().map(|k| k.code.as_str()), Some("KeyB"));
        assert_eq!(e.show().cue(d).unwrap().follow, Follow::new(FollowWhen::After { secs: 2.0 }));
    }

    #[test]
    fn a_group_takes_the_first_cues_second_trigger_and_gives_it_back() {
        let exit = ExitLoop { mode: ExitMode::Immediate, level: LoopLevel::All, stop: true };
        for second in [
            SecondTrigger::Ignore,
            SecondTrigger::Stop,
            SecondTrigger::FadeOut,
            SecondTrigger::ExitLoop { exit },
            SecondTrigger::NextItem,
        ] {
            let stays = second == SecondTrigger::NextItem;
            let mut e = Editor::new(Show::default());
            let mut first =
                if stays { Cue::new(CueKind::Playlist(PlaylistCue::new(Vec::new()))) } else { sound("a") };
            first.hotkey = Some(crate::Chord::new("KeyA", "a"));
            (first.second_trigger, first.release_trigger) = (second, true);
            let mut next = sound("b");
            next.second_trigger = SecondTrigger::Restart;
            let (a, b) = (e.insert(0, first), e.insert(1, next));
            let before = e.show().cues.clone();

            let g = e.group(&[a, b]).unwrap();
            let trigger = |id| {
                let cue = e.show().cue(id).unwrap();
                (cue.second_trigger, cue.release_trigger)
            };
            let (with, without) = ((second, true), (SecondTrigger::Ignore, false));
            assert_eq!((trigger(g), trigger(a)), if stays { (without, with) } else { (with, without) });
            assert_eq!(trigger(b).0, SecondTrigger::Restart, "only the first cue's");
            e.ungroup(&[g]);
            assert_eq!(e.show().cues, before);
        }
    }

    #[test]
    fn an_ungrouped_cue_gets_the_second_trigger_set_on_the_group() {
        let mut e = Editor::new(Show::default());
        let mut playlist = Cue::new(CueKind::Playlist(PlaylistCue::new(Vec::new())));
        playlist.second_trigger = SecondTrigger::NextItem;
        let a = e.insert(0, playlist);
        let g = e.group(&[a]).unwrap();
        let mut group = e.show().cue(g).unwrap().clone();
        (group.second_trigger, group.release_trigger) = (SecondTrigger::Stop, true);
        e.update(group);
        e.ungroup(&[g]);
        let cue = e.show().cue(a).unwrap();
        assert_eq!((cue.second_trigger, cue.release_trigger), (SecondTrigger::Stop, true));
    }

    #[test]
    fn a_go_to_cue_follows_the_first_grouped_cue() {
        let mut e = Editor::new(Show::default());
        let go_to = |target| Cue::new(CueKind::GoTo(GoToCue { target: Some(target), start: true }));
        let a = e.insert(0, sound("a"));
        let b = e.insert(1, sound("b"));
        let to_a = e.insert(2, go_to(a));
        let to_b = e.insert(3, go_to(b));
        let target = |e: &Editor, id| match &e.show().cue(id).unwrap().kind {
            CueKind::GoTo(g) => g.target,
            _ => panic!(),
        };
        let g = e.group(&[a, b]).unwrap();
        assert_eq!(target(&e, to_a), Some(g), "starts the same cue");
        assert_eq!(target(&e, to_b), Some(b), "no cue of the main list any more");
        e.ungroup(&[g]);
        assert_eq!((target(&e, to_a), target(&e, to_b)), (Some(a), Some(b)));
    }

    #[test]
    fn scene_markers_are_not_grouped() {
        let mut e = Editor::new(Show::default());
        let act = e.insert(0, Cue::new(CueKind::Scene(crate::model::SceneCue {})));
        let a = e.insert(1, sound("a"));
        let revision = e.revision();
        assert!(e.group(&[act, a]).is_err());
        assert!(e.group(&[]).is_err());
        assert_eq!(e.revision(), revision, "nothing changed");
    }

    #[test]
    fn renumbering_leaves_scene_markers_without_a_number() {
        let mut e = Editor::new(Show::default());
        let mut act = Cue::new(CueKind::Scene(crate::model::SceneCue {}));
        act.number = "7".into();
        e.insert(0, act);
        let a = e.insert(1, sound("a"));
        e.insert(2, Cue::new(CueKind::Scene(crate::model::SceneCue {})));
        let b = e.insert(3, sound("b"));
        e.renumber();
        let numbers: Vec<_> = e.show().cues.iter().map(|c| c.number.as_str()).collect();
        assert_eq!(numbers, ["", "1", "", "2"]);
        assert_eq!(e.show().next_after(a), Some(b), "chains pass the marker");
        assert_eq!(e.show().playable_from(0), Some(1));
        assert_eq!(e.show().playable_from(2), Some(3));
        assert_eq!(e.show().playable_from(4), None);
    }

    #[test]
    fn renumbering_prefixes_groups_cues_with_the_group_number() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        let g = e.insert(1, group(GroupMode::Sequence));
        let b = e.insert_into(g, None, sound("b")).unwrap();
        let inner = e.insert_into(g, None, group(GroupMode::All)).unwrap();
        let c = e.insert_into(inner, None, sound("c")).unwrap();
        let d = e.insert(2, sound("d"));
        e.renumber();
        let number = |id| e.show().cue(id).unwrap().number.clone();
        assert_eq!([a, g, b, inner, c, d].map(number), ["1", "2", "2.1", "2.2", "2.2.1", "3"]);
    }

    #[test]
    fn duplicate_gets_a_number_after_the_original() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        e.insert(1, sound("b"));
        e.renumber();
        let copy = e.duplicate(a, false).unwrap();
        assert_eq!(e.show().cue(copy).map(|c| c.number.as_str()), Some("1.5"));
        let copy = e.duplicate(copy, false).unwrap();
        assert_eq!(e.show().cue(copy).map(|c| c.number.as_str()), Some("1.75"));
    }

    #[test]
    fn a_duplicated_groups_cues_are_numbered_after_the_copy() {
        // The copy of the copy goes between 3 and 4: 3.1 is taken in parts.
        for (numbering, next) in [(Numbering::Decimal, "3.5"), (Numbering::Parts, "5")] {
            let tree =
                |n: &str| [n.into(), format!("{n}.1"), String::new(), format!("{n}.2"), format!("{n}.2.1")];
            let mut e = Editor::new(Show { numbering, ..Show::default() });
            e.insert(0, sound("x"));
            let g = e.insert(1, group(GroupMode::Sequence));
            e.insert_into(g, None, sound("a")).unwrap();
            let bare = e.insert_into(g, None, sound("no number")).unwrap();
            let inner = e.insert_into(g, None, group(GroupMode::All)).unwrap();
            e.insert_into(inner, None, sound("b")).unwrap();
            let end = e.insert(2, sound("y"));
            // As the operator numbered them, one cue left out.
            e.change(|s| {
                let ids: Vec<CueId> = s.all().into_iter().map(|c| c.id).collect();
                for (id, number) in ids.into_iter().zip(["1", "2", "2.1", "", "2.2", "2.2.1", "4"]) {
                    s.cue_mut(id).unwrap().number = number.into();
                }
            });
            assert!(e.show().cue(bare).unwrap().number.is_empty());
            let numbers = |e: &Editor, id| -> Vec<String> {
                let group = e.show().cue(id).unwrap();
                let inside = group.descendants().into_iter().map(|id| e.show().cue(id).unwrap());
                std::iter::once(group).chain(inside).map(|c| c.number.clone()).collect()
            };
            let copy = e.duplicate(g, false).unwrap();
            assert_eq!(numbers(&e, g), tree("2"), "the original stays");
            assert_eq!(numbers(&e, copy), tree("3"));
            let copy = e.duplicate(copy, false).unwrap();
            assert_eq!(numbers(&e, copy), tree(next));
            assert_eq!(e.show().cue(end).unwrap().number, "4");
        }
    }

    #[test]
    fn numbers_inside_a_copy_are_unique_whatever_the_show_holds() {
        let mut e = Editor::new(Show::default());
        let g = e.insert(0, group(GroupMode::Sequence));
        let a = e.insert_into(g, None, sound("a")).unwrap();
        let b = e.insert_into(g, None, sound("b")).unwrap();
        let c = e.insert(1, sound("c"));
        let set = |e: &mut Editor, numbers: [(CueId, &str); 4]| {
            e.change(|s| numbers.into_iter().for_each(|(id, n)| s.cue_mut(id).unwrap().number = n.into()));
        };
        let inside = |e: &Editor, id| -> Vec<String> {
            let cues = e.show().cue(id).unwrap().descendants();
            cues.into_iter().map(|id| e.show().cue(id).unwrap().number.clone()).collect()
        };
        // Another cue has the first number the copy would get.
        set(&mut e, [(g, "1"), (a, "1.1"), (b, "1.2"), (c, "2.1")]);
        let copy = e.duplicate(g, false).unwrap();
        assert_eq!(e.show().cue(copy).unwrap().number, "2");
        assert_eq!(inside(&e, copy), ["2.2", "2.3"]);
        e.undo();
        // A group without a number: its cues count on in the list.
        set(&mut e, [(g, ""), (a, "1"), (b, "2"), (c, "3")]);
        let copy = e.duplicate(g, false).unwrap();
        assert_eq!(e.show().cue(copy).unwrap().number, "");
        assert_eq!(inside(&e, copy), ["4", "5"]);
    }

    #[test]
    fn duplicating_a_group_renews_ids_and_inner_references() {
        let mut e = Editor::new(Show::default());
        let g = e.insert(0, group(GroupMode::Sequence));
        let a = e.insert_into(g, None, sound("a")).unwrap();
        let mut exit = Cue::new(CueKind::ExitLoop(ExitLoopCue {
            targets: Targets::Cues(vec![a]),
            exit: ExitLoop { mode: ExitMode::LoopEnd, ..Default::default() },
        }));
        exit.follow = Follow::new(FollowWhen::LoopExit { of: Some(a) });
        e.insert_into(g, None, exit).unwrap();
        let copy = e.duplicate(g, false).unwrap();
        let Some(CueKind::Group(c)) = e.show().cue(copy).map(|c| &c.kind) else { panic!() };
        let (new_a, exit) = (c.cues[0].id, &c.cues[1]);
        assert_ne!(new_a, a);
        let CueKind::ExitLoop(d) = &exit.kind else { panic!() };
        assert_eq!(d.targets, Targets::Cues(vec![new_a]), "points at the copy's sound, not the original");
        assert_eq!(exit.follow.when, FollowWhen::LoopExit { of: Some(new_a) });
        assert_eq!(e.show().cue(a).map(|c| c.title.as_str()), Some("a"), "original untouched");
        // Deleting the group removes what is inside.
        e.delete(&[copy]);
        assert!(e.show().cue(new_a).is_none());
    }

    fn sound_of(e: &Editor, id: CueId) -> &SoundCue {
        let Some(CueKind::Sound(s)) = e.show().cue(id).map(|c| &c.kind) else { panic!() };
        s
    }

    fn with_volume(e: &Editor, id: CueId, volume_db: f64) -> Cue {
        let mut c = e.show().cue(id).unwrap().clone();
        let CueKind::Sound(s) = &mut c.kind else { panic!() };
        s.volume_db = volume_db;
        c
    }

    #[test]
    fn linked_cues_share_all_but_their_instance_fields() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        let b = e.insert(1, sound("b"));
        let c = e.insert(2, sound("c"));
        let mut template = with_volume(&e, a, -6.0);
        template.color = Some("#5b4a8a".into());
        e.update(template);
        e.link(a, &[b]).unwrap();
        assert_eq!(sound_of(&e, b).file, "a.wav", "takes the source's settings");
        assert_eq!(sound_of(&e, b).volume_db, -6.0);
        assert_eq!(e.show().cue(b).unwrap().color, None, "the color belongs to the instance");

        let mut edit = with_volume(&e, b, -3.0);
        edit.title = "B".into();
        edit.color = Some("#8a4a4a".into());
        edit.notes = "auf Ansage".into();
        edit.hotkey = Some(crate::Chord::new("KeyX", "x"));
        edit.pre_wait = 2.0;
        e.update(edit);
        let first = e.show().cue(a).unwrap();
        assert_eq!(sound_of(&e, a).volume_db, -3.0);
        assert_eq!(first.pre_wait, 2.0);
        assert_eq!((first.title.as_str(), first.notes.as_str(), first.hotkey.as_ref()), ("a", "", None));
        assert_eq!(first.color.as_deref(), Some("#5b4a8a"));
        assert_eq!(sound_of(&e, c).volume_db, 0.0, "not linked");

        e.undo();
        assert_eq!((sound_of(&e, a).volume_db, sound_of(&e, b).volume_db), (-6.0, -6.0), "one undo step");
    }

    #[test]
    fn edits_through_change_reach_linked_cues() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        let b = e.insert(1, sound("b"));
        e.link(a, &[b]).unwrap();
        e.change(|s| {
            if let Some(Cue { kind: CueKind::Sound(sound), .. }) = s.cue_mut(b) {
                sound.file = "neu.wav".into();
            }
        });
        assert_eq!(sound_of(&e, a).file, "neu.wav");
    }

    #[test]
    fn update_keeps_the_link() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        let b = e.insert(1, sound("b"));
        e.link(a, &[b]).unwrap();
        let mut stale = with_volume(&e, a, -10.0);
        stale.link = None;
        e.update(stale);
        assert!(e.show().cue(a).unwrap().link.is_some());
        assert_eq!(sound_of(&e, b).volume_db, -10.0);
    }

    #[test]
    fn links_need_two_cues_of_one_type_and_no_groups() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        let w = e.insert(1, Cue::new(CueKind::Wait(crate::model::WaitCue { duration: 1.0 })));
        let g = e.insert(2, group(GroupMode::All));
        let g2 = e.insert(3, group(GroupMode::All));
        assert!(e.link(a, &[w]).is_err());
        assert!(e.link(g, &[g2]).is_err());
        assert!(e.link(a, &[a]).is_err());
        assert!(e.show().all().iter().all(|c| c.link.is_none()), "nothing linked");
    }

    #[test]
    fn linking_merges_links_and_unlinking_or_deleting_dissolves_single_ones() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        let b = e.insert(1, sound("b"));
        let c = e.insert(2, sound("c"));
        let d = e.insert(3, sound("d"));
        e.link(a, &[b]).unwrap();
        e.link(c, &[d]).unwrap();
        e.link(c, &[a]).unwrap();
        let link = e.show().cue(c).unwrap().link;
        assert!([a, b, d].iter().all(|id| e.show().cue(*id).unwrap().link == link), "one link");
        assert_eq!(sound_of(&e, b).file, "c.wav", "b came along");

        e.unlink(&[a]);
        assert_eq!(e.show().cue(a).unwrap().link, None);
        assert_eq!(sound_of(&e, a).file, "c.wav", "keeps its settings");
        e.delete(&[b, c]);
        assert_eq!(e.show().cue(d).unwrap().link, None, "alone, so no longer linked");
    }

    #[test]
    fn linked_duplicates_and_copies_of_groups() {
        let mut e = Editor::new(Show::default());
        let a = e.insert(0, sound("a"));
        let plain = e.duplicate(a, false).unwrap();
        assert_eq!(e.show().cue(plain).unwrap().link, None);
        let copy = e.duplicate(a, true).unwrap();
        assert_eq!(e.show().linked(a), [copy]);
        e.update(with_volume(&e, copy, -1.0));
        assert_eq!(sound_of(&e, a).volume_db, -1.0);

        let g = e.insert(0, group(GroupMode::All));
        let inner = e.insert_into(g, None, sound("x")).unwrap();
        e.link(a, &[inner]).unwrap();
        assert_eq!(sound_of(&e, inner).file, "a.wav", "cues inside groups link too");
        let g_copy = e.duplicate(g, true).unwrap();
        assert_eq!(e.show().cue(g_copy).unwrap().link, None, "groups do not link");
        let Some(CueKind::Group(gr)) = e.show().cue(g_copy).map(|c| &c.kind) else { panic!() };
        assert_eq!(gr.cues[0].link, None, "copies inside are no instances");
    }

    #[test]
    fn sync_repairs_loaded_links() {
        let link = Some(LinkId::new());
        let mut show = Show::default();
        for (n, kind) in [
            ("a", CueKind::Sound(SoundCue::new("a.wav"))),
            ("b", CueKind::Sound(SoundCue::new("b.wav"))),
            ("w", CueKind::Wait(crate::model::WaitCue { duration: 1.0 })),
            ("g", CueKind::Group(GroupCue::default())),
        ] {
            let mut c = Cue::new(kind);
            c.title = n.into();
            c.link = link;
            show.cues.push(c);
        }
        let repaired = show.sync_links(None);
        assert_eq!(repaired, [show.cues[1].id]);
        let CueKind::Sound(b) = &show.cues[1].kind else { panic!() };
        assert_eq!(b.file, "a.wav", "the first one wins");
        assert_eq!(show.cues[1].link, link);
        assert_eq!((show.cues[2].link, show.cues[3].link), (None, None), "other type, group");
    }
}
