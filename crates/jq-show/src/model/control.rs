//! Cues that act on other cues, on busses or on the way of the show, and whom they are for ([`Targets`]).

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use super::CueId;
use super::cue::CueKind;
use super::sound::default_rate;
use super::written::{
    default_plain_curve, omit_default_crossfade_ms, omit_default_plain_curve, omit_in_file,
};
use crate::bus::{Bus, BusSend};
use crate::curve::FadeCurve;
#[cfg(doc)]
use crate::effect::EffectCue;

/// Fades its targets to a level, by a step, or out and stops them; or the
/// fader of a bus ([`Targets::BusFader`]) to a level or by a step. To a level
/// or by a step it can also fade how loud its targets go to single busses,
/// together with their own level or instead of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VolumeCue {
    pub targets: Targets,
    pub action: VolumeAction,
    /// Target level for [`VolumeAction::FadeTo`] (`None`: silence), or the step for [`VolumeAction::FadeBy`]
    /// (`None`: 0).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub volume_db: Option<f64>,
    /// Overrides the target cue's own fade time; `None` uses it. A bus has
    /// none: without a time its fader moves at once.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: Option<f64>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub curve: FadeCurve,
    /// The sends of its targets it fades, one for each bus: to this level for [`VolumeAction::FadeTo`], by this step
    /// for [`VolumeAction::FadeBy`]. A target that does not go to a bus gets no send to it. What it fades is
    /// [`VolumeCue::faded_sends`].
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub sends: Vec<BusSend>,
    /// Leaves the targets' own level as it is, to fade only sends; `volume_db` says nothing then. Whether it fades
    /// that level is [`VolumeCue::fades_level`].
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub keep_level: bool,
}

impl VolumeCue {
    /// The largest step, dB, up or down: from the lowest minimum a show can have to the highest maximum
    /// ([`super::LevelLimits::RANGE`]).
    pub const STEP_DB: f64 = 124.0;

    /// How long a new one fades until told otherwise, in seconds; so does one that has no time when it is set to fade a
    /// bus.
    pub const FADE: f64 = 3.0;

    /// Changes what it does. A level is no step, so neither is taken for the other; a step is done at once unless it
    /// has a time, so that it can be repeated quickly. A fade to a level starts at 0 dB if there is none yet. The sends
    /// start again like the level: at 0 dB, or a step of 0 dB. A bus's fader cannot be faded out and stopped: the cues on the bus take its place then. Fading out is of
    /// the whole cue, so no sends are left.
    pub fn set_action(&mut self, action: VolumeAction) {
        let by = |action| action == VolumeAction::FadeBy;
        if by(action) != by(self.action) {
            self.volume_db = by(action).then_some(0.0);
            self.sends.iter_mut().for_each(|send| send.level_db = 0.0);
            if by(action) {
                self.duration = self.duration.or(Some(0.0));
            }
        }
        if action == VolumeAction::FadeTo && self.action != action {
            self.volume_db = self.volume_db.or(Some(0.0));
        }
        self.action = action;
        if action == VolumeAction::FadeOut {
            self.targets.settle_bus(TargetMode::Bus);
        }
        self.settle_sends();
    }

    /// Whether it can fade sends: to a level or by a step, and of cues, not the fader of a bus.
    pub fn can_fade_sends(&self) -> bool {
        self.action != VolumeAction::FadeOut && self.fades_bus().is_none()
    }

    /// Drops the sends and `keep_level` where it cannot fade sends ([`VolumeCue::can_fade_sends`]).
    pub(crate) fn settle_sends(&mut self) {
        if !self.can_fade_sends() {
            self.sends.clear();
            self.keep_level = false;
        }
    }

    /// The sends of its targets that it fades, each to its level or by it as a step; none where it fades out or moves
    /// the fader of a bus.
    pub fn faded_sends(&self) -> &[BusSend] {
        if self.can_fade_sends() { &self.sends } else { &[] }
    }

    /// Whether it fades its targets' own level, also out; not where it fades only sends or the fader of a bus.
    pub fn fades_level(&self) -> bool {
        self.fades_bus().is_none() && !(self.keep_level && self.can_fade_sends())
    }

    /// What the levels of its sends can be: [`BusSend::RANGE`], or a step up to [`VolumeCue::STEP_DB`] either way.
    pub fn send_range(&self) -> RangeInclusive<f64> {
        match self.action {
            VolumeAction::FadeBy => -Self::STEP_DB..=Self::STEP_DB,
            VolumeAction::FadeTo | VolumeAction::FadeOut => BusSend::RANGE,
        }
    }

    /// The bus (its id) whose fader it moves, if it does not act on cues.
    pub fn fades_bus(&self) -> Option<&str> {
        match &self.targets {
            Targets::BusFader { bus_fader } if self.action != VolumeAction::FadeOut => Some(bus_fader),
            _ => None,
        }
    }
}

/// What a control cue acts on: `"previous"`, `"trigger"`, `"all"`, `["<cue id>", …]`,
/// `{"bus": "<bus id>"}`, `{"bus_fader": "<bus id>"}` or `{"bus_effects": "<bus id>"}`. A group as target
/// means everything in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Targets {
    /// The entry directly before the control cue in its list, so linked
    /// control cues each act on their own predecessor.
    Previous(PreviousKeyword),
    /// The cue whose trigger started it, whichever that is: only for a cue that a trigger has of its own or that is in
    /// such a group ([`Show::own_place`](super::Show::own_place)). So copies and presets of the cue with the trigger
    /// each act on themselves.
    Trigger(TriggerKeyword),
    All(AllKeyword),
    Cues(Vec<CueId>),
    /// Every cue that goes to this bus.
    Bus {
        bus: String,
    },
    /// The fader of this bus itself, whatever plays on it: only for a volume
    /// cue that fades to a level or by a step ([`VolumeCue::fades_bus`]).
    BusFader {
        bus_fader: String,
    },
    /// The effects of this bus itself: only for an effect cue ([`EffectCue::fades_bus`]).
    BusEffects {
        bus_effects: String,
    },
}

impl Targets {
    /// Whether a start cue can have them: it starts only cues that are named.
    pub fn can_start(&self) -> bool {
        matches!(self, Self::Previous(_) | Self::Trigger(_) | Self::Cues(_))
    }

    /// Names what `mode` does of the bus where a bus itself (its fader or its effects) is named and a cue cannot change
    /// that of it: the cues on it, its fader or its effects.
    pub(crate) fn settle_bus(&mut self, mode: TargetMode) {
        if let Self::BusFader { bus_fader: id } | Self::BusEffects { bus_effects: id } = self {
            *self = mode.targets(std::mem::take(id));
        }
    }

    /// The bus (its id) they name, for its cues, its fader or its effects.
    pub fn bus(&self) -> Option<&str> {
        match self {
            Self::Bus { bus: id }
            | Self::BusFader { bus_fader: id }
            | Self::BusEffects { bus_effects: id } => Some(id),
            Self::Previous(_) | Self::Trigger(_) | Self::All(_) | Self::Cues(_) => None,
        }
    }
}

/// How a control cue picks its targets: the kinds of [`Targets`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetMode {
    Previous,
    /// The cue with the trigger.
    Trigger,
    Cues,
    All,
    /// The cues that go to a bus.
    Bus,
    /// The fader of a bus itself.
    BusFader,
    /// The effects of a bus itself.
    BusEffects,
}

impl TargetMode {
    pub fn of(targets: &Targets) -> Self {
        match targets {
            Targets::Previous(_) => Self::Previous,
            Targets::Trigger(_) => Self::Trigger,
            Targets::All(_) => Self::All,
            Targets::Cues(_) => Self::Cues,
            Targets::Bus { .. } => Self::Bus,
            Targets::BusFader { .. } => Self::BusFader,
            Targets::BusEffects { .. } => Self::BusEffects,
        }
    }

    /// Targets picked this way: no cues yet, or `bus`.
    fn targets(self, bus: String) -> Targets {
        match self {
            Self::Previous => Targets::Previous(PreviousKeyword::Previous),
            Self::Trigger => Targets::Trigger(TriggerKeyword::Trigger),
            Self::All => Targets::All(AllKeyword::All),
            Self::Cues => Targets::Cues(Vec::new()),
            Self::Bus => Targets::Bus { bus },
            Self::BusFader => Targets::BusFader { bus_fader: bus },
            Self::BusEffects => Targets::BusEffects { bus_effects: bus },
        }
    }
}

impl CueKind {
    /// Whether it is a start/stop cue that starts its targets.
    pub fn starts(&self) -> bool {
        matches!(self, Self::StartStop(control) if control.action == StartStopAction::Start)
    }

    /// The ways a control cue can pick its targets: a start cue only the previous cue with sound or chosen cues, which
    /// it can start; every other one also all running cues or those of a bus. Only a fade to a level or by a step also
    /// moves the fader of a bus, and only an effect cue changes its effects.
    /// Those of a trigger's own cues can have one more ([`Show::target_modes`](super::Show::target_modes)).
    /// `alone`: it stands on a button of the soundboard or is a trigger's own, where no cue comes before it; only one
    /// that has that target all the same (linked with a cue of the list) still shows it.
    pub fn target_modes(&self, alone: bool) -> Vec<TargetMode> {
        let mut modes = vec![TargetMode::Previous, TargetMode::Cues];
        if !self.starts() {
            modes.extend([TargetMode::All, TargetMode::Bus]);
        }
        if matches!(self, Self::Volume(control) if control.action != VolumeAction::FadeOut) {
            modes.push(TargetMode::BusFader);
        }
        if matches!(self, Self::Effect(_)) {
            modes.push(TargetMode::BusEffects);
        }
        if alone && !matches!(self.targets(), Some(Targets::Previous(_))) {
            modes.retain(|mode| *mode != TargetMode::Previous);
        }
        modes
    }

    /// Lets a control cue pick its targets in another way: it starts with no cues yet, or the bus it had, else the
    /// first ("main" without one).
    pub fn pick_targets_by(&mut self, mode: TargetMode, first_bus: Option<&str>) {
        let Some(targets) = self.targets() else { return };
        let bus = targets.bus().or(first_bus).unwrap_or(Bus::MAIN).to_owned();
        self.set_targets(mode.targets(bus));
    }

    /// Gives a control cue `targets`, which are picked in one of its ways
    /// ([`Show::target_modes`](super::Show::target_modes)). One that fades a bus from now on gets a time: a bus has none
    /// of its own that would stand in; and it has no sends to fade.
    pub fn set_targets(&mut self, targets: Targets) {
        let faded = matches!(self.targets(), Some(Targets::BusFader { .. }));
        let Some(slot) = self.targets_mut() else { return };
        *slot = targets;
        if let Self::Volume(control) = self
            && matches!(control.targets, Targets::BusFader { .. })
        {
            if !faded {
                control.duration.get_or_insert(VolumeCue::FADE);
            }
            control.settle_sends();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviousKeyword {
    Previous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllKeyword {
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKeyword {
    Trigger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeAction {
    FadeTo,
    /// By so many dB from the level each target has, within the show's limits.
    FadeBy,
    FadeOut,
}

/// Leaves the current loop or vamp of running cues; with several vamps,
/// each one releases the next. A counted loop with passes left ends after
/// the pass it is on (on its last pass there is nothing to leave). No
/// target running counts as success.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExitLoopCue {
    pub targets: Targets,
    #[serde(flatten)]
    pub exit: ExitLoop,
}

/// Starts or stops its targets without moving the playhead.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StartStopCue {
    pub targets: Targets,
    pub action: StartStopAction,
    /// Start sound cues from here (seconds in cue time) instead of their
    /// start position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    /// How a sound cue started `from` fades in.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub start_fade: StartFade,
    /// Fades a sound cue started `from` in over this time, not its own
    /// fade-in's ([`StartFade::Here`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_in: Option<f64>,
}

impl StartStopCue {
    /// One that starts or stops `targets` from their start, as they fade in there.
    pub fn new(targets: Targets, action: StartStopAction) -> Self {
        Self { targets, action, from: None, start_fade: StartFade::Here, fade_in: None }
    }

    /// Changes what it does. A start cannot have all running cues or those of a bus as targets: it takes the previous
    /// cue then (which the show makes "chosen cues" on a button of the soundboard).
    pub fn set_action(&mut self, action: StartStopAction) {
        self.action = action;
        if action == StartStopAction::Start && !self.targets.can_start() {
            self.targets = Targets::Previous(PreviousKeyword::Previous);
        }
    }
}

/// How a start cue's target started from a later position fades in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartFade {
    /// From where it starts, as if it began there: over its own fade-in
    /// time, or the start cue's.
    #[default]
    Here,
    /// As its file has it: its fade-in counts from its own start, so it
    /// starts at the level the fade-in has there, or at full level past it.
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartStopAction {
    /// Starts targets that do not run, resumes paused ones.
    Start,
    Stop,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PauseCue {
    pub targets: Targets,
    pub action: PauseAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseAction {
    Pause,
    Resume,
    /// Pauses all targets if anything of them still plays, else resumes them.
    Toggle,
}

/// Moves the balance of its targets over a time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanCue {
    pub targets: Targets,
    /// -1 (left) … +1 (right).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub pan: f64,
    /// `pan` is a step from where each target is.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub relative: bool,
    /// Seconds; 0 = at once (with a short smoothing).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: f64,
    #[serde(default = "default_plain_curve", skip_serializing_if = "omit_default_plain_curve")]
    pub curve: FadeCurve,
}

impl PanCue {
    /// Makes it a step or a value; what it was is taken for neither.
    pub fn set_relative(&mut self, relative: bool) {
        if relative != self.relative {
            (self.relative, self.pan) = (relative, 0.0);
        }
    }
}

/// Changes rate and transposition of its targets over a time; whether the
/// pitch follows the rate stays the target's own setting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RateCue {
    pub targets: Targets,
    /// Percent (100 = original); `None` leaves the rate as it is.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub rate: Option<f64>,
    /// Semitones; `None` leaves the transposition as it is.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub transpose: Option<f64>,
    /// `rate` (then in points) and `transpose` are steps from where each target is.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub relative: bool,
    /// Seconds; 0 = at once (with a short smoothing).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: f64,
    #[serde(default = "default_plain_curve", skip_serializing_if = "omit_default_plain_curve")]
    pub curve: FadeCurve,
}

impl RateCue {
    /// Makes it a step or a value: what it changes stays, but starts at no change.
    pub fn set_relative(&mut self, relative: bool) {
        if relative != self.relative {
            self.relative = relative;
            self.rate = self.rate.map(|_| if relative { 0.0 } else { default_rate() });
            self.transpose = self.transpose.map(|_| 0.0);
        }
    }
}

/// Jumps within running sound cues (a playlist: within its current item,
/// relative jumps only).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PositionCue {
    pub targets: Targets,
    pub to: PositionTo,
    /// Crossfade from the old position to the new one, ms.
    #[serde(default = "default_crossfade_ms", skip_serializing_if = "omit_default_crossfade_ms")]
    pub crossfade_ms: f64,
}

pub(super) fn default_crossfade_ms() -> f64 {
    20.0
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PositionTo {
    /// Seconds in cue time (the file's without parts), like marks.
    Absolute {
        secs: f64,
    },
    /// Seconds ahead (negative: back) of the current position.
    Relative {
        secs: f64,
    },
    /// Mark number `index` of the cue, from 1.
    Mark {
        index: usize,
    },
    NextMark,
    PreviousMark,
}

/// Brings the level, pan, rate, transposition and sends of its targets back to their cues' own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResetCue {
    pub targets: Targets,
    /// Seconds.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: f64,
}

/// Longest countdown of a stopwatch, seconds (100 hours).
pub const MAX_COUNTDOWN: f64 = 360_000.0;

/// A named stopwatch of the show; with `countdown` it counts down.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stopwatch {
    pub id: String,
    pub name: String,
    /// Seconds a countdown starts from (> 0); it runs on past 0 into
    /// overtime. `None` = counts up from 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub countdown: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StopwatchCue {
    /// [`Stopwatch::id`]; `None` = not set yet.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub stopwatch: Option<String>,
    pub action: StopwatchAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopwatchAction {
    /// Runs on from the time it shows.
    Start,
    /// Stands still; the time stays.
    Stop,
    /// Back to 0, standing still.
    Reset,
    /// Back to 0 and running.
    Restart,
}

/// How a loop is left: by an exit-loop cue or a second trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExitLoop {
    pub mode: ExitMode,
    pub level: LoopLevel,
    /// The cue ends at the exit instead of playing on past the loop.
    pub stop: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopLevel {
    /// The first loop or vamp not left yet; a further trigger leaves the next.
    #[default]
    Innermost,
    /// Every loop and vamp at once.
    All,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitMode {
    /// Finish the current pass, then play on (musically clean).
    #[default]
    LoopEnd,
    /// Leave at the next mark inside the vamp (e.g. a bar start).
    NextMark,
    /// Short crossfade to the exit right away (emergency, missed cue); heard
    /// about 140 ms later while the pitch is kept apart from the rate.
    Immediate,
}

/// Moves the playhead to another top-level cue (a group as a whole), and
/// starts it if so set: the only jump in the list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GoToCue {
    /// Kept when the target is deleted (it then counts as missing).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub target: Option<CueId>,
    /// Start the target like a GO on it, not only select it.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub start: bool,
}
