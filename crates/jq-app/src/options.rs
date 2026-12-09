//! Selection lists used more than once (`app/src/lib/options.ts`); only what ported regions use.

use jq_show::{
    Cue, CueKind, DevampMode, FadeCurve, GroupMode, LoopLevel, LoopMode, OthersAction, PauseAction, Repeat,
    Show, Shuffle, VolumeAction,
};

use crate::cue::others_label;
use crate::i18n::t;
use crate::widgets::{Choice, Toggle};

/// The show's outputs (`outputOptions`).
pub fn output_choices(show: &Show) -> Vec<Choice<String>> {
    show.outputs.iter().map(|output| Choice::new(output.id.clone(), output.name.clone())).collect()
}

/// A group's start mode (`groupModeOptions`).
pub fn group_mode_choices() -> Vec<Choice<GroupMode>> {
    vec![
        Choice::new(GroupMode::All, t!("options.group_mode.all")),
        Choice::new(GroupMode::Sequence, t!("options.group_mode.sequence")),
    ]
}

/// What a fade cue does (`volumeActionOptions`).
pub fn volume_action_choices() -> Vec<Choice<VolumeAction>> {
    vec![
        Choice::new(VolumeAction::FadeStop, t!("options.volume_action.fade_stop")),
        Choice::new(VolumeAction::FadeTo, t!("options.volume_action.fade_to")),
    ]
}

/// What a pause cue does (`pauseActionOptions`).
pub fn pause_action_choices() -> Vec<Choice<PauseAction>> {
    vec![
        Choice::new(PauseAction::Pause, t!("options.pause_action.pause")),
        Choice::new(PauseAction::Resume, t!("options.pause_action.resume")),
        Choice::new(PauseAction::Toggle, t!("options.pause_action.toggle")),
    ]
}

/// When a loop is left (`devampModeOptions`).
pub fn devamp_mode_choices() -> Vec<Choice<DevampMode>> {
    vec![
        Choice::new(DevampMode::LoopEnd, t!("options.devamp.loop_end")),
        Choice::new(DevampMode::NextMark, t!("options.devamp.next_mark")),
        Choice::new(DevampMode::Immediate, t!("options.devamp.immediate")),
    ]
}

/// Which loops are left (`exitLevelOptions`).
pub fn exit_level_choices() -> Vec<Choice<LoopLevel>> {
    vec![
        Choice::new(LoopLevel::Innermost, t!("options.exit_level.innermost")),
        Choice::new(LoopLevel::All, t!("options.exit_level.all")),
    ]
}

/// A fade's curve (`curveOptions` of `lib/cue.ts`).
pub fn curve_choices() -> Vec<Choice<FadeCurve>> {
    vec![
        Choice::new(FadeCurve::DecibelSlowTop, t!("curve.decibel_slow_top")),
        Choice::new(FadeCurve::DecibelSlowBottom, t!("curve.decibel_slow_bottom")),
        Choice::new(FadeCurve::DecibelS, t!("curve.decibel_s")),
        Choice::new(FadeCurve::Decibel, t!("curve.decibel")),
        Choice::new(FadeCurve::Linear, t!("curve.linear")),
        Choice::new(FadeCurve::SCurve, t!("curve.s_curve")),
    ]
}

/// The kind of a loop or repeat count (`CountKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CountKind {
    Off,
    Times,
    Forever,
}

/// A count's kind; a count of 0 or 1 is "off" (`countKind`).
pub fn count_kind(count: Repeat) -> CountKind {
    match count {
        Repeat::Forever => CountKind::Forever,
        Repeat::Times(times) if times > 1 => CountKind::Times,
        _ => CountKind::Off,
    }
}

/// The count a newly chosen kind starts with; `current` is kept if it already is a number of times (`countOf`).
pub fn count_of(kind: CountKind, current: Repeat) -> Repeat {
    match kind {
        CountKind::Forever => Repeat::Forever,
        CountKind::Off => Repeat::Off,
        CountKind::Times if count_kind(current) == CountKind::Times => current,
        CountKind::Times => Repeat::Times(2),
    }
}

/// A sound cue's loop count as a count (`LoopMode` and `Repeat` are stored alike).
pub fn loop_count(mode: LoopMode) -> Repeat {
    match mode {
        LoopMode::Off => Repeat::Off,
        LoopMode::Times(times) => Repeat::Times(times),
        LoopMode::Forever => Repeat::Forever,
    }
}

/// A count as a sound cue's loop.
pub fn loop_mode(count: Repeat) -> LoopMode {
    match count {
        Repeat::Off => LoopMode::Off,
        Repeat::Times(times) => LoopMode::Times(times),
        Repeat::Forever => LoopMode::Forever,
    }
}

/// The kind of a cue's loop; "off" for cues other than sound cues (`loopKind`).
pub fn loop_kind(cue: &Cue) -> CountKind {
    match &cue.kind {
        CueKind::Sound(sound) => count_kind(loop_count(sound.loop_mode)),
        _ => CountKind::Off,
    }
}

/// A playlist's random order (`shuffleOptions`).
pub fn shuffle_choices() -> Vec<Choice<Shuffle>> {
    vec![
        Choice::new(Shuffle::Off, t!("options.off")),
        Choice::new(Shuffle::PerStart, t!("options.shuffle.per_start")),
        Choice::new(Shuffle::PerPass, t!("options.shuffle.per_pass")),
    ]
}

/// What a starting cue does to the others (`othersOptions`).
pub fn others_choices() -> Vec<Choice<OthersAction>> {
    [OthersAction::None, OthersAction::FadeStop, OthersAction::Duck]
        .into_iter()
        .map(|effect| Choice::new(effect, others_label(effect)))
        .collect()
}

/// A sound cue's loop count (`loopOptions`).
pub fn loop_options() -> Vec<Toggle<CountKind>> {
    vec![
        Toggle { value: CountKind::Off, label: t!("options.off").into() },
        Toggle { value: CountKind::Times, label: t!("options.loop.times").into() },
        Toggle { value: CountKind::Forever, label: t!("options.loop.forever").into() },
    ]
}

/// The GOs a cue's repeat takes (`repeatOptions`).
#[allow(dead_code, reason = "the flow tab's repeat row, a later step of the inspector")]
pub fn repeat_options() -> Vec<Toggle<CountKind>> {
    vec![
        Toggle { value: CountKind::Off, label: t!("options.off").into() },
        Toggle { value: CountKind::Times, label: t!("options.repeat.times").into() },
        Toggle { value: CountKind::Forever, label: t!("options.repeat.forever").into() },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_have_kinds_and_keep_their_number() {
        assert_eq!(count_kind(Repeat::Off), CountKind::Off);
        assert_eq!(count_kind(Repeat::Times(1)), CountKind::Off);
        assert_eq!(count_kind(Repeat::Times(3)), CountKind::Times);
        assert_eq!(count_kind(Repeat::Forever), CountKind::Forever);
        assert_eq!(count_of(CountKind::Times, Repeat::Times(5)), Repeat::Times(5));
        assert_eq!(count_of(CountKind::Times, Repeat::Forever), Repeat::Times(2));
        assert_eq!(count_of(CountKind::Off, Repeat::Times(5)), Repeat::Off);
        assert_eq!(count_of(CountKind::Forever, Repeat::Off), Repeat::Forever);
    }
}
