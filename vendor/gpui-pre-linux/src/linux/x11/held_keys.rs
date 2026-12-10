//! jq-player patch: which keys are down, so that a key press says whether it is an automatic repeat
//! (`KeyDownEvent::is_held`), as on Wayland, Windows and macOS.

use std::collections::{HashMap, HashSet};

/// The longest time in milliseconds (the server's) between the release and the press of an automatic repeat, for a
/// server that sends both for each one.
const REPEAT_GAP: u32 = 20;

/// The keys that are down, by X11 keycode: modifiers may change while a key repeats, its code stays.
#[derive(Debug, Default)]
pub(crate) struct HeldKeys {
    down: HashSet<u8>,
    /// The keys among `down` whose last press was a repeat.
    repeating: HashSet<u8>,
    /// When keys went up, on the server's clock.
    released: HashMap<u8, u32>,
}

impl HeldKeys {
    pub(crate) fn press(&mut self, code: u8, time: u32) {
        let again = self
            .released
            .remove(&code)
            .is_some_and(|released| time.wrapping_sub(released) <= REPEAT_GAP);
        if !self.down.insert(code) || again {
            self.repeating.insert(code);
        }
    }

    pub(crate) fn release(&mut self, code: u8, time: u32) {
        self.down.remove(&code);
        self.repeating.remove(&code);
        self.released.insert(code, time);
    }

    /// Forgets every key. After the keyboard focus is lost, releases no longer arrive.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Whether the last press of this key was an automatic repeat.
    pub(crate) fn is_repeat(&self, code: u8) -> bool {
        self.repeating.contains(&code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACE: u8 = 65;
    const SHIFT: u8 = 50;

    /// Presses a key and says whether that was a repeat.
    fn press(keys: &mut HeldKeys, code: u8, time: u32) -> bool {
        keys.press(code, time);
        keys.is_repeat(code)
    }

    #[test]
    fn a_held_key_repeats_until_it_is_released() {
        let mut keys = HeldKeys::default();
        assert!(!press(&mut keys, SPACE, 1000));
        assert!(press(&mut keys, SPACE, 1660));
        assert!(press(&mut keys, SPACE, 1700));
        keys.release(SPACE, 1710);
        assert!(!press(&mut keys, SPACE, 1800));
    }

    #[test]
    fn another_key_does_not_end_the_repeat() {
        let mut keys = HeldKeys::default();
        assert!(!press(&mut keys, SPACE, 1000));
        assert!(!press(&mut keys, SHIFT, 1100));
        assert!(press(&mut keys, SPACE, 1660));
        keys.release(SHIFT, 1670);
        assert!(press(&mut keys, SPACE, 1700));
    }

    #[test]
    fn a_release_and_press_at_once_are_a_repeat() {
        let mut keys = HeldKeys::default();
        assert!(!press(&mut keys, SPACE, u32::MAX - 5));
        keys.release(SPACE, u32::MAX);
        assert!(press(&mut keys, SPACE, 0));
        keys.release(SPACE, 40);
        assert!(press(&mut keys, SPACE, 40));
        keys.release(SPACE, 50);
        assert!(!press(&mut keys, SPACE, 100));
    }

    #[test]
    fn a_lost_focus_forgets_the_keys() {
        let mut keys = HeldKeys::default();
        keys.press(SPACE, 1000);
        keys.clear();
        assert!(!press(&mut keys, SPACE, 1010));
    }
}
