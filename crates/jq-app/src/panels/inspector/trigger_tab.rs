//! The "Trigger" tab (`tabs/TriggerTab.svelte`): the hotkey and MIDI trigger of one top-level cue (in the look of
//! the settings' shortcut table), triggering again on release, and what a trigger does while the cue runs.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Div, ElementId, Entity, Role, SharedString, TestSupportExt,
    Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::session::LearnTarget;
use jq_show::{Cue, CueId, CueKind, DevampMode, ExitLoop, LoopLevel, SecondTrigger};

use super::edit::{CueEdit, patch};
use super::effect::exit_loop_fields;
use super::rows::{FieldGroup, FieldRow, Rows, own_mark, small_button, switch_row};
use super::tabs::plays_media;
use crate::assets::Icon;
use crate::cue::{cue_label, second_trigger_label};
use crate::format::{midi_trigger, midi_trigger_short};
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{
    Choice, KeyCapture, Tip, TipExt, ghost, hint, icon, outline_content, select_or, tracked,
};

/// How long a pulse of "Press on the controller …" takes (`animate-pulse`).
const PULSE: Duration = Duration::from_secs(2);

/// The second triggers in the web UI's order, an exit with its defaults (`secondTriggerOptions`).
fn second_triggers() -> [SecondTrigger; 7] {
    [
        SecondTrigger::Ignore,
        SecondTrigger::Pause,
        SecondTrigger::Stop,
        SecondTrigger::FadeOut,
        SecondTrigger::Restart,
        SecondTrigger::ExitLoop { exit: default_exit() },
        SecondTrigger::NextItem,
    ]
}

/// The exit a newly chosen "Exit loop" starts with.
fn default_exit() -> ExitLoop {
    ExitLoop { mode: DevampMode::LoopEnd, level: LoopLevel::Innermost, stop: false }
}

/// A second trigger as its choice in the select: an exit with its defaults, whatever its settings.
fn choice_of(trigger: &SecondTrigger) -> SecondTrigger {
    match trigger {
        SecondTrigger::ExitLoop { .. } => SecondTrigger::ExitLoop { exit: default_exit() },
        other => *other,
    }
}

/// The cue a MIDI control is being learned for, if any (`view.midi.learning`).
pub fn learning_cue(store: &Store) -> Option<CueId> {
    match store.show.as_ref()?.view.midi.learning? {
        LearnTarget::Cue { cue } => Some(cue),
        LearnTarget::Action { .. } => None,
    }
}

/// Learns the next MIDI control for `cue`, or with `None` stops learning (`midiLearn`).
pub fn midi_learn(store: &Entity<Store>, cue: Option<CueId>, cx: &App) {
    let target = cue.map(|cue| LearnTarget::Cue { cue });
    store.read(cx).send(|reply| Request::MidiLearn(target, reply), cx);
}

/// The tab's groups; `info` is the one cue's (none for several).
pub fn trigger_tab(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    info: Option<&crate::model::CueInfo>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldGroup> {
    let single = edit.single().cloned();
    // Hotkeys, MIDI triggers and release apply to top-level cues only.
    let top_level = single
        .as_ref()
        .is_some_and(|cue| store.read(cx).show.as_ref().is_some_and(|show| show.position(cue.id).is_some()));
    let plays = edit.cues().iter().all(plays_media);
    let mut groups = Vec::new();
    if let Some(cue) = single.as_ref().filter(|_| top_level) {
        let shared: Vec<String> = info.map_or_else(Vec::new, |info| {
            let store = store.read(cx);
            let show = store.show.as_ref();
            info.hotkey_shared.iter().filter_map(|&id| show?.cue(id)).map(cue_label).collect()
        });
        let keys = keys_row(cue, rows, store, shared, window, cx);
        let mut group = FieldGroup::new(t!("trigger.keys")).row(FieldRow::bare().child(keys));
        if rows.linked {
            group = group.aside(own_mark(t!("trigger.own").into(), true));
        }
        if plays {
            let release = switch_row(
                rows,
                "release",
                t!("trigger.release"),
                t!("trigger.release_text"),
                edit.value(|cue| cue.release_trigger),
                rows.setter.write(|cue, on: &bool| cue.release_trigger = *on),
                window,
                cx,
            )
            .own(true);
            let release = if cue.release_trigger { release.child(hint(release_hint(cue))) } else { release };
            group = group.row(release);
        }
        groups.push(group);
    }
    if plays {
        groups.push(second_group(edit, rows, single.as_ref(), window, cx));
    }
    groups
}

/// What releasing the key does with the cue's second trigger (`releaseHint`).
fn release_hint(cue: &Cue) -> String {
    match cue.second_trigger {
        SecondTrigger::Stop => t!("trigger.release_stop"),
        SecondTrigger::Ignore => t!("trigger.release_ignore"),
        _ => t!("trigger.release_like"),
    }
}

/// A caption of the table (`text-[11px] tracking-[0.06em] text-muted-foreground uppercase`).
fn caption(text_: &str, window: &Window) -> Div {
    let size = 11.0;
    div().flex().min_w_0().text_color(rgb(color::MUTED_FOREGROUND)).child(tracked(
        &text_.to_uppercase(),
        gpui_kit::font(font::SANS),
        px(size),
        px(16.0),
        px(size * 0.06),
        window,
    ))
}

/// Two cells of the table's grid (`grid-cols-[minmax(0,1fr)_minmax(0,1fr)] items-center gap-x-2`).
fn cells(left: impl IntoElement, right: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap_x(space(2.0))
        .child(div().flex().flex_1().min_w_0().child(left))
        .child(div().flex().flex_1().min_w_0().child(right))
}

/// The hotkey and MIDI table: captions, the key field, the MIDI trigger or "Learn", the hints below.
fn keys_row(
    cue: &Cue,
    rows: &Rows,
    store: &Entity<Store>,
    shared: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let label: SharedString = t!("cuerow.hotkey").into();
    let capture = window.use_keyed_state(ElementId::Name("hotkey-capture".into()), cx, {
        let label = label.clone();
        move |window, cx| KeyCapture::new(label, window, cx)
    });
    let setter = rows.setter.clone();
    capture.update(cx, |field, cx| {
        field.on_change(move |hotkey, _, cx| {
            setter.set(patch(move |cue| cue.hotkey = hotkey.clone()), false, cx);
        });
        field.show(cue.hotkey.clone(), Some(t!("trigger.unassigned").into()), rows.locked, false, cx);
    });
    let midi = midi_cell(cue, rows, store, cx);
    let shared = (!shared.is_empty()).then(|| hint(t!("trigger.shared", cues = shared.join(", "))));
    div()
        .id("trigger-keys")
        .flex()
        .flex_col()
        .gap_y(space(1.0))
        .text(text::arbitrary(13.0))
        .child(cells(caption(&label, window), caption("MIDI", window)))
        .child(cells(capture, midi))
        .child(hint(t!("trigger.hint", del = t!("key.delete"))))
        .children(shared)
        .test_support()
        .into_any_element()
}

/// The MIDI cell: "Press on the controller …" with Cancel while learning, the learned control with its ×, or
/// "Learn" (disabled without a MIDI input, with the tooltip saying so).
fn midi_cell(cue: &Cue, rows: &Rows, store: &Entity<Store>, cx: &App) -> AnyElement {
    let id = cue.id;
    let enabled = !rows.locked;
    let (port, learning) = {
        let store = store.read(cx);
        (
            store.show.as_ref().is_some_and(|show| show.view.midi.port.is_some()),
            learning_cue(store) == Some(id),
        )
    };
    let cell = div().flex().min_w_0().items_center().gap(space(1.0));
    if learning {
        let press = div()
            .id("midi-learning")
            .min_w_0()
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .text(text::XS)
            .text_color(rgb(color::PRIMARY))
            .child(t!("trigger.press_controller"));
        let press = if cx.reduce_motion() {
            press.into_any_element()
        } else {
            // `animate-pulse`: down to half and back, `cubic-bezier(0.4, 0, 0.6, 1)`.
            press
                .with_animation("pulse", Animation::new(PULSE).repeat(), |this, progress| {
                    let half = if progress < 0.5 { progress * 2.0 } else { (1.0 - progress) * 2.0 };
                    this.opacity(1.0 - 0.5 * ease_in_out(half))
                })
                .into_any_element()
        };
        let store = store.clone();
        let cancel_label: SharedString = t!("common.cancel").into();
        let cancel = ghost("midi-learn-cancel", enabled, cx)
            .min_h(space(7.0))
            .px(space(2.5))
            .rounded(radius::MD)
            .accessibility_label(cancel_label.clone())
            .child(outline_content().text(text::XS).child(cancel_label))
            .on_click(move |_, _, cx| midi_learn(&store, None, cx));
        return cell.child(press).child(cancel).into_any_element();
    }
    if let Some(trigger) = &cue.midi_trigger {
        let full = midi_trigger(trigger);
        let shown = div()
            .id("midi-trigger")
            .role(Role::Label)
            .aria_label(full.clone())
            .min_w_0()
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .font_family(font::MONO)
            .text_size(px(11.5))
            .text_color(rgb(color::FG_2))
            .child(midi_trigger_short(trigger))
            .with_tip(Tip::new(full));
        let setter = rows.setter.clone();
        // `variant="ghost" size="icon-xs"`: `size-6 rounded-md text-sm`.
        let remove = ghost("midi-trigger-remove", enabled, cx)
            .size(space(6.0))
            .flex_none()
            .rounded(radius::MD)
            .accessibility_label(t!("trigger.remove_midi"))
            .child(icon(Icon::X, px(14.0 * 1.2)))
            .on_click(move |_, _, cx| setter.set(patch(|cue| cue.midi_trigger = None), false, cx));
        return cell.child(shown).child(remove).into_any_element();
    }
    let store = store.clone();
    let learn = small_button("midi-learn", t!("trigger.learn"), enabled && port, cx)
        .on_click(move |_, _, cx| midi_learn(&store, Some(id), cx));
    let wrap = div().id("midi-learn-wrap").flex().child(learn);
    let wrap = if port { wrap } else { wrap.with_tip(Tip::new(t!("trigger.no_midi_input"))) };
    cell.child(wrap).into_any_element()
}

/// `cubic-bezier(0.4, 0, 0.6, 1)`, Tailwind's pulse timing.
fn ease_in_out(progress: f32) -> f32 {
    gpui_kit::base::Easing::CubicBezier { x1: 0.4, y1: 0.0, x2: 0.6, y2: 1.0 }.sample(progress)
}

/// "Second trigger": what a trigger does while the cue runs, with the exit's settings for "Exit loop".
fn second_group(
    edit: &CueEdit,
    rows: &Rows,
    single: Option<&Cue>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    // "Next item" exists for playlists only.
    let playlists = edit.cues().iter().all(|cue| matches!(cue.kind, CueKind::Playlist(_)));
    let choices = second_triggers()
        .into_iter()
        .filter(|trigger| playlists || *trigger != SecondTrigger::NextItem)
        .map(|trigger| {
            let label = second_trigger_label(&trigger);
            Choice::new(trigger, label)
        })
        .collect();
    let value = edit.value(|cue| choice_of(&cue.second_trigger)).shown();
    let select = select_or(
        "select-second-trigger",
        choices,
        value.as_ref(),
        t!("field.mixed").into(),
        rows.locked,
        t!("trigger.second"),
        rows.setter.write(|cue, next: &SecondTrigger| cue.second_trigger = *next),
        cx,
    );
    let group = FieldGroup::new(t!("trigger.second")).row(
        FieldRow::new(t!("trigger.while_running"))
            .own(true)
            .child(select)
            .child(hint(t!("trigger.second_hint"))),
    );
    let Some(SecondTrigger::ExitLoop { exit }) = single.map(|cue| &cue.second_trigger) else {
        return group;
    };
    let setter = rows.setter.clone();
    let fields = exit_loop_fields(
        rows,
        "second-exit",
        *exit,
        true,
        move |exit, _, cx| {
            setter.set(patch(move |cue| cue.second_trigger = SecondTrigger::ExitLoop { exit }), false, cx)
        },
        window,
        cx,
    );
    group.rows(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exit_is_one_choice_whatever_its_settings() {
        let exit = ExitLoop { mode: DevampMode::Immediate, level: LoopLevel::All, stop: true };
        assert_eq!(
            choice_of(&SecondTrigger::ExitLoop { exit }),
            SecondTrigger::ExitLoop { exit: default_exit() }
        );
        assert_eq!(choice_of(&SecondTrigger::Pause), SecondTrigger::Pause);
        assert_eq!(second_triggers().len(), 7);
    }

    #[test]
    fn releasing_names_what_it_does() {
        let mut cue = Cue::new(CueKind::Wait(jq_show::WaitCue { duration: 1.0 }));
        cue.second_trigger = SecondTrigger::Stop;
        assert_eq!(release_hint(&cue), t!("trigger.release_stop"));
        cue.second_trigger = SecondTrigger::Ignore;
        assert_eq!(release_hint(&cue), t!("trigger.release_ignore"));
        cue.second_trigger = SecondTrigger::Restart;
        assert_eq!(release_hint(&cue), t!("trigger.release_like"));
    }
}
