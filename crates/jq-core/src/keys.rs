//! Global shortcuts: the actions keyboard and MIDI bindings trigger, the
//! default keys and the rules for binding them. Esc is always panic (fixed,
//! see [`PANIC_KEY`]); further keys and MIDI can be bound to it. The UI resolves keys itself
//! (it has the selection, and a field may take a key first); the
//! bindings and their checks live here.

use std::sync::OnceLock;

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
    /// Of two computers with the same show, this one takes over from the other.
    TakeOver,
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
    PlayheadToSelected,
    Preview,
    TogglePauseCue,
    StopCue,
    FadeCue,
    RestartCue,
    ExitLoopCue,
    NextItem,
    /// Breaks off the fade-out to a stop of the selected cue.
    KeepCue,
    /// Breaks off what the selected cue would still start by its follow setting.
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
    /// Selects what the selected cue acts on or goes to.
    JumpToTarget,
    /// Arms the selected cues, or disarms them.
    ToggleArmed,
    /// Flags the selected cues, or takes their flags off.
    ToggleFlag,
    /// Between edit and show mode.
    ToggleMode,
    FullScreen,
    // Show a panel where it was last, or hide it.
    ToggleTransport,
    ToggleCues,
    ToggleActive,
    ToggleInspector,
    TogglePlayhead,
    ToggleStopwatches,
    ToggleSoundboard,
    ToggleMixer,
    ToggleCommands,
    /// Shows the command line and puts the focus in its field.
    FocusCommands,
}

impl ControlAction {
    /// Every action, in the order they are declared.
    pub const ALL: [Self; 54] = [
        Self::Go,
        Self::StopAll,
        Self::Panic,
        Self::Oops,
        Self::ResetShow,
        Self::TakeOver,
        Self::FadeAll,
        Self::PauseAll,
        Self::ResumeAll,
        Self::TogglePauseAll,
        Self::PlayheadNext,
        Self::PlayheadPrev,
        Self::SceneNext,
        Self::ScenePrev,
        Self::PlayheadToRunning,
        Self::PageNext,
        Self::PagePrev,
        Self::StopPreview,
        Self::PlayheadToSelected,
        Self::Preview,
        Self::TogglePauseCue,
        Self::StopCue,
        Self::FadeCue,
        Self::RestartCue,
        Self::ExitLoopCue,
        Self::NextItem,
        Self::KeepCue,
        Self::CancelFollowCue,
        Self::JumpBack,
        Self::JumpForward,
        Self::JumpEnd,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::PanLeft,
        Self::PanRight,
        Self::RateUp,
        Self::RateDown,
        Self::FocusGoto,
        Self::LoadAtCue,
        Self::JumpToTarget,
        Self::ToggleArmed,
        Self::ToggleFlag,
        Self::ToggleMode,
        Self::FullScreen,
        Self::ToggleTransport,
        Self::ToggleCues,
        Self::ToggleActive,
        Self::ToggleInspector,
        Self::TogglePlayhead,
        Self::ToggleStopwatches,
        Self::ToggleSoundboard,
        Self::ToggleMixer,
        Self::ToggleCommands,
        Self::FocusCommands,
    ];

    /// Works on the UI itself (what it shows, its selection) or edits the show from there: keys only.
    pub fn keys_only(self) -> bool {
        use ControlAction as C;
        matches!(
            self,
            C::FocusGoto
                | C::LoadAtCue
                | C::JumpToTarget
                | C::ToggleArmed
                | C::ToggleFlag
                | C::ToggleMode
                | C::FullScreen
                | C::ToggleTransport
                | C::ToggleCues
                | C::ToggleActive
                | C::ToggleInspector
                | C::TogglePlayhead
                | C::ToggleStopwatches
                | C::ToggleSoundboard
                | C::ToggleMixer
                | C::ToggleCommands
                | C::FocusCommands
        )
    }

    /// Works on the selected cues, which only the UI knows: from MIDI the UI
    /// carries it out.
    pub fn on_selected_cue(self) -> bool {
        !self.keys_only() && self != Self::TakeOver && self.action(None).is_none()
    }

    /// What the runner does for this action on the cues `selected`: it to each of them, or to the first what can only be
    /// done with one cue (the playhead, a preview).
    pub fn on_cues(self, selected: &[CueId]) -> Vec<Action> {
        let one = !self.on_selected_cue() || matches!(self, Self::PlayheadToSelected | Self::Preview);
        let cues = &selected[..if one { selected.len().min(1) } else { selected.len() }];
        cues.iter().filter_map(|cue| self.action(Some(*cue))).collect()
    }

    /// The runner's action; `None` if it needs a cue and `selected` is none,
    /// or if it is the UI's own or [`ControlAction::TakeOver`], which is none of the runner's.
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
            C::TakeOver => return None,
            own if own.keys_only() => return None,
            on_cue => {
                let cue = selected?;
                match on_cue {
                    C::PlayheadToSelected => Action::SetPlayhead(cue),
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

/// The keys of a new machine.
pub fn default_keys() -> Vec<KeyBinding> {
    let mut keys = first_default_keys();
    keys.extend(added_default_keys().into_iter().map(|(_, binding)| binding));
    keys
}

/// The newest round of `added_default_keys`; the settings file keeps which one it knows.
pub const KEYS_ROUND: u32 = 2;

/// The default keys of actions that came later, each with its round: a machine whose settings are from before gets
/// them once ([`add_new_defaults`]).
fn added_default_keys() -> Vec<(u32, KeyBinding)> {
    use ControlAction as C;
    let ctrl = |code: &str, label: &str, action| KeyBinding { chord: Chord::new(code, label).ctrl(), action };
    let first = [
        ctrl("KeyE", "e", C::ToggleMode),
        KeyBinding { chord: Chord::new("F11", "F11"), action: C::FullScreen },
        KeyBinding { chord: Chord::new("KeyD", "d"), action: C::ToggleArmed },
        ctrl("KeyM", "m", C::ToggleFlag),
        ctrl("KeyJ", "j", C::JumpToTarget),
        ctrl("KeyI", "i", C::ToggleInspector),
        ctrl("KeyL", "l", C::ToggleActive),
        ctrl("KeyB", "b", C::ToggleSoundboard),
    ];
    let second = [ctrl("KeyK", "k", C::FocusCommands)];
    let rounds = [(1, first.to_vec()), (2, second.to_vec())];
    rounds.into_iter().flat_map(|(round, keys)| keys.into_iter().map(move |key| (round, key))).collect()
}

/// Adds to `keys`, whose settings know the rounds up to `known`, the default keys of the later ones, where the key is
/// free and the action has none.
pub(crate) fn add_new_defaults(keys: &mut Vec<KeyBinding>, known: u32) {
    for (round, binding) in added_default_keys() {
        let taken = keys.iter().any(|own| own.action == binding.action || own.chord.same(&binding.chord));
        if round > known && !taken {
            keys.push(binding);
        }
    }
}

/// The default keys of round 0: the transport and "Go to".
fn first_default_keys() -> Vec<KeyBinding> {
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

/// Characters that with Ctrl are the app's own commands (save, open, close, undo,
/// clipboard, duplicate, finding a cue or a setting, the settings …), by the character on the key, whatever its
/// position.
const FIXED_CTRL_LETTERS: [&str; 13] = ["s", "n", "o", "w", "z", "y", "c", "x", "v", "a", "f", "d", ","];
/// Those of them that do something of their own with Shift too, listed beside them: save as, redo, paste
/// and duplicate linked.
const FIXED_CTRL_SHIFT_LETTERS: [&str; 4] = ["s", "z", "v", "d"];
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
/// Keys fixed with Ctrl, with or without Shift: Ctrl+Up and Down move the selection by scenes, Ctrl+Left and Right
/// close and open all groups.
const FIXED_CTRL_CODES: [&str; 4] = ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"];

/// Keys the app keeps for itself (Esc always panics); they cannot be bound.
pub fn fixed_keys() -> Vec<Chord> {
    let code = |letter: &str| match letter {
        "," => "Comma".to_owned(),
        letter => format!("Key{}", letter.to_uppercase()),
    };
    let ctrl = FIXED_CTRL_LETTERS.iter().flat_map(|l| {
        let chord = Chord::new(&code(l), l).ctrl();
        let shifted = FIXED_CTRL_SHIFT_LETTERS.contains(l).then(|| chord.clone().shift());
        std::iter::once(chord).chain(shifted)
    });
    let plain = FIXED_CODES.iter().map(|c| Chord::new(c, ""));
    let shifted = FIXED_SHIFTED_CODES.iter().map(|c| Chord::new(c, "").shift());
    let ctrl_codes = FIXED_CTRL_CODES.iter().map(|c| Chord::new(c, "").ctrl());
    ctrl.chain(ctrl_codes).chain(plain).chain(shifted).collect()
}

/// What a key (by its code) types on the keyboard layout in use, see [`set_layout`].
static LAYOUT: OnceLock<fn(&str) -> Option<String>> = OnceLock::new();

/// Tells this layer how to ask for what a key types on the keyboard layout in use (`None`: not known); the first one
/// given stays. Asked on any thread.
pub fn set_layout(label: fn(&str) -> Option<String>) {
    let _ = LAYOUT.set(label);
}

/// True if the app keeps `chord` for itself (see [`fixed_keys`]), by the layout it was recorded on: for checks that
/// refuse an edit, which must not depend on the layout of the moment.
pub fn is_fixed(chord: &Chord) -> bool {
    is_fixed_as(chord, &chord.label)
}

/// True if the app keeps `chord` for itself on the keyboard layout in use, which is what counts when it is pressed; by
/// the one it was recorded on where that is not known.
pub fn is_fixed_here(chord: &Chord) -> bool {
    let label = LAYOUT.get().and_then(|label| label(&chord.code));
    is_fixed_as(chord, label.as_deref().unwrap_or(&chord.label))
}

/// [`is_fixed`] if the key types `label`.
fn is_fixed_as(chord: &Chord, label: &str) -> bool {
    if chord.ctrl && !chord.alt {
        // The letter it types; the code if there is none.
        let letter = if label.chars().count() == 1 {
            label.to_lowercase()
        } else if chord.code == "Comma" {
            ",".to_owned()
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
    keys.iter().enumerate().try_for_each(|(i, binding)| check_key(&keys[..i], binding))
}

/// [`check_keys`] for `binding` beside those that are bound already.
pub(crate) fn check_key(bound: &[KeyBinding], binding: &KeyBinding) -> Result<(), KeyError> {
    let KeyBinding { chord, action } = binding;
    let action = *action;
    if chord.code.trim().is_empty() {
        return Err(KeyError::KeyMissing { action });
    }
    if is_fixed(chord) {
        return Err(KeyError::KeyFixed { key: chord.clone() });
    }
    if let Some(other) = bound.iter().find(|other| other.chord.same(chord)) {
        return Err(KeyError::KeyTaken { key: chord.clone(), action: other.action });
    }
    if bound.iter().filter(|other| other.action == action).count() >= KEYS_PER_ACTION {
        return Err(KeyError::TooManyKeys { action, max: KEYS_PER_ACTION });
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
        assert!(check_keys(&[go(Chord::new("ArrowRight", "").ctrl())]).is_err(), "Ctrl+Right opens all");
        assert!(check_keys(&[go(Chord::new("KeyD", "d").ctrl())]).is_err(), "Ctrl+D duplicates");
        assert!(check_keys(&[go(Chord::new("Comma", "").ctrl())]).is_err(), "Ctrl+, opens the settings");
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
        let two = [CueId::new(), CueId::new()];
        assert_eq!(ControlAction::FadeCue.on_cues(&two), two.map(Action::FadeCue), "each of them");
        assert_eq!(ControlAction::Preview.on_cues(&two), [Action::Preview(two[0])], "one at a time");
        assert_eq!(ControlAction::FadeCue.on_cues(&[]), []);
        assert_eq!(ControlAction::Preview.action(None), None);
        let id = CueId::new();
        assert_eq!(ControlAction::RateUp.action(Some(id)), Some(Action::RateUp(id)));
        assert_eq!(ControlAction::Go.action(Some(id)), Some(Action::Go));
    }

    #[test]
    fn all_actions_are_listed() {
        // serde names every variant when it knows none of that name.
        let error = serde_json::from_str::<ControlAction>("\"-\"").unwrap_err().to_string();
        let names: Vec<&str> = error.split('`').skip(3).step_by(2).collect();
        let listed = ControlAction::ALL.map(|action| serde_json::to_value(action).unwrap());
        assert_eq!(listed.to_vec(), names);
    }

    #[test]
    fn new_default_keys_take_nothing_away() {
        let latest = added_default_keys().iter().map(|(round, _)| *round).max();
        assert_eq!(latest, Some(KEYS_ROUND));
        // Ctrl+E is taken, full screen has a key of its own.
        let own = vec![
            KeyBinding { chord: Chord::new("KeyE", "e").ctrl(), action: ControlAction::Go },
            KeyBinding { chord: Chord::new("F5", ""), action: ControlAction::FullScreen },
        ];
        let mut keys = own.clone();
        add_new_defaults(&mut keys, KEYS_ROUND);
        assert_eq!(keys, own, "known already");
        add_new_defaults(&mut keys, 0);
        assert_eq!(check_keys(&keys), Ok(()));
        assert_eq!(keys[..2], own);
        assert!(keys.iter().all(|binding| binding.action != ControlAction::ToggleMode));
        assert_eq!(bound(&keys, &Chord::new("F11", "")), None);
        assert_eq!(bound(&keys, &Chord::new("KeyD", "")), Some(ControlAction::ToggleArmed));
    }

    #[test]
    fn cue_actions_act_on_the_selected_cue() {
        let id = CueId::new();
        for action in ControlAction::ALL {
            let Some(with) = action.action(Some(id)) else {
                let own = action.keys_only() || action == ControlAction::TakeOver;
                assert!(own, "only the UI's own and the takeover have no runner action: {action:?}");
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
        for code in ["KeyS", "KeyZ", "KeyV", "KeyD"] {
            let shifted = Chord::new(code, "").ctrl().shift();
            assert!(fixed_keys().iter().any(|chord| chord.same(&shifted)), "listed: {code}");
        }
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
        // A show from an AZERTY keyboard on a QWERTY one, where the key types another letter, and the other way round.
        let recorded = Chord::new("KeyQ", "a").ctrl();
        assert!(is_fixed(&recorded) && !is_fixed_as(&recorded, "q"));
        assert!(is_fixed_as(&Chord::new("KeyQ", "q").ctrl(), "a"));
        // Ctrl+F finds a cue, or a setting.
        assert!(is_fixed(&Chord::new("KeyF", "f").ctrl()));
        // The context menu's keys: the Menu key, and F10 only with Shift.
        assert!(is_fixed(&Chord::new("ContextMenu", "")));
        assert!(is_fixed(&Chord::new("F10", "").shift()));
        assert!(!is_fixed(&Chord::new("F10", "")), "plain F10 is free");
        assert!(!is_fixed(&Chord { alt: true, ..Chord::new("Escape", "") }));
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
