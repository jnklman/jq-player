//! The cue list's selection: view state of this window, not show state. One cue is *the* selected one (the inspector's,
//! where new cues go); Ctrl- and Shift-clicks add further cues of the main list. How it goes together with the playhead
//! is the machine's selection mode (`settings.selection_mode`): selecting may move the playhead, the playhead may move
//! the selection. The functions here change the selection and say which action to send (moving the playhead); the store
//! sends it.

use std::borrow::Borrow;

use jq_core::Action;
use jq_core::SelectionMode;
use jq_show::{Cue, CueId, CueKind, scene_start};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// The cue the inspector shows and new cues go after.
    pub selected: Option<CueId>,
    /// Further selected cues of the main list (Ctrl/Shift-click).
    pub marked: Vec<CueId>,
    /// The moving end of a Shift range, which runs from `selected` to here.
    pub range_end: Option<CueId>,
}

/// Where the selection moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    /// By so many cues (up when negative).
    By(i32),
    Start,
    End,
    /// To the first cue of the scene before or after.
    PrevScene,
    NextScene,
}

/// Selecting moves the playhead there.
fn playhead_follows(mode: SelectionMode) -> bool {
    matches!(mode, SelectionMode::PlayheadFollows | SelectionMode::Linked)
}

/// The playhead moves the selection.
pub fn selection_follows(mode: SelectionMode) -> bool {
    matches!(mode, SelectionMode::SelectionFollows | SelectionMode::Linked)
}

/// The selection keys move the playhead, which takes the selection along. Where the selection only follows the playhead,
/// they move the selection alone, until the playhead moves again.
pub fn keys_move_playhead(mode: SelectionMode) -> bool {
    mode == SelectionMode::Linked
}

fn is_scene(cue: &Cue) -> bool {
    matches!(cue.kind, CueKind::Scene(_))
}

impl Selection {
    /// Whether `id` is selected.
    pub fn contains(&self, id: CueId) -> bool {
        self.selected == Some(id) || self.marked.contains(&id)
    }

    /// The selected cues of the main list, in list order.
    pub fn ids<C: Borrow<Cue>>(&self, list: &[C]) -> Vec<CueId> {
        list.iter().map(|cue| cue.borrow().id).filter(|&id| self.contains(id)).collect()
    }

    /// Selects one cue (or none), ending a multi-selection; with the playhead following, it moves
    /// there.
    pub fn select(
        &mut self,
        id: Option<CueId>,
        mode: SelectionMode,
        playhead: Option<CueId>,
    ) -> Option<Action> {
        *self = Selection { selected: id, ..Selection::default() };
        let id = id.filter(|&id| playhead_follows(mode) && Some(id) != playhead)?;
        Some(Action::SetPlayhead(id))
    }

    /// Selects these cues; the first is the selected one.
    pub fn select_all(&mut self, ids: &[CueId]) {
        *self = Selection {
            selected: ids.first().copied(),
            marked: ids.iter().skip(1).copied().collect(),
            range_end: None,
        };
    }

    /// Adds the cue or takes it out (Ctrl-click); an added one becomes the selected one.
    pub fn toggle(&mut self, id: CueId) {
        self.range_end = None;
        if self.selected == Some(id) {
            self.selected = (!self.marked.is_empty()).then(|| self.marked.remove(0));
        } else if self.marked.contains(&id) {
            self.marked.retain(|&other| other != id);
        } else {
            if let Some(selected) = self.selected {
                self.marked.push(selected);
            }
            self.selected = Some(id);
        }
    }

    /// Selects the range from the selected cue to `to` (Shift-click, Shift+arrow); without a selection just `to`.
    pub fn extend<C: Borrow<Cue>>(
        &mut self,
        to: CueId,
        list: &[C],
        mode: SelectionMode,
        playhead: Option<CueId>,
    ) -> Option<Action> {
        let from = self.selected.and_then(|selected| list.iter().position(|cue| cue.borrow().id == selected));
        let at = list.iter().position(|cue| cue.borrow().id == to);
        let (Some(from), Some(at)) = (from, at) else {
            return self.select(Some(to), mode, playhead);
        };
        self.range_end = Some(to);
        let selected = self.selected;
        self.marked = list[from.min(at)..=from.max(at)]
            .iter()
            .map(|cue| cue.borrow().id)
            .filter(|&id| Some(id) != selected)
            .collect();
        None
    }

    /// Forgets selected cues that are gone (deleted, cut, undone), so no key acts on them.
    pub fn prune<C: Borrow<Cue>>(&mut self, list: &[C]) {
        let there = |id: &CueId| list.iter().any(|cue| cue.borrow().id == *id);
        let kept: Vec<CueId> = self.selected.iter().chain(&self.marked).copied().filter(there).collect();
        if kept.len() == self.marked.len() + usize::from(self.selected.is_some()) {
            return;
        }
        if self.range_end.is_some_and(|end| !there(&end)) {
            self.range_end = None;
        }
        self.selected = kept.first().copied();
        self.marked = kept.into_iter().skip(1).collect();
    }

    /// Moves the selection; without one, down goes to the first cue and up to the last. With `extend` the end of a
    /// range moves (Shift) and the selected cue stays. With selection and playhead linked the keys move the playhead
    /// instead, stepping over scene markers and disarmed cues. Returns the action to send and the cue to scroll to.
    pub fn move_by<C: Borrow<Cue>>(
        &mut self,
        to: Move,
        extend: bool,
        list: &[C],
        mode: SelectionMode,
        playhead: Option<CueId>,
    ) -> (Option<Action>, Option<CueId>) {
        if list.is_empty() {
            return (None, None);
        }
        let list: Vec<&Cue> = list.iter().map(Borrow::borrow).collect();
        let last = list.len() - 1;
        let from = if extend { self.range_end.or(self.selected) } else { self.selected };
        let at = from.and_then(|from| list.iter().position(|cue| cue.id == from));
        // The playhead passes over disarmed cues, the selection does not.
        let following = !extend && keys_move_playhead(mode);
        let stands = |cue: &Cue| if following { cue.is_playable() } else { !cue.is_scene() };
        let next = match to {
            Move::Start => 0,
            Move::End => last,
            Move::PrevScene | Move::NextScene => {
                match scene_start(&list, at, to == Move::NextScene, stands) {
                    Some(start) => start,
                    None => return (None, None),
                }
            }
            Move::By(by) => match at {
                None if by > 0 => 0,
                None => last,
                Some(at) => (at as i64 + i64::from(by)).clamp(0, last as i64) as usize,
            },
        };
        if following {
            let step: i64 = if to == Move::End || matches!(to, Move::By(by) if by < 0) { -1 } else { 1 };
            let playable = |i: i64| i >= 0 && (i as usize) < list.len() && stands(list[i as usize]);
            let walk = |step: i64| {
                let mut i = next as i64;
                while i >= 0 && (i as usize) < list.len() && !playable(i) {
                    i += step;
                }
                playable(i).then_some(i as usize)
            };
            let found = walk(step).or_else(|| walk(-step));
            return (found.map(|i| Action::SetPlayhead(list[i].id)), None);
        }
        let id = list[next].id;
        let action = if extend {
            self.extend(id, &list, mode, playhead)
        } else {
            self.select(Some(id), mode, playhead)
        };
        (action, Some(id))
    }

    /// Selects a scene marker with its cues, up to the next marker.
    pub fn select_scene<C: Borrow<Cue>>(&mut self, id: CueId, list: &[C]) {
        let Some(at) = list.iter().position(|cue| cue.borrow().id == id) else {
            return;
        };
        let end = list
            .iter()
            .skip(at + 1)
            .position(|cue| is_scene(cue.borrow()))
            .map_or(list.len(), |next| at + 1 + next);
        let ids: Vec<CueId> = list[at..end].iter().map(|cue| cue.borrow().id).collect();
        self.select_all(&ids);
    }
}

/// The cue with this number, for "Go to": written just so, else in upper or lower case; a scene marker only where no
/// cue has it.
pub fn numbered<C: Borrow<Cue>>(number: &str, list: &[C]) -> Option<CueId> {
    let wanted = number.trim();
    if wanted.is_empty() {
        return None;
    }
    let find = |scene: bool, is: &dyn Fn(&str) -> bool| {
        list.iter().map(Borrow::borrow).find(|cue| is_scene(cue) == scene && is(&cue.number))
    };
    let find = |scene: bool| {
        find(scene, &|number| number == wanted)
            .or_else(|| find(scene, &|number| jq_core::osc::same_number(number, wanted)))
    };
    find(false).or_else(|| find(true)).map(|cue| cue.id)
}

#[cfg(test)]
mod tests {
    use jq_show::{SceneCue, WaitCue};

    use super::*;

    fn cue(number: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        cue.number = number.into();
        cue
    }

    fn scene() -> Cue {
        Cue::new(CueKind::Scene(SceneCue::default()))
    }

    const SEPARATE: SelectionMode = SelectionMode::Separate;

    #[test]
    fn click_ctrl_click_and_shift_click() {
        let list = vec![cue("1"), cue("2"), cue("3"), cue("4")];
        let id = |i: usize| list[i].id;
        let mut selection = Selection::default();
        assert_eq!(selection.select(Some(id(1)), SEPARATE, None), None);
        selection.toggle(id(3));
        assert_eq!(selection.selected, Some(id(3)));
        assert_eq!(selection.ids(&list), [id(1), id(3)]);
        selection.toggle(id(3));
        assert_eq!((selection.selected, selection.ids(&list)), (Some(id(1)), vec![id(1)]));
        selection.extend(id(3), &list, SEPARATE, None);
        assert_eq!(selection.ids(&list), [id(1), id(2), id(3)]);
        assert_eq!(selection.selected, Some(id(1)), "the selected cue stays");
        // Shift+arrow moves the range's end.
        selection.move_by(Move::By(-3), true, &list, SEPARATE, None);
        assert_eq!(selection.ids(&list), [id(0), id(1)]);
        selection.prune(&list[1..]);
        assert_eq!(selection.ids(&list), [id(1)]);
    }

    #[test]
    fn the_playhead_follows_selecting() {
        let list = [cue("1"), cue("2")];
        let mut selection = Selection::default();
        let follows = SelectionMode::PlayheadFollows;
        assert_eq!(selection.select(Some(list[1].id), follows, None), Some(Action::SetPlayhead(list[1].id)));
        assert_eq!(selection.select(Some(list[1].id), follows, Some(list[1].id)), None, "already there");
    }

    #[test]
    fn arrows_move_the_selection_or_the_playhead_past_scenes() {
        let list = vec![scene(), cue("1"), cue("2"), scene(), cue("3")];
        let mut selection = Selection::default();
        let (action, reveal) = selection.move_by(Move::By(1), false, &list, SEPARATE, None);
        assert_eq!((action, reveal, selection.selected), (None, Some(list[0].id), Some(list[0].id)));
        selection.move_by(Move::NextScene, false, &list, SEPARATE, None);
        assert_eq!(selection.selected, Some(list[1].id));
        selection.move_by(Move::NextScene, false, &list, SEPARATE, None);
        assert_eq!(selection.selected, Some(list[4].id));
        selection.move_by(Move::PrevScene, false, &list, SEPARATE, None);
        assert_eq!(selection.selected, Some(list[1].id));
        selection.move_by(Move::End, false, &list, SEPARATE, None);
        assert_eq!(selection.selected, Some(list[4].id));
        // Linked with the playhead: the keys move it, never onto a marker.
        let linked = SelectionMode::Linked;
        let mut following = Selection { selected: Some(list[2].id), ..Selection::default() };
        let (action, _) = following.move_by(Move::By(1), false, &list, linked, None);
        assert_eq!(action, Some(Action::SetPlayhead(list[4].id)));
        let (action, _) = following.move_by(Move::Start, false, &list, linked, None);
        assert_eq!(action, Some(Action::SetPlayhead(list[1].id)));
    }

    #[test]
    fn the_keys_move_a_selection_that_only_follows_the_playhead() {
        let list = vec![cue("1"), scene(), cue("2")];
        let playhead = Some(list[0].id);
        let mode = SelectionMode::SelectionFollows;
        let mut selection = Selection { selected: playhead, ..Selection::default() };
        for at in [1, 2] {
            let moved = selection.move_by(Move::By(1), false, &list, mode, playhead);
            assert_eq!(moved, (None, Some(list[at].id)), "the playhead stays");
            assert_eq!(selection.selected, Some(list[at].id));
        }
    }

    #[test]
    fn the_playhead_steps_over_disarmed_cues_and_the_selection_does_not() {
        let mut list = vec![cue("1"), cue("2"), cue("3")];
        list[1].disarmed = true;
        let mut selection = Selection { selected: Some(list[0].id), ..Selection::default() };
        let (action, _) = selection.move_by(Move::By(1), false, &list, SelectionMode::Linked, None);
        assert_eq!(action, Some(Action::SetPlayhead(list[2].id)));
        let mut selection = Selection { selected: Some(list[0].id), ..Selection::default() };
        selection.move_by(Move::By(1), false, &list, SEPARATE, None);
        assert_eq!(selection.selected, Some(list[1].id));
    }

    #[test]
    fn numbers_and_scenes() {
        let mut list = vec![cue("1"), scene(), cue("2"), cue("a3"), scene()];
        list[1].number = "2".into();
        list[4].number = "4".into();
        assert_eq!(numbered(" 2 ", &list), Some(list[2].id), "the cue, not the marker");
        assert_eq!(numbered("A3", &list), Some(list[3].id));
        assert_eq!(numbered("4", &list), Some(list[4].id));
        assert_eq!(numbered("9", &list), None);
        assert_eq!(numbered("", &list), None);
        let mut selection = Selection::default();
        selection.select_scene(list[1].id, &list);
        assert_eq!(selection.ids(&list), [list[1].id, list[2].id, list[3].id]);
    }
}
