//! The rules of the keys tab: which actions it lists, which keys are fixed, and binding, resetting and displacing keys.

use jq_core::keys::{ControlAction, KeyBinding};
use jq_show::Chord;

use crate::i18n::t;
use crate::keys::{key_label, key_text};
use crate::problems::action_name;

/// A group of the shortcut table, by what its actions act on.
pub struct ActionGroup {
    pub id: &'static str,
    /// The key of its title.
    pub title: &'static str,
    /// The key of what its actions act on, after the title ("keys only").
    pub scope: Option<&'static str>,
    /// The key of the words the search finds besides the names (e.g. for the step fields of the group).
    pub keywords: Option<&'static str>,
    pub actions: &'static [ControlAction],
}

use ControlAction as A;

/// The global actions in the table's groups, in order.
pub const ACTION_GROUPS: [ActionGroup; 11] = [
    ActionGroup {
        id: "flow",
        title: "actions.group.flow",
        scope: None,
        keywords: None,
        actions: &[A::Go, A::StopAll, A::Panic, A::Oops, A::FadeAll, A::ResetShow],
    },
    ActionGroup {
        id: "pause",
        title: "actions.group.pause",
        scope: None,
        keywords: None,
        actions: &[A::PauseAll, A::ResumeAll, A::TogglePauseAll],
    },
    ActionGroup {
        id: "playhead",
        title: "actions.group.playhead",
        scope: None,
        keywords: None,
        actions: &[
            A::PlayheadNext,
            A::PlayheadPrev,
            A::SceneNext,
            A::ScenePrev,
            A::PlayheadToRunning,
            A::PlayheadToSelected,
        ],
    },
    ActionGroup {
        id: "board",
        title: "board.title",
        scope: None,
        keywords: None,
        actions: &[A::PageNext, A::PagePrev],
    },
    ActionGroup {
        id: "preview",
        title: "actions.group.preview",
        scope: None,
        keywords: None,
        actions: &[A::Preview, A::StopPreview],
    },
    ActionGroup {
        id: "selected",
        title: "actions.group.selected",
        scope: None,
        keywords: None,
        actions: &[
            A::TogglePauseCue,
            A::StopCue,
            A::FadeCue,
            A::RestartCue,
            A::ExitLoopCue,
            A::NextItem,
            A::KeepCue,
            A::CancelFollowCue,
        ],
    },
    ActionGroup {
        id: "jump",
        title: "actions.group.jump",
        scope: Some("actions.scope.selected"),
        keywords: Some("actions.keywords.jump"),
        actions: &[A::JumpBack, A::JumpForward, A::JumpEnd],
    },
    ActionGroup {
        id: "level",
        title: "actions.group.level",
        scope: Some("actions.scope.selected"),
        keywords: Some("actions.keywords.level"),
        actions: &[A::VolumeUp, A::VolumeDown, A::PanLeft, A::PanRight, A::RateUp, A::RateDown],
    },
    ActionGroup {
        id: "list",
        title: "actions.group.list",
        scope: Some("actions.scope.keys_only"),
        keywords: None,
        actions: &[A::FocusGoto, A::LoadAtCue, A::JumpToTarget],
    },
    ActionGroup {
        id: "edit",
        title: "layout.editing",
        scope: Some("actions.scope.keys_only"),
        keywords: None,
        actions: &[A::ToggleArmed, A::ToggleFlag],
    },
    ActionGroup {
        id: "view",
        title: "layout.view",
        scope: Some("actions.scope.keys_only"),
        keywords: None,
        actions: &[
            A::ToggleMode,
            A::FullScreen,
            A::ToggleTransport,
            A::ToggleCues,
            A::ToggleActive,
            A::ToggleInspector,
            A::TogglePlayhead,
            A::ToggleStopwatches,
            A::ToggleSoundboard,
            A::ToggleCommands,
            A::FocusCommands,
        ],
    },
];

/// The keys of `action`, in order.
pub fn keys_of(keys: &[KeyBinding], action: ControlAction) -> Vec<Chord> {
    keys.iter().filter(|binding| binding.action == action).map(|binding| binding.chord.clone()).collect()
}

/// Whether the app keeps `chord` for itself. A fixed key with Ctrl is a letter (as on the key, whatever its place) or,
/// without a label, a place on the keyboard; one without Ctrl is a place on the keyboard, with or without Shift unless
/// it is fixed only with Shift.
pub fn is_fixed(chord: &Chord, fixed: &[Chord]) -> bool {
    fixed.iter().any(|key| {
        if key.ctrl && key.label.is_empty() {
            chord.ctrl && !chord.alt && chord.code == key.code
        } else if key.ctrl {
            chord.ctrl && !chord.alt && key_label(chord).to_lowercase() == key.label
        } else {
            !chord.ctrl && !chord.alt && chord.code == key.code && (!key.shift || chord.shift)
        }
    })
}

/// What [`bind_key`] comes to.
#[derive(Debug, PartialEq)]
pub struct Bound {
    pub keys: Vec<KeyBinding>,
    /// The key could not be bound: the app keeps it for itself.
    pub fixed: Option<Chord>,
    /// The binding another action had of the key, which moved here.
    pub displaced: Vec<KeyBinding>,
}

/// Sets (or with `None` removes) key `index` of `action`; a key another action had moves here, and its former binding
/// is returned as displaced. A fixed key is not bound.
pub fn bind_key(
    keys: &[KeyBinding],
    action: ControlAction,
    index: usize,
    chord: Option<Chord>,
    fixed: &[Chord],
) -> Bound {
    if let Some(chord) = chord.as_ref().filter(|chord| is_fixed(chord, fixed)) {
        return Bound { keys: keys.to_vec(), fixed: Some(chord.clone()), displaced: Vec::new() };
    }
    let takes = |binding: &KeyBinding| chord.as_ref().is_some_and(|chord| binding.chord.same(chord));
    let before = keys.iter().find(|binding| binding.action != action && takes(binding)).cloned();
    let mut own = keys_of(keys, action);
    match &chord {
        Some(chord) => {
            if index < own.len() {
                own[index] = chord.clone();
            } else {
                own.push(chord.clone());
            }
            let at = index.min(own.len() - 1);
            // The chord the action already has in another slot would be a duplicate.
            own = own
                .into_iter()
                .enumerate()
                .filter(|(i, key)| *i == at || !key.same(chord))
                .map(|(_, key)| key)
                .collect();
        }
        None => {
            if index < own.len() {
                own.remove(index);
            }
        }
    }
    let mut next: Vec<KeyBinding> =
        keys.iter().filter(|binding| binding.action != action && !takes(binding)).cloned().collect();
    next.extend(own.into_iter().map(|chord| KeyBinding { chord, action }));
    Bound { keys: next, fixed: None, displaced: before.into_iter().collect() }
}

/// Whether the keys of `action` differ from its default keys (order aside).
pub fn keys_changed(keys: &[KeyBinding], defaults: &[KeyBinding], action: ControlAction) -> bool {
    let own = keys_of(keys, action);
    let standard = keys_of(defaults, action);
    own.len() != standard.len() || !own.iter().all(|chord| standard.iter().any(|other| chord.same(other)))
}

/// Gives `action` its default keys again; a default key another action has moves here, and those former bindings are
/// returned as displaced.
pub fn reset_keys(
    keys: &[KeyBinding],
    defaults: &[KeyBinding],
    action: ControlAction,
) -> (Vec<KeyBinding>, Vec<KeyBinding>) {
    let standard = keys_of(defaults, action);
    let taken = |binding: &KeyBinding| {
        binding.action != action && standard.iter().any(|chord| chord.same(&binding.chord))
    };
    let displaced: Vec<KeyBinding> = keys.iter().filter(|binding| taken(binding)).cloned().collect();
    let mut next: Vec<KeyBinding> =
        keys.iter().filter(|binding| binding.action != action && !taken(binding)).cloned().collect();
    next.extend(standard.into_iter().map(|chord| KeyBinding { chord, action }));
    (next, displaced)
}

/// The note on keys `action` took from other actions, as long as it still has them in `keys` and they are not applied
/// yet (not so in `applied`).
pub fn displaced_text(
    displaced: &[KeyBinding],
    action: ControlAction,
    keys: &[KeyBinding],
    applied: &[KeyBinding],
) -> Option<String> {
    let holds = |list: &[KeyBinding], chord: &Chord| {
        list.iter().any(|binding| binding.action == action && binding.chord.same(chord))
    };
    let open: Vec<String> = displaced
        .iter()
        .filter(|binding| holds(keys, &binding.chord) && !holds(applied, &binding.chord))
        .map(|binding| {
            t!("keys.was_bound", key = key_text(&binding.chord), action = action_name(binding.action))
        })
        .collect();
    (!open.is_empty()).then(|| open.join(", "))
}

#[cfg(test)]
mod tests {
    use jq_core::keys::{default_keys, fixed_keys};

    use super::*;

    fn key(code: &str) -> Chord {
        Chord::new(code, "")
    }

    fn bind(code: &str, action: ControlAction) -> KeyBinding {
        KeyBinding { chord: key(code), action }
    }

    #[test]
    fn every_action_is_in_one_group() {
        let grouped: Vec<_> = ACTION_GROUPS.iter().flat_map(|group| group.actions.iter()).collect();
        assert_eq!(grouped.len(), 52);
        for (i, action) in grouped.iter().enumerate() {
            assert!(!grouped[i + 1..].contains(action), "{action:?} twice");
        }
    }

    #[test]
    fn a_key_moves_from_the_action_that_had_it() {
        let keys = vec![bind("Space", A::Go), bind("F1", A::StopAll), bind("F2", A::StopAll)];
        let bound = bind_key(&keys, A::Go, 1, Some(key("F1")), &[]);
        assert_eq!(keys_of(&bound.keys, A::Go), [key("Space"), key("F1")]);
        assert_eq!(keys_of(&bound.keys, A::StopAll), [key("F2")]);
        assert_eq!(bound.displaced, [bind("F1", A::StopAll)]);
        // Its own other key again: no duplicate.
        let again = bind_key(&bound.keys, A::Go, 0, Some(key("F1")), &[]);
        assert_eq!(keys_of(&again.keys, A::Go), [key("F1")]);
        // Removing the first key moves the second up.
        let removed = bind_key(&bound.keys, A::Go, 0, None, &[]);
        assert_eq!(keys_of(&removed.keys, A::Go), [key("F1")]);
    }

    #[test]
    fn a_fixed_key_is_refused() {
        let keys = vec![bind("Space", A::Go)];
        let ctrl_s = Chord { ctrl: true, ..Chord::new("KeyS", "s") };
        let bound = bind_key(&keys, A::Go, 0, Some(ctrl_s.clone()), &fixed_keys());
        assert_eq!((bound.keys, bound.fixed), (keys.clone(), Some(ctrl_s)));
        assert!(is_fixed(&key("Escape"), &fixed_keys()));
        assert!(!is_fixed(&Chord { alt: true, ..key("Escape") }, &fixed_keys()));
        assert!(is_fixed(&key("ContextMenu"), &fixed_keys()));
        assert!(is_fixed(&Chord { shift: true, ..key("F10") }, &fixed_keys()));
        assert!(!is_fixed(&key("F10"), &fixed_keys()), "plain F10 is free");
        assert!(is_fixed(&key("ArrowUp").ctrl(), &fixed_keys()), "Ctrl+Up moves by scenes");
        assert!(is_fixed(&key("ArrowDown").ctrl().shift(), &fixed_keys()));
        assert!(is_fixed(&key("ArrowRight").ctrl(), &fixed_keys()), "Ctrl+Right opens all groups");
        assert!(is_fixed(&Chord::new("Comma", ",").ctrl(), &fixed_keys()));
    }

    #[test]
    fn reset_takes_the_defaults_back_and_names_what_moved() {
        let defaults = default_keys();
        let go = keys_of(&defaults, A::Go);
        let taken = KeyBinding { chord: go[0].clone(), action: A::StopAll };
        let keys = vec![taken.clone()];
        assert!(keys_changed(&keys, &defaults, A::Go));
        let (next, displaced) = reset_keys(&keys, &defaults, A::Go);
        assert!(!keys_changed(&next, &defaults, A::Go));
        assert_eq!(displaced, [taken]);
        assert!(displaced_text(&displaced, A::Go, &next, &[]).is_some());
        // Once applied, the note is gone.
        assert_eq!(displaced_text(&displaced, A::Go, &next, &next), None);
    }
}
