//! Cues that are in no list: what the cue of a soundboard button and that of a trigger have in common, and those the
//! triggers of sound cues and playlists have of their own ([`CueStart::Own`]).
//!
//! Such a cue is one of the show's as any other: it is found by its id, plays files, runs and is checked
//! ([`Show::roots`]). What is done to a cue "with everything in it" means the cues of groups; the own cues of its
//! triggers are cues beside it, which only copies, ids and what puts a cue right take along ([`Cue::visit_mut`]).

use std::collections::{HashMap, HashSet};

use super::control::{AllKeyword, TargetMode, Targets, TriggerKeyword};
use super::cue::{Cue, CueKind};
use super::mark::{CueStart, MarkPlace, MarkTrigger};
use super::{CueId, Show, with_inner};
use crate::board::BoardButton;

/// Where an own cue belongs.
#[derive(Clone, Copy, Debug)]
pub struct OwnPlace<'a> {
    /// The cue with the trigger.
    pub of: &'a Cue,
    /// Where in it the trigger is.
    pub at: MarkPlace,
    pub trigger: &'a MarkTrigger,
}

impl Cue {
    /// Takes from it what only the cue list has: numbers, also those of the cues in it, passes and the next cue.
    pub(crate) fn leave_list(&mut self) {
        fn unnumbered(cue: &mut Cue) {
            cue.number.clear();
            if let CueKind::Group(group) = &mut cue.kind {
                group.cues.iter_mut().for_each(unnumbered);
            }
        }
        unnumbered(self);
        self.repeat = Default::default();
        self.follow = Default::default();
    }

    /// The targets of a control cue that is in no list and so has no entry before it: what would act on that one acts on
    /// everything that runs, and a start cue, which cannot start that, has its cues yet to be chosen.
    pub(crate) fn without_previous(&mut self) {
        let starts = self.kind.starts();
        if let Some(targets @ Targets::Previous(_)) = self.kind.targets_mut() {
            *targets = if starts { Targets::Cues(Vec::new()) } else { Targets::All(AllKeyword::All) };
        }
    }

    /// The targets of it and of the cues inside it, none of which a trigger has of its own: what would act on the cue with
    /// the trigger has its cues yet to be chosen. The own cues of their triggers keep it.
    fn without_trigger(&mut self) {
        if let Some(targets @ Targets::Trigger(_)) = self.kind.targets_mut() {
            *targets = Targets::Cues(Vec::new());
        }
        if let CueKind::Group(group) = &mut self.kind {
            group.cues.iter_mut().for_each(Cue::without_trigger);
        }
    }

    /// Makes the own cues of its triggers, also of those inside it, what they can be, however they came there: without
    /// what only the cue list has, keys, links with other cues and an entry before them: what would act on that one acts
    /// on the cue with the trigger (a start cue has its cues yet to be chosen). The triggers in them have no own cues,
    /// only links to the list's, and a scene marker is none at all; such a trigger has nothing to start then. Items of a
    /// playlist keep only triggers of their marks.
    pub fn settle_own_cues(&mut self) {
        self.visit_mut(&mut |cue| {
            if let CueKind::Playlist(list) = &mut cue.kind {
                list.items.iter_mut().for_each(|item| item.marks.retain(|mark| !mark.is_jump()));
            }
        });
        self.change_own_triggers(&mut |trigger| match &mut trigger.starts {
            Some(CueStart::Own(cue)) if cue.is_scene() => trigger.starts = None,
            Some(CueStart::Own(cue)) => cue.settle_as_own(),
            Some(CueStart::Link(_)) | None => {}
        });
    }

    fn settle_as_own(&mut self) {
        self.leave_list();
        if !self.kind.starts()
            && let Some(targets @ Targets::Previous(_)) = self.kind.targets_mut()
        {
            *targets = Targets::Trigger(TriggerKeyword::Trigger);
        }
        self.without_previous();
        self.change_own_triggers(&mut |trigger| {
            if trigger.own_cue().is_some() {
                trigger.starts = None;
            }
        });
        self.visit_mut(&mut |cue| (cue.hotkey, cue.midi_trigger, cue.link) = (None, None, None));
    }

    /// Does `change` to its triggers and to those of the cues inside it, not to those of their own cues.
    fn change_own_triggers(&mut self, change: &mut impl FnMut(&mut MarkTrigger)) {
        match &mut self.kind {
            CueKind::Group(group) => group.cues.iter_mut().for_each(|cue| cue.change_own_triggers(change)),
            kind => kind.triggers_mut().for_each(change),
        }
    }

    /// The own cues of its triggers and of those of the cues inside it.
    pub fn own_cues(&self) -> Vec<&Cue> {
        with_inner([self]).into_iter().flat_map(Cue::triggers).filter_map(|(_, own)| own.own_cue()).collect()
    }

    /// It, the cues inside it and the own cues of their triggers with what is in those.
    pub fn with_own(&self) -> Vec<&Cue> {
        with_inner(std::iter::once(self).chain(self.own_cues()))
    }

    /// [`Cue::own_cues`], to be changed.
    pub(crate) fn own_cues_mut(&mut self) -> Vec<&mut Cue> {
        self.owned_mut().into_iter().map(|(_, cue)| cue).collect()
    }

    /// The same, each with the id of the cue whose trigger has it.
    pub(super) fn owned_mut(&mut self) -> Vec<(CueId, &mut Cue)> {
        let id = self.id;
        match &mut self.kind {
            CueKind::Group(group) => group.cues.iter_mut().flat_map(Cue::owned_mut).collect(),
            kind => kind.triggers_mut().filter_map(MarkTrigger::own_cue_mut).map(|cue| (id, cue)).collect(),
        }
    }

    /// Does `visit` to it, to the cues inside it and to the own cues of their triggers with what is in those.
    pub fn visit_mut(&mut self, visit: &mut dyn FnMut(&mut Cue)) {
        visit(self);
        match &mut self.kind {
            CueKind::Group(group) => group.cues.iter_mut().for_each(|cue| cue.visit_mut(visit)),
            kind => {
                let own = kind.triggers_mut().filter_map(MarkTrigger::own_cue_mut);
                own.for_each(|cue| cue.visit_mut(visit));
            }
        }
    }

    /// Whether it is the same as `other` but for the ids of the two and of what is in them.
    pub(crate) fn is_like(&self, other: &Cue) -> bool {
        let mut other = other.clone();
        other.take_ids_of(self);
        *self == other
    }

    /// Takes the ids of `old`, whose place it takes, and gives the cues in a group those of their counterparts there:
    /// the ones that are alike, then the next of the same type. The others get new ones. References between them follow.
    fn take_ids_of(&mut self, old: &Cue) {
        let mut map = HashMap::new();
        self.take_ids(old, &mut map);
        self.remap_references(&map, &map, &HashMap::new());
    }

    /// [`Cue::take_ids_of`] but for the references: `map` gets the ids, its own to the new.
    pub(super) fn take_ids(&mut self, old: &Cue, map: &mut HashMap<CueId, CueId>) {
        map.insert(self.id, old.id);
        self.id = old.id;
        let CueKind::Group(group) = &mut self.kind else { return };
        let mut left: Vec<&Cue> =
            if let CueKind::Group(old) = &old.kind { old.cues.iter().collect() } else { vec![] };
        let alike = |cue: &Cue, old: &Cue| old.id == cue.id || Self { id: cue.id, ..old.clone() } == *cue;
        let same_type = |cue: &Cue, old: &Cue| cue.kind.type_name() == old.kind.type_name();
        let mut counterparts: Vec<Option<&Cue>> = vec![None; group.cues.len()];
        for fits in [&alike as &dyn Fn(&Cue, &Cue) -> bool, &same_type] {
            for (cue, counterpart) in group.cues.iter().zip(&mut counterparts) {
                if counterpart.is_none()
                    && let Some(at) = left.iter().position(|old| fits(cue, old))
                {
                    *counterpart = Some(left.remove(at));
                }
            }
        }
        for (cue, counterpart) in group.cues.iter_mut().zip(counterparts) {
            match counterpart {
                Some(old) => cue.take_ids(old, map),
                None => cue.assign_new_ids(map),
            }
        }
    }

    /// Has what refers to one of the cues `ids` in it, in what is inside it and in own cues of triggers refer to the one
    /// that is given for it.
    pub fn follow_ids(&mut self, ids: &HashMap<CueId, CueId>) {
        let none = HashMap::new();
        self.remap_references(ids, &none, &none);
    }

    /// Keeps the ids of its own cues when it has just taken the settings of the cue `from`, which it is linked with, in
    /// place of `old`: counterparts are those of the same trigger. What refers in `from` to that cue or its own cues
    /// refers here to this one and its own.
    pub(super) fn keep_own_ids(&mut self, old: &CueKind, from: CueId) {
        let before: Vec<&MarkTrigger> = old.triggers().map(|(_, trigger)| trigger).collect();
        let mut map = HashMap::from([(from, self.id)]);
        let mut own: Vec<&mut Cue> = Vec::new();
        for trigger in self.kind.triggers_mut() {
            let counterpart = before.iter().find(|old| old.id == trigger.id).and_then(|old| old.own_cue());
            let Some(cue) = trigger.own_cue_mut() else { continue };
            match counterpart {
                Some(old) => cue.take_ids(old, &mut map),
                None => cue.assign_new_ids(&mut map),
            }
            own.push(cue);
        }
        // Both ways, so that one that refers to the other instance still does so when it is taken back from there.
        let back: Vec<(CueId, CueId)> = map.iter().map(|(from, to)| (*to, *from)).collect();
        for (from, to) in back {
            map.entry(from).or_insert(to);
        }
        let none = HashMap::new();
        own.into_iter().for_each(|cue| cue.remap_references(&map, &none, &none));
    }
}

impl Show {
    /// The cues that can have triggers with own cues: those of the main list, then the buttons' own.
    pub fn hosts(&self) -> impl Iterator<Item = &Cue> {
        self.cues.iter().chain(self.board_cues())
    }

    pub(crate) fn hosts_mut(&mut self) -> impl Iterator<Item = &mut Cue> {
        let buttons = self.soundboard.iter_mut().flat_map(|page| &mut page.buttons);
        self.cues.iter_mut().chain(buttons.filter_map(BoardButton::own_cue_mut))
    }

    /// The own cues of all triggers.
    pub fn own_cues(&self) -> Vec<&Cue> {
        self.hosts().flat_map(Cue::own_cues).collect()
    }

    pub(crate) fn own_cues_mut(&mut self) -> Vec<&mut Cue> {
        self.hosts_mut().flat_map(Cue::own_cues_mut).collect()
    }

    /// The trigger whose own cue `id` is, or that has it in its group.
    pub fn own_place(&self, id: CueId) -> Option<OwnPlace<'_>> {
        with_inner(self.hosts()).into_iter().find_map(|of| {
            let mut triggers = of.triggers();
            let (at, trigger) = triggers.find(|(_, own)| own.own_cue().is_some_and(|cue| cue.holds(id)))?;
            Some(OwnPlace { of, at, trigger })
        })
    }

    /// The ways the control cue `cue`, as edited, can pick its targets where the show has it
    /// ([`CueKind::target_modes`]): one that a trigger has of its own, also in a group, can act on the cue with the
    /// trigger as well.
    pub fn target_modes(&self, cue: &Cue) -> Vec<TargetMode> {
        let alone = !self.is_in_list(cue.id) && self.is_root(cue.id);
        let mut modes = cue.kind.target_modes(alone);
        if self.own_place(cue.id).is_some() {
            modes.insert(0, TargetMode::Trigger);
        }
        modes
    }

    /// The cues that stand by themselves, in no group: the main list's, then the buttons' own and those of triggers.
    pub fn roots(&self) -> impl Iterator<Item = &Cue> {
        self.hosts().chain(std::iter::once_with(|| self.own_cues()).flatten())
    }

    /// Does `change` to each of [`Show::roots`]. (Those of triggers are inside others, so it cannot be a list of them.)
    pub fn change_roots(&mut self, mut change: impl FnMut(&mut Cue)) {
        self.hosts_mut().for_each(&mut change);
        self.own_cues_mut().into_iter().for_each(change);
    }

    pub fn is_root(&self, id: CueId) -> bool {
        self.roots().any(|cue| cue.id == id)
    }

    /// Whether it can have a hotkey and MIDI trigger: a cue outside groups that no trigger has of its own.
    pub fn takes_keys(&self, id: CueId) -> bool {
        self.hosts().any(|cue| cue.id == id)
    }

    /// [`Cue::settle_own_cues`] of every cue; one that no trigger has of its own names no cue with a trigger.
    pub(crate) fn settle_own_cues(&mut self) {
        self.hosts_mut().for_each(|cue| {
            cue.settle_own_cues();
            cue.without_trigger();
        });
    }

    /// Of the own cues of triggers and what is in them.
    pub(crate) fn own_ids(&self) -> HashSet<CueId> {
        with_inner(self.own_cues()).into_iter().map(|cue| cue.id).collect()
    }
}

#[cfg(test)]
mod tests;
