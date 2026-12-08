//! The window's global keys, as `app/src/lib/shortcuts.ts` (`onKeydown`) decides them: panic (Esc, fixed), the
//! fixed keys of the cue list (arrows, Home, End and Ctrl + arrows move the selection, Shift extends it while
//! editing; Delete deletes while editing and stops the selected cue in show mode), the fixed Ctrl shortcuts of edit
//! mode (undo, redo, copy, cut, paste, select all), the show's own (Ctrl+S saves, Ctrl+Shift+S saves as, Ctrl+N and
//! Ctrl+O create and open a show; also from a field, not N and O behind a dialog) and the actions bound in the settings' key bindings
//! (`settings.keys`: GO, FADE ALL, PAUSE ALL, STOP ALL, the actions on the selected cue, "Go to", …). The main view
//! takes them before the focused element sees them (capture phase), so a focused control never also acts on them:
//! a button reached with Tab does not click on Space as well (the web UI's `onKeyup`), and GO does not depend on what
//! has the focus. Cue hotkeys come last (a key bound to an action is never a hotkey): a press starts every top-level
//! cue with that key; the cues among them with a release trigger are released when the key goes up (or the window
//! loses the keys).
//!
//! Who keeps a key (`isTyping`): a text field in edit mode keeps everything but Esc; in show mode GO and panic win
//! even over a text field, which keeps its other keys. Buttons, switches and toggles keep nothing, except a control
//! of a dialog reached with Tab (`isTabbedControl`): in edit mode it keeps its keys (Space clicks it), but not Esc.
//! Behind an open dialog the cue list keeps still (`inDialog`): its keys (arrows, Home, End, Delete), the clipboard,
//! undo and redo and "Go to" are left alone; GO, panic and the other transport keys still act.
//!
//! A binding names the physical key (`KeyboardEvent.code`) as the web UI records it; GPUI tells the key by name and,
//! for character keys, by the character of the current layout. Named keys are matched by name; a character key by
//! the character it had when it was recorded (its `label`), which is the same key unless the layout changed since.
//! The key's name as shown (`keyText`) follows `lib/keys.svelte.ts`, with the recorded character for character keys.

use gpui_kit::{Keystroke, Window};
use jq_core::Action;
use jq_core::keys::{ControlAction, KeyBinding};
use jq_show::{Chord, Cue, CueId};

use crate::i18n::t;
use crate::layout::Mode;
use crate::selection::Move;

/// What has the keyboard focus, as far as the global keys go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focused {
    /// Nothing that types: a button, a switch, the window itself.
    Control,
    /// A text field (gpui-component's `Input`, key context `Input`).
    TextField,
    /// A control of a dialog reached with Tab (not with the pointer).
    Tabbed,
}

impl Focused {
    /// From the key contexts on the focused element's path; `tabbed`: the focus is on a control of a dialog and was
    /// not placed by the pointer.
    pub fn of(window: &Window, tabbed: bool) -> Self {
        if window.context_stack().iter().any(|context| context.contains("Input")) {
            Focused::TextField
        } else if tabbed {
            Focused::Tabbed
        } else {
            Focused::Control
        }
    }
}

/// What the window does with a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Sent once per press (a held key does not repeat it).
    Act(Action),
    /// Sent on every repeat of a held key too (the step actions on the selected cue: volume, pan, rate).
    Step(Action),
    /// Moves the selection (or, following it, the playhead); `extend` moves the end of a range.
    Move(Move, bool),
    /// Deletes the selected cues (edit mode).
    Delete,
    FocusGoto,
    Copy,
    Cut,
    /// `linked` with Shift.
    Paste(bool),
    SelectAll,
    Undo,
    Redo,
    /// Space for the topmost dialog's player (the waveform dialog's preview).
    Player,
    /// Ctrl+S.
    Save,
    /// Ctrl+Shift+S (nothing in show mode).
    SaveAs,
    /// Ctrl+N.
    NewShow,
    /// Ctrl+O.
    OpenShow,
    /// Starts the cues whose hotkey this is ([`hotkey_cues`]).
    Hotkey,
    /// Taken and left without effect (Ctrl+N and Ctrl+O behind a dialog, which would stay open on another show).
    Nothing,
}

impl Key {
    /// Whether a held key does it again on every repeat.
    pub fn repeats(self) -> bool {
        matches!(self, Key::Step(_) | Key::Move(..))
    }
}

/// What the keys depend on besides the key itself.
#[derive(Clone, Copy, Debug)]
pub struct Situation<'a> {
    pub mode: Mode,
    pub focused: Focused,
    pub keys: &'a [KeyBinding],
    /// The top-level cues, whose hotkeys the window takes.
    pub cues: &'a [Cue],
    /// The selected cue (the inspector's).
    pub selected: Option<CueId>,
    /// Some cue is selected (also only a marked one).
    pub has_selection: bool,
    /// A dialog is open.
    pub in_dialog: bool,
    /// The topmost dialog steps through its draft with undo and redo (`claimUndo`).
    pub dialog_undo: bool,
    /// The topmost dialog takes Space for its player (`ui.waveformOpen`).
    pub player: bool,
}

/// The step actions, which repeat while their key is held (`REPEATING`).
fn repeating(action: ControlAction) -> bool {
    use ControlAction as C;
    matches!(action, C::VolumeUp | C::VolumeDown | C::PanLeft | C::PanRight | C::RateUp | C::RateDown)
}

/// Leaves Space and Esc to the window's keys (GO and panic) where gpui-component's menus and popovers bind them for
/// themselves (a focused menu would close on Esc, a Tab-focused menu trigger open on Space): key bindings are
/// matched before any key listener, so the window's capture listener would never see them. Esc then closes a menu
/// only when the settings say so (`EscapeMode::CloseFirst`, done by the window); Enter still opens a trigger. After
/// `gpui_kit::init`, whose bindings these outrank.
pub fn bind_overlay_keys(cx: &mut gpui_kit::App) {
    const LIBRARY_SEARCH: &str = "LibrarySearch > Input";
    fn free(key: &'static str, context: &'static str) -> gpui_kit::KeyBinding {
        gpui_kit::KeyBinding::new(key, gpui_kit::NoAction, Some(context))
    }
    cx.bind_keys([
        free("space", "Popover"),
        free("escape", "Popover"),
        free("escape", "PopoverContent"),
        free("escape", "PopupMenu"),
        // A recording key field takes these too (`widgets::key_capture`).
        free("tab", crate::widgets::KEY_CAPTURE),
        free("shift-tab", crate::widgets::KEY_CAPTURE),
        free("ctrl-c", crate::widgets::KEY_CAPTURE),
        free("cmd-c", crate::widgets::KEY_CAPTURE),
        // The library dialog's search field leaves Up and Down to the dialog, which moves through its list.
        free("up", LIBRARY_SEARCH),
        free("down", LIBRARY_SEARCH),
    ]);
}

/// What the window does with `keystroke`, if it takes the key; `None` leaves it to the focused element.
pub fn global_key(keystroke: &Keystroke, now: &Situation) -> Option<Key> {
    let modifiers = &keystroke.modifiers;
    let ctrl = modifiers.control || modifiers.platform;
    // Esc always panics, also with Shift, and no field keeps it.
    if keystroke.key == "escape" && !(ctrl || modifiers.alt) {
        return Some(Key::Act(Action::Panic));
    }
    // The show's own keys, from a field too (its text is sent first); not with AltGr (Ctrl+Alt), which types.
    if ctrl && !modifiers.alt {
        match keystroke.key.as_str() {
            "s" => return Some(if modifiers.shift { Key::SaveAs } else { Key::Save }),
            "n" | "o" if !modifiers.shift => {
                return Some(match keystroke.key.as_str() {
                    _ if now.in_dialog => Key::Nothing,
                    "n" => Key::NewShow,
                    _ => Key::OpenShow,
                });
            }
            _ => {}
        }
    }
    let typing = now.focused == Focused::TextField;
    let editing = now.mode == Mode::Edit;
    if editing && typing {
        return None;
    }
    // The fixed Ctrl shortcuts of edit mode, by the letter typed; behind a dialog they act on nothing, but undo and
    // redo go to a dialog that claims them (`claimUndo`).
    if editing && ctrl && !modifiers.alt {
        let shift = modifiers.shift;
        if now.in_dialog && matches!(keystroke.key.as_str(), "z" | "y" | "c" | "x" | "a" | "v") {
            let undo = match keystroke.key.as_str() {
                "z" => Some(if shift { Key::Redo } else { Key::Undo }),
                "y" => Some(Key::Redo),
                _ => None,
            };
            return undo.filter(|_| now.dialog_undo);
        }
        let key = match keystroke.key.as_str() {
            "z" => Some(if shift { Key::Redo } else { Key::Undo }),
            "y" => Some(Key::Redo),
            "c" | "x" if now.has_selection => Some(if keystroke.key == "c" { Key::Copy } else { Key::Cut }),
            "a" => Some(Key::SelectAll),
            "v" => Some(Key::Paste(shift)),
            _ => None,
        };
        if key.is_some() {
            return key;
        }
    }
    let bound =
        now.keys.iter().find(|binding| matches(&binding.chord, keystroke)).map(|binding| binding.action);
    // In show mode GO and panic win even over a focused field.
    let wins = !editing && matches!(bound, Some(ControlAction::Go | ControlAction::Panic));
    if typing && !wins {
        return None;
    }
    // The waveform dialog's player takes Space (`playerKey`), but not from a control reached with Tab while editing,
    // which clicks with it.
    if now.player && keystroke.key == "space" && !ctrl && !modifiers.alt && !wins {
        return (!(editing && now.focused == Focused::Tabbed)).then_some(Key::Player);
    }
    if now.focused == Focused::Tabbed && !wins && bound != Some(ControlAction::Panic) {
        return None;
    }
    let plain = !ctrl && !modifiers.alt;
    let extend = modifiers.shift && editing;
    let list_move = match keystroke.key.as_str() {
        "down" => Some(Move::By(1)),
        "up" => Some(Move::By(-1)),
        "home" => Some(Move::Start),
        "end" => Some(Move::End),
        _ => None,
    };
    let ctrl_move = ctrl && !modifiers.alt && matches!(keystroke.key.as_str(), "up" | "down");
    if now.in_dialog && ((plain && list_move.is_some()) || ctrl_move || keystroke.key == "delete") {
        return None;
    }
    if plain && let Some(to) = list_move {
        return Some(Key::Move(to, extend));
    }
    if ctrl && !modifiers.alt {
        match keystroke.key.as_str() {
            "up" => return Some(Key::Move(Move::PrevScene, extend)),
            "down" => return Some(Key::Move(Move::NextScene, extend)),
            _ => {}
        }
    }
    if plain && !modifiers.shift && keystroke.key == "delete" {
        return if editing {
            now.has_selection.then_some(Key::Delete)
        } else {
            now.selected.map(|cue| Key::Step(Action::StopCue(cue)))
        };
    }
    // Cue hotkeys come last.
    let Some(bound) = bound else {
        return hotkey_cues(now.cues, keystroke).next().map(|_| Key::Hotkey);
    };
    if bound == ControlAction::FocusGoto {
        return (!now.in_dialog).then_some(Key::FocusGoto);
    }
    if let Some(action) = bound.action(None) {
        return Some(Key::Act(action));
    }
    // An action on the selected cue: nothing without one.
    let action = bound.action(Some(now.selected?))?;
    Some(if repeating(bound) { Key::Step(action) } else { Key::Act(action) })
}

/// The cues `keystroke` is the hotkey of (`sameChord`); a key several cues have starts them all.
pub fn hotkey_cues<'a>(cues: &'a [Cue], keystroke: &'a Keystroke) -> impl Iterator<Item = &'a Cue> {
    cues.iter().filter(|cue| cue.hotkey.as_ref().is_some_and(|hotkey| matches(hotkey, keystroke)))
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
        "ScrollLock" => "scrolllock",
        _ if is_function_key(code) || (cfg!(windows) && is_numpad_key(code)) => {
            return Some(code.to_lowercase());
        }
        _ => return None,
    };
    Some(name.to_owned())
}

/// The numpad's keys GPUI names apart from the top row's on Windows (vendored `gpui-pre-windows`, `parse_immutable`):
/// "Numpad1" is "numpad1". Numpad Enter is "enter" there, as everywhere else; other systems name them by the character
/// they type, so there a numpad chord matches by its label as a character key does.
fn is_numpad_key(code: &str) -> bool {
    const KEYS: [&str; 5] = ["Multiply", "Add", "Subtract", "Decimal", "Divide"];
    code.strip_prefix("Numpad").is_some_and(|rest| {
        (rest.len() == 1 && rest.chars().all(|c| c.is_ascii_digit())) || KEYS.contains(&rest)
    })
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

/// The chord of a key press (`chordOf`): the key with Ctrl (or Cmd), Shift and Alt; `None` for a key it cannot name.
/// A named key gets its `KeyboardEvent.code`; a character key the code of the key that has the character on the
/// current layout ([`code_of_character`]) and the character as its label.
pub fn chord_of(keystroke: &Keystroke) -> Option<Chord> {
    let key = keystroke.key.as_str();
    let (code, label) = match code_of_name(key) {
        Some(code) => {
            let label = match keystroke.key_char.as_deref() {
                _ if code == "Space" => " ".to_owned(),
                // A numpad key's label is the character it types (`KeyboardEvent.key`), "1" or ",".
                Some(typed) if is_numpad_key(&code) => typed.to_owned(),
                _ => code.clone(),
            };
            (code, label)
        }
        None => {
            let mut chars = key.chars();
            let character = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            (code_of_character(character), key.to_owned())
        }
    };
    let modifiers = &keystroke.modifiers;
    Some(Chord {
        code,
        ctrl: modifiers.control || modifiers.platform,
        shift: modifiers.shift,
        alt: modifiers.alt,
        label,
    })
}

/// The code of a key GPUI names (the inverse of [`key_name`]); `None` for a character key.
fn code_of_name(name: &str) -> Option<String> {
    let code = match name {
        "space" => "Space",
        "escape" => "Escape",
        "enter" => "Enter",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "pause" => "Pause",
        "scrolllock" => "ScrollLock",
        _ => {
            let upper = name.to_uppercase();
            if is_function_key(&upper) {
                return Some(upper);
            }
            let numpad = name.strip_prefix("numpad").map(|rest| {
                let mut chars = rest.chars();
                let first = chars.next().map(|c| c.to_ascii_uppercase());
                format!("Numpad{}{}", first.map(String::from).unwrap_or_default(), chars.as_str())
            });
            return numpad.filter(|code| is_numpad_key(code));
        }
    };
    Some(code.to_owned())
}

/// The code (`KeyboardEvent.code`, the key's place) of the key that types `character` on the current layout. On
/// Windows the layout is asked, so a key gets the code the web UI records (the Z of a German keyboard is `KeyY`);
/// elsewhere it is the place on a US keyboard, and a character that has none there (`ü`) is its own code, which no
/// other key has (GPUI does not tell the key's place).
fn code_of_character(character: char) -> String {
    if let Some(code) = platform::code_of(character) {
        return code.to_owned();
    }
    let lower = character.to_ascii_lowercase();
    if lower.is_ascii_lowercase() {
        return format!("Key{}", lower.to_ascii_uppercase());
    }
    if lower.is_ascii_digit() {
        return format!("Digit{lower}");
    }
    let code = match lower {
        '`' => "Backquote",
        '-' => "Minus",
        '=' => "Equal",
        '[' => "BracketLeft",
        ']' => "BracketRight",
        '\\' => "Backslash",
        ';' => "Semicolon",
        '\'' => "Quote",
        ',' => "Comma",
        '.' => "Period",
        '/' => "Slash",
        _ => return character.to_uppercase().collect(),
    };
    code.to_owned()
}

/// `KeyboardEvent.code` of the character keys and their PC scan code (set 1), as `app/src-tauri/src/key_labels.rs`.
#[cfg(windows)]
const SCAN_CODES: [(&str, u32); 48] = [
    ("Backquote", 41),
    ("Digit1", 2),
    ("Digit2", 3),
    ("Digit3", 4),
    ("Digit4", 5),
    ("Digit5", 6),
    ("Digit6", 7),
    ("Digit7", 8),
    ("Digit8", 9),
    ("Digit9", 10),
    ("Digit0", 11),
    ("Minus", 12),
    ("Equal", 13),
    ("KeyQ", 16),
    ("KeyW", 17),
    ("KeyE", 18),
    ("KeyR", 19),
    ("KeyT", 20),
    ("KeyY", 21),
    ("KeyU", 22),
    ("KeyI", 23),
    ("KeyO", 24),
    ("KeyP", 25),
    ("BracketLeft", 26),
    ("BracketRight", 27),
    ("KeyA", 30),
    ("KeyS", 31),
    ("KeyD", 32),
    ("KeyF", 33),
    ("KeyG", 34),
    ("KeyH", 35),
    ("KeyJ", 36),
    ("KeyK", 37),
    ("KeyL", 38),
    ("Semicolon", 39),
    ("Quote", 40),
    ("Backslash", 43),
    ("KeyZ", 44),
    ("KeyX", 45),
    ("KeyC", 46),
    ("KeyV", 47),
    ("KeyB", 48),
    ("KeyN", 49),
    ("KeyM", 50),
    ("Comma", 51),
    ("Period", 52),
    ("Slash", 53),
    ("IntlBackslash", 86),
];

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, MAPVK_VK_TO_VSC, MapVirtualKeyExW, VkKeyScanExW,
    };

    /// The code of the key that types `character` (unshifted or shifted) on the thread's layout.
    pub fn code_of(character: char) -> Option<&'static str> {
        let mut units = [0u16; 2];
        let [unit] = character.encode_utf16(&mut units) else {
            return None;
        };
        // SAFETY: plain Win32 calls without pointers.
        let scan = unsafe {
            let layout = GetKeyboardLayout(0);
            let found = VkKeyScanExW(*unit, layout);
            if found == -1 {
                return None;
            }
            MapVirtualKeyExW(u32::from(found as u16 & 0xff), MAPVK_VK_TO_VSC, layout)
        };
        super::SCAN_CODES.iter().find(|(_, code)| *code == scan).map(|(name, _)| *name)
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn code_of(_: char) -> Option<&'static str> {
        None
    }
}

/// The keys of the chord (`keyParts`): "Strg", "Umschalt", "F5".
pub fn key_parts(chord: &Chord) -> Vec<String> {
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
    parts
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
    key_parts(chord).join(" + ")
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
    use jq_show::{CueKind, WaitCue};

    use super::*;

    fn situation<'a>(mode: Mode, focused: Focused, keys: &'a [KeyBinding]) -> Situation<'a> {
        Situation {
            mode,
            focused,
            keys,
            cues: &[],
            selected: None,
            has_selection: false,
            in_dialog: false,
            dialog_undo: false,
            player: false,
        }
    }

    fn key(key: &'static str, mode: Mode, focused: Focused) -> Option<Key> {
        global_key(&Keystroke::parse(key).unwrap(), &situation(mode, focused, &default_keys()))
    }

    fn action(name: &'static str, mode: Mode, focused: Focused) -> Option<Action> {
        match key(name, mode, focused) {
            Some(Key::Act(action)) => Some(action),
            _ => None,
        }
    }

    fn bind(chord: Chord, action: ControlAction) -> KeyBinding {
        KeyBinding { chord, action }
    }

    #[test]
    fn the_shows_own_keys_work_from_fields_and_not_behind_dialogs() {
        assert_eq!(key("ctrl-s", Mode::Edit, Focused::TextField), Some(Key::Save));
        assert_eq!(key("ctrl-s", Mode::Show, Focused::Control), Some(Key::Save));
        assert_eq!(key("ctrl-shift-s", Mode::Edit, Focused::Control), Some(Key::SaveAs));
        assert_eq!(key("ctrl-n", Mode::Edit, Focused::TextField), Some(Key::NewShow));
        assert_eq!(key("ctrl-o", Mode::Show, Focused::Control), Some(Key::OpenShow));
        assert_eq!(key("ctrl-alt-s", Mode::Edit, Focused::TextField), None, "AltGr types");
        let mut in_dialog = situation(Mode::Edit, Focused::Control, &[]);
        in_dialog.in_dialog = true;
        let take = |name| global_key(&Keystroke::parse(name).unwrap(), &in_dialog);
        assert_eq!(take("ctrl-o"), Some(Key::Nothing));
        assert_eq!(take("ctrl-n"), Some(Key::Nothing));
        assert_eq!(take("ctrl-s"), Some(Key::Save));
    }

    #[test]
    fn go_panic_and_the_list_keys() {
        assert_eq!(action("space", Mode::Edit, Focused::Control), Some(Action::Go));
        assert_eq!(action("escape", Mode::Edit, Focused::Control), Some(Action::Panic));
        assert_eq!(action("shift-escape", Mode::Show, Focused::Control), Some(Action::Panic));
        assert_eq!(key("down", Mode::Show, Focused::Control), Some(Key::Move(Move::By(1), false)));
        assert_eq!(key("shift-up", Mode::Edit, Focused::Control), Some(Key::Move(Move::By(-1), true)));
        assert_eq!(key("shift-up", Mode::Show, Focused::Control), Some(Key::Move(Move::By(-1), false)));
        assert_eq!(key("home", Mode::Show, Focused::Control), Some(Key::Move(Move::Start, false)));
        assert_eq!(key("ctrl-down", Mode::Show, Focused::Control), Some(Key::Move(Move::NextScene, false)));
        assert_eq!(key("ctrl-space", Mode::Show, Focused::Control), None);
        assert_eq!(key("enter", Mode::Show, Focused::Control), None);
    }

    #[test]
    fn the_bound_transport_keys() {
        assert_eq!(action("f", Mode::Show, Focused::Control), Some(Action::FadeAll));
        assert_eq!(action("pause", Mode::Show, Focused::Control), Some(Action::TogglePauseAll));
        assert_eq!(action("shift-f", Mode::Show, Focused::Control), None);
        let keys = [
            bind(Chord::new("F12", ""), ControlAction::StopAll),
            bind(Chord::new("KeyP", "p").ctrl().shift(), ControlAction::PauseAll),
            bind(Chord::new("Digit1", "1"), ControlAction::ResumeAll),
        ];
        let take = |name| {
            global_key(&Keystroke::parse(name).unwrap(), &situation(Mode::Show, Focused::Control, &keys))
        };
        assert_eq!(take("f12"), Some(Key::Act(Action::StopAll)));
        assert_eq!(take("ctrl-shift-p"), Some(Key::Act(Action::PauseAll)));
        assert_eq!(take("1"), Some(Key::Act(Action::ResumeAll)));
        assert_eq!(take("space"), None, "GO only where it is bound");
    }

    #[test]
    fn actions_on_the_selected_cue() {
        let mut keys = default_keys();
        keys.push(bind(Chord::new("KeyV", "v"), ControlAction::VolumeUp));
        let cue = CueId::new();
        let take = |name, selected| {
            let now = Situation {
                selected,
                has_selection: selected.is_some(),
                ..situation(Mode::Show, Focused::Control, &keys)
            };
            global_key(&Keystroke::parse(name).unwrap(), &now)
        };
        assert_eq!(take("k", None), None, "nothing to act on");
        assert_eq!(take("k", Some(cue)), Some(Key::Act(Action::TogglePauseCue(cue))));
        assert_eq!(take("v", Some(cue)), Some(Key::Step(Action::VolumeUp(cue))));
        assert_eq!(take("delete", Some(cue)), Some(Key::Step(Action::StopCue(cue))));
        assert_eq!(take("ctrl-g", None), Some(Key::FocusGoto));
        assert!(Key::Step(Action::VolumeUp(cue)).repeats() && !Key::Act(Action::Go).repeats());
    }

    #[test]
    fn the_edit_shortcuts() {
        let keys = default_keys();
        let take = |name, has_selection| {
            let now = Situation { has_selection, ..situation(Mode::Edit, Focused::Control, &keys) };
            global_key(&Keystroke::parse(name).unwrap(), &now)
        };
        assert_eq!(take("ctrl-z", false), Some(Key::Undo));
        assert_eq!(take("ctrl-shift-z", false), Some(Key::Redo));
        assert_eq!(take("ctrl-y", false), Some(Key::Redo));
        assert_eq!(take("ctrl-c", false), None);
        assert_eq!(take("ctrl-c", true), Some(Key::Copy));
        assert_eq!(take("ctrl-x", true), Some(Key::Cut));
        assert_eq!(take("ctrl-shift-v", false), Some(Key::Paste(true)));
        assert_eq!(take("ctrl-a", false), Some(Key::SelectAll));
        assert_eq!(take("delete", false), None);
        assert_eq!(take("delete", true), Some(Key::Delete));
        let show = situation(Mode::Show, Focused::Control, &keys);
        assert_eq!(global_key(&Keystroke::parse("ctrl-z").unwrap(), &show), None, "not in show mode");
    }

    #[test]
    fn a_text_field_keeps_its_keys_but_not_go_in_show_mode() {
        assert_eq!(key("space", Mode::Edit, Focused::TextField), None);
        assert_eq!(key("down", Mode::Edit, Focused::TextField), None);
        assert_eq!(key("ctrl-a", Mode::Edit, Focused::TextField), None);
        assert_eq!(action("escape", Mode::Edit, Focused::TextField), Some(Action::Panic));
        assert_eq!(action("space", Mode::Show, Focused::TextField), Some(Action::Go));
        assert_eq!(key("f", Mode::Show, Focused::TextField), None);
        assert_eq!(key("down", Mode::Show, Focused::TextField), None);
    }

    /// Behind a dialog the list's keys, the clipboard and "Go to" do nothing; GO, panic and the transport keys still
    /// act. A dialog's control reached with Tab keeps Space in edit mode, not in show mode, and never Esc.
    #[test]
    fn keys_behind_a_dialog() {
        let mut keys = default_keys();
        keys.push(bind(Chord::new("KeyG", "g").ctrl(), ControlAction::FocusGoto));
        let take = |name, mode, focused| {
            let now = Situation { in_dialog: true, has_selection: true, ..situation(mode, focused, &keys) };
            global_key(&Keystroke::parse(name).unwrap(), &now)
        };
        for name in ["down", "home", "ctrl-up", "delete", "ctrl-c", "ctrl-v", "ctrl-z", "ctrl-g"] {
            assert_eq!(take(name, Mode::Edit, Focused::Control), None, "{name}");
        }
        assert_eq!(take("space", Mode::Edit, Focused::Control), Some(Key::Act(Action::Go)));
        assert_eq!(take("f", Mode::Edit, Focused::Control), Some(Key::Act(Action::FadeAll)));
        assert_eq!(take("space", Mode::Edit, Focused::Tabbed), None, "the button clicks");
        assert_eq!(take("f", Mode::Show, Focused::Tabbed), None);
        assert_eq!(take("space", Mode::Show, Focused::Tabbed), Some(Key::Act(Action::Go)));
        assert_eq!(take("escape", Mode::Edit, Focused::Tabbed), Some(Key::Act(Action::Panic)));
    }

    /// The waveform dialog: Space plays (not from a field, nor from a control reached with Tab while editing; GO
    /// wins in show mode), Ctrl+Z/Y step through its draft.
    #[test]
    fn the_waveform_dialog_takes_space_and_undo() {
        let keys = default_keys();
        let take = |name, mode, focused| {
            let now = Situation {
                in_dialog: true,
                dialog_undo: true,
                player: true,
                ..situation(mode, focused, &keys)
            };
            global_key(&Keystroke::parse(name).unwrap(), &now)
        };
        assert_eq!(take("space", Mode::Edit, Focused::Control), Some(Key::Player));
        assert_eq!(take("shift-space", Mode::Edit, Focused::Control), Some(Key::Player));
        assert_eq!(take("space", Mode::Edit, Focused::Tabbed), None);
        assert_eq!(take("space", Mode::Edit, Focused::TextField), None);
        assert_eq!(take("ctrl-space", Mode::Edit, Focused::Control), None);
        assert_eq!(take("space", Mode::Show, Focused::Control), Some(Key::Act(Action::Go)), "GO wins");
        assert_eq!(take("ctrl-z", Mode::Edit, Focused::Control), Some(Key::Undo));
        assert_eq!(take("ctrl-y", Mode::Edit, Focused::Control), Some(Key::Redo));
        assert_eq!(take("ctrl-c", Mode::Edit, Focused::Control), None);
        assert_eq!(take("f", Mode::Edit, Focused::Control), Some(Key::Act(Action::FadeAll)));
    }

    /// Hotkeys come after everything bound and the list's keys; not from a text field or a dialog's control reached
    /// with Tab, but behind a dialog; several cues with the same key all start.
    #[test]
    fn cue_hotkeys() {
        let keys = default_keys();
        let cue = |chord: Option<Chord>| Cue {
            hotkey: chord,
            ..Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))
        };
        let cues = [
            cue(Some(Chord::new("KeyR", "r"))),
            cue(Some(Chord::new("F5", "").shift())),
            cue(Some(Chord::new("KeyR", "r"))),
            cue(None),
            // A bound key (FADE ALL) is never a hotkey.
            cue(Some(Chord::new("KeyF", "f"))),
        ];
        let take = |name, mode, focused, in_dialog| {
            let now = Situation { cues: &cues, in_dialog, ..situation(mode, focused, &keys) };
            global_key(&Keystroke::parse(name).unwrap(), &now)
        };
        assert_eq!(take("r", Mode::Show, Focused::Control, false), Some(Key::Hotkey));
        assert_eq!(take("r", Mode::Edit, Focused::Control, true), Some(Key::Hotkey));
        assert_eq!(take("shift-f5", Mode::Show, Focused::Control, false), Some(Key::Hotkey));
        assert_eq!(take("f5", Mode::Show, Focused::Control, false), None);
        assert_eq!(take("shift-r", Mode::Show, Focused::Control, false), None);
        assert_eq!(take("r", Mode::Show, Focused::TextField, false), None);
        assert_eq!(take("r", Mode::Edit, Focused::Tabbed, true), None);
        assert_eq!(take("f", Mode::Show, Focused::Control, false), Some(Key::Act(Action::FadeAll)));
        let r = Keystroke::parse("r").unwrap();
        let started: Vec<CueId> = hotkey_cues(&cues, &r).map(|cue| cue.id).collect();
        assert_eq!(started, [cues[0].id, cues[2].id]);
    }

    #[test]
    fn a_press_becomes_a_chord_that_matches_it() {
        let chord = |name| chord_of(&Keystroke::parse(name).unwrap()).unwrap();
        let f5 = chord("ctrl-shift-f5");
        assert_eq!((f5.code.as_str(), f5.ctrl, f5.shift, f5.alt), ("F5", true, true, false));
        assert_eq!((chord("space").code.as_str(), chord("space").label.as_str()), ("Space", " "));
        assert_eq!(chord("up").code, "ArrowUp");
        assert_eq!(chord("k").label, "k");
        assert!(chord("k").code.starts_with("Key"), "a letter has a letter key's code");
        for name in ["ctrl-shift-f5", "space", "up", "delete", "alt-k", "1", "pause", "scrolllock"] {
            assert!(matches(&chord(name), &Keystroke::parse(name).unwrap()), "{name}");
        }
        assert_eq!(key_parts(&f5), [t!("key.ctrl"), t!("key.shift"), "F5".to_owned()]);
        assert_eq!(code_of_name("f13").as_deref(), Some("F13"));
        assert_eq!(code_of_name("scrolllock").as_deref(), Some("ScrollLock"));
        assert_eq!(code_of_name("ü"), None);
        // The numpad's keys are told apart from the top row's (on Windows, where GPUI names them).
        let one = chord("numpad1");
        assert_eq!((one.code.as_str(), key_label(&one).as_str()), ("Numpad1", "Num 1"));
        assert_eq!(chord("ctrl-numpaddecimal").code, "NumpadDecimal");
        assert_eq!(code_of_name("numpadenter"), None);
        assert!(!matches(&chord("1"), &Keystroke::parse("numpad1").unwrap()));
        if cfg!(windows) {
            assert!(matches(&one, &Keystroke::parse("numpad1").unwrap()));
            assert!(!matches(&one, &Keystroke::parse("1").unwrap()));
        }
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
