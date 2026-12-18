//! Global shortcuts: the actions keyboard and MIDI bindings trigger, the
//! default keys and the rules for binding them. Esc is always panic (fixed,
//! see [`PANIC_KEY`]); further keys and MIDI can be bound to it. The UI resolves keys itself
//! (it has the selection and must stop the browser's default at once); the
//! bindings and their checks live here.

use jq_show::{Chord, CueId};
use serde::{Deserialize, Serialize};

use crate::runner::Action;

/// Actions that can be bound to keys and (all but the UI's own) to MIDI. Those on
/// the selected cue go through the UI, which knows the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlAction {
    Go,
    StopAll,
    Panic,
    /// Takes back the last GO.
    Oops,
    /// Stops everything and puts the playhead on the first cue (the show's edits stay).
    ResetShow,
    FadeAll,
    PauseAll,
    ResumeAll,
    TogglePauseAll,
    PlayheadNext,
    PlayheadPrev,
    /// The playhead by scenes (Ctrl+Up and Down move the selection so).
    SceneNext,
    ScenePrev,
    PlayheadToRunning,
    /// Turns the soundboard's page.
    PageNext,
    PagePrev,
    StopPreview,
    // On the selected cue:
    Preview,
    TogglePauseCue,
    StopCue,
    FadeCue,
    RestartCue,
    ExitLoopCue,
    NextItem,
    /// Breaks off the fade-out to a stop of the selected cue.
    KeepCue,
    /// Breaks off what the selected cue would still start (post-wait, auto-follow …).
    CancelFollowCue,
    JumpBack,
    JumpForward,
    JumpEnd,
    VolumeUp,
    VolumeDown,
    PanLeft,
    PanRight,
    RateUp,
    RateDown,
    // Of the UI alone (keys only):
    /// Focuses the "Go to" field of the cue list toolbar.
    FocusGoto,
    /// Asks for a time to load or start the selected cue at.
    LoadAtCue,
}

impl ControlAction {
    /// Works on the UI itself (it focuses a field or opens a dialog to type into): keys only.
    pub fn keys_only(self) -> bool {
        matches!(self, ControlAction::FocusGoto | ControlAction::LoadAtCue)
    }

    /// Works on the selected cue, which only the UI knows: from MIDI the UI
    /// carries it out.
    pub fn on_selected_cue(self) -> bool {
        !self.keys_only() && self.action(None).is_none()
    }

    /// The runner's action; `None` if it needs a cue and `selected` is none,
    /// or if it is the UI's own.
    pub fn action(self, selected: Option<CueId>) -> Option<Action> {
        use ControlAction as C;
        Some(match self {
            C::Go => Action::Go,
            C::StopAll => Action::StopAll,
            C::Panic => Action::Panic,
            C::Oops => Action::Oops,
            C::ResetShow => Action::ResetShow,
            C::FadeAll => Action::FadeAll,
            C::PauseAll => Action::PauseAll,
            C::ResumeAll => Action::ResumeAll,
            C::TogglePauseAll => Action::TogglePauseAll,
            C::PlayheadNext => Action::PlayheadNext,
            C::PlayheadPrev => Action::PlayheadPrev,
            C::SceneNext => Action::SceneNext,
            C::ScenePrev => Action::ScenePrev,
            C::PlayheadToRunning => Action::PlayheadToRunning,
            C::PageNext => Action::PageNext,
            C::PagePrev => Action::PagePrev,
            C::StopPreview => Action::StopPreview,
            C::FocusGoto | C::LoadAtCue => return None,
            on_cue => {
                let cue = selected?;
                match on_cue {
                    C::Preview => Action::Preview(cue),
                    C::TogglePauseCue => Action::TogglePauseCue(cue),
                    C::StopCue => Action::StopCue(cue),
                    C::FadeCue => Action::FadeCue(cue),
                    C::RestartCue => Action::RestartCue(cue),
                    C::ExitLoopCue => Action::ExitLoopCue(cue),
                    C::NextItem => Action::NextItem(cue),
                    C::KeepCue => Action::KeepCue(cue),
                    C::CancelFollowCue => Action::CancelFollow(cue),
                    C::JumpBack => Action::JumpBack(cue),
                    C::JumpForward => Action::JumpForward(cue),
                    C::JumpEnd => Action::JumpEnd(cue),
                    C::VolumeUp => Action::VolumeUp(cue),
                    C::VolumeDown => Action::VolumeDown(cue),
                    C::PanLeft => Action::PanLeft(cue),
                    C::PanRight => Action::PanRight(cue),
                    C::RateUp => Action::RateUp(cue),
                    C::RateDown => Action::RateDown(cue),
                    _ => unreachable!("handled above"),
                }
            }
        })
    }
}

/// A key bound to a global action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyBinding {
    pub chord: Chord,
    pub action: ControlAction,
}

/// The key that always panics (also with Shift, like all fixed keys), besides the keys bound to [`ControlAction::Panic`].
pub const PANIC_KEY: &str = "Escape";

/// Keys per action at most (a fixed key such as [`PANIC_KEY`] does not count).
pub const KEYS_PER_ACTION: usize = 2;

/// The keys of a new machine (the transport keys from before they could be
/// changed).
pub fn default_keys() -> Vec<KeyBinding> {
    let bind = |code: &str, label: &str, action| KeyBinding { chord: Chord::new(code, label), action };
    vec![
        bind("Space", " ", ControlAction::Go),
        bind("KeyF", "f", ControlAction::FadeAll),
        bind("Pause", "Pause", ControlAction::TogglePauseAll),
        bind("KeyK", "k", ControlAction::TogglePauseCue),
        bind("KeyP", "p", ControlAction::Preview),
        KeyBinding { chord: Chord::new("KeyG", "g").ctrl(), action: ControlAction::FocusGoto },
    ]
}

/// Letters that with Ctrl are the app's own commands (save, open, undo,
/// clipboard, the settings' search …), by the letter on the key, whatever its position.
const FIXED_CTRL_LETTERS: [&str; 10] = ["s", "n", "o", "z", "y", "c", "x", "v", "a", "f"];
/// Panic and the keys of the list (Left and Right open and close groups), of focus and of the context menu, with or
/// without Shift.
const FIXED_CODES: [&str; 12] = [
    PANIC_KEY,
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Home",
    "End",
    "Delete",
    "Tab",
    "Enter",
    "NumpadEnter",
    "ContextMenu",
];
/// Keys fixed only with Shift: Shift+F10 opens the context menu, as the Menu key does.
const FIXED_SHIFTED_CODES: [&str; 1] = ["F10"];
/// Keys fixed with Ctrl, with or without Shift: Ctrl+Up and Down move the selection by scenes.
const FIXED_CTRL_CODES: [&str; 2] = ["ArrowUp", "ArrowDown"];

/// Keys the app keeps for itself (Esc always panics); they cannot be bound.
pub fn fixed_keys() -> Vec<Chord> {
    let ctrl = FIXED_CTRL_LETTERS.iter().map(|l| Chord::new(&format!("Key{}", l.to_uppercase()), l).ctrl());
    let plain = FIXED_CODES.iter().map(|c| Chord::new(c, ""));
    let shifted = FIXED_SHIFTED_CODES.iter().map(|c| Chord::new(c, "").shift());
    let ctrl_codes = FIXED_CTRL_CODES.iter().map(|c| Chord::new(c, "").ctrl());
    ctrl.chain(ctrl_codes).chain(plain).chain(shifted).collect()
}

/// True if the app keeps `chord` for itself (see [`fixed_keys`]).
pub fn is_fixed(chord: &Chord) -> bool {
    if chord.ctrl && !chord.alt {
        // The letter as recorded on this machine's layout; the code if there is none.
        let letter = if chord.label.chars().count() == 1 {
            chord.label.to_lowercase()
        } else {
            chord.code.strip_prefix("Key").unwrap_or("").to_lowercase()
        };
        if FIXED_CTRL_LETTERS.contains(&letter.as_str()) || FIXED_CTRL_CODES.contains(&chord.code.as_str()) {
            return true;
        }
    }
    let code = chord.code.as_str();
    !chord.ctrl
        && !chord.alt
        && (FIXED_CODES.contains(&code) || (chord.shift && FIXED_SHIFTED_CODES.contains(&code)))
}

/// The global action on `chord`, if any.
pub fn bound(keys: &[KeyBinding], chord: &Chord) -> Option<ControlAction> {
    keys.iter().find(|b| b.chord.same(chord)).map(|b| b.action)
}

/// Why key bindings are refused (the UI words it).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KeyError {
    KeyMissing {
        action: ControlAction,
    },
    /// The key is reserved (Esc, the editing shortcuts, …).
    KeyFixed {
        key: Chord,
    },
    KeyTaken {
        key: Chord,
        action: ControlAction,
    },
    TooManyKeys {
        action: ControlAction,
        max: usize,
    },
}

/// Refuses bindings with an empty or fixed key, a key used twice, or more
/// than [`KEYS_PER_ACTION`] keys for one action.
pub fn check_keys(keys: &[KeyBinding]) -> Result<(), KeyError> {
    for (i, b) in keys.iter().enumerate() {
        if b.chord.code.trim().is_empty() {
            return Err(KeyError::KeyMissing { action: b.action });
        }
        if is_fixed(&b.chord) {
            return Err(KeyError::KeyFixed { key: b.chord.clone() });
        }
        if let Some(other) = keys[..i].iter().find(|o| o.chord.same(&b.chord)) {
            return Err(KeyError::KeyTaken { key: b.chord.clone(), action: other.action });
        }
        if keys[..=i].iter().filter(|o| o.action == b.action).count() > KEYS_PER_ACTION {
            return Err(KeyError::TooManyKeys { action: b.action, max: KEYS_PER_ACTION });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_the_old_transport_keys() {
        let keys = default_keys();
        assert_eq!(check_keys(&keys), Ok(()));
        assert_eq!(bound(&keys, &Chord::new("Space", "")), Some(ControlAction::Go));
        assert_eq!(
            bound(&keys, &Chord::new("KeyF", "F")),
            Some(ControlAction::FadeAll),
            "label does not count"
        );
        assert_eq!(bound(&keys, &Chord::new("KeyF", "f").shift()), None, "modifiers count");
        assert!(keys.iter().all(|b| b.action != ControlAction::Panic), "Esc is fixed");
    }

    #[test]
    fn checks_refuse_bad_bindings() {
        let go = |chord: Chord| KeyBinding { chord, action: ControlAction::Go };
        let three = [go(Chord::new("F1", "")), go(Chord::new("F2", "")), go(Chord::new("F3", ""))];
        assert!(check_keys(&three).is_err());
        assert!(check_keys(&three[..2]).is_ok());
        assert!(check_keys(&[go(Chord::new("KeyS", "s").ctrl())]).is_err(), "Ctrl+S saves");
        // QWERTZ: the key labelled Z sits where QWERTY has Y.
        assert!(check_keys(&[go(Chord::new("KeyY", "z").ctrl())]).is_err(), "Ctrl+Z undoes");
        assert!(check_keys(&[go(Chord::new("KeyZ", "y").ctrl().shift())]).is_err());
        assert!(check_keys(&[go(Chord::new("KeyB", "b").ctrl())]).is_ok());
        assert!(check_keys(&[go(Chord::new("ArrowUp", ""))]).is_err());
        assert!(check_keys(&[go(Chord::new("ArrowUp", "").ctrl())]).is_err(), "Ctrl+Up moves by scenes");
        assert!(check_keys(&[go(Chord::new("ArrowDown", "").ctrl().shift())]).is_err());
        let mut alt = Chord::new("ArrowUp", "").ctrl();
        alt.alt = true;
        assert!(check_keys(&[go(alt)]).is_ok(), "Ctrl+Alt+Up is free");
        assert!(check_keys(&[go(Chord::new("ArrowLeft", ""))]).is_err(), "Left closes a group");
        assert!(check_keys(&[go(Chord::new("ArrowRight", "").ctrl())]).is_ok());
        let panic = |chord: Chord| KeyBinding { chord, action: ControlAction::Panic };
        assert!(check_keys(&[panic(Chord::new(PANIC_KEY, "Escape"))]).is_err(), "Esc is panic anyway");
        assert!(check_keys(&[panic(Chord::new(PANIC_KEY, "").shift())]).is_err());
        let two = [panic(Chord::new("F11", "")), panic(Chord::new("F12", ""))];
        assert!(check_keys(&two).is_ok(), "two keys besides Esc");
        assert!(check_keys(&[go(Chord::new("", ""))]).is_err());
        let twice = [
            go(Chord::new("F1", "")),
            KeyBinding { chord: Chord::new("F1", ""), action: ControlAction::StopAll },
        ];
        assert!(check_keys(&twice).is_err());
    }

    #[test]
    fn selected_cue_actions_need_a_cue() {
        assert!(ControlAction::Preview.on_selected_cue() && !ControlAction::Preview.keys_only());
        assert!(!ControlAction::Go.keys_only() && !ControlAction::Go.on_selected_cue());
        assert!(ControlAction::FocusGoto.keys_only(), "the UI's own");
        assert!(!ControlAction::FocusGoto.on_selected_cue());
        assert_eq!(ControlAction::FocusGoto.action(Some(CueId::new())), None);
        assert_eq!(ControlAction::Preview.action(None), None);
        let id = CueId::new();
        assert_eq!(ControlAction::RateUp.action(Some(id)), Some(Action::RateUp(id)));
        assert_eq!(ControlAction::Go.action(Some(id)), Some(Action::Go));
    }

    const ALL: [ControlAction; 37] = {
        use ControlAction as C;
        [
            C::Go,
            C::StopAll,
            C::Panic,
            C::Oops,
            C::ResetShow,
            C::FadeAll,
            C::PauseAll,
            C::ResumeAll,
            C::TogglePauseAll,
            C::PlayheadNext,
            C::PlayheadPrev,
            C::SceneNext,
            C::ScenePrev,
            C::PlayheadToRunning,
            C::PageNext,
            C::PagePrev,
            C::StopPreview,
            C::Preview,
            C::TogglePauseCue,
            C::StopCue,
            C::FadeCue,
            C::RestartCue,
            C::ExitLoopCue,
            C::NextItem,
            C::KeepCue,
            C::CancelFollowCue,
            C::JumpBack,
            C::JumpForward,
            C::JumpEnd,
            C::VolumeUp,
            C::VolumeDown,
            C::PanLeft,
            C::PanRight,
            C::RateUp,
            C::RateDown,
            C::FocusGoto,
            C::LoadAtCue,
        ]
    };

    #[test]
    fn cue_actions_act_on_the_selected_cue() {
        let id = CueId::new();
        for action in ALL {
            let Some(with) = action.action(Some(id)) else {
                assert!(action.keys_only(), "only the UI's own has no runner action: {action:?}");
                continue;
            };
            let on_cue = format!("{with:?}").contains(&format!("{id:?}"));
            assert_eq!(on_cue, action.on_selected_cue(), "{action:?} → {with:?}");
            // The same action on another cue is another runner action.
            assert_eq!(with == action.action(Some(CueId::new())).unwrap(), !on_cue, "{action:?}");
        }
    }

    #[test]
    fn fixed_keys_cannot_be_bound() {
        for chord in fixed_keys() {
            assert!(is_fixed(&chord), "{chord:?}");
            let shifted = Chord { shift: true, ..chord.clone() };
            assert!(is_fixed(&shifted), "also with Shift: {chord:?}");
            let binding = KeyBinding { chord, action: ControlAction::StopAll };
            assert!(check_keys(&[binding]).is_err());
        }
        // Ctrl+Alt is AltGr on many layouts: AltGr+S is no save.
        let mut alt_gr = Chord::new("KeyS", "s").ctrl();
        alt_gr.alt = true;
        assert!(!is_fixed(&alt_gr));
        assert!(!is_fixed(&Chord::new("KeyS", "s")), "a plain letter is free");
        // A Ctrl key whose recorded label is no single letter goes by its code.
        assert!(is_fixed(&Chord::new("KeyV", "").ctrl()));
        assert!(!is_fixed(&Chord::new("Digit1", "").ctrl()));
        // Ctrl+F searches the settings.
        assert!(is_fixed(&Chord::new("KeyF", "f").ctrl()));
        // The context menu's keys: the Menu key, and F10 only with Shift.
        assert!(is_fixed(&Chord::new("ContextMenu", "")));
        assert!(is_fixed(&Chord::new("F10", "").shift()));
        assert!(!is_fixed(&Chord::new("F10", "")), "plain F10 is free");
    }

    #[test]
    fn refusals_name_the_key_and_the_action() {
        let bind = |chord: Chord, action| KeyBinding { chord, action };
        assert_eq!(
            check_keys(&[bind(Chord::new(" ", ""), ControlAction::FadeAll)]),
            Err(KeyError::KeyMissing { action: ControlAction::FadeAll })
        );
        let save = Chord::new("KeyS", "s").ctrl();
        assert_eq!(
            check_keys(&[bind(save.clone(), ControlAction::Go)]),
            Err(KeyError::KeyFixed { key: save })
        );
        assert_eq!(
            check_keys(&[
                bind(Chord::new("F1", ""), ControlAction::Go),
                bind(Chord::new("F1", ""), ControlAction::StopAll)
            ]),
            Err(KeyError::KeyTaken { key: Chord::new("F1", ""), action: ControlAction::Go })
        );
        let go = |code| bind(Chord::new(code, ""), ControlAction::Go);
        assert_eq!(
            check_keys(&[go("F1"), go("F2"), go("F3")]),
            Err(KeyError::TooManyKeys { action: ControlAction::Go, max: 2 })
        );
    }
}
