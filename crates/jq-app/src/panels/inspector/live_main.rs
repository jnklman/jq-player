//! The first tab of live cues: the input they play, with what it is patched to on this computer, how it is doing (of a
//! program also where else it is heard) and its level as it comes in; and how long they last, with their fades.

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, SharedString, TestSupportExt, Window, div};
use jq_backend::session::InputState;
use jq_core::MeterOf;
use jq_show::{Cue, CueKind, Input, LiveCue};

use super::edit::{CueEdit, Patch, Shared, patch};
use super::fades::fade_rows;
use super::rows::{FieldGroup, FieldRow, Rows, number_field, select_row, small_button, warning};
use crate::dialogs::DialogKind;
use crate::i18n::t;
use crate::live_inputs::{TAKES_OVER, direct_line, is_mono, patched_to, state_text};
use crate::meters::MeterView;
use crate::store::Store;
use crate::theme::{space, text};
use crate::widgets::{
    Choice, NumberSpec, Toggle, ToggleLook, hint, link, status_line, toggle_group_with, with_missing,
};

/// The seconds a cue is first given that is to end by itself.
const DURATION: f64 = 30.0;

fn live(cue: &Cue) -> Option<&LiveCue> {
    match &cue.kind {
        CueKind::Live(live) => Some(live),
        _ => None,
    }
}

/// Changes the edited live cues with `change`.
fn live_patch(change: impl Fn(&mut LiveCue) + 'static) -> Patch {
    patch(move |cue| {
        if let CueKind::Live(live) = &mut cue.kind {
            change(live);
        }
    })
}

/// The tab's groups; every edited cue is a live cue.
pub fn live_main(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldGroup> {
    let times = FieldGroup::new(t!("live_main.duration_fades"))
        .row(duration_row(edit, rows, window, cx))
        .rows(fade_rows(edit, rows, None, window, cx));
    vec![input_group(edit, rows, store, window, cx), times]
}

/// What the input can be: none, or one of the show's; one the show no longer has stays, marked as deleted.
fn input_choices(inputs: &[Input], current: Option<&String>) -> Vec<Choice<String>> {
    let none = Choice::new(String::new(), t!("live_main.no_input"));
    let inputs = inputs.iter().map(|input| Choice::new(input.id.clone(), input.name.clone()));
    with_missing(std::iter::once(none).chain(inputs).collect(), current, t!("control_main.deleted"))
}

fn open(
    kind: DialogKind,
    store: &Entity<Store>,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
    let store = store.clone();
    move |_, _, cx| store.update(cx, |store, cx| store.open_dialog(kind, cx))
}

/// The input with its patch and state, and its meter; without any in the show the way to make one.
fn input_group(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let group = FieldGroup::new(t!("live_main.input_group"));
    let Some(show) = store.read(cx).show.as_ref() else {
        return group;
    };
    let inputs = show.view.show.inputs.clone();
    if inputs.is_empty() {
        let set_up =
            small_button("open-inputs", t!("inputs.set_up"), true).on_click(open(DialogKind::Inputs, store));
        let row = FieldRow::new(t!("live_main.input"))
            .field("input")
            .child(hint(t!("live_main.no_inputs")))
            .child(div().flex().child(set_up));
        return group.row(row);
    }
    let value = edit.value(|cue| live(cue).map(|live| live.input.clone()).unwrap_or_default());
    let current = value.clone().shown();
    let input = current.as_ref().and_then(|id| inputs.iter().find(|input| input.id == *id)).cloned();
    let patched = input.as_ref().and_then(|input| show.view.settings.input_routing.get(&input.id));
    let mono = patched.is_some_and(is_mono);
    let state = input.as_ref().map_or_else(Vec::new, |input| match patched {
        None => vec![warning(t!("live_main.not_patched")).into_any_element()],
        Some(patch) => {
            let on = patched_to(patch, &show.view.settings.input_names);
            // Not taken in yet: the show thread opens what the cues use.
            let opening = InputState::default();
            let state = store.read(cx).state.inputs.get(&input.id).unwrap_or(&opening);
            let (status, said) = state_text(patch, state, on);
            let line = status_line("live-input-state", status, said).test_support().into_any_element();
            let direct = direct_line("live-input-direct", patch, state, TAKES_OVER);
            std::iter::once(line).chain(direct).collect()
        }
    });
    let patched = patched.is_some();

    let setter = rows.setter.clone();
    let choices = input_choices(&inputs, current.as_ref());
    let select = select_row(rows, "input", t!("live_main.input"), choices, value, move |id, _, cx| {
        setter.set(live_patch(move |live| live.input = id.clone()), false, cx)
    });
    let to_inputs = link("open-inputs", t!("inputs.title"), text::XS, !rows.locked)
        .on_click(open(DialogKind::Inputs, store));
    let group = group.aside(to_inputs).row(select.field("input").children(state));
    let Some(input) = input.filter(|_| patched) else {
        return group;
    };
    let name: SharedString = input.name.clone().into();
    let of = MeterOf::Input(input.id);
    let meter = window.use_keyed_state("live-input-meter", cx, |_, cx| {
        cx.new(|cx| MeterView::new(of.clone(), name.clone(), cx))
    });
    let meter = meter.read(cx).clone();
    meter.update(cx, |meter, cx| meter.lay(of, &name, if mono { 1 } else { 2 }, cx));
    // In the middle of the label's line.
    let meter = div().flex().items_center().min_h(space(8.0)).child(meter);
    group.row(FieldRow::new(t!("live_main.signal")).child(meter))
}

/// How long the cues last: until they are stopped, or a number of seconds beside the choice.
fn duration_row(edit: &CueEdit, rows: &Rows, window: &mut Window, cx: &mut App) -> FieldRow {
    let label: SharedString = t!("field.duration").into();
    let ends = edit.value(|cue| live(cue).is_some_and(|live| live.duration.is_some())).shown();
    let items = vec![
        Toggle { value: Some(false), label: t!("live_main.until_stopped").into() },
        Toggle { value: Some(true), label: t!("live_main.fixed").into() },
    ];
    let setter = rows.setter.clone();
    let choose = move |ends: Option<bool>, _: &mut Window, cx: &mut App| {
        let Some(ends) = ends else { return };
        // Each cue keeps the time it has.
        let change = move |live: &mut LiveCue| {
            live.duration = ends.then(|| live.duration.unwrap_or(DURATION));
        };
        setter.set(live_patch(change), false, cx);
    };
    let look = ToggleLook { small: true, disabled: rows.locked };
    let toggles = toggle_group_with("live-duration", items, Some(ends), look, choose, window, cx)
        .aria_label(label.clone());
    let number = (ends == Some(true)).then(|| {
        let secs = edit.value(|cue| live(cue).and_then(|live| live.duration));
        let mixed = secs == Shared::Mixed;
        let field = number_field("number-live-duration", t!("live_main.duration_secs").into(), window, cx);
        let setter = rows.setter.clone();
        field.update(cx, |field, cx| {
            field.on_change(move |secs, _, cx| {
                if let Some(secs) = secs {
                    setter.set(live_patch(move |live| live.duration = Some(secs)), false, cx);
                }
            });
            let spec = NumberSpec { min: Some(0.1), max: None, step: 1.0, integer: false, optional: mixed };
            let placeholder = if mixed { t!("field.mixed").into() } else { SharedString::default() };
            field.configure(spec, Some("s".into()), placeholder, window, cx);
            field.show(secs.shown().flatten(), rows.locked, window, cx);
        });
        div().w(space(28.0)).child(field)
    });
    // As tall as the number field even without it, so the row keeps its height when the field comes and goes.
    FieldRow::new(label).child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_h(space(8.0))
            .gap(space(2.0))
            .child(toggles)
            .children(number),
    )
}
