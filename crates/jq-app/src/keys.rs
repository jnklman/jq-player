//! The window's global keys, as `app/src/lib/shortcuts.ts` (`onKeydown`) decides them: GO (Space), panic (Esc) and
//! the playhead (arrows up and down). The main view takes them before the focused element sees them (capture phase),
//! so a focused control never also acts on them: a button reached with Tab does not click on Space as well (the web
//! UI's `onKeyup`), and GO does not depend on what has the focus.
//!
//! Who keeps a key (`isTyping`): a text field in edit mode keeps everything but Esc; in show mode GO and panic win
//! even over a text field, which keeps its other keys. Buttons, switches and toggles keep nothing (in the web UI only
//! tabs and the controls of a dialog reached with Tab do, neither of which the native frontend has yet).

use gpui_kit::{Keystroke, Window};
use jq_core::Action;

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

/// The action `keystroke` stands for in `mode` with `focused` holding the focus, if the window takes the key.
pub fn global_action(keystroke: &Keystroke, mode: Mode, focused: Focused) -> Option<Action> {
    let modifiers = &keystroke.modifiers;
    // Esc always panics, also with Shift, and no field keeps it.
    if keystroke.key == "escape" && !(modifiers.control || modifiers.alt || modifiers.platform) {
        return Some(Action::Panic);
    }
    if modifiers.modified() {
        return None;
    }
    let typing = focused == Focused::TextField;
    match keystroke.key.as_str() {
        "space" if !typing || mode == Mode::Show => Some(Action::Go),
        "down" if !typing => Some(Action::PlayheadNext),
        "up" if !typing => Some(Action::PlayheadPrev),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(key: &'static str, mode: Mode, focused: Focused) -> Option<Action> {
        global_action(&Keystroke::parse(key).unwrap(), mode, focused)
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
    fn a_text_field_keeps_its_keys_but_not_go_in_show_mode() {
        assert_eq!(action("space", Mode::Edit, Focused::TextField), None);
        assert_eq!(action("down", Mode::Edit, Focused::TextField), None);
        assert_eq!(action("escape", Mode::Edit, Focused::TextField), Some(Action::Panic));
        assert_eq!(action("space", Mode::Show, Focused::TextField), Some(Action::Go));
        assert_eq!(action("down", Mode::Show, Focused::TextField), None);
    }
}
