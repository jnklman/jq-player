//! The first tab of a control cue (`ControlMain.svelte`): what it acts on, then what it does ([`super::effect`]). A
//! stopwatch cue instead picks its stopwatch and what to do with it. The type is changed in the inspector's head.
//!
//! Chosen cues are picked in a bordered box: a filter field over a list of checkboxes (every cue the type can act
//! on, groups' cues included, without the cue itself) that scrolls past `max-h-44` with the hover scrollbar.

use std::time::Instant;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ElementId, Entity, MouseButton, ScrollHandle, SharedString, TestSupportExt, Window, div, px, rgb,
};
use jq_show::{ControlKind, Cue, CueId, CueKind, StopwatchAction, Targets};

use super::edit::{CueEdit, patch};
use super::effect::effect_rows;
use super::rows::{FieldGroup, FieldRow, Rows, warning};
use crate::assets::Icon;
use crate::control::{
    TargetMode, control_kind, previous_of, target_mode, target_mode_label, target_modes, targetable,
    targets_for, targets_mut, targets_of,
};
use crate::dialogs::DialogKind;
use crate::i18n::t;
use crate::model::ShowModel;
use crate::options::output_choices;
use crate::store::Store;
use crate::theme::{color, font, radius, space, text};
use crate::widgets::{
    Choice, HoverBar, checkbox_with, hint, icon, link, reveal_focus, scroll_scope, select, smooth_wheel,
    with_missing,
};

/// Words of `filter` each found in a cue's "number title", ignoring case (`shownCandidates`).
pub fn matches_filter(cue: &Cue, filter: &str) -> bool {
    let text_ = format!("{} {}", cue.number, cue.title).to_lowercase();
    filter.to_lowercase().split_whitespace().all(|word| text_.contains(word))
}

/// The cues a control cue `cue` of `kind` can act on (`candidates`): every cue of the show but itself, by type.
pub fn candidates<'a>(show: &'a ShowModel, cue: &Cue, kind: ControlKind) -> Vec<&'a Cue> {
    show.all_cues().into_iter().filter(|other| other.id != cue.id && targetable(kind, other)).collect()
}

/// `targets` with `id` added (`on`) or taken out (`toggleTarget`).
pub fn toggled(targets: &[CueId], id: CueId, on: bool) -> Vec<CueId> {
    if on {
        targets.iter().copied().chain([id]).collect()
    } else {
        targets.iter().copied().filter(|&target| target != id).collect()
    }
}

/// The tab's groups for one control cue; `target_missing` from its `CueInfo`.
pub fn control_main(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    target_missing: bool,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldGroup> {
    let Some(cue) = edit.single().cloned() else {
        return Vec::new();
    };
    match &cue.kind {
        CueKind::Stopwatch(stopwatch) => {
            vec![stopwatch_group(rows, store, stopwatch.watch.clone(), stopwatch.action, target_missing, cx)]
        }
        _ => {
            let Some(kind) = control_kind(&cue.kind) else {
                return Vec::new();
            };
            let target = target_group(&cue, kind, rows, store, window, cx);
            let effect = FieldGroup::new(t!("control_main.effect")).rows(effect_rows(edit, rows, window, cx));
            vec![target, effect]
        }
    }
}

/// The stopwatch and the action of a stopwatch cue, with the link to the stopwatches dialog.
fn stopwatch_group(
    rows: &Rows,
    store: &Entity<Store>,
    watch: Option<String>,
    action: StopwatchAction,
    target_missing: bool,
    cx: &mut App,
) -> FieldGroup {
    let watches: Vec<Choice<String>> = store
        .read(cx)
        .show
        .as_ref()
        .map(|show| {
            show.view
                .show
                .stopwatches
                .iter()
                .map(|watch| Choice::new(watch.id.clone(), watch.name.clone()))
                .collect()
        })
        .unwrap_or_default();
    let choices = [Choice::new(String::new(), t!("control_main.none"))].into_iter().chain(watches).collect();
    let choices = with_missing(choices, watch.as_ref(), t!("control_main.deleted"));
    let label: SharedString = t!("stopwatches.watch").into();
    let watch_select = select(
        "select-watch",
        choices,
        &watch.unwrap_or_default(),
        rows.locked,
        label.clone(),
        rows.setter.write(|cue, watch: &String| {
            if let CueKind::Stopwatch(stopwatch) = &mut cue.kind {
                stopwatch.watch = (!watch.is_empty()).then(|| watch.clone());
            }
        }),
    );
    let actions = vec![
        Choice::new(StopwatchAction::Start, t!("control_main.watch_start")),
        Choice::new(StopwatchAction::Stop, t!("control_main.watch_stop")),
        Choice::new(StopwatchAction::Reset, t!("control_main.watch_reset")),
        Choice::new(StopwatchAction::Restart, t!("control_main.watch_restart")),
    ];
    let action_label: SharedString = t!("field.action").into();
    let action_select = select(
        "select-watch-action",
        actions,
        &action,
        rows.locked,
        action_label.clone(),
        rows.setter.write(|cue, action: &StopwatchAction| {
            if let CueKind::Stopwatch(stopwatch) = &mut cue.kind {
                stopwatch.action = *action;
            }
        }),
    );
    let store = store.clone();
    let open = link("open-stopwatches", t!("control_main.stopwatches"), text::XS, !rows.locked).on_click(
        move |_, _, cx| store.update(cx, |store, cx| store.open_dialog(DialogKind::Stopwatches, cx)),
    );
    FieldGroup::new(label.clone())
        .aside(open)
        .row(
            FieldRow::new(label)
                .field("watch")
                .child(watch_select)
                .children(target_missing.then(|| warning(t!("control_main.watch_deleted")))),
        )
        .row(FieldRow::new(action_label).child(action_select).child(hint(t!("control_main.watch_hint"))))
}

/// What a control cue acts on: the way it picks, then the chosen cues or the output.
fn target_group(
    cue: &Cue,
    kind: ControlKind,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let group = FieldGroup::new(t!("control_main.target"));
    let Some(targets) = targets_of(&cue.kind).cloned() else {
        return group;
    };
    let show_store = store.read(cx);
    let Some(show) = show_store.show.as_ref() else {
        return group;
    };
    let outputs = output_choices(&show.view.show);
    let first_output = outputs.first().map(|output| output.value.clone());
    let previous =
        previous_of(show, cue).map(|previous| format!("{} \u{2013} {}", previous.number, previous.title));
    let candidates: Vec<Cue> = candidates(show, cue, kind).into_iter().cloned().collect();
    let modes =
        target_modes(&cue.kind).into_iter().map(|mode| Choice::new(mode, target_mode_label(mode))).collect();
    let setter = rows.setter.clone();
    let mode_select = select(
        "select-targets",
        modes,
        &target_mode(&targets),
        rows.locked,
        t!("control_main.target"),
        move |mode: TargetMode, _, cx| {
            let next = targets_for(mode, first_output.as_deref());
            setter.set(
                patch(move |cue| {
                    if let Some(targets) = targets_mut(&mut cue.kind) {
                        *targets = next.clone();
                    }
                }),
                false,
                cx,
            )
        },
    );
    let previous = matches!(targets, Targets::Previous(_)).then_some(previous).flatten();
    let acts_on = FieldRow::new(t!("control_main.acts_on"))
        .field("targets")
        .child(mode_select)
        .children(previous.map(hint));
    let group = group.row(acts_on);
    match targets {
        Targets::Cues(chosen) => group.row(chosen_row(&chosen, &candidates, rows, window, cx)),
        Targets::Output { output } => {
            let label: SharedString = t!("field.output").into();
            let output_select = select(
                "select-target-output",
                outputs,
                &output,
                rows.locked,
                label.clone(),
                rows.setter.write(|cue, output: &String| {
                    if let Some(targets) = targets_mut(&mut cue.kind) {
                        *targets = Targets::Output { output: output.clone() };
                    }
                }),
            );
            group.row(FieldRow::new(label).sub().child(output_select))
        }
        Targets::Previous(_) | Targets::All(_) => group,
    }
}

/// The picker of chosen cues and how many are chosen.
fn chosen_row(
    chosen: &[CueId],
    candidates: &[Cue],
    rows: &Rows,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    let filter = window.use_keyed_state("target-filter", cx, |window, cx| {
        let mut input = InputState::new(window, cx);
        input.set_placeholder(t!("control_main.filter"), window, cx);
        input
    });
    let scroll = window.use_keyed_state("target-scroll", cx, |_, _| ScrollHandle::new()).read(cx).clone();
    let bar = window.use_keyed_state("target-bar", cx, |_, _| HoverBar::default());
    let typed = filter.read(cx).value().to_string();
    let shown: Vec<&Cue> = candidates.iter().filter(|other| matches_filter(other, &typed)).collect();
    let items: Vec<_> = shown
        .iter()
        .enumerate()
        .map(|(i, other)| {
            let id = other.id;
            let on = chosen.contains(&id);
            let chosen = chosen.to_vec();
            let setter = rows.setter.clone();
            let name = format!("{} {}", other.number, other.title).trim().to_owned();
            // `<Label class="font-normal text-fg-2">`: the number in `font-mono text-primary`, the title cut off.
            let content = div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(space(2.0))
                .child(
                    div()
                        .flex_none()
                        .font_family(font::MONO)
                        .text_color(rgb(color::PRIMARY))
                        .child(other.number.clone()),
                )
                .child(div().min_w_0().truncate().child(other.title.clone()));
            checkbox_with(
                ElementId::NamedInteger("target".into(), i as u64),
                on,
                rows.locked,
                name,
                content,
                move |next, _, cx| {
                    let next = toggled(&chosen, id, next);
                    setter.set(
                        patch(move |cue| {
                            if let Some(targets) = targets_mut(&mut cue.kind) {
                                *targets = Targets::Cues(next.clone());
                            }
                        }),
                        false,
                        cx,
                    )
                },
            )
            .min_w_0()
            .into_any_element()
        })
        .collect();
    let empty = items.is_empty().then(|| {
        hint(if candidates.is_empty() {
            t!("control_main.no_candidates")
        } else {
            t!("control_main.no_match")
        })
    });
    // `border-b border-line`, the icon at `left-2.5` in `text-xs text-dim`, the input `min-h-7 rounded-none border-0
    // bg-transparent pl-7 text-xs`.
    let filter_focus = gpui_kit::Focusable::focus_handle(&filter, cx);
    let search = div()
        .relative()
        .border_b_1()
        .border_color(rgb(color::LINE))
        // `Input::h` sizes only a multi-line input; the frame's own height is the style's.
        .child(reveal_focus(
            &filter_focus,
            Styled::h(
                Input::new(&filter)
                    .aria_label(t!("control_main.filter_cues"))
                    .disabled(rows.locked)
                    .bordered(false)
                    .focus_bordered(false)
                    .w_full()
                    .py_0()
                    .rounded(px(0.0))
                    .pl(space(7.0))
                    .pr(space(2.5))
                    .bg(gpui_kit::transparent_black())
                    .text_size(text::XS.size),
                space(7.0),
            ),
        ))
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(space(2.5))
                .flex()
                .items_center()
                .text_color(rgb(color::DIM))
                .child(icon(Icon::MagnifyingGlass, px(12.0 * 1.2))),
        );
    // The padding keeps the checkboxes' focus ring inside the scrolling box, which clips it.
    let list = div().flex().flex_col().gap(space(1.5)).p(space(2.0)).children(items).children(empty);
    let scroller = scroll_scope(
        &scroll,
        div().id("target-list").max_h(space(44.0)).overflow_y_scroll().track_scroll(&scroll).child(list),
    );
    let (hover_bar, press_bar, release_bar) = (bar.clone(), bar.clone(), bar.clone());
    let area = div()
        .id("target-area")
        .relative()
        .child(smooth_wheel("target-wheel", &scroll))
        .child(scroller)
        .children(bar.read(cx).scrollbar(&scroll, Instant::now()))
        .on_hover(move |hovered, _, cx| hover_bar.update(cx, |bar, cx| bar.hover(*hovered, cx)))
        .capture_any_mouse_down(move |_, _, cx| press_bar.update(cx, |bar, cx| bar.press(true, cx)))
        .capture_any_mouse_up({
            let bar = bar.clone();
            move |_, _, cx| bar.update(cx, |bar, cx| bar.press(false, cx))
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            release_bar.update(cx, |bar, cx| bar.press(false, cx))
        })
        .test_support();
    let picker = div()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(radius::LG)
        .border_1()
        .border_color(rgb(color::LINE))
        .child(search)
        .child(area);
    let count = if chosen.is_empty() {
        warning(t!("control_main.no_target"))
    } else {
        hint(t!("control_main.chosen", count = chosen.len()))
    };
    FieldRow::new(t!("control_main.cues")).sub().child(picker).child(count)
}

#[cfg(test)]
mod tests {
    use jq_show::{PreviousKeyword, VolumeCue};

    use super::*;
    use crate::model::View;

    fn cue(number: &str, title: &str, kind: CueKind) -> Cue {
        let mut cue = Cue::new(kind);
        cue.number = number.into();
        cue.title = title.into();
        cue
    }

    fn sound(number: &str, title: &str) -> Cue {
        cue(
            number,
            title,
            CueKind::Sound(serde_json::from_value(serde_json::json!({ "file": "a.wav" })).unwrap()),
        )
    }

    #[test]
    fn the_filter_takes_every_word() {
        let rain = sound("12", "Heavy Rain");
        assert!(matches_filter(&rain, ""));
        assert!(matches_filter(&rain, "rain 12"));
        assert!(matches_filter(&rain, "  HEAVY  "));
        assert!(!matches_filter(&rain, "rain 13"));
    }

    #[test]
    fn candidates_are_the_cues_a_type_can_act_on() {
        let fade = cue(
            "3",
            "",
            CueKind::Volume(VolumeCue {
                targets: Targets::Previous(PreviousKeyword::Previous),
                action: jq_show::VolumeAction::FadeTo,
                volume_db: None,
                duration: None,
                curve: Default::default(),
            }),
        );
        let wait = cue("2", "Wait", CueKind::Wait(jq_show::WaitCue { duration: 1.0 }));
        let mut view = View::default();
        view.show.cues = vec![sound("1", "Rain"), wait, fade.clone()];
        let show = ShowModel::new(view);
        let numbers =
            |kind| candidates(&show, &fade, kind).iter().map(|cue| cue.number.clone()).collect::<Vec<_>>();
        // A fade acts on sound cues, not on a wait or itself; start/stop on any cue.
        assert_eq!(numbers(ControlKind::Volume), ["1"]);
        assert_eq!(numbers(ControlKind::StartStop), ["1", "2"]);
    }

    #[test]
    fn targets_are_added_and_taken_out() {
        let (first, second) = (CueId::new(), CueId::new());
        assert_eq!(toggled(&[first], second, true), [first, second]);
        assert_eq!(toggled(&[first, second], first, false), [second]);
    }
}
