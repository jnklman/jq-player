//! Choosing a cue of the list, for whatever starts one: a soundboard button, a trigger.

use gpui_kit::{App, ElementId, SharedString, Window};
use jq_show::{Cue, CueId, MarkTrigger};

use crate::cue::{own_title, picker_name};
use crate::i18n::t;
use crate::model::ShowModel;
use crate::triggers;
use crate::widgets::{Choice, MenuTrigger, select_or};

/// The cues of the main list that are `wanted`, as a picker's choices.
pub fn cue_choices(show: &ShowModel, wanted: impl Fn(&Cue) -> bool) -> Vec<Choice<CueId>> {
    let cues = show.cues().iter().filter(|cue| wanted(cue));
    cues.map(|cue| Choice::new(cue.id, picker_name(cue))).collect()
}

/// The choices for what starts `cue`: the cues of the main list but scene markers and those `without`, and `cue` itself
/// where it is none of them (inside a group, or deleted).
fn start_choices(show: &ShowModel, cue: Option<CueId>, without: impl Fn(&Cue) -> bool) -> Vec<Choice<CueId>> {
    let mut choices = cue_choices(show, |cue| !cue.is_scene() && !without(cue));
    if let Some(cue) = cue.filter(|cue| choices.iter().all(|choice| choice.value != *cue)) {
        let label = show.cue(cue).map_or_else(|| t!("board.cue_deleted"), picker_name);
        choices.insert(0, Choice::new(cue, label));
    }
    choices
}

/// A select of the cue that something starts (`None`: still to be chosen); `without` are cues it does not offer.
pub fn start_select(
    id: impl Into<ElementId>,
    show: &ShowModel,
    cue: Option<CueId>,
    without: impl Fn(&Cue) -> bool,
    disabled: bool,
    name: impl Into<SharedString>,
    on_change: impl Fn(CueId, &mut Window, &mut App) + 'static,
) -> MenuTrigger {
    let choices = start_choices(show, cue, without);
    select_or(id, choices, cue.as_ref(), t!("board.choose_cue").into(), disabled, name, on_change)
}

/// The choices for what `trigger` starts, a cue of its own first, and the chosen one.
fn trigger_choices(
    show: &ShowModel,
    trigger: &MarkTrigger,
    without: impl Fn(&Cue) -> bool,
) -> (Vec<Choice<CueId>>, Option<CueId>) {
    let linked = triggers::linked(trigger);
    let mut choices = start_choices(show, linked, without);
    let own = trigger.own_cue();
    if let Some(own) = own {
        choices.insert(0, Choice::new(own.id, t!("own_cue.choice", title = own_title(own))));
    }
    (choices, own.map(|own| own.id).or(linked))
}

/// A [`start_select`] for a trigger, which can have a cue of its own: another one chosen takes its place.
pub fn trigger_select(
    id: impl Into<ElementId>,
    show: &ShowModel,
    trigger: &MarkTrigger,
    without: impl Fn(&Cue) -> bool,
    disabled: bool,
    name: impl Into<SharedString>,
    on_change: impl Fn(CueId, &mut Window, &mut App) + 'static,
) -> MenuTrigger {
    let (choices, chosen) = trigger_choices(show, trigger, without);
    let choose = move |cue: CueId, window: &mut Window, cx: &mut App| {
        if Some(cue) != chosen {
            on_change(cue, window, cx);
        }
    };
    select_or(id, choices, chosen.as_ref(), t!("board.choose_cue").into(), disabled, name, choose)
}

#[cfg(test)]
mod tests {
    use jq_show::{CueKind, CueStart, GroupCue, SceneCue, Show, WaitCue};

    use super::*;
    use crate::model::View;

    fn wait(number: &str) -> Cue {
        let cue = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        Cue { number: number.into(), title: "Rain".into(), ..cue }
    }

    #[test]
    fn an_own_cue_is_chosen_before_those_of_the_list() {
        let (listed, own) = (wait("1"), wait(""));
        let show = Show { cues: vec![listed.clone()], ..Show::default() };
        let show = ShowModel::new(View { show, ..View::default() });
        let ids = |starts| {
            let trigger = MarkTrigger { starts, ..MarkTrigger::default() };
            let (choices, chosen) = trigger_choices(&show, &trigger, |_| false);
            (choices.into_iter().map(|choice| choice.value).collect::<Vec<_>>(), chosen)
        };
        assert_eq!(ids(None), (vec![listed.id], None));
        assert_eq!(ids(Some(CueStart::Link(listed.id))), (vec![listed.id], Some(listed.id)));
        let id = own.id;
        assert_eq!(ids(Some(CueStart::Own(Box::new(own)))), (vec![id, listed.id], Some(id)));
    }

    #[test]
    fn a_cue_that_is_not_offered_keeps_its_name() {
        let (own, other, inside) = (wait("1"), wait("2"), wait("3.1"));
        let ids = [own.id, other.id, inside.id];
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inside], ..GroupCue::default() }));
        let scene = Cue::new(CueKind::Scene(SceneCue::default()));
        let group_id = group.id;
        let show = Show { cues: vec![own, scene, other, group], ..Show::default() };
        let show = ShowModel::new(View { show, ..View::default() });
        let choices = |cue| start_choices(&show, cue, |cue| cue.id == ids[0]);
        let values = |cue| -> Vec<CueId> {
            choices(cue).into_iter().map(|choice: Choice<CueId>| choice.value).collect()
        };
        assert_eq!(values(None), [ids[1], group_id]);
        assert_eq!(values(Some(ids[1])), [ids[1], group_id]);
        assert_eq!(values(Some(ids[2])), [ids[2], ids[1], group_id]);
        assert_eq!(choices(Some(ids[2]))[0].label.as_ref(), "3.1 · Rain");
        assert_eq!(choices(Some(CueId::new()))[0].label.as_ref(), t!("board.cue_deleted"));
    }
}
