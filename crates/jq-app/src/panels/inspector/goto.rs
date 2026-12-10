//! Target and jump of a go-to cue.

use gpui_kit::prelude::*;
use gpui_kit::{App, SharedString, Window};
use jq_show::{Cue, CueId, CueKind, GoToCue};

use super::rows::{FieldGroup, FieldRow, Rows, toggle_row, warning};
use crate::cue::cue_label;
use crate::i18n::t;
use crate::model::ShowModel;
use crate::widgets::{Choice, Toggle, hint, select};

/// A cue as pickers name it: "number · title", without a number only the title.
pub fn cue_name(cue: &Cue) -> String {
    if cue.number.is_empty() { cue_label(cue) } else { format!("{} \u{b7} {}", cue.number, cue.title) }
}

/// The cues of the main list that are `wanted`, as a picker's choices.
pub fn cue_choices(show: &ShowModel, wanted: impl Fn(&Cue) -> bool) -> Vec<Choice<CueId>> {
    let cues = show.cues().iter().filter(|cue| wanted(cue));
    cues.map(|cue| Choice::new(cue.id, cue_name(cue))).collect()
}

/// The choices of a go-to cue's target: none, every top-level cue but the go-to itself (a group as a
/// whole), and a target that is no longer valid under what became of it (inside a group, or gone).
pub fn target_choices(show: &ShowModel, cue: &Cue, target: Option<CueId>) -> Vec<Choice<Option<CueId>>> {
    let mut choices: Vec<Choice<Option<CueId>>> = [Choice::new(None, t!("goto_fields.no_target"))]
        .into_iter()
        .chain(
            cue_choices(show, |other| other.id != cue.id)
                .into_iter()
                .map(|choice| Choice::new(Some(choice.value), choice.label)),
        )
        .collect();
    if let Some(target) = target
        && !choices.iter().any(|choice| choice.value == Some(target))
    {
        let label = match show.cue(target) {
            Some(nested) => t!("goto_fields.in_group", number = nested.number),
            None => t!("goto_fields.target_missing"),
        };
        choices.push(Choice::new(Some(target), label));
    }
    choices
}

/// The go-to's group with its target `choices` ([`target_choices`]); `target_missing` from its `CueInfo`.
pub fn goto_fields(
    goto: &GoToCue,
    choices: Vec<Choice<Option<CueId>>>,
    rows: &Rows,
    target_missing: bool,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let label: SharedString = t!("goto_fields.target_cue").into();
    let target = select(
        "select-goto-target",
        choices,
        &goto.target,
        rows.locked,
        label.clone(),
        rows.setter.write(|cue, target: &Option<CueId>| {
            if let CueKind::GoTo(goto) = &mut cue.kind {
                goto.target = *target;
            }
        }),
    );
    let items = vec![
        Toggle { value: false, label: t!("goto_fields.select_only").into() },
        Toggle { value: true, label: t!("goto_fields.select_start").into() },
    ];
    let then = toggle_row(
        rows,
        "goto-start",
        t!("goto_fields.then").into(),
        t!("effect.jump").into(),
        items,
        Some(goto.start),
        rows.setter.write(|cue, start: &bool| {
            if let CueKind::GoTo(goto) = &mut cue.kind {
                goto.start = *start;
            }
        }),
        window,
        cx,
    );
    let means = if goto.start { t!("goto_fields.like_go") } else { t!("goto_fields.playhead_on_target") };
    FieldGroup::new(t!("inspector.tab.goto"))
        .row(
            FieldRow::new(label)
                .field("target")
                .child(target)
                .children(target_missing.then(|| warning(t!("goto_fields.target_gone")))),
        )
        .row(then.child(hint(means)))
}

#[cfg(test)]
mod tests {
    use jq_show::{GroupCue, WaitCue};

    use super::*;
    use crate::model::View;

    fn wait(number: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        cue.number = number.into();
        cue
    }

    #[test]
    fn targets_are_the_other_top_level_cues() {
        let goto = Cue::new(CueKind::GoTo(GoToCue::default()));
        let inner = wait("5");
        let mut group = Cue::new(CueKind::Group(GroupCue::default()));
        group.number = "4".into();
        if let CueKind::Group(cues) = &mut group.kind {
            cues.cues.push(inner.clone());
        }
        let mut view = View::default();
        view.show.cues = vec![wait("1"), goto.clone(), group];
        let show = ShowModel::new(view);
        let labels = |target| {
            target_choices(&show, &goto, target)
                .into_iter()
                .map(|choice| choice.label.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(labels(None), [t!("goto_fields.no_target"), "1 · ".into(), "4 · ".into()]);
        // A target inside a group, or gone, stays a choice under what became of it.
        assert_eq!(labels(Some(inner.id)).last().unwrap(), &t!("goto_fields.in_group", number = "5"));
        assert_eq!(labels(Some(CueId::new())).last().unwrap(), &t!("goto_fields.target_missing"));
    }
}
