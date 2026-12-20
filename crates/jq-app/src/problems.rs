//! What the backend finds wrong with a cue (`CueInfo::problems`, `timing`), in words, and the names of cues and actions
//! in such texts.

use jq_backend::session::{CueProblem, Problem};
use jq_core::CueName;
use jq_core::keys::ControlAction;
use jq_show::{TimeField, TimingIssue, ValueIssue};

use crate::errors::detail_text;
use crate::format::secs;
use crate::i18n::t;
use crate::keys::key_text;
use crate::panels::PanelId;

/// A timing issue's text.
pub fn timing_text(issue: &TimingIssue) -> String {
    let number = |index: &usize| index + 1;
    match issue {
        TimingIssue::StartPastEnd => t!("timing.start_past_end"),
        TimingIssue::EndPastFile => t!("timing.end_past_file"),
        TimingIssue::VampEmpty { index } => t!("timing.vamp_empty", number = number(index)),
        TimingIssue::VampBeforeStart { index } => t!("timing.vamp_before_start", number = number(index)),
        TimingIssue::VampPastEnd { index } => t!("timing.vamp_past_end", number = number(index)),
        TimingIssue::VampOverlap { index, other } => {
            t!("timing.vamp_overlap", number = number(index), other = number(other))
        }
        TimingIssue::VampCut { index } => t!("timing.vamp_cut", number = number(index)),
        TimingIssue::MarkOutside { index } => t!("timing.mark_outside", number = number(index)),
        TimingIssue::MarkDuplicate { index } => t!("timing.mark_duplicate", number = number(index)),
        TimingIssue::FadeInTooLong => t!("timing.fade_in_too_long"),
        TimingIssue::EndFadeTooLong => t!("timing.end_fade_too_long"),
        TimingIssue::LoopOverlapCut => t!("timing.loop_overlap_cut"),
    }
}

/// How a cue is named: "12 „Title“", the number alone, or the title in quotes.
pub fn cue_name(cue: &CueName) -> String {
    let CueName { number, title } = cue;
    if !number.is_empty() && !title.is_empty() {
        return t!("notice.cue_both", number = number, title = title);
    }
    if !number.is_empty() {
        return number.clone();
    }
    let title = if title.is_empty() { t!("cue.untitled") } else { title.clone() };
    t!("cue.quoted", title = title)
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
        | C::ToggleCommands => {
            let panel = PanelId::ALL.into_iter().find(|panel| panel.toggle() == action);
            t!("action.toggle_panel", panel = panel.map_or_else(String::new, PanelId::title))
        }
    }
}

/// The name of a time field with a problem.
fn field_name(field: TimeField) -> String {
    match field {
        TimeField::PreWait => t!("check.field.pre_wait"),
        TimeField::FollowTime => t!("check.field.follow_time"),
        TimeField::Start => t!("check.field.start"),
        TimeField::FadeIn => t!("check.field.fade_in"),
        TimeField::FadeOut => t!("check.field.fade_out"),
        TimeField::Gap => t!("check.field.gap"),
        TimeField::Duration => t!("check.field.duration"),
        TimeField::FadeDuration => t!("check.field.fade_duration"),
        TimeField::StartFrom => t!("check.field.start_from"),
        TimeField::Crossfade => t!("check.field.crossfade"),
        TimeField::Wait => t!("check.field.wait"),
    }
}

/// A problem's text.
pub fn problem_text(problem: &Problem) -> String {
    match problem {
        Problem::Value(issue) => value_issue_text(issue),
        Problem::Cue(problem) => cue_problem_text(problem),
    }
}

fn value_issue_text(issue: &ValueIssue) -> String {
    use ValueIssue as V;
    let value = |text: String, item: &Option<usize>| match item {
        Some(item) => t!("value.item", number = item, issue = text),
        None => text,
    };
    match issue {
        V::Negative { field, item } => value(t!("value.negative", name = field_name(*field)), item),
        V::PanRange { item } => value(t!("value.pan_range"), item),
        V::RateRange { item, min, max } => value(t!("value.rate_range", min = min, max = max), item),
        V::TransposeRange { item, max } => value(t!("value.transpose_range", max = max), item),
        V::OutputUnknown { output } => t!("value.output_unknown", output = output),
        V::NextItemOnlyPlaylist => t!("value.next_item_only_playlist"),
    }
}

fn cue_problem_text(problem: &CueProblem) -> String {
    use CueProblem as P;
    match problem {
        P::StartFromSoundOnly { cue } => t!("problem.start_from_sound_only", cue = cue_name(cue)),
        P::StartFromAfterEnd { time, cue, end } => {
            t!("problem.start_from_after_end", time = secs(*time), cue = cue_name(cue), end = secs(*end))
        }
        P::StartFromBeforeStart { time, cue, start } => t!(
            "problem.start_from_before_start",
            time = secs(*time),
            cue = cue_name(cue),
            start = secs(*start)
        ),
        P::NoStopwatch => t!("problem.no_stopwatch"),
        P::StopwatchDeleted => t!("problem.stopwatch_deleted"),
        P::TargetDeleted => t!("problem.target_deleted"),
        P::TargetsDeleted { gone, total } => t!("problem.targets_deleted", gone = gone, total = total),
        P::NoPrevious => t!("problem.no_previous"),
        P::StartNeedsChosen => t!("problem.start_needs_chosen"),
        P::OutputMissing { output } => t!("problem.output_missing", output = output),
        P::StartsItself => t!("problem.starts_itself"),
        P::PositionPlaylist { cue } => t!("problem.position_playlist", cue = cue_name(cue)),
        P::PositionAfterEnd { time, cue, end } => {
            t!("problem.position_after_end", time = secs(*time), cue = cue_name(cue), end = secs(*end))
        }
        P::PositionBeforeStart { time, cue, start } => {
            t!("problem.position_before_start", time = secs(*time), cue = cue_name(cue), start = secs(*start))
        }
        P::NoMarks { cue } => t!("problem.no_marks", cue = cue_name(cue)),
        P::MarkMissing { index, cue, count } => {
            t!("problem.mark_missing", index = index, cue = cue_name(cue), count = count)
        }
        P::HotkeyNoKey => t!("problem.hotkey_no_key"),
        P::HotkeyOutsideMain { key } => t!("problem.hotkey_outside_main", key = key_text(key)),
        P::HotkeyReserved { key } => t!("problem.hotkey_reserved", key = key_text(key)),
        P::HotkeyTakenGlobally { key, action } => {
            t!("problem.hotkey_taken_globally", key = key_text(key), action = action_name(*action))
        }
        P::MidiOutsideMain => t!("problem.midi_outside_main"),
        P::MidiTakenGlobally { action } => t!("problem.midi_taken_globally", action = action_name(*action)),
        P::ReleaseIgnored => t!("problem.release_ignored"),
        P::FileUnreadable { item, reason } => match item {
            None => t!("problem.file_unreadable", reason = detail_text(reason)),
            Some(item) => t!("problem.item_unreadable", item = item, reason = detail_text(reason)),
        },
    }
}

#[cfg(test)]
mod tests {
    use jq_show::Chord;

    use super::*;

    #[test]
    fn problems_and_timing_are_worded_with_their_data() {
        let negative =
            problem_text(&Problem::Value(ValueIssue::Negative { field: TimeField::PreWait, item: None }));
        assert!(negative.contains(&t!("check.field.pre_wait")), "{negative}");
        let pan = problem_text(&Problem::Value(ValueIssue::PanRange { item: Some(2) }));
        assert!(pan.contains('2'), "{pan}");
        let gone = problem_text(&Problem::Cue(CueProblem::TargetsDeleted { gone: 1, total: 3 }));
        assert!(gone.contains('3'), "{gone}");
        let (key, action) = (Chord::new("KeyF", "f"), ControlAction::FadeAll);
        let taken = problem_text(&Problem::Cue(CueProblem::HotkeyTakenGlobally { key, action }));
        assert!(taken.contains(&t!("action.fade_all")), "{taken}");
        let reason = jq_i18n::Detail::text("broken");
        let unreadable = problem_text(&Problem::Cue(CueProblem::FileUnreadable { item: None, reason }));
        assert!(unreadable.contains("broken"), "{unreadable}");
        // Counted from 1 in the text.
        assert!(timing_text(&TimingIssue::VampOverlap { index: 0, other: 1 }).contains('2'));
    }

    #[test]
    fn cues_are_named_like_notices() {
        let both = CueName { number: "3".into(), title: "Rain".into() };
        assert!(cue_name(&both).contains("Rain") && cue_name(&both).contains('3'));
        assert_eq!(cue_name(&CueName { number: "3".into(), title: String::new() }), "3");
        assert!(cue_name(&CueName::default()).contains(&t!("cue.untitled")));
    }
}
