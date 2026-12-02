//! The window's global keys, as `app/src/lib/shortcuts.ts` (`onKeydown`) decides them: panic (Esc, fixed), the
//! playhead (arrows up and down) and the global actions bound in the settings' key bindings (`settings.keys`: GO,
//! FADE ALL, PAUSE ALL, STOP ALL, …). The main view takes them before the focused element sees them (capture phase),
//! so a focused control never also acts on them: a button reached with Tab does not click on Space as well (the web
//! UI's `onKeyup`), and GO does not depend on what has the focus. The actions on the selected cue and "Go to" are
//! not taken yet (the native frontend has no selection yet).
//!
//! Who keeps a key (`isTyping`): a text field in edit mode keeps everything but Esc; in show mode GO and panic win
//! even over a text field, which keeps its other keys. Buttons, switches and toggles keep nothing (in the web UI only
//! tabs and the controls of a dialog reached with Tab do, neither of which the native frontend has yet).
//!
//! A binding names the physical key (`KeyboardEvent.code`) as the web UI records it; GPUI tells the key by name and,
//! for character keys, by the character of the current layout. Named keys are matched by name; a character key by
//! the character it had when it was recorded (its `label`), which is the same key unless the layout changed since.
//! The key's name as shown (`keyText`) follows `lib/keys.svelte.ts`, with the recorded character for character keys.

use gpui_kit::{Keystroke, Window};
use jq_core::Action;
use jq_core::keys::{ControlAction, KeyBinding};
use jq_show::Chord;

use crate::i18n::t;
use crate::layout::Mode;

/// What has the keyboard focus, as far as the global keys go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focused {
    /// Nothing that types: a button, a switch, the window itself.
    Control,
    /// A text field (gpui-component's `Input`, key context `Input`).
    TextField,
}

impl Focused {
    /// From the key contexts on the focused element's path.
    pub fn of(window: &Window) -> Self {
        if window.context_stack().iter().any(|context| context.contains("Input")) {
            Focused::TextField
        } else {
            Focused::Control
        }
    }
}

/// The action `keystroke` stands for in `mode` with `focused` holding the focus and `keys` bound, if the window
/// takes the key.
pub fn global_action(
    keystroke: &Keystroke,
    mode: Mode,
    focused: Focused,
    keys: &[KeyBinding],
) -> Option<Action> {
    let modifiers = &keystroke.modifiers;
    // Esc always panics, also with Shift, and no field keeps it.
    if keystroke.key == "escape" && !(modifiers.control || modifiers.alt || modifiers.platform) {
        return Some(Action::Panic);
    }
    let typing = focused == Focused::TextField;
    let editing = mode == Mode::Edit;
    if editing && typing {
        return None;
    }
    if !modifiers.modified() {
        match keystroke.key.as_str() {
            "down" if !typing => return Some(Action::PlayheadNext),
            "up" if !typing => return Some(Action::PlayheadPrev),
            _ => {}
        }
    }
    let bound = keys.iter().find(|binding| matches(&binding.chord, keystroke))?.action;
    // In show mode GO and panic win even over a focused field.
    let wins = !editing && matches!(bound, ControlAction::Go | ControlAction::Panic);
    if typing && !wins {
        return None;
    }
    // The actions on the selected cue and the UI's own ones have none here.
    bound.action(None)
}

/// GPUI's name of the key a chord's code names; `None` for one matched by its character or not known.
fn key_name(code: &str) -> Option<String> {
    let name = match code {
        "Space" => "space",
        "Escape" => "escape",
        "Enter" | "NumpadEnter" => "enter",
        "Tab" => "tab",
        "Backspace" => "backspace",
        "Delete" => "delete",
        "Insert" => "insert",
        "Home" => "home",
        "End" => "end",
        "PageUp" => "pageup",
        "PageDown" => "pagedown",
        "ArrowUp" => "up",
        "ArrowDown" => "down",
        "ArrowLeft" => "left",
        "ArrowRight" => "right",
        "Pause" => "pause",
        _ if is_function_key(code) => return Some(code.to_lowercase()),
        _ => return None,
    };
    Some(name.to_owned())
}

/// F1 … F24.
fn is_function_key(code: &str) -> bool {
    code.strip_prefix('F')
        .is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
}

/// Whether `keystroke` is the chord (`sameChord`): the same key, Ctrl (or Cmd), Shift and Alt alike.
fn matches(chord: &Chord, keystroke: &Keystroke) -> bool {
    let modifiers = &keystroke.modifiers;
    if chord.ctrl != (modifiers.control || modifiers.platform)
        || chord.shift != modifiers.shift
        || chord.alt != modifiers.alt
    {
        return false;
    }
    match key_name(&chord.code) {
        Some(name) => keystroke.key == name,
        None => character(chord).is_some_and(|character| keystroke.key == character.to_lowercase()),
    }
}

/// The character a character key had when it was recorded; else the one its code names on a US layout ("KeyF",
/// "Digit1").
fn character(chord: &Chord) -> Option<String> {
    let label = chord.label.trim();
    if label.chars().count() == 1 {
        return Some(label.to_owned());
    }
    let code = chord.code.as_str();
    code.strip_prefix("Key")
        .or_else(|| code.strip_prefix("Digit"))
        .filter(|rest| rest.chars().count() == 1)
        .map(str::to_owned)
}

/// The key alone, as printed on it (`keyName`): "F5", "Num 1", "Leertaste", "Ü".
pub fn key_label(chord: &Chord) -> String {
    let code = chord.code.as_str();
    let named = match code {
        "Space" => t!("key.space"),
        "Escape" => t!("key.escape"),
        "Enter" => t!("key.enter"),
        "Tab" => t!("key.tab"),
        "Backspace" => t!("key.backspace"),
        "Delete" => t!("key.delete"),
        "Insert" => t!("key.insert"),
        "Home" => t!("key.home"),
        "End" => t!("key.end"),
        "PageUp" => t!("key.page_up"),
        "PageDown" => t!("key.page_down"),
        "ArrowUp" => t!("key.arrow_up"),
        "ArrowDown" => t!("key.arrow_down"),
        "ArrowLeft" => t!("key.arrow_left"),
        "ArrowRight" => t!("key.arrow_right"),
        "Pause" => t!("key.pause"),
        "PrintScreen" => t!("key.print_screen"),
        "ScrollLock" => t!("key.scroll_lock"),
        "ContextMenu" => t!("key.context_menu"),
        "NumpadAdd" => t!("key.numpad_add"),
        "NumpadSubtract" => t!("key.numpad_subtract"),
        "NumpadMultiply" => t!("key.numpad_multiply"),
        "NumpadDivide" => t!("key.numpad_divide"),
        "NumpadDecimal" => t!("key.numpad_decimal"),
        "NumpadEnter" => t!("key.numpad_enter"),
        "NumpadEqual" => t!("key.numpad_equal"),
        _ => String::new(),
    };
    if !named.is_empty() {
        return named;
    }
    if is_function_key(code) {
        return code.to_owned();
    }
    if let Some(digit) = code.strip_prefix("Numpad").filter(|rest| rest.len() == 1) {
        return format!("Num {digit}");
    }
    let label = &chord.label;
    if !label.trim().is_empty() && label.chars().count() == 1 {
        return label.to_uppercase();
    }
    code.trim_start_matches("Key").trim_start_matches("Digit").to_owned()
}

/// The whole chord (`keyText`): "Strg + Umschalt + F5".
pub fn key_text(chord: &Chord) -> String {
    let mut parts = Vec::new();
    if chord.ctrl {
        parts.push(t!("key.ctrl"));
    }
    if chord.alt {
        parts.push(t!("key.alt"));
    }
    if chord.shift {
        parts.push(t!("key.shift"));
    }
    parts.push(key_label(chord));
    parts.join(" + ")
}

/// The keys bound to the first of `actions` that has any (`boundKeys`), "Leertaste / F1"; empty if none has. Panic
/// always has Esc.
pub fn bound_keys(keys: &[KeyBinding], actions: &[ControlAction]) -> String {
    for &action in actions {
        let mut own: Vec<String> = keys
            .iter()
            .filter(|binding| binding.action == action)
            .map(|binding| key_text(&binding.chord))
            .collect();
        if action == ControlAction::Panic {
            own.insert(0, t!("key.escape"));
        }
        if !own.is_empty() {
            return own.join(" / ");
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use jq_core::keys::default_keys;

    use super::*;

    fn action(key: &'static str, mode: Mode, focused: Focused) -> Option<Action> {
        global_action(&Keystroke::parse(key).unwrap(), mode, focused, &default_keys())
    }

    fn bind(chord: Chord, action: ControlAction) -> KeyBinding {
        KeyBinding { chord, action }
    }

    #[test]
    fn go_panic_and_the_playhead() {
        assert_eq!(action("space", Mode::Edit, Focused::Control), Some(Action::Go));
        assert_eq!(action("escape", Mode::Edit, Focused::Control), Some(Action::Panic));
        assert_eq!(action("shift-escape", Mode::Show, Focused::Control), Some(Action::Panic));
        assert_eq!(action("down", Mode::Show, Focused::Control), Some(Action::PlayheadNext));
        assert_eq!(action("up", Mode::Show, Focused::Control), Some(Action::PlayheadPrev));
        assert_eq!(action("ctrl-space", Mode::Show, Focused::Control), None);
        assert_eq!(action("enter", Mode::Show, Focused::Control), None);
    }

    #[test]
    fn the_bound_transport_keys() {
        assert_eq!(action("f", Mode::Show, Focused::Control), Some(Action::FadeAll));
        assert_eq!(action("pause", Mode::Show, Focused::Control), Some(Action::TogglePauseAll));
        assert_eq!(action("shift-f", Mode::Show, Focused::Control), None);
        // Bound to an action on the selected cue: not taken yet.
        assert_eq!(action("k", Mode::Show, Focused::Control), None);
        let keys = [
            bind(Chord::new("F12", ""), ControlAction::StopAll),
            bind(Chord::new("KeyS", "s").ctrl().shift(), ControlAction::PauseAll),
            bind(Chord::new("Digit1", "1"), ControlAction::ResumeAll),
        ];
        let take = |key| global_action(&Keystroke::parse(key).unwrap(), Mode::Show, Focused::Control, &keys);
        assert_eq!(take("f12"), Some(Action::StopAll));
        assert_eq!(take("ctrl-shift-s"), Some(Action::PauseAll));
        assert_eq!(take("1"), Some(Action::ResumeAll));
        assert_eq!(take("space"), None, "GO only where it is bound");
    }

    #[test]
    fn a_text_field_keeps_its_keys_but_not_go_in_show_mode() {
        assert_eq!(action("space", Mode::Edit, Focused::TextField), None);
        assert_eq!(action("down", Mode::Edit, Focused::TextField), None);
        assert_eq!(action("escape", Mode::Edit, Focused::TextField), Some(Action::Panic));
        assert_eq!(action("space", Mode::Show, Focused::TextField), Some(Action::Go));
        assert_eq!(action("f", Mode::Show, Focused::TextField), None);
        assert_eq!(action("down", Mode::Show, Focused::TextField), None);
    }

    #[test]
    fn keys_are_named_like_the_web_ui() {
        let keys = default_keys();
        assert_eq!(bound_keys(&keys, &[ControlAction::Go]), t!("key.space"));
        assert_eq!(bound_keys(&keys, &[ControlAction::FadeAll]), "F");
        assert_eq!(
            bound_keys(&keys, &[ControlAction::TogglePauseAll, ControlAction::PauseAll]),
            t!("key.pause")
        );
        assert_eq!(bound_keys(&keys, &[ControlAction::StopAll, ControlAction::Panic]), t!("key.escape"));
        assert_eq!(bound_keys(&keys, &[ControlAction::StopAll]), "");
        let two = [
            bind(Chord::new("F1", ""), ControlAction::Go),
            bind(Chord { alt: true, ..Chord::new("Numpad1", "1").ctrl() }, ControlAction::Go),
        ];
        let (ctrl, alt) = (t!("key.ctrl"), t!("key.alt"));
        assert_eq!(bound_keys(&two, &[ControlAction::Go]), format!("F1 / {ctrl} + {alt} + Num 1"));
    }
}
