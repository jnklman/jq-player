//! A key press as a [`Chord`] and whether it is one: by the physical key where the platform tells it, else by the key's
//! name or character.

use jq_show::Chord;

use super::Press;

/// Whether `press` is the chord: the same key, Ctrl (or Cmd), Shift and Alt alike.
pub(super) fn matches(chord: &Chord, press: &Press) -> bool {
    let modifiers = press.modifiers();
    if chord.ctrl != (modifiers.control || modifiers.platform)
        || chord.shift != modifiers.shift
        || chord.alt != modifiers.alt
    {
        return false;
    }
    if let Some(physical) = press.physical {
        return chord.code == physical.code;
    }
    match key_name(&chord.code) {
        Some(name) => press.keystroke.key == name,
        None => character(chord).is_some_and(|character| press.keystroke.key == character.to_lowercase()),
    }
}

/// Without the physical key: GPUI's name of the key a chord's code names; `None` for one matched by its character
/// or not known.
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
        _ if is_function_key(code) => return Some(code.to_lowercase()),
        _ => return None,
    };
    Some(name.to_owned())
}

/// F1 … F24.
pub(super) fn is_function_key(code: &str) -> bool {
    code.strip_prefix('F')
        .is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
}

/// Without the physical key: the character a character key had when it was recorded; else the one its code names on
/// a US layout ("KeyF", "Digit1").
pub(super) fn character(chord: &Chord) -> Option<String> {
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

/// The chord of a key press: the key's code with Ctrl (or Cmd), Shift and Alt, and what it types (or, for a key that
/// types nothing, its code) as the label; `None` for a key it cannot name.
pub fn chord_of(press: &Press) -> Option<Chord> {
    let keystroke = &press.keystroke;
    let code = match press.physical {
        Some(physical) => physical.code.to_owned(),
        None => code_of_name(&keystroke.key).or_else(|| single(&keystroke.key).map(code_of_character))?,
    };
    let label = if code == "Space" {
        " ".to_owned()
    } else if let Some(typed) = keystroke.key_char.as_deref().filter(|typed| single(typed).is_some()) {
        typed.to_owned()
    } else if single(&keystroke.key).is_some() {
        keystroke.key.clone()
    } else {
        code.clone()
    };
    let modifiers = press.modifiers();
    Some(Chord {
        code,
        ctrl: modifiers.control || modifiers.platform,
        shift: modifiers.shift,
        alt: modifiers.alt,
        label,
    })
}

/// The one character of `text`, if it is one that can be seen.
fn single(text: &str) -> Option<char> {
    let mut chars = text.chars();
    chars.next().filter(|c| chars.next().is_none() && !c.is_control())
}

/// Without the physical key: the code of a key GPUI names (the inverse of [`key_name`]); `None` for a character key.
pub(super) fn code_of_name(name: &str) -> Option<String> {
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
            return is_function_key(&upper).then_some(upper);
        }
    };
    Some(code.to_owned())
}

/// Without the physical key: the code of the key that types `character` on a US keyboard; a character that has none
/// there (`ü`) is its own code, which no other key has.
fn code_of_character(character: char) -> String {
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
