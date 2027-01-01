//! What the backend finds wrong with a cue (`CueInfo::problems`, `timing`), in words.

use jq_backend::session::{CueProblem, Problem};
use jq_core::InputProblem;
use jq_show::{MarkPlace, TimeField, TimingIssue, ValueIssue};

use crate::cue::{cue_name, quoted};
use crate::errors::detail_text;
use crate::format::{position, secs};
use crate::i18n::t;
use crate::keys::{action_name, key_text};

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
        TimingIssue::TriggerOutside { at } => t!("timing.trigger_outside", time = position(*at)),
        TimingIssue::TriggerPassNever { at, pass, passes } => {
            t!("timing.trigger_pass_never", time = position(*at), pass = pass, count = passes)
        }
        TimingIssue::FadeInTooLong => t!("timing.fade_in_too_long"),
        TimingIssue::EndFadeTooLong => t!("timing.end_fade_too_long"),
        TimingIssue::LoopOverlapCut => t!("timing.loop_overlap_cut"),
        TimingIssue::PartPastFile { index } => t!("timing.part_past_file", number = number(index)),
        TimingIssue::PartEmpty { index } => t!("timing.part_empty", number = number(index)),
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
        Problem::Timing(issue) => timing_text(issue),
        Problem::OwnCue { place, title, problem } => {
            let (time, cue) = (position(place.at), quoted(title));
            of_item(place, t!("problem.own_cue", time = time, cue = cue, problem = problem_text(problem)))
        }
    }
}

/// `text` about the mark at `place`, with the playlist's item it is in.
fn of_item(place: &MarkPlace, text: String) -> String {
    match place.item {
        Some(item) => t!("value.item", number = item + 1, issue = text),
        None => text,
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
        V::BusUnknown { bus } => t!("value.bus_unknown", bus = bus),
        V::BusBeyondLimit { bus, max } => t!("value.bus_beyond_limit", bus = bus, max = max),
        V::SendRange { bus, max, .. } => t!("value.send_range", bus = bus, max = max),
        V::FadeBusUnknown { bus } => t!("value.fade_bus_unknown", bus = bus),
        V::SendStepRange { bus, max } => t!("value.send_step_range", bus = bus, max = max),
        V::FadesNothing => t!("value.fades_nothing"),
        V::ChangesNoEffect => t!("value.changes_no_effect"),
        V::NoRoomForEffects { max } => t!("value.no_room_for_effects", max = max),
        V::BusRange { bus, min, max } => t!("value.bus_range", bus = bus, min = min, max = max),
        V::InputUnknown { input } if input.is_empty() => t!("value.no_input"),
        V::InputUnknown { input } => t!("value.input_unknown", input = input),
        V::InputBeyondLimit { input, max } => t!("value.input_beyond_limit", input = input, max = max),
        V::SideChainUnknown { bus } if bus.is_empty() => t!("value.side_chain_none"),
        V::SideChainUnknown { .. } => t!("value.side_chain_unknown"),
        V::SideChainBeyondLimit { bus, max } => t!("value.side_chain_beyond_limit", bus = bus, max = max),
        V::NextItemOnlyPlaylist => t!("value.next_item_only_playlist"),
    }
}

/// Why an input is not heard, as part of a sentence.
pub fn input_problem_text(problem: &InputProblem) -> String {
    match problem {
        InputProblem::NotInShow => t!("input.not_in_show"),
        InputProblem::BeyondLimit => t!("input.beyond_limit", max = jq_show::MAX_INPUTS),
        InputProblem::NotAssigned => t!("input.not_patched"),
        InputProblem::NotFound(reason) => t!("input.not_found", reason = detail_text(reason)),
        InputProblem::Failed(reason) => detail_text(reason),
        InputProblem::Silent => t!("input.silent"),
        InputProblem::Muted => t!("input.muted"),
        InputProblem::NoSignal => t!("input.no_signal"),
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
        P::BusMissing { bus } => t!("problem.bus_missing", bus = bus),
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
        P::TargetLive { cue } => t!("problem.target_live", cue = cue_name(cue)),
        P::TargetTimecode { cue } => t!("problem.target_timecode", cue = cue_name(cue)),
        P::TimecodeOutput { channel: None } => t!("problem.timecode_output"),
        P::TimecodeOutput { channel: Some(channel) } => t!("problem.timecode_channel", channel = channel),
        P::TimecodeOverlap { cue } => t!("problem.timecode_overlap", cue = cue_name(cue)),
        P::Input { input, why } => {
            t!("problem.input", input = input, why = input_problem_text(why))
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
        P::TriggerEmpty { place } => of_item(place, t!("problem.trigger_empty", time = position(place.at))),
        P::TriggerDeleted { place } => {
            of_item(place, t!("problem.trigger_deleted", time = position(place.at)))
        }
        P::TriggerCircle => t!("problem.trigger_circle"),
        P::FileMissing => t!("inspector.notice.missing"),
        P::FileUnreadable { item, reason } => match item {
            None => t!("problem.file_unreadable", reason = detail_text(reason)),
            Some(item) => t!("problem.item_unreadable", item = item, reason = detail_text(reason)),
        },
    }
}

#[cfg(test)]
mod tests {
    use jq_core::keys::ControlAction;
    use jq_show::Chord;

    use super::*;

    #[test]
    fn problems_and_timing_are_worded_with_their_data() {
        let negative =
            problem_text(&Problem::Value(ValueIssue::Negative { field: TimeField::PreWait, item: None }));
        assert!(negative.contains(&t!("check.field.pre_wait")), "{negative}");
        let pan = problem_text(&Problem::Value(ValueIssue::PanRange { item: Some(2) }));
        assert!(pan.contains('2'), "{pan}");
        let step = ValueIssue::SendStepRange { bus: "Foyer".into(), max: 124.0 };
        let step = problem_text(&Problem::Value(step));
        assert!(step.contains("Foyer") && step.contains("124"), "{step}");
        let gone = problem_text(&Problem::Cue(CueProblem::TargetsDeleted { gone: 1, total: 3 }));
        assert!(gone.contains('3'), "{gone}");
        let (key, action) = (Chord::new("KeyF", "f"), ControlAction::FadeAll);
        let taken = problem_text(&Problem::Cue(CueProblem::HotkeyTakenGlobally { key, action }));
        assert!(taken.contains(&t!("action.fade_all")), "{taken}");
        let reason = jq_i18n::Detail::text("broken");
        let unreadable = problem_text(&Problem::Cue(CueProblem::FileUnreadable { item: None, reason }));
        assert!(unreadable.contains("broken"), "{unreadable}");
        let input = |why| problem_text(&Problem::Cue(CueProblem::Input { input: "Lectern".into(), why }));
        let gone = input(InputProblem::NotFound(jq_i18n::Detail::text("unplugged")));
        assert!(gone.contains("Lectern") && gone.contains("unplugged"), "{gone}");
        assert!(input(InputProblem::NotAssigned).contains(&t!("input.not_patched")));
        let unknown =
            |input: &str| problem_text(&Problem::Value(ValueIssue::InputUnknown { input: input.into() }));
        assert!(unknown("mic").contains("mic"));
        assert_eq!(unknown(""), t!("value.no_input"));
        let key = |bus: &str| problem_text(&Problem::Value(ValueIssue::SideChainUnknown { bus: bus.into() }));
        assert_eq!([key(""), key("b7")], [t!("value.side_chain_none"), t!("value.side_chain_unknown")]);
        let full = problem_text(&Problem::Value(ValueIssue::NoRoomForEffects { max: 8 }));
        assert!(full.contains('8'), "{full}");
        let place = MarkPlace { item: None, at: 83.4 };
        let deleted = problem_text(&Problem::Cue(CueProblem::TriggerDeleted { place }));
        assert!(deleted.contains(&position(83.4)), "{deleted}");
        let third = MarkPlace { item: Some(2), ..place };
        let of_track = problem_text(&Problem::Cue(CueProblem::TriggerDeleted { place: third }));
        assert_eq!(of_track, t!("value.item", number = 3, issue = deleted));
        let never = timing_text(&TimingIssue::TriggerPassNever { at: 83.4, pass: 5, passes: 4 });
        assert!(never.contains(&position(83.4)) && never.contains('5') && never.contains('4'), "{never}");
        let of_own = |problem| Problem::OwnCue { place, title: "Rain".into(), problem: Box::new(problem) };
        let own = problem_text(&of_own(Problem::Cue(CueProblem::FileMissing)));
        assert!(own.contains(&position(83.4)) && own.contains("Rain"), "{own}");
        assert!(own.contains(&t!("inspector.notice.missing")), "{own}");
        let late = problem_text(&of_own(Problem::Timing(TimingIssue::StartPastEnd)));
        assert!(late.contains(&t!("timing.start_past_end")), "{late}");
        // Counted from 1 in the text.
        assert!(timing_text(&TimingIssue::VampOverlap { index: 0, other: 1 }).contains('2'));
        assert!(timing_text(&TimingIssue::PartPastFile { index: 2 }).contains('3'));
        assert!(timing_text(&TimingIssue::PartEmpty { index: 3 }).contains('4'));
    }
}
