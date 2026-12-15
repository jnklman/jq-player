//! jq-player patch: the physical key of the key event being dispatched.
//!
//! [`Keystroke::key`] names a key by what it means (and, for character keys, by the character the layout gives it),
//! so the platform backends drop which key was pressed; and its modifiers leave out Shift where Shift made the
//! character ("!" for Shift+1). The backends put both here, the key as the web's `KeyboardEvent.code` ("KeyZ",
//! "Digit1", "Numpad1", "NumpadEnter"), around the dispatch of each key press and release, so a key listener can
//! ask for them with [`physical_key`]. `Keystroke`, the key events and GPUI's key binding matching are unchanged.

use std::cell::RefCell;
use std::sync::Mutex;

use crate::{Keystroke, Modifiers, PlatformInput};

/// A key press or release as the web tells it (`KeyboardEvent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysicalKey {
    /// The key's place on the keyboard, as `KeyboardEvent.code` names it: "KeyZ" is the key right of left Shift on a
    /// US keyboard, whatever the layout types with it.
    pub code: &'static str,
    /// Every modifier held, Shift included where the keystroke leaves it out.
    pub modifiers: Modifiers,
}

thread_local! {
    static CURRENT: RefCell<Option<(Keystroke, PhysicalKey)>> = const { RefCell::new(None) };
}

/// The physical key of the key press or release being dispatched with `keystroke`; `None` when the backend does not
/// know it, or for a keystroke that is not the one the platform is dispatching (one replayed by GPUI after a pending
/// multi-key binding).
pub fn physical_key(keystroke: &Keystroke) -> Option<PhysicalKey> {
    CURRENT.with_borrow(|current| {
        current
            .as_ref()
            .filter(|(current, _)| current == keystroke)
            .map(|(_, key)| *key)
    })
}

/// Makes `code` (with `modifiers`) the physical key of `input`, a key press or release, until it is dropped: a backend
/// holds it while it dispatches `input`; tests can do the same. What was there before is restored on drop, so scopes
/// may nest.
#[must_use = "the key is only known while the scope is held"]
pub struct PhysicalKeyScope {
    previous: Option<(Keystroke, PhysicalKey)>,
}

impl PhysicalKeyScope {
    /// Sets the physical key of `input`'s keystroke; other input, or no code, clears it.
    pub fn new(input: &PlatformInput, code: Option<&'static str>, modifiers: Modifiers) -> Self {
        let keystroke = match input {
            PlatformInput::KeyDown(event) => Some(&event.keystroke),
            PlatformInput::KeyUp(event) => Some(&event.keystroke),
            _ => None,
        };
        let entry = keystroke
            .zip(code)
            .map(|(keystroke, code)| (keystroke.clone(), PhysicalKey { code, modifiers }));
        Self {
            previous: CURRENT.replace(entry),
        }
    }
}

impl Drop for PhysicalKeyScope {
    fn drop(&mut self) {
        CURRENT.set(self.previous.take());
    }
}

/// The character each character key types on the keyboard layout in use, unshifted, by its physical key
/// ([`PhysicalKey::code`]): what is printed on the key ("z" for "KeyY" on a German layout). A backend that knows the
/// layout ([`set_layout_labels`]: Linux, on X11 and Wayland) keeps it current as the layout changes, before it calls
/// the `on_keyboard_layout_change` observers; empty where none does (Windows asks the system itself).
pub fn layout_labels() -> Vec<(&'static str, String)> {
    LAYOUT_LABELS.lock().map(|labels| labels.clone()).unwrap_or_default()
}

/// Sets what [`layout_labels`] answers; for the platform backends.
pub fn set_layout_labels(labels: Vec<(&'static str, String)>) {
    if let Ok(mut current) = LAYOUT_LABELS.lock() {
        *current = labels;
    }
}

static LAYOUT_LABELS: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());
