//! What the character keys type on the keyboard layout in use (`loadKeyLabels`, `learnKeyLabel` in
//! `app/src/lib/keys.svelte.ts`; the Tauri app's `key_labels.rs`), so a key is named by what is printed on it: a show
//! whose keys were recorded on a US keyboard names the key right of left Shift "Y" on a German one, where it types
//! "y", not "Z" as stored with the chord. Keys are named by their code (`KeyboardEvent.code`); what is not known falls
//! back to the label stored with the chord ([`crate::keys::key_label`]).
//!
//! Where it comes from: on Windows the system's layout of the UI thread (`ToUnicodeEx`), on Linux GPUI's backend,
//! which reads it from XKB on X11 and Wayland (`gpui::layout_labels`, our patch, `vendor/README.md`). Asked again when
//! the layout changes and when a window comes to the front; a plain press of a character key teaches its character
//! as typed right now (a second layout group the system was not asked about).

use std::collections::HashMap;
use std::sync::RwLock;

use gpui_kit::App;

use crate::keys::Press;

/// The characters by key code; read while drawing, written on the UI thread.
static LABELS: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);

/// What the key with `code` types, unshifted, if the layout is known.
pub fn label(code: &str) -> Option<String> {
    LABELS.read().ok()?.as_ref()?.get(code).cloned()
}

/// Asks the layout now and follows its changes; call once at start.
pub fn init(cx: &mut App) {
    load(cx);
    cx.on_keyboard_layout_change(load).detach();
}

/// Asks the layout again (a window came to the front: the layout may have been switched meanwhile); keeps what it knew
/// where the system tells nothing.
pub fn load(cx: &mut App) {
    let asked = platform::labels();
    if asked.is_empty() {
        return;
    }
    if replace(asked) {
        cx.refresh_windows();
    }
}

/// A plain press of a character key tells what it types on the layout active right now.
pub fn learn(press: &Press, cx: &mut App) {
    let Some(physical) = press.physical else { return };
    let modifiers = physical.modifiers;
    if modifiers.control || modifiers.alt || modifiers.shift || modifiers.platform {
        return;
    }
    let Some(typed) = press.keystroke.key_char.as_deref() else { return };
    let mut chars = typed.chars();
    if chars.next().is_none_or(char::is_control) || chars.next().is_some() {
        return;
    }
    if label(physical.code).as_deref() == Some(typed) {
        return;
    }
    if let Ok(mut labels) = LABELS.write() {
        labels.get_or_insert_default().insert(physical.code.to_owned(), typed.to_owned());
    }
    cx.refresh_windows();
}

/// Puts `next` in place of what was known; whether that changed anything.
fn replace(next: HashMap<String, String>) -> bool {
    let Ok(mut labels) = LABELS.write() else { return false };
    if labels.as_ref() == Some(&next) {
        return false;
    }
    *labels = Some(next);
    true
}

#[cfg(target_os = "linux")]
mod platform {
    use std::collections::HashMap;

    /// As GPUI's backend has it from XKB (the active layout group, on X11 and Wayland).
    pub fn labels() -> HashMap<String, String> {
        gpui_kit::layout_labels()
            .into_iter()
            .filter(|(_, text)| !text.trim().is_empty())
            .map(|(code, text)| (code.to_owned(), text))
            .collect()
    }
}

#[cfg(windows)]
mod platform {
    use std::collections::HashMap;

    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW, ToUnicodeEx,
    };

    /// `KeyboardEvent.code` of the character keys → their PC scan code (set 1).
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

    /// The unshifted character of each character key on the layout of this (the UI) thread.
    pub fn labels() -> HashMap<String, String> {
        SCAN_CODES.iter().filter_map(|&(code, scan)| Some((code.to_owned(), label(scan)?))).collect()
    }

    fn label(scan: u32) -> Option<String> {
        // SAFETY: plain Win32 calls with buffers that outlive them.
        unsafe {
            let layout = GetKeyboardLayout(0);
            let vk = MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK_EX, layout);
            if vk == 0 {
                return None;
            }
            let state = [0u8; 256];
            let mut text = [0u16; 8];
            // Flag 4: leaves the keyboard state (a pending dead key) as it is.
            let n = ToUnicodeEx(vk, scan, state.as_ptr(), text.as_mut_ptr(), text.len() as i32, 4, layout);
            // A dead key (n < 0) still writes its character.
            let len = match n {
                0 => return None,
                n if n < 0 => 1,
                n => n as usize,
            };
            let text = String::from_utf16_lossy(&text[..len]);
            (!text.trim().is_empty() && !text.chars().any(char::is_control)).then_some(text)
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    /// Not asked here: what plain presses teach.
    pub fn labels() -> std::collections::HashMap<String, String> {
        std::collections::HashMap::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    /// One process-wide table: only a key no other test names.
    fn a_layout_replaces_what_was_known() {
        let layout = || HashMap::from([("IntlBackslash".to_owned(), "<".to_owned())]);
        assert!(replace(layout()));
        assert_eq!(label("IntlBackslash").as_deref(), Some("<"));
        assert!(!replace(layout()), "the same again changes nothing");
    }

    /// Whatever the machine's layout, its letter keys each type one character that can be seen.
    #[cfg(windows)]
    #[test]
    fn windows_tells_what_the_letter_keys_type() {
        let labels = platform::labels();
        for code in ["KeyA", "KeyQ", "KeyY", "KeyZ", "KeyM"] {
            let text = labels.get(code).unwrap_or_else(|| panic!("{code} is known: {labels:?}"));
            assert_eq!(text.chars().count(), 1, "{code}: {text:?}");
        }
    }
}
