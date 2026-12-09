//! What the backend finds wrong with a cue (`CueInfo.problems`, `timing`), mirrored from `app/src/lib/api.ts` and
//! worded as `app/src/lib/problems.ts` does it. A kind this frontend does not know yet reads as `Unknown` and is
//! left out.

use jq_core::keys::ControlAction;
use jq_show::Chord;
use serde::Deserialize;
use serde_json::Value;

use crate::errors::detail_text;
use crate::format::secs;
use crate::i18n::{t, translate};
use crate::keys::key_text;

/// `TimingIssue`: a position or fade time that does not fit the file (`index` from 0).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Timing {
    StartPastEnd,
    EndPastFile,
    VampEmpty {
        index: usize,
    },
    VampBeforeStart {
        index: usize,
    },
    VampPastEnd {
        index: usize,
    },
    VampOverlap {
        index: usize,
        other: usize,
    },
    VampCut {
        index: usize,
    },
    MarkOutside {
        index: usize,
    },
    MarkDuplicate {
        index: usize,
    },
    FadeInTooLong,
    EndFadeTooLong,
    LoopOverlapCut,
    #[serde(other)]
    Unknown,
}

/// How a problem names a cue (`CueName`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CueName {
    pub number: String,
    pub title: String,
}

/// `Problem`: a value issue (`ValueIssue`, `item` of a playlist from 1) or a cue problem (`CueProblem`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Problem {
    Negative {
        field: String,
        item: Option<usize>,
    },
    PanRange {
        item: Option<usize>,
    },
    RateRange {
        item: Option<usize>,
        min: f64,
        max: f64,
    },
    TransposeRange {
        item: Option<usize>,
        max: f64,
    },
    OutputUnknown {
        output: String,
    },
    NextItemOnlyPlaylist,
    StartFromSoundOnly {
        cue: CueName,
    },
    StartFromAfterEnd {
        time: f64,
        cue: CueName,
        end: f64,
    },
    StartFromBeforeStart {
        time: f64,
        cue: CueName,
        start: f64,
    },
    NoStopwatch,
    StopwatchDeleted,
    TargetDeleted,
    TargetsDeleted {
        gone: usize,
        total: usize,
    },
    NoPrevious,
    StartNeedsChosen,
    OutputMissing {
        output: String,
    },
    StartsItself,
    PositionPlaylist {
        cue: CueName,
    },
    PositionAfterEnd {
        time: f64,
        cue: CueName,
        end: f64,
    },
    PositionBeforeStart {
        time: f64,
        cue: CueName,
        start: f64,
    },
    NoMarks {
        cue: CueName,
    },
    MarkMissing {
        index: usize,
        cue: CueName,
        count: usize,
    },
    HotkeyNoKey,
    HotkeyOutsideMain {
        key: Chord,
    },
    HotkeyReserved {
        key: Chord,
    },
    HotkeyTakenGlobally {
        key: Chord,
        action: ControlAction,
    },
    MidiOutsideMain,
    MidiTakenGlobally {
        action: ControlAction,
    },
    ReleaseIgnored,
    FileUnreadable {
        item: Option<usize>,
        reason: Value,
    },
    #[serde(other)]
    Unknown,
}

/// `timingText`; `None` for a kind not known here.
pub fn timing_text(issue: &Timing) -> Option<String> {
    let number = |index: &usize| index + 1;
    Some(match issue {
        Timing::StartPastEnd => t!("timing.start_past_end"),
        Timing::EndPastFile => t!("timing.end_past_file"),
        Timing::VampEmpty { index } => t!("timing.vamp_empty", number = number(index)),
        Timing::VampBeforeStart { index } => t!("timing.vamp_before_start", number = number(index)),
        Timing::VampPastEnd { index } => t!("timing.vamp_past_end", number = number(index)),
        Timing::VampOverlap { index, other } => {
            t!("timing.vamp_overlap", number = number(index), other = number(other))
        }
        Timing::VampCut { index } => t!("timing.vamp_cut", number = number(index)),
        Timing::MarkOutside { index } => t!("timing.mark_outside", number = number(index)),
        Timing::MarkDuplicate { index } => t!("timing.mark_duplicate", number = number(index)),
        Timing::FadeInTooLong => t!("timing.fade_in_too_long"),
        Timing::EndFadeTooLong => t!("timing.end_fade_too_long"),
        Timing::LoopOverlapCut => t!("timing.loop_overlap_cut"),
        Timing::Unknown => return None,
    })
}

/// `cueName` of `lib/notices.ts`: "12 „Title“", the number alone, or the title in quotes.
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

/// `actionName`: a global action's name (`action.*`).
pub fn action_name(action: ControlAction) -> String {
    match serde_json::to_value(action) {
        Ok(Value::String(name)) => translate(&format!("action.{name}"), &[]),
        _ => format!("{action:?}"),
    }
}

/// `problemText`; `None` for a kind not known here.
pub fn problem_text(problem: &Problem) -> Option<String> {
    use Problem as P;
    let value = |text: String, item: &Option<usize>| match item {
        Some(item) => t!("value.item", number = item, issue = text),
        None => text,
    };
    Some(match problem {
        P::Negative { field, item } => {
            let name = translate(&format!("check.field.{field}"), &[]);
            value(t!("value.negative", name = name), item)
        }
        P::PanRange { item } => value(t!("value.pan_range"), item),
        P::RateRange { item, min, max } => value(t!("value.rate_range", min = min, max = max), item),
        P::TransposeRange { item, max } => value(t!("value.transpose_range", max = max), item),
        P::OutputUnknown { output } => t!("value.output_unknown", output = output),
        P::NextItemOnlyPlaylist => t!("value.next_item_only_playlist"),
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
        P::Unknown => return None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn problems_and_timing_read_as_the_backend_sends_them() {
        let problems: Vec<Problem> = serde_json::from_value(json!([
            { "kind": "negative", "field": "pre_wait", "item": null },
            { "kind": "pan_range", "item": 2 },
            { "kind": "targets_deleted", "gone": 1, "total": 3 },
            { "kind": "hotkey_taken_globally", "key": { "code": "KeyF", "label": "f" }, "action": "fade_all" },
            { "kind": "file_unreadable", "item": null, "reason": "broken" },
            { "kind": "something_new", "x": 1 },
        ]))
        .unwrap();
        let texts: Vec<_> = problems.iter().map(problem_text).collect();
        assert!(texts[0].as_ref().unwrap().contains(&t!("check.field.pre_wait")));
        assert!(texts[1].as_ref().unwrap().contains('2'), "{texts:?}");
        assert!(texts[2].as_ref().unwrap().contains('3'));
        assert!(texts[3].as_ref().unwrap().contains(&t!("action.fade_all")), "{texts:?}");
        assert!(texts[4].as_ref().unwrap().contains("broken"));
        assert_eq!(texts[5], None);
        assert!(texts.iter().flatten().all(|text| !text.contains('{')), "{texts:?}");
        let timing: Vec<Timing> = serde_json::from_value(
            json!([{ "kind": "vamp_overlap", "index": 0, "other": 1 }, { "kind": "new" }]),
        )
        .unwrap();
        assert!(timing_text(&timing[0]).unwrap().contains('2'));
        assert_eq!(timing_text(&timing[1]), None);
    }

    #[test]
    fn cues_are_named_like_notices() {
        let both = CueName { number: "3".into(), title: "Rain".into() };
        assert!(cue_name(&both).contains("Rain") && cue_name(&both).contains('3'));
        assert_eq!(cue_name(&CueName { number: "3".into(), title: String::new() }), "3");
        assert!(cue_name(&CueName::default()).contains(&t!("cue.untitled")));
    }
}
