//! What keys, chords and the actions bound to them are called.

use jq_core::keys::{ControlAction, KeyBinding};
use jq_show::Chord;

use super::chord::is_function_key;
use crate::i18n::t;
use crate::panels::PanelId;
use crate::store::Store;

/// The keys of the chord: "Strg", "Umschalt", "F5".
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

/// The key alone, as printed on it: "F5", "Num 1", "Leertaste", "Ü".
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
    // What the key types on the layout in use, else what it typed when it was recorded.
    if let Some(typed) = crate::key_labels::label(code) {
        return typed.to_uppercase();
    }
    let label = &chord.label;
    if !label.trim().is_empty() && label.chars().count() == 1 {
        return label.to_uppercase();
    }
    code.trim_start_matches("Key").trim_start_matches("Digit").to_owned()
}

/// The whole chord: "Strg + Umschalt + F5".
pub fn key_text(chord: &Chord) -> String {
    key_parts(chord).join(" + ")
}

/// A global action's name.
pub fn action_name(action: ControlAction) -> String {
    use ControlAction as C;
    match action {
        C::Go => t!("action.go"),
        C::StopAll => t!("action.stop_all"),
        C::Panic => t!("action.panic"),
        C::Oops => t!("action.oops"),
        C::ResetShow => t!("action.reset_show"),
        C::TakeOver => t!("action.take_over"),
        C::FadeAll => t!("action.fade_all"),
        C::PauseAll => t!("action.pause_all"),
        C::ResumeAll => t!("action.resume_all"),
        C::TogglePauseAll => t!("action.toggle_pause_all"),
        C::PlayheadNext => t!("action.playhead_next"),
        C::PlayheadPrev => t!("action.playhead_prev"),
        C::SceneNext => t!("action.scene_next"),
        C::ScenePrev => t!("action.scene_prev"),
        C::PlayheadToRunning => t!("action.playhead_to_running"),
        C::PlayheadToSelected => t!("action.playhead_to_selected"),
        C::PageNext => t!("action.page_next"),
        C::PagePrev => t!("action.page_prev"),
        C::StopPreview => t!("action.stop_preview"),
        C::Preview => t!("action.preview"),
        C::TogglePauseCue => t!("action.toggle_pause_cue"),
        C::StopCue => t!("action.stop_cue"),
        C::FadeCue => t!("action.fade_cue"),
        C::RestartCue => t!("action.restart_cue"),
        C::ExitLoopCue => t!("action.exit_loop_cue"),
        C::NextItem => t!("action.next_item"),
        C::KeepCue => t!("action.keep_cue"),
        C::CancelFollowCue => t!("action.cancel_follow_cue"),
        C::JumpBack => t!("action.jump_back"),
        C::JumpForward => t!("action.jump_forward"),
        C::JumpEnd => t!("action.jump_end"),
        C::VolumeUp => t!("action.volume_up"),
        C::VolumeDown => t!("action.volume_down"),
        C::PanLeft => t!("action.pan_left"),
        C::PanRight => t!("action.pan_right"),
        C::RateUp => t!("action.rate_up"),
        C::RateDown => t!("action.rate_down"),
        C::FocusGoto => t!("action.focus_goto"),
        C::LoadAtCue => t!("action.load_at_cue"),
        C::JumpToTarget => t!("action.jump_to_target"),
        C::ToggleArmed => t!("action.toggle_armed"),
        C::ToggleFlag => t!("action.toggle_flag"),
        C::ToggleMode => t!("action.toggle_mode"),
        C::FullScreen => t!("layout.full_screen"),
        C::FocusCommands => t!("action.focus_commands"),
        C::ToggleTransport
        | C::ToggleCues
        | C::ToggleActive
        | C::ToggleInspector
        | C::TogglePlayhead
        | C::ToggleStopwatches
        | C::ToggleSoundboard
        | C::ToggleMixer
        | C::ToggleCommands => {
            let panel = PanelId::ALL.into_iter().find(|panel| panel.toggle() == action);
            t!("action.toggle_panel", panel = panel.map_or_else(String::new, PanelId::title))
        }
    }
}

/// The keys bound to `action` on this machine, as menu items and tooltips name them; empty if none are.
pub fn shortcut(store: &Store, action: ControlAction) -> String {
    store.show.as_ref().map_or_else(String::new, |show| bound_keys(&show.view.settings.keys, &[action]))
}

/// The keys bound to the first of `actions` that has any, "Leertaste / F1"; empty if none has. Panic always has Esc.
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
