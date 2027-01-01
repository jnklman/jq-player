//! Finding cues and going through the list: the main list, what groups hold, the own cues of soundboard and triggers, scenes and links.

use std::collections::{HashMap, HashSet};

use super::control::Targets;
use super::cue::{Cue, CueKind, GroupMode};
use super::{CueId, LinkId, MAX_GROUP_DEPTH, NetDevice, Show, Stopwatch};

/// `cues` with each group's cues after the group, depth first.
pub fn with_inner<'a>(cues: impl IntoIterator<Item = &'a Cue>) -> Vec<&'a Cue> {
    fn walk<'a>(cues: impl IntoIterator<Item = &'a Cue>, out: &mut Vec<&'a Cue>) {
        for cue in cues {
            out.push(cue);
            if let CueKind::Group(group) = &cue.kind {
                walk(&group.cues, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(cues, &mut out);
    out
}

/// Whether all `cues` are armed, as toggling several makes them alike: disarmed if they are, otherwise armed. `None`
/// without one that can be (scene markers cannot).
pub fn all_armed<'a>(cues: impl IntoIterator<Item = &'a Cue>) -> Option<bool> {
    let mut cues = cues.into_iter().filter(|cue| !cue.is_scene()).peekable();
    cues.peek()?;
    Some(cues.all(|cue| !cue.disarmed))
}

impl Cue {
    /// The cue with `id` among it, the cues inside it and the own cues of their triggers.
    pub fn find(&self, id: CueId) -> Option<&Cue> {
        find([self], id).or_else(|| find_own([self], id))
    }
}

impl Show {
    /// Gives a cue whose id an earlier one has (copied by hand in the show
    /// file, or with a trigger by an edit) and everything inside it new ids: looked up by its id, only the
    /// first would ever be found. References from elsewhere mean the first. Of the own cues of triggers it is the one
    /// that belonged to the same cue in `before` that keeps its id.
    pub(crate) fn separate_ids(&mut self, before: Option<&Show>) {
        fn walk(c: &mut Cue, seen: &mut HashSet<CueId>) {
            if seen.contains(&c.id) {
                c.renew_ids();
            }
            seen.insert(c.id);
            if let CueKind::Group(g) = &mut c.kind {
                g.cues.iter_mut().for_each(|cue| walk(cue, seen));
            }
        }
        let mut seen = HashSet::new();
        let all = self.all();
        if all.iter().all(|cue| seen.insert(cue.id)) {
            return;
        }
        seen.clear();
        self.hosts_mut().for_each(|cue| walk(cue, &mut seen));
        let owners = |show: &Show| -> HashMap<CueId, CueId> {
            let hosts = with_inner(show.cues.iter().chain(show.board_cues()));
            let own = hosts.into_iter().flat_map(|of| of.triggers().map(|(_, trigger)| (of.id, trigger)));
            own.filter_map(|(of, trigger)| Some((of, trigger.own_cue()?)))
                .flat_map(|(of, cue)| with_inner([cue]).into_iter().map(move |cue| (cue.id, of)))
                .collect()
        };
        let was_of = before.map(owners).unwrap_or_default();
        for keeps in [true, false] {
            for (of, cue) in self.hosts_mut().flat_map(Cue::owned_mut) {
                if (was_of.get(&cue.id) == Some(&of)) == keeps {
                    walk(cue, &mut seen);
                }
            }
        }
    }

    /// The cue with `id`, also inside groups, on the soundboard and among the own cues of triggers.
    pub fn cue(&self, id: CueId) -> Option<&Cue> {
        // (Without making a list of the own cues, as cues are looked up all the time.)
        find(self.hosts(), id).or_else(|| find_own(self.hosts(), id))
    }

    pub fn cue_mut(&mut self, id: CueId) -> Option<&mut Cue> {
        // (Looked for first, as what was borrowed for looking cannot be let go again.)
        if find(self.cues.iter().chain(self.board_cues()), id).is_some() {
            return find_mut(self.hosts_mut(), id);
        }
        find_mut(self.own_cues_mut(), id)
    }

    /// Every cue, the soundboard's (after the list's), the own cues of triggers (at the end) and groups' cues included (each
    /// group before its cues).
    pub fn all(&self) -> Vec<&Cue> {
        with_inner(self.roots())
    }

    /// The cues that what others do when they start leaves alone ([`Cue::ignore_others`]), with everything in them, and
    /// timecode cues: nobody hears them, and the timecode of a whole show is not to end with its first song.
    pub fn ignoring_others(&self) -> HashSet<CueId> {
        let silent = |cue: &Cue| matches!(cue.kind, CueKind::Timecode(_));
        let ignoring = self.all().into_iter().filter(|cue| cue.ignore_others || silent(cue));
        with_inner(ignoring).into_iter().map(|cue| cue.id).collect()
    }

    /// Index in the top-level list (the playhead's list).
    pub fn index_of(&self, id: CueId) -> Option<usize> {
        self.cues.iter().position(|c| c.id == id)
    }

    /// Whether cue `id` is in the main list or in a group of it, not a button's or a trigger's own.
    pub fn is_in_list(&self, id: CueId) -> bool {
        siblings(&self.cues, id).is_some()
    }

    /// The list holding cue `id`: the show's or a group's; the own cue of a button or a trigger is alone.
    pub fn siblings(&self, id: CueId) -> Option<&[Cue]> {
        siblings(&self.cues, id)
            .or_else(|| self.roots().find_map(|cue| siblings(std::slice::from_ref(cue), id)))
    }

    /// The cues of the list `group` holds (`None`: the main list); none if it is no group (any more).
    pub fn list_of(&self, group: Option<CueId>) -> Option<&[Cue]> {
        let Some(group) = group else { return Some(&self.cues) };
        match &self.cue(group)?.kind {
            CueKind::Group(inner) => Some(&inner.cues),
            _ => None,
        }
    }

    /// [`Self::list_of`], to be changed.
    pub fn list_of_mut(&mut self, group: Option<CueId>) -> Option<&mut Vec<Cue>> {
        let Some(group) = group else { return Some(&mut self.cues) };
        match &mut self.cue_mut(group)?.kind {
            CueKind::Group(inner) => Some(&mut inner.cues),
            _ => None,
        }
    }

    /// [`Self::list_of`] and what the numbers in it begin with ([`Cue::number_prefix`]).
    pub fn numbered_list(&self, group: Option<CueId>) -> Option<(&[Cue], String)> {
        let prefix = group.and_then(|group| self.cue(group)).map(Cue::number_prefix).unwrap_or_default();
        Some((self.list_of(group)?, prefix))
    }

    /// The stopwatch with this id.
    pub fn stopwatch(&self, id: &str) -> Option<&Stopwatch> {
        self.stopwatches.iter().find(|watch| watch.id == id)
    }

    /// The network device with this id.
    pub fn device(&self, id: &str) -> Option<&NetDevice> {
        self.devices.iter().find(|device| device.id == id)
    }

    /// The group holding cue `id` (`None`: the main list) and where in it the cue is; none for the own cue of a button or
    /// a trigger.
    pub fn place_of(&self, id: CueId) -> Option<(Option<CueId>, usize)> {
        let group = self.parent(id).map(|group| group.id);
        let at = self.list_of(group)?.iter().position(|cue| cue.id == id)?;
        Some((group, at))
    }

    /// The list holding cue `id`, to be changed; none for the own cue of a button or a trigger.
    pub(crate) fn siblings_mut(&mut self, id: CueId) -> Option<&mut Vec<Cue>> {
        let (group, _) = self.place_of(id)?;
        self.list_of_mut(group)
    }

    /// The cue that `follow` starts after `id`: its next sibling, past
    /// scene markers. Children of a group that starts all at once do not chain.
    pub fn next_after(&self, id: CueId) -> Option<CueId> {
        if let Some(group) = self.parent(id)
            && let CueKind::Group(g) = &group.kind
            && g.mode == GroupMode::All
        {
            return None;
        }
        let list = self.siblings(id)?;
        let i = list.iter().position(|c| c.id == id)?;
        list[i + 1..].iter().find(|c| !c.is_scene()).map(|c| c.id)
    }

    /// Index of the first top-level cue from `index` on that the playhead
    /// can stand on (scene markers and disarmed cues are passed over).
    pub fn playable_from(&self, index: usize) -> Option<usize> {
        self.cues.iter().skip(index).position(Cue::is_playable).map(|i| i + index)
    }

    /// The nearest previous sibling that can receive control-cue changes.
    pub fn previous_control_target_before(&self, id: CueId) -> Option<CueId> {
        let list = self.siblings(id)?;
        let i = list.iter().position(|c| c.id == id)?;
        list[..i].iter().rev().find(|cue| cue.accepts_control_changes()).map(|cue| cue.id)
    }

    /// The cues the targets of control cue `id` name: the chosen ones (also
    /// deleted ones), or the nearest one before it that it can act on (a fade
    /// cue in between is passed over), or the one whose trigger has it; none for "all", a bus, its fader or its effects.
    pub fn chosen_targets(&self, id: CueId, targets: &Targets) -> Vec<CueId> {
        match targets {
            Targets::Cues(ids) => ids.clone(),
            Targets::Previous(_) => self.previous_control_target_before(id).into_iter().collect(),
            Targets::Trigger(_) => self.own_place(id).map(|place| place.of.id).into_iter().collect(),
            Targets::All(_) | Targets::Bus { .. } | Targets::BusFader { .. } | Targets::BusEffects { .. } => {
                Vec::new()
            }
        }
    }

    /// The groups holding cue `id`, the outermost first: none in the main list or as the own cue of a button
    /// or a trigger.
    pub fn groups_around(&self, id: CueId) -> Vec<CueId> {
        let mut around: Vec<CueId> = std::iter::successors(self.parent(id), |group| self.parent(group.id))
            .map(|group| group.id)
            .collect();
        around.reverse();
        around
    }

    /// Whether the cues `ids` can be put into a group of their own where they are: all of one list, the main list or a
    /// group's, without a scene marker and without groups nesting deeper than [`MAX_GROUP_DEPTH`] then.
    pub fn can_group(&self, ids: &[CueId]) -> bool {
        // Not the own cue of a button or a trigger, which is in no list.
        let place = ids.first().and_then(|&first| self.place_of(first));
        let Some((group, list)) = place.and_then(|(group, _)| Some((group, self.list_of(group)?))) else {
            return false;
        };
        let picked: Vec<&Cue> = list.iter().filter(|cue| ids.contains(&cue.id)).collect();
        let levels = picked.iter().map(|cue| cue.group_levels()).max().unwrap_or(0);
        let around = group.map_or(0, |group| self.groups_around(group).len() + 1);
        ids.iter().all(|id| picked.iter().any(|cue| cue.id == *id))
            && !picked.iter().any(|cue| cue.is_scene())
            && around + 1 + levels <= MAX_GROUP_DEPTH
    }

    /// Whether `cues` fit into the group `group` (the main list for `None`) without groups nesting deeper than
    /// [`MAX_GROUP_DEPTH`].
    pub fn fits_in<'a>(&self, group: Option<CueId>, cues: impl IntoIterator<Item = &'a Cue>) -> bool {
        let around = group.map_or(0, |group| self.groups_around(group).len() + 1);
        cues.into_iter().all(|cue| around + cue.group_levels() <= MAX_GROUP_DEPTH)
    }

    /// The cue in no group that `id` is or is in.
    pub fn root_of(&self, id: CueId) -> CueId {
        self.groups_around(id).first().copied().unwrap_or(id)
    }

    /// `ids` without the cues in a group among them, which go with it.
    pub fn outermost(&self, mut ids: Vec<CueId>) -> Vec<CueId> {
        let inside: HashSet<CueId> =
            ids.iter().filter_map(|id| self.cue(*id)).flat_map(Cue::descendants).collect();
        ids.retain(|id| !inside.contains(id));
        ids
    }

    /// The group directly containing `id`.
    pub fn parent(&self, id: CueId) -> Option<&Cue> {
        fn walk<'a>(cues: impl IntoIterator<Item = &'a Cue>, id: CueId) -> Option<&'a Cue> {
            cues.into_iter().find_map(|c| match &c.kind {
                CueKind::Group(g) if g.cues.iter().any(|k| k.id == id) => Some(c),
                CueKind::Group(g) => walk(&g.cues, id),
                _ => None,
            })
        }
        walk(self.roots(), id)
    }

    /// The other cues linked with `id`, in list order.
    pub fn linked(&self, id: CueId) -> Vec<CueId> {
        let Some(link) = self.cue(id).and_then(|c| c.link) else { return Vec::new() };
        self.all().into_iter().filter(|c| c.link == Some(link) && c.id != id).map(|c| c.id).collect()
    }

    /// Copies the shared part of cue `id` to every cue linked with it; an own cue of a trigger is shared with its trigger.
    pub fn spread_link(&mut self, id: CueId) {
        let id = self.own_place(id).map_or(id, |place| place.of.id);
        let Some(source) = self.cue(id).cloned() else { return };
        for other in self.linked(id) {
            if let Some(c) = self.cue_mut(other) {
                c.copy_shared(&source);
            }
        }
    }

    /// Makes linked cues consistent after an edit from `before` (or after
    /// loading, `None`). Per link the source is the first cue, in list
    /// order, whose shared part changed since `before`, else the first one
    /// that existed before, else the first one; the others take its shared
    /// part, by way of the first cue: what own cues of triggers refer to in an instance is not the same for each
    /// ([`Cue::copy_shared`]), and is what it is as seen from there. Groups, cues of another type than the source and links left
    /// with a single cue lose the link. Returns the cues that were changed.
    pub fn sync_links(&mut self, before: Option<&Show>) -> Vec<CueId> {
        let all = self.all();
        if all.iter().all(|c| c.link.is_none()) {
            return Vec::new();
        }
        let old: HashMap<CueId, &Cue> =
            before.map(|b| b.all().into_iter().map(|c| (c.id, c)).collect()).unwrap_or_default();
        let mut links: Vec<(LinkId, Vec<&Cue>)> = Vec::new();
        for c in all.into_iter().filter(|c| c.link.is_some()) {
            match links.iter_mut().find(|(l, _)| Some(*l) == c.link) {
                Some((_, members)) => members.push(c),
                None => links.push((c.link.unwrap_or_default(), vec![c])),
            }
        }
        // (cue, source to copy from; None = drop the link)
        let mut plan: Vec<(CueId, Option<Cue>)> = Vec::new();
        for (_, members) in links {
            let linkable: Vec<&Cue> = members.iter().copied().filter(|c| c.can_link()).collect();
            let changed = |c: &&Cue| old.get(&c.id).is_some_and(|o| !o.shares_with(c));
            let source = linkable
                .iter()
                .find(|c| changed(c))
                .or_else(|| linkable.iter().find(|c| old.contains_key(&c.id)))
                .or(linkable.first())
                .copied();
            let same_type: Vec<&Cue> = match source {
                Some(s) => {
                    linkable.iter().copied().filter(|c| c.kind.type_name() == s.kind.type_name()).collect()
                }
                None => Vec::new(),
            };
            let first = same_type.first().zip(source).map(|(first, source)| {
                let mut first = (*first).clone();
                first.copy_shared(source);
                first
            });
            for c in &members {
                if same_type.len() < 2 || !same_type.iter().any(|k| k.id == c.id) {
                    plan.push((c.id, None));
                } else if let Some(first) = first.as_ref().filter(|first| !c.shares_with(first)) {
                    plan.push((c.id, Some(first.clone())));
                }
            }
        }
        let mut changed = Vec::new();
        for (id, source) in plan {
            let Some(c) = self.cue_mut(id) else { continue };
            match source {
                Some(s) => {
                    c.copy_shared(&s);
                    changed.push(id);
                }
                None => c.link = None,
            }
        }
        changed
    }
}

/// Where a move by scenes from `at` in `list` lands: the first cue of a scene (the cues before the first marker count
/// as one) of those that `stands` says the move can stand on; a scene with none of them is passed over. Back (`forward`
/// false) to the start of `at`'s scene, or of the one before if `at` is there already; forward to the start of the next
/// scene, past the last one's start to the last cue. Without `at`, forward goes to the first scene and back to the
/// last. `None` if `list` has no cue to stand on.
pub fn scene_start<C: std::borrow::Borrow<Cue>>(
    list: &[C],
    at: Option<usize>,
    forward: bool,
    stands: impl Fn(&Cue) -> bool,
) -> Option<usize> {
    let (mut playable, mut starts) = (Vec::new(), Vec::new());
    let mut begins = true;
    for (i, cue) in list.iter().enumerate() {
        let cue = cue.borrow();
        if cue.is_scene() {
            begins = true;
        } else if stands(cue) {
            playable.push(i);
            if std::mem::take(&mut begins) {
                starts.push(i);
            }
        }
    }
    let first = *starts.first()?;
    Some(if forward {
        let after = |i: usize| at.is_none_or(|at| i > at);
        match starts.iter().copied().find(|&i| after(i)) {
            Some(next) => next,
            None => *playable.last().unwrap_or(&first),
        }
    } else {
        let before = at.unwrap_or(list.len());
        starts.iter().rev().copied().find(|&i| i < before).unwrap_or(first)
    })
}

fn find<'a>(cues: impl IntoIterator<Item = &'a Cue>, id: CueId) -> Option<&'a Cue> {
    cues.into_iter().find_map(|c| match &c.kind {
        _ if c.id == id => Some(c),
        CueKind::Group(g) => find(&g.cues, id),
        _ => None,
    })
}

/// Among the own cues of the triggers of `cues`.
fn find_own<'a>(cues: impl IntoIterator<Item = &'a Cue>, id: CueId) -> Option<&'a Cue> {
    cues.into_iter().find_map(|c| match &c.kind {
        CueKind::Group(g) => find_own(&g.cues, id),
        _ => c.triggers().find_map(|(_, trigger)| find(trigger.own_cue(), id)),
    })
}

fn find_mut<'a>(cues: impl IntoIterator<Item = &'a mut Cue>, id: CueId) -> Option<&'a mut Cue> {
    for c in cues {
        if c.id == id {
            return Some(c);
        }
        if let CueKind::Group(g) = &mut c.kind
            && let Some(found) = find_mut(&mut g.cues, id)
        {
            return Some(found);
        }
    }
    None
}

fn siblings(cues: &[Cue], id: CueId) -> Option<&[Cue]> {
    if cues.iter().any(|c| c.id == id) {
        return Some(cues);
    }
    cues.iter().find_map(|c| match &c.kind {
        CueKind::Group(g) => siblings(&g.cues, id),
        _ => None,
    })
}
