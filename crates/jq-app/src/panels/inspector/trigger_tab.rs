//! The "Trigger" tab: the hotkey and MIDI trigger of one cue in no group (in the look of the settings' shortcut table),
//! triggering again on release, and what a trigger does while the cue runs.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, ElementId, Entity, SharedString, TestSupportExt, Window, div};
use jq_backend::backend::Request;
use jq_backend::session::LearnTarget;
use jq_show::{
    Chord, Cue, CueId, CueKind, ExitLoop, ExitMode, LoopLevel, MidiTrigger, PageId, SecondTrigger, Trigger,
    Triggered,
};

use super::edit::{CueEdit, patch};
use super::effect::exit_loop_fields;
use super::rows::{FieldGroup, FieldRow, Rows, own_mark, switch_row};
use super::tabs::plays_media;
use crate::assets::Icon;
use crate::board::action_name;
use crate::cue::{cue_label, second_trigger_label};
use crate::i18n::t;
use crate::panels::board::page_name;
use crate::store::Store;
use crate::theme::{StyleExt, space, text};
use crate::widgets::{
    Choice, KeyCapture, Tip, TipExt, ghost, hint, learning_note, midi_label, outline, select_or,
    table_caption,
};

/// The second triggers in the order the select offers them, an exit with its defaults.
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

/// Whether the select offers `trigger` for `cues`: "Next item" exists for playlists only, a live or a timecode cue has
/// no loop to exit, and timecode cannot be faded out.
fn is_offered(trigger: &SecondTrigger, cues: &[Cue]) -> bool {
    match trigger {
        SecondTrigger::NextItem => cues.iter().all(|cue| matches!(cue.kind, CueKind::Playlist(_))),
        SecondTrigger::ExitLoop { .. } => {
            !cues.iter().all(|cue| matches!(cue.kind, CueKind::Live(_) | CueKind::Timecode(_)))
        }
        SecondTrigger::FadeOut => !cues.iter().any(|cue| matches!(cue.kind, CueKind::Timecode(_))),
        _ => true,
    }
}

/// The exit a newly chosen "Exit loop" starts with.
fn default_exit() -> ExitLoop {
    ExitLoop { mode: ExitMode::LoopEnd, level: LoopLevel::Innermost, stop: false }
}

/// A second trigger as its choice in the select: an exit with its defaults, whatever its settings.
fn choice_of(trigger: &SecondTrigger) -> SecondTrigger {
    match trigger {
        SecondTrigger::ExitLoop { .. } => SecondTrigger::ExitLoop { exit: default_exit() },
        other => *other,
    }
}

/// What a MIDI control is being learned for, if anything.
pub fn learning(store: &Store) -> Option<LearnTarget> {
    store.show.as_ref()?.view.midi.learning
}

/// The cue a MIDI control is being learned for, if any.
pub fn learning_cue(store: &Store) -> Option<CueId> {
    match learning(store)? {
        LearnTarget::Cue { cue } => Some(cue),
        LearnTarget::Action { .. } | LearnTarget::Button { .. } | LearnTarget::Page { .. } => None,
    }
}

/// Learns the next MIDI control for `target`, or with `None` stops learning.
pub fn midi_learn(store: &Entity<Store>, target: Option<LearnTarget>, cx: &App) {
    store.read(cx).send(|reply| Request::MidiLearn(target, reply), cx);
}

/// The tab's groups.
pub fn trigger_tab(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldGroup> {
    let single = edit.single().cloned();
    // Hotkeys, MIDI triggers and release apply to cues in no group only.
    let top_level = single
        .as_ref()
        .is_some_and(|cue| store.read(cx).show.as_ref().is_some_and(|show| show.takes_keys(cue.id)));
    let plays = edit.cues().iter().all(Cue::has_voice);
    let mut groups = Vec::new();
    if let Some(cue) = single.as_ref().filter(|_| top_level) {
        let shared = shared_with(store.read(cx), cue.hotkey.as_ref(), None, |other| {
            other.cue().is_some_and(|other| other.id == cue.id)
        });
        let (hotkey, midi) = (rows.setter.clone(), rows.setter.clone());
        let keys = Keys {
            target: LearnTarget::Cue { cue: cue.id },
            hotkey: cue.hotkey.clone(),
            midi: cue.midi_trigger,
            shared,
            locked: rows.locked,
            set_hotkey: Rc::new(move |next: Option<Chord>, cx| {
                hotkey.set(patch(move |cue| cue.hotkey = next.clone()), false, cx)
            }),
            forget_midi: Rc::new(move |cx| midi.set(patch(|cue| cue.midi_trigger = None), false, cx)),
        };
        let keys = keys_row(keys, store, window, cx);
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
    // A timecode cue has no file to keep.
    if edit.cues().iter().all(plays_media) {
        let keep = switch_row(
            rows,
            "keep-loaded",
            t!("trigger.keep_loaded"),
            t!("trigger.keep_loaded_text"),
            edit.value(|cue| cue.keep_loaded),
            rows.setter.write(|cue, on: &bool| cue.keep_loaded = *on),
            window,
            cx,
        )
        .own(true)
        .child(hint(t!("trigger.keep_loaded_hint")));
        groups.push(FieldGroup::new(t!("trigger.loading")).row(keep));
    }
    groups
}

/// What else has the hotkey `key`: cues, soundboard buttons with an action and pages but `page`; `own` finds the trigger
/// it is asked for.
pub fn shared_with(
    store: &Store,
    key: Option<&Chord>,
    page: Option<PageId>,
    own: impl Fn(&Trigger) -> bool,
) -> Vec<String> {
    let Some((show, key)) = store.show.as_ref().zip(key) else {
        return Vec::new();
    };
    let same = |other: Option<&Chord>| other.is_some_and(|other| other.same(key));
    let triggers = show.view.show.triggers().filter(|other| same(other.hotkey) && !own(other));
    let mut names: Vec<String> = triggers
        .map(|other| match other.does {
            Triggered::Cue(cue) => cue_label(cue),
            Triggered::Gone(_) => t!("board.cue_deleted"),
            Triggered::Action(button) => {
                button.label.clone().unwrap_or_else(|| action_name(button.action, show))
            }
        })
        .collect();
    let pages = show.pages().iter().enumerate().filter(|(_, other)| Some(other.id) != page);
    names.extend(pages.filter(|(_, page)| same(page.hotkey.as_ref())).map(|(i, page)| page_name(page, i)));
    // A cue and a button that starts it.
    let mut seen = std::collections::HashSet::new();
    names.retain(|name| seen.insert(name.clone()));
    names
}

/// What releasing the key does with the cue's second trigger.
fn release_hint(cue: &Cue) -> String {
    match cue.second_trigger {
        SecondTrigger::Stop => t!("trigger.release_stop"),
        SecondTrigger::Ignore => t!("trigger.release_ignore"),
        _ => t!("trigger.release_like"),
    }
}

/// Two cells of the table's grid, sharing the row equally.
fn cells(left: impl IntoElement, right: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap_x(space(2.0))
        .child(div().flex().flex_1().min_w_0().child(left))
        .child(div().flex().flex_1().min_w_0().child(right))
}

/// What a changed hotkey is handed to.
type SetHotkey = Rc<dyn Fn(Option<Chord>, &mut App)>;

/// What has a hotkey and a MIDI trigger: a cue, or a button or page of the soundboard.
pub struct Keys {
    pub target: LearnTarget,
    pub hotkey: Option<Chord>,
    pub midi: Option<MidiTrigger>,
    /// What else has the hotkey.
    pub shared: Vec<String>,
    pub locked: bool,
    pub set_hotkey: SetHotkey,
    pub forget_midi: Rc<dyn Fn(&mut App)>,
}

/// The hotkey and MIDI table: captions, the key field, the MIDI trigger or "Learn", the hints below.
pub fn keys_row(keys: Keys, store: &Entity<Store>, window: &mut Window, cx: &mut App) -> AnyElement {
    let label: SharedString = t!("cuerow.hotkey").into();
    let capture = window.use_keyed_state(ElementId::Name("hotkey-capture".into()), cx, {
        let label = label.clone();
        move |window, cx| KeyCapture::new(label, window, cx)
    });
    let set = keys.set_hotkey.clone();
    capture.update(cx, |field, cx| {
        field.set_name(label.clone(), cx);
        field.on_change(move |hotkey, _, cx| set(hotkey, cx));
        field.show(keys.hotkey.clone(), Some(t!("trigger.unassigned").into()), keys.locked, false, cx);
    });
    let midi = midi_cell(&keys, store, cx);
    let shared = (!keys.shared.is_empty()).then(|| hint(t!("trigger.shared", cues = keys.shared.join(", "))));
    div()
        .id("trigger-keys")
        .flex()
        .flex_col()
        .gap_y(space(1.0))
        .text(text::arbitrary(13.0))
        .child(cells(table_caption(&label, window), table_caption("MIDI", window)))
        .child(cells(capture, midi))
        .child(hint(t!("trigger.hint", del = t!("key.delete"))))
        .children(shared)
        .test_support()
        .into_any_element()
}

/// The MIDI cell: "Press on the controller …" with Cancel while learning, the learned control with its ×, or
/// "Learn" (disabled without a MIDI input, with the tooltip saying so).
fn midi_cell(keys: &Keys, store: &Entity<Store>, cx: &App) -> AnyElement {
    let target = keys.target;
    let enabled = !keys.locked;
    let (port, learns) = {
        let store = store.read(cx);
        (
            store.show.as_ref().is_some_and(|show| show.view.midi.port.is_some()),
            learning(store) == Some(target),
        )
    };
    let cell = div().flex().min_w_0().items_center().gap(space(1.0));
    if learns {
        let press = learning_note("midi-learning", cx);
        let store = store.clone();
        let cancel_label: SharedString = t!("common.cancel").into();
        let cancel = ghost("midi-learn-cancel", enabled)
            .small(cancel_label)
            .on_click(move |_, _, cx| midi_learn(&store, None, cx));
        return cell.child(press).child(cancel).into_any_element();
    }
    if let Some(trigger) = &keys.midi {
        let shown = midi_label("midi-trigger", trigger);
        let forget = keys.forget_midi.clone();
        // A 24 px ghost icon button.
        let remove = ghost("midi-trigger-remove", enabled)
            .with_small_icon(Icon::X, t!("trigger.remove_midi"))
            .on_click(move |_, _, cx| forget(cx));
        return cell.child(shown).child(remove).into_any_element();
    }
    let store = store.clone();
    let learn = outline("midi-learn", enabled && port)
        .small(t!("trigger.learn"))
        .on_click(move |_, _, cx| midi_learn(&store, Some(target), cx));
    let wrap = div().id("midi-learn-wrap").flex().child(learn);
    let wrap = if port { wrap } else { wrap.with_tip(Tip::new(t!("trigger.no_midi_input"))) };
    cell.child(wrap).into_any_element()
}

/// "Second trigger": what a trigger does while the cue runs, with the exit's settings for "Exit loop".
fn second_group(
    edit: &CueEdit,
    rows: &Rows,
    single: Option<&Cue>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let choices = second_triggers()
        .into_iter()
        .filter(|trigger| is_offered(trigger, edit.cues()))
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
        let exit = ExitLoop { mode: ExitMode::Immediate, level: LoopLevel::All, stop: true };
        assert_eq!(
            choice_of(&SecondTrigger::ExitLoop { exit }),
            SecondTrigger::ExitLoop { exit: default_exit() }
        );
        assert_eq!(choice_of(&SecondTrigger::Pause), SecondTrigger::Pause);
        assert_eq!(second_triggers().len(), 7);
    }

    #[test]
    fn timecode_has_nothing_to_fade_or_exit() {
        let cue = Cue::new(CueKind::Timecode(jq_show::TimecodeCue::default()));
        let offered: Vec<_> =
            second_triggers().into_iter().filter(|it| is_offered(it, std::slice::from_ref(&cue))).collect();
        assert_eq!(
            offered,
            [SecondTrigger::Ignore, SecondTrigger::Pause, SecondTrigger::Stop, SecondTrigger::Restart]
        );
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
