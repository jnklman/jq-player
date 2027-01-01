//! What is wrong with a cue of the open show, found whenever the show is shown: targets it cannot act on, triggers that
//! never fire, positions its targets do not have.

use std::collections::HashSet;

use jq_core::keys::{self, ControlAction};
use jq_core::{CueName, InputProblem, LocalSettings, midi};
use jq_i18n::Detail;
use jq_show::{
    Chord, Cue, CueId, CueKind, FollowWhen, MarkPlace, PositionTo, Repeat, SecondTrigger, Show, SoundCue,
    StartStopAction, Targets, TimingIssue, ValueIssue, VolumeAction,
};

/// A further problem of a cue (the UI words it): values only a hand-edited
/// show file has, a trigger that never fires, a target it cannot act on, a
/// file that is no audio. `time`, `end` and `start` are seconds.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    Value(ValueIssue),
    Cue(CueProblem),
    /// A position or fade time that does not fit the file; told by itself only of an own cue of a trigger, else among
    /// `CueInfo::timing`.
    Timing(TimingIssue),
    /// What is wrong with the own cue of the trigger at `place`, or with one in its group: `title` is that one's.
    OwnCue {
        place: MarkPlace,
        title: String,
        problem: Box<Problem>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum CueProblem {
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
    BusMissing {
        bus: String,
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
    /// Mark `index` (from 1) of `count`.
    MarkMissing {
        index: usize,
        cue: CueName,
        count: usize,
    },
    /// A rate, position or exit loop cue acts on nothing of a live cue.
    TargetLive {
        cue: CueName,
    },
    /// A cue that changes a sound acts on nothing of a timecode cue.
    TargetTimecode {
        cue: CueName,
    },
    /// Its timecode goes out nowhere on this computer: no output is set for it, or (`channel`) the device lacks that.
    TimecodeOutput {
        channel: Option<usize>,
    },
    /// Its timecode has addresses that another cue's has as well, so what follows cannot tell the two apart.
    TimecodeOverlap {
        cue: CueName,
    },
    /// The input (its name) a live cue plays is not heard on this computer.
    Input {
        input: String,
        why: InputProblem,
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
    /// The trigger at `place` starts nothing yet.
    TriggerEmpty {
        place: MarkPlace,
    },
    /// The cue the trigger at `place` starts was deleted or is not in the list.
    TriggerDeleted {
        place: MarkPlace,
    },
    /// Its triggers start cues that start it again.
    TriggerCircle,
    /// The file of an own cue of a trigger is not in the media folder (of others: `CueInfo::missing`).
    FileMissing,
    /// The file (of playlist `item`, from 1) is no audio the program reads.
    FileUnreadable {
        item: Option<usize>,
        reason: Detail,
    },
}

/// The cues a control cue's targets name, as playback picks them; none for another cue.
pub(super) fn chosen_targets(show: &Show, cue: &Cue) -> Vec<CueId> {
    cue.kind.targets().map_or_else(Vec::new, |targets| show.chosen_targets(cue.id, targets))
}

/// A go-to cue's target was deleted or is no longer at the top level, a
/// control cue has no target left (or a stopwatch cue's stopwatch is gone),
/// or a loop exit cue waits for the exit of a cue no longer in its target.
pub(super) fn target_missing(show: &Show, cue: &Cue) -> bool {
    if let Some(Targets::Cues(ids)) = cue.kind.targets()
        && (ids.is_empty() || ids.iter().any(|id| show.cue(*id).is_none()))
    {
        return true;
    }
    match (&cue.kind, cue.follow.when) {
        (CueKind::GoTo(g), _) => g.target.is_some_and(|t| show.index_of(t).is_none()),
        (CueKind::Stopwatch(w), _) => w.stopwatch.as_ref().is_some_and(|id| show.stopwatch(id).is_none()),
        (CueKind::ExitLoop(d), FollowWhen::LoopExit { of: Some(of) }) => {
            // Any running cue may be the one.
            if matches!(d.targets, Targets::All(_) | Targets::Bus { .. }) {
                return false;
            }
            let mut targets = chosen_targets(show, cue).into_iter().filter_map(|t| show.cue(t));
            cue.follow.active && !targets.any(|target| target.holds(of))
        }
        _ => false,
    }
}

/// Targets a control cue cannot act on (for a position cue also
/// [`position_problems`]): none chosen, deleted ones, no entry
/// before it, a stopwatch that is gone, "all" or a bus for a start cue
/// (which starts only chosen cues), or start cues starting themselves.
pub(super) fn target_problems(show: &Show, cue: &Cue) -> Vec<CueProblem> {
    let mut problems = Vec::new();
    let starts = cue.kind.starts();
    match &cue.kind {
        CueKind::Stopwatch(w) => match &w.stopwatch {
            None => problems.push(CueProblem::NoStopwatch),
            Some(id) if show.stopwatch(id).is_none() => {
                problems.push(CueProblem::StopwatchDeleted);
            }
            _ => {}
        },
        kind => match kind.targets() {
            None => {}
            Some(Targets::Cues(ids)) if !ids.is_empty() => {
                let gone = ids.iter().filter(|id| show.cue(**id).is_none()).count();
                if gone == ids.len() {
                    problems.push(CueProblem::TargetDeleted);
                } else if gone > 0 {
                    problems.push(CueProblem::TargetsDeleted { gone, total: ids.len() });
                }
            }
            Some(Targets::Previous(_)) if show.previous_control_target_before(cue.id).is_none() => {
                problems.push(CueProblem::NoPrevious);
            }
            Some(targets) if starts && !targets.can_start() => {
                problems.push(CueProblem::StartNeedsChosen);
            }
            Some(targets) => {
                if let Some(bus) = targets.bus().filter(|bus| show.bus(bus).is_none()) {
                    problems.push(CueProblem::BusMissing { bus: bus.to_owned() });
                }
            }
        },
    }
    if matches!(cue.kind, CueKind::Rate(_) | CueKind::ExitLoop(_)) {
        let targets = chosen_targets(show, cue).into_iter().filter_map(|t| show.cue(t));
        let live = targets.filter(|t| matches!(t.kind, CueKind::Live(_)));
        problems.extend(live.map(|t| CueProblem::TargetLive { cue: CueName::of(show, t) }));
    }
    let of_sound = match &cue.kind {
        CueKind::Volume(volume) => volume.action != VolumeAction::FadeOut,
        kind => matches!(
            kind,
            CueKind::Pan(_)
                | CueKind::Rate(_)
                | CueKind::ExitLoop(_)
                | CueKind::Position(_)
                | CueKind::Effect(_)
                | CueKind::Reset(_)
        ),
    };
    if of_sound {
        let targets = chosen_targets(show, cue).into_iter().filter_map(|t| show.cue(t));
        let silent = targets.filter(|t| matches!(t.kind, CueKind::Timecode(_)));
        problems.extend(silent.map(|t| CueProblem::TargetTimecode { cue: CueName::of(show, t) }));
    }
    if starts_itself(show, cue) {
        problems.push(CueProblem::StartsItself);
    }
    problems
}

/// What is wrong with the timecode a cue sends; the main device has `channels`.
pub(super) fn timecode_problems(
    show: &Show,
    settings: &LocalSettings,
    channels: usize,
    cue: &Cue,
    duration: impl Fn(&String) -> Option<f64>,
) -> Vec<CueProblem> {
    if !cue.sends_timecode() {
        return Vec::new();
    }
    let mut problems = Vec::new();
    match settings.ltc.channel {
        Some(channel) if channel <= channels => {}
        channel => problems.push(CueProblem::TimecodeOutput { channel }),
    }
    let span = |cue: &Cue| {
        let file = match &cue.kind {
            CueKind::Sound(sound) => duration(&sound.file),
            _ => None,
        };
        cue.timecode_span(show.timecode_rate, file)
    };
    let Some(own) = span(cue) else { return problems };
    // (Linked cues are meant to be the same.)
    let others = show.all().into_iter().filter(|other| {
        other.id != cue.id && other.sends_timecode() && (cue.link.is_none() || other.link != cue.link)
    });
    let overlaps = |other: &&Cue| span(other).is_some_and(|other| own.overlaps(other));
    problems.extend(
        others
            .into_iter()
            .find(overlaps)
            .map(|cue| CueProblem::TimecodeOverlap { cue: CueName::of(show, cue) }),
    );
    problems
}

/// True if starting the start cue `cue` starts it again at once, directly
/// or through other start cues (none of them with a pre-wait in between).
pub(super) fn starts_itself(show: &Show, cue: &Cue) -> bool {
    if !cue.kind.starts() || cue.pre_wait > 0.0 {
        return false;
    }
    let mut seen = HashSet::new();
    let mut stack = vec![cue.id];
    while let Some(id) = stack.pop() {
        let Some(current) = show.cue(id) else { continue };
        for target in chosen_targets(show, current) {
            if target == cue.id {
                return true;
            }
            if show.cue(target).is_some_and(|t| t.kind.starts() && t.pre_wait <= 0.0) && seen.insert(target) {
                stack.push(target);
            }
        }
    }
    false
}

/// Where a sound cue ends, in cue time: its end position, else the end of
/// its parts or file (`None` while the file's length is not known).
pub(super) fn sound_end(s: &SoundCue, duration: impl Fn(&String) -> Option<f64>) -> Option<f64> {
    duration(&s.file).map(|file_secs| s.end_secs(file_secs)).or(s.end)
}

/// A start cue's "start from" that its targets cannot play from: past a
/// sound cue's end (it ends at once), before its start (it plays from
/// there), past the duration of a live or timecode cue, or a target that is neither (it starts from the top).
pub(super) fn start_from_problems(
    show: &Show,
    cue: &Cue,
    duration: impl Fn(&String) -> Option<f64>,
) -> Vec<CueProblem> {
    let CueKind::StartStop(c) = &cue.kind else { return Vec::new() };
    let Some(from) = c.from.filter(|_| c.action == StartStopAction::Start) else { return Vec::new() };
    let targets = chosen_targets(show, cue);
    let mut problems = Vec::new();
    for target in targets.iter().filter_map(|t| show.cue(*t)) {
        let name = CueName::of(show, target);
        let length = match &target.kind {
            CueKind::Live(live) => Some(live.length()),
            CueKind::Timecode(timecode) => Some(timecode.length()),
            _ => None,
        };
        if let Some(length) = length {
            if let Some(end) = length.filter(|end| from >= *end) {
                problems.push(CueProblem::StartFromAfterEnd { time: from, cue: name, end });
            }
            continue;
        }
        let CueKind::Sound(s) = &target.kind else {
            problems.push(CueProblem::StartFromSoundOnly { cue: name });
            continue;
        };
        if let Some(end) = sound_end(s, &duration).filter(|end| from >= *end) {
            problems.push(CueProblem::StartFromAfterEnd { time: from, cue: name, end });
        } else if from < s.start {
            problems.push(CueProblem::StartFromBeforeStart { time: from, cue: name, start: s.start });
        }
    }
    problems
}

/// A position cue's jump its targets cannot make: past a sound cue's end
/// (it ends at once), a mark it does not have, or anything but a relative
/// jump on a playlist (which is ignored), or any on a live cue. A group as target: its cues.
pub(super) fn position_problems(
    show: &Show,
    cue: &Cue,
    duration: impl Fn(&String) -> Option<f64>,
) -> Vec<CueProblem> {
    let CueKind::Position(p) = &cue.kind else { return Vec::new() };
    let mut targets: Vec<&Cue> = Vec::new();
    for target in chosen_targets(show, cue).into_iter().filter_map(|t| show.cue(t)) {
        match &target.kind {
            CueKind::Group(_) => targets.extend(target.descendants().into_iter().filter_map(|d| show.cue(d))),
            _ => targets.push(target),
        }
    }
    let mut problems = Vec::new();
    for target in targets {
        let name = CueName::of(show, target);
        match (&target.kind, p.to) {
            (CueKind::Playlist(_), PositionTo::Relative { .. }) => {}
            (CueKind::Live(_), _) => problems.push(CueProblem::TargetLive { cue: name }),
            (CueKind::Playlist(_), _) => problems.push(CueProblem::PositionPlaylist { cue: name }),
            (CueKind::Sound(s), PositionTo::Absolute { secs }) => {
                if let Some(end) = sound_end(s, &duration).filter(|end| secs >= *end) {
                    problems.push(CueProblem::PositionAfterEnd { time: secs, cue: name, end });
                } else if secs < s.start {
                    problems.push(CueProblem::PositionBeforeStart { time: secs, cue: name, start: s.start });
                }
            }
            (
                CueKind::Sound(s),
                PositionTo::Mark { .. } | PositionTo::NextMark | PositionTo::PreviousMark,
            ) if s.jump_marks().is_empty() => {
                problems.push(CueProblem::NoMarks { cue: name });
            }
            (CueKind::Sound(s), PositionTo::Mark { index }) if index == 0 || index > s.jump_marks().len() => {
                problems.push(CueProblem::MarkMissing { index, cue: name, count: s.jump_marks().len() });
            }
            _ => {}
        }
    }
    problems
}

/// Triggers on the waveform that start nothing, and those that lead back to the cue.
pub(super) fn mark_problems(show: &Show, cue: &Cue) -> Vec<CueProblem> {
    let mut problems: Vec<CueProblem> = cue
        .triggers()
        .filter(|(_, trigger)| show.started_by(trigger).is_none())
        .map(|(place, trigger)| match trigger.starts {
            None => CueProblem::TriggerEmpty { place },
            Some(_) => CueProblem::TriggerDeleted { place },
        })
        .collect();
    // (Asked for every cue of the view: no list walk for the many without one.)
    if cue.triggers().next().is_some() && show.triggers_itself(cue.id) {
        problems.push(CueProblem::TriggerCircle);
    }
    problems
}

/// Hotkeys and MIDI triggers that never fire, e.g. after this machine's
/// global shortcuts changed or on a cue moved into a group.
pub(super) fn trigger_problems(show: &Show, settings: &LocalSettings, cue: &Cue) -> Vec<CueProblem> {
    let mut problems = Vec::new();
    // Asked for every cue of the view: no list walk for the many without one.
    if cue.hotkey.is_none() && cue.midi_trigger.is_none() {
        return problems;
    }
    let main = show.takes_keys(cue.id);
    if let Some(key) = &cue.hotkey {
        if key.code.trim().is_empty() {
            problems.push(CueProblem::HotkeyNoKey);
        } else if !main {
            problems.push(CueProblem::HotkeyOutsideMain { key: key.clone() });
        } else if keys::is_fixed_here(key) {
            problems.push(CueProblem::HotkeyReserved { key: key.clone() });
        } else if let Some(action) = keys::bound(&settings.keys, key) {
            problems.push(CueProblem::HotkeyTakenGlobally { key: key.clone(), action });
        }
    }
    if let Some(trigger) = cue.midi_trigger {
        if !main {
            problems.push(CueProblem::MidiOutsideMain);
        } else if let Some(action) = midi::bound(&settings.midi, trigger) {
            problems.push(CueProblem::MidiTakenGlobally { action });
        }
    }
    if cue.release_trigger
        && cue.second_trigger == SecondTrigger::Ignore
        && (cue.hotkey.is_some() || cue.midi_trigger.is_some())
    {
        problems.push(CueProblem::ReleaseIgnored);
    }
    problems
}

/// Repeat can never apply: a GO while the cue runs is ignored, and it never
/// ends by itself.
pub(super) fn repeat_blocked(cue: &Cue) -> bool {
    cue.repeat != Repeat::Off && cue.second_trigger == SecondTrigger::Ignore && !cue.ends_by_itself()
}
