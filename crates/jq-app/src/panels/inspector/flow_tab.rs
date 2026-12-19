//! The "Flow" tab: pre-wait, when the next cue starts, and how many GOs the playhead stays on the cue.

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, SharedString, Window, div};
use jq_show::{AdvanceAt, Cue, CueId, CueKind, Repeat, SecondTrigger, Targets};

use super::edit::{CueEdit, Patch, Shared, patch};
use super::goto::cue_name;
use super::rows::{
    FieldGroup, FieldRow, NumberRow, Rows, count_row, number_field, number_row, switch_row, warning,
};
use crate::control::previous_of;
use crate::cue::{AdvanceKind, advance_at, advance_points, effective_at, loop_cues, shown_point};
use crate::i18n::t;
use crate::model::{CueInfo, ShowModel};
use crate::options::repeat_options;
use crate::store::Store;
use crate::theme::space;
use crate::widgets::{Choice, NumberSpec, hint, select_or, with_missing};

/// Changes the advance point of every edited cue with `at`.
fn set_at(at: impl Fn(&Cue) -> AdvanceAt + 'static) -> Patch {
    patch(move |cue| cue.advance.at = at(cue))
}

/// The seconds of an advance point that has some.
fn secs_of(at: AdvanceAt) -> Option<f64> {
    match at {
        AdvanceAt::After { secs } | AdvanceAt::BeforeEnd { secs } | AdvanceAt::AfterEnd { secs } => {
            Some(secs)
        }
        _ => None,
    }
}

/// The tab's groups; `info` is the one cue's (none for several).
pub fn flow_tab(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    info: Option<&CueInfo>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldGroup> {
    let pre_wait = NumberRow {
        unit: Some("s".into()),
        min: Some(0.0),
        ..NumberRow::new("pre_wait", t!("check.field.pre_wait"))
    };
    let pre_wait = number_row(
        rows,
        pre_wait,
        edit.value(|cue| Some(cue.pre_wait)),
        |cue, secs| {
            if let Some(secs) = secs {
                cue.pre_wait = secs;
            }
        },
        window,
        cx,
    );
    let mut groups = vec![FieldGroup::new(t!("type.start")).row(pre_wait)];

    // Nothing follows on the soundboard: a button's own cue starts and ends by itself.
    let buttons = edit.single().is_some_and(|cue| {
        let show = store.read(cx).show.as_ref();
        show.is_some_and(|show| show.position(cue.id).is_none() && show.is_root(cue.id))
    });
    if buttons {
        return groups;
    }
    let (exits, top_level) = match store.read(cx).show.as_ref() {
        Some(show) => {
            (exit_choices(show, edit.single()), edit.cues().iter().all(|cue| show.position(cue.id).is_some()))
        }
        None => (Vec::new(), false),
    };
    groups.push(then_group(edit, rows, info, exits, window, cx));
    if top_level {
        groups.push(
            FieldGroup::new(t!("actions.group.playhead")).row(repeat_row(edit, rows, info, window, cx)),
        );
    }
    groups
}

/// The sound cues a loop exit cue's next cue can wait for, as `(id, "number · title")`.
fn exit_choices(show: &ShowModel, single: Option<&Cue>) -> Vec<(CueId, String)> {
    let Some(cue) = single else {
        return Vec::new();
    };
    let CueKind::ExitLoop(exit) = &cue.kind else {
        return Vec::new();
    };
    let found: Vec<&Cue> = match &exit.targets {
        Targets::Cues(ids) => ids.iter().flat_map(|&id| loop_cues(show.cue(id))).collect(),
        Targets::Previous(_) => loop_cues(previous_of(show, cue)),
        _ => Vec::new(),
    };
    found.into_iter().map(|exit| (exit.id, cue_name(exit))).collect()
}

/// "Then": whether the next cue starts by itself, at which point (with its seconds), and for a loop exit cue which
/// exit it waits for.
fn then_group(
    edit: &CueEdit,
    rows: &Rows,
    info: Option<&CueInfo>,
    exits: Vec<(CueId, String)>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let cues = edit.cues();
    let start_next = edit.value(|cue| cue.advance.start_next);
    let on = start_next == Shared::Same(true);
    let follow = switch_row(
        rows,
        "next",
        t!("flow.follow_cue"),
        t!("flow.start_next"),
        start_next,
        rows.setter.write(|cue, start_next: &bool| cue.advance.start_next = *start_next),
        window,
        cx,
    )
    .own(true)
    .field("next");
    let group = FieldGroup::new(t!("flow.then")).row(follow);
    if !on {
        return group;
    }

    // The points every cue offers, in the first one's order.
    let points: Vec<AdvanceKind> = cues.first().map(advance_points).unwrap_or_default();
    let points: Vec<AdvanceKind> =
        points.into_iter().filter(|kind| cues.iter().all(|cue| advance_points(cue).contains(kind))).collect();
    let kind = edit.value(|cue| AdvanceKind::of(shown_point(cue))).shown();
    let secs = edit.value(|cue| secs_of(shown_point(cue))).shown().flatten();
    let label: SharedString = t!("flow.point").into();
    let choices = points.iter().map(|&point| Choice::new(point, point.label())).collect();
    let point = select_or(
        "select-advance",
        choices,
        kind.as_ref(),
        t!("field.mixed").into(),
        rows.locked,
        label.clone(),
        {
            let setter = rows.setter.clone();
            move |next: AdvanceKind, _: &mut Window, cx: &mut App| {
                setter.set(set_at(move |cue| advance_at(next, cue.advance.at)), false, cx)
            }
        },
    );
    // The name of the seconds' field and, where the choice does not say it, what they count from.
    let timed = match kind {
        Some(AdvanceKind::After) => Some((t!("flow.secs_after_start"), Some(t!("flow.after_start")))),
        Some(AdvanceKind::BeforeEnd) => Some((t!("flow.secs_before_end"), None)),
        Some(AdvanceKind::AfterEnd) => Some((t!("flow.secs_after_end"), None)),
        _ => None,
    };
    let (name, explain) = timed.unzip();
    let seconds = name.map(|name| {
        let field = number_field("advance-secs", name.into(), window, cx);
        let spec =
            NumberSpec { min: Some(0.0), max: None, step: 0.1, integer: false, optional: secs.is_none() };
        let placeholder: SharedString =
            if secs.is_none() { t!("field.mixed").into() } else { SharedString::default() };
        let setter = rows.setter.clone();
        field.update(cx, |field, cx| {
            field.on_change(move |value, _, cx| {
                if let Some(secs) = value {
                    setter.set(
                        set_at(move |cue| match cue.advance.at {
                            AdvanceAt::After { .. } => AdvanceAt::After { secs },
                            AdvanceAt::BeforeEnd { .. } => AdvanceAt::BeforeEnd { secs },
                            AdvanceAt::AfterEnd { .. } => AdvanceAt::AfterEnd { secs },
                            at => at,
                        }),
                        false,
                        cx,
                    )
                }
            });
            field.configure(spec, Some("s".into()), placeholder, window, cx);
            field.show(secs, rows.locked, window, cx);
        });
        div().w(space(28.0)).child(field)
    });
    let line = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space(2.0))
        .child(div().min_w(space(44.0)).flex_grow(1.0).child(point))
        .children(seconds);
    let explain = explain.flatten().map(hint);
    // A point the cue type reads otherwise (after the fade-in without one).
    let read_as = edit.single().filter(|cue| cue.advance.start_next).and_then(|cue| {
        let effective = AdvanceKind::of(effective_at(cue));
        (effective != AdvanceKind::of(shown_point(cue)))
            .then(|| hint(t!("flow.read_as", point = effective.label())))
    });
    let point_row = FieldRow::new(label).own(true).sub().child(line).children(explain).children(read_as);
    let mut group = group.row(point_row);

    if let Some(AdvanceAt::LoopExit { of }) = edit.single().map(|cue| cue.advance.at) {
        let label: SharedString = t!("flow.exit_of").into();
        let mut choices = vec![Choice::new(None, t!("flow.first_exit"))];
        choices.extend(exits.into_iter().map(|(id, name)| Choice::new(Some(id), name)));
        let choices = with_missing(choices, Some(&of), t!("flow.not_in_target"));
        let select = select_or(
            "select-exit-of",
            choices,
            Some(&of),
            SharedString::default(),
            rows.locked,
            label.clone(),
            rows.setter.write(|cue, of: &Option<CueId>| cue.advance.at = AdvanceAt::LoopExit { of: *of }),
        );
        let gone = info.is_some_and(|info| info.target_missing).then(|| warning(t!("flow.exit_gone")));
        group = group.row(FieldRow::new(label).sub().child(select).children(gone));
    }
    group
}

/// "Repeat": how many GOs the playhead stays on the cue, and why it never or only partly takes effect.
fn repeat_row(
    edit: &CueEdit,
    rows: &Rows,
    info: Option<&CueInfo>,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    let row = count_row(
        rows,
        edit,
        "passes",
        t!("flow.repeat"),
        repeat_options(),
        t!("flow.repeat_unit"),
        false,
        None,
        |cue| cue.passes,
        |cue, passes| cue.passes = passes,
        window,
        cx,
    )
    .own(true)
    .field("repeat");
    if info.is_some_and(|info| info.repeat_blocked) {
        return row.child(warning(t!("flow.repeat_blocked")));
    }
    let ignored = edit
        .single()
        .is_some_and(|cue| cue.passes != Repeat::Off && cue.second_trigger == SecondTrigger::Ignore);
    if ignored { row.child(hint(t!("flow.repeat_ignored"))) } else { row }
}
