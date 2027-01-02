//! The properties of a cue that a command can change: what each can be ([`Field::kind`]). Where a cue has it is in
//! `access.rs`, what each cue gets of what was typed in `settle.rs`; how a value is typed is in `value.rs`.

use jq_show::{
    Bus, ChainRef, ControlKind, Cue, CueId, CurveRef, DuckKey, Effect, EffectRef, EffectType, ExitMode,
    FadeCurve, FadeDomain, FadeShape, GroupMode, LoopLevel, Material, MscCommand, OnPass, OthersAction,
    OthersEffect, OthersScope, PauseAction, PlaylistCue, PlaylistItem, RATE_MAX, RATE_MIN, SecondTrigger,
    Show, Shuffle, StartFade, StartStopAction, StopwatchAction, TRANSPOSE_MAX, VolumeAction,
};

use super::pick::Pick;
use super::{Problem, Scene};
use crate::effects::typed::EffectPart;
use crate::osc::same_name;
use crate::runner::stopwatch_named;

mod access;
mod effects;
mod settle;

use access::{access, devices, of_item};
pub(super) use access::{midi_trigger, position};
pub(super) use effects::played;
pub use effects::{ChainPart, READY};
pub use settle::{Change, changed, now};
pub(super) use settle::{
    Takers, find_bus, names, now_of_bus, now_of_item, settle, settle_bus, settle_items, shared,
};
use settle::{input_named, library_chain, library_curve};

/// A property of a cue, named as it is typed ([`Field::name`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Title,
    Number,
    Notes,
    Script,
    Color,
    Flag,
    /// The note on the flag; one sets the flag too.
    FlagNote,
    Armed,
    PreWait,
    /// Whether and when the next cue starts by itself.
    Follow,
    /// The GOs the playhead stays on it for.
    Repeat,
    /// Only to be taken away: which key it is depends on the keyboard's layout.
    Hotkey,
    Midi,
    Volume,
    Pan,
    Rate,
    Transpose,
    PreservePitch,
    /// Whether a sound cue plays backwards as a whole.
    Reversed,
    Normalized,
    /// The busses it goes to, each at a level; of a volume cue, those it fades the level of its targets to. Where a
    /// line names cues of both kinds, it is for those that sound.
    Bus,
    /// A part of one of the effects a cue or a bus goes through; of an effect cue, of the state it
    /// holds. Where a line names cues of both kinds, it is for those that sound.
    Effect(EffectRef, EffectPart),
    /// All effects it goes through, or an effect cue holds.
    Effects,
    /// What a live cue plays.
    Input,
    /// The address a cue's timecode starts at; `none` for a sound cue that sends none.
    Timecode,
    /// What a sound cue's timecode does when a loop or a vamp begins again.
    TimecodePass,
    /// Where its file begins to play, or (a start cue) its targets do.
    StartPoint,
    /// How a start cue's targets fade in where it starts them.
    StartFade,
    /// A start cue's own time for that, `none` for its targets' own.
    StartFadeTime,
    EndPoint,
    FadeIn,
    FadeOut,
    EndFade,
    /// Of a fade, pan or rate cue, or of both fades of a cue that sounds.
    Curve,
    FadeInCurve,
    FadeOutCurve,
    Loop,
    LoopGap,
    Vamps,
    Marks,
    /// The parts of its file a sound cue plays, in order.
    Parts,
    Gap,
    Shuffle,
    SecondTrigger,
    ReleaseTrigger,
    KeepLoaded,
    Others,
    OthersFade,
    OthersReduction,
    OthersScope,
    OthersCurve,
    OthersMode,
    OthersThreshold,
    OthersAttack,
    OthersHold,
    OthersRelease,
    OthersHysteresis,
    OthersLowCut,
    IgnoreOthers,
    /// Of a control cue.
    Type,
    Targets,
    Action,
    Duration,
    /// Where a position cue goes.
    Jump,
    Crossfade,
    Exit,
    ExitLevel,
    ExitStop,
    Stopwatch,
    Device,
    Messages,
    GroupMode,
}

/// What a property can be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `on`, `off` or `toggle`.
    Switch,
    /// How often, `off` or `forever`.
    Count,
    /// One of some words.
    Words(&'static [&'static str]),
    /// A cue's number.
    Number,
    Text,
    /// OSC or MIDI messages.
    Texts,
    /// Of a device, a stopwatch or an input.
    Name,
    /// Names of busses, each with the level the cue goes there at.
    Sends,
    /// In what a fade is even ([`DOMAINS`]) and its shape ([`SHAPES`]), or the name of a library's curve.
    Curve,
    /// Percent to the left (below 0) or right.
    Pan,
    Decibels,
    Percent,
    /// Hz.
    Frequency,
    Bits,
    /// A ratio, or how narrow a band is.
    Factor,
    /// Effects and chains of them.
    Chain,
    Semitones,
    Time,
    /// Also below 0.
    SignedTime,
    /// `#rrggbb`.
    Color,
    Times,
    Ranges,
    /// Ranges of the file, each played so many times, or silence: a sound cue's parts.
    Parts,
    Targets,
    Jump,
    /// An address, or that of the time of day.
    Timecode,
    Follow,
    /// Can only be emptied.
    Nothing,
}

/// What is done to properties.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verb {
    Set,
    Live,
    Add,
    Remove,
    /// [`Verb::Set`], of items of a playlist.
    Items,
    /// The same of a bus.
    BusSet,
    BusLive,
    BusAdd,
    BusRemove,
}

/// The first effect of a kind.
const fn first(kind: EffectType) -> Field {
    Field::Effect(EffectRef { kind, number: 1 }, EffectPart::Whole)
}

/// All of them; of the effects the first of each kind.
const FIELDS: &[(Field, &str, Kind)] = {
    use Field as F;
    &[
        (F::Title, "title", Kind::Text),
        (F::Number, "number", Kind::Number),
        (F::Notes, "notes", Kind::Text),
        (F::Script, "script", Kind::Text),
        (F::Color, "color", Kind::Color),
        (F::Flag, "flag", Kind::Switch),
        (F::FlagNote, "flag-note", Kind::Text),
        (F::Armed, "armed", Kind::Switch),
        (F::PreWait, "pre-wait", Kind::Time),
        (F::Follow, "follow", Kind::Follow),
        (F::Repeat, "repeat", Kind::Count),
        (F::Hotkey, "hotkey", Kind::Nothing),
        (F::Midi, "midi", Kind::Text),
        (F::Volume, "volume", Kind::Decibels),
        (F::Pan, "pan", Kind::Pan),
        (F::Rate, "rate", Kind::Percent),
        (F::Transpose, "transpose", Kind::Semitones),
        (F::PreservePitch, "preserve-pitch", Kind::Switch),
        (F::Reversed, "reversed", Kind::Switch),
        (F::Normalized, "normalized", Kind::Switch),
        (F::Bus, "bus", Kind::Sends),
        (F::Effects, "effects", Kind::Chain),
        (first(EffectType::Eq), "eq", Kind::Switch),
        (first(EffectType::Delay), "delay", Kind::Switch),
        (first(EffectType::Reverb), "reverb", Kind::Switch),
        (first(EffectType::Compressor), "compressor", Kind::Switch),
        (first(EffectType::Gate), "gate", Kind::Switch),
        (first(EffectType::Limiter), "limiter", Kind::Switch),
        (first(EffectType::Lofi), "lofi", Kind::Switch),
        (first(EffectType::Stereo), "stereo", Kind::Switch),
        (F::Input, "input", Kind::Name),
        (F::Timecode, "timecode", Kind::Timecode),
        (F::TimecodePass, "timecode-pass", Kind::Words(&["jump-back", "run-on"])),
        (F::StartPoint, "start-point", Kind::Time),
        (F::StartFade, "start-fade", Kind::Words(&["here", "file"])),
        (F::StartFadeTime, "start-fade-time", Kind::Time),
        (F::EndPoint, "end-point", Kind::Time),
        (F::FadeIn, "fade-in", Kind::Time),
        (F::FadeOut, "fade-out", Kind::Time),
        (F::EndFade, "end-fade", Kind::Switch),
        (F::Curve, "curve", Kind::Curve),
        (F::FadeInCurve, "fade-in-curve", Kind::Curve),
        (F::FadeOutCurve, "fade-out-curve", Kind::Curve),
        (F::Loop, "loop", Kind::Count),
        (F::LoopGap, "loop-gap", Kind::SignedTime),
        (F::Vamps, "vamps", Kind::Ranges),
        (F::Marks, "marks", Kind::Times),
        (F::Parts, "parts", Kind::Parts),
        (F::Gap, "gap", Kind::Time),
        (F::Shuffle, "shuffle", Kind::Words(&["off", "start", "pass"])),
        (
            F::SecondTrigger,
            "second-trigger",
            Kind::Words(&["ignore", "pause", "stop", "fade", "restart", "exit-loop", "next-item"]),
        ),
        (F::ReleaseTrigger, "release-trigger", Kind::Switch),
        (F::KeepLoaded, "keep-loaded", Kind::Switch),
        (F::Others, "others", Kind::Words(&["default", "none", "fade", "duck"])),
        (F::OthersFade, "others-fade", Kind::Time),
        (F::OthersReduction, "others-reduction", Kind::Decibels),
        (F::OthersScope, "others-scope", Kind::Words(&["all", "bus", "board"])),
        (F::OthersCurve, "others-curve", Kind::Curve),
        (F::OthersMode, "others-mode", Kind::Words(&["static", "level"])),
        (F::OthersThreshold, "others-threshold", Kind::Decibels),
        (F::OthersAttack, "others-attack", Kind::Time),
        (F::OthersHold, "others-hold", Kind::Time),
        (F::OthersRelease, "others-release", Kind::Time),
        (F::OthersHysteresis, "others-hysteresis", Kind::Decibels),
        (F::OthersLowCut, "others-low-cut", Kind::Switch),
        (F::IgnoreOthers, "ignore-others", Kind::Switch),
        (
            F::Type,
            "type",
            Kind::Words(&[
                "start",
                "pause",
                "volume",
                "pan",
                "rate",
                "position",
                "exit-loop",
                "reset",
                "stopwatch",
                "effects",
            ]),
        ),
        (F::Targets, "targets", Kind::Targets),
        (
            F::Action,
            "action",
            Kind::Words(&[
                "fade-out", "fade-to", "fade-by", "set", "step", "start", "stop", "pause", "resume",
                "toggle", "reset", "restart", "move", "go",
            ]),
        ),
        (F::Duration, "duration", Kind::Time),
        (F::Jump, "jump", Kind::Jump),
        (F::Crossfade, "crossfade", Kind::Time),
        (F::Exit, "exit", Kind::Words(&["loop-end", "mark", "now"])),
        (F::ExitLevel, "exit-level", Kind::Words(&["innermost", "all"])),
        (F::ExitStop, "exit-stop", Kind::Switch),
        (F::Stopwatch, "stopwatch", Kind::Name),
        (F::Device, "device", Kind::Name),
        (F::Messages, "messages", Kind::Texts),
        (F::GroupMode, "group-mode", Kind::Words(&["all", "sequence"])),
    ]
};

impl Field {
    pub fn all() -> impl Iterator<Item = Self> {
        FIELDS.iter().map(|(field, ..)| *field)
    }

    /// The word its value follows: of a part of an effect the last one.
    pub fn name(self) -> &'static str {
        match self {
            Self::Effect(_, EffectPart::BandOn(_)) => "band",
            Self::Effect(effect, EffectPart::Whole) => effect.kind.name(),
            Self::Effect(_, part) => part.name(),
            field => field.listed().map_or("", |(_, name, _)| name),
        }
    }

    pub fn kind(self) -> Kind {
        match self {
            Self::Effect(_, part) => Kind::of(part),
            field => field.listed().map_or(Kind::Nothing, |(.., kind)| kind),
        }
    }

    fn listed(self) -> Option<(Self, &'static str, Kind)> {
        FIELDS.iter().find(|(field, ..)| *field == self).copied()
    }

    /// Whether `none` empties it.
    pub fn empties(self) -> bool {
        use Field as F;
        matches!(
            self,
            F::Title
                | F::Number
                | F::Notes
                | F::Script
                | F::Color
                | F::FlagNote
                | F::Hotkey
                | F::Midi
                | F::StartPoint
                | F::StartFadeTime
                | F::EndPoint
                | F::Vamps
                | F::Marks
                | F::Parts
                | F::Input
                | F::Timecode
                | F::Effects
                | F::Duration
                | F::Targets
                | F::Stopwatch
                | F::Device
                | F::Messages
                | F::Effect(_, EffectPart::SideChain)
        )
    }

    /// Whether it can be set to `none`: what that empties, and what a volume or effect cue can leave alone.
    pub(super) fn takes_none(self) -> bool {
        matches!(self, Self::Effect(_, EffectPart::Whole))
            || self.empties()
            || matches!(self, Self::Volume | Self::Bus)
    }

    /// Whether it can be changed in show mode too: the flag, which has a command of its own.
    pub fn in_show_mode(self) -> bool {
        matches!(self, Self::Flag | Self::FlagNote)
    }

    /// Whether `-inf` stands for silence.
    pub(super) fn ends_in_silence(self) -> bool {
        matches!(
            self,
            Self::Volume | Self::Bus | Self::Effect(_, EffectPart::Value(jq_show::EffectValue::Range))
        )
    }

    /// The numbers it can be, as they are typed, where they end somewhere.
    pub fn range(self) -> Option<(f64, f64)> {
        match self {
            Self::Effect(effect, EffectPart::Value(value)) => Some(effects::typed_range(value, effect.kind)),
            Self::Pan => Some((-100.0, 100.0)),
            Self::Rate => Some((RATE_MIN, RATE_MAX)),
            Self::Transpose => Some((-TRANSPOSE_MAX, TRANSPOSE_MAX)),
            Self::OthersFade => Some(OthersEffect::FADE_RANGE.into_inner()),
            Self::OthersReduction => Some(OthersEffect::DUCK_RANGE.into_inner()),
            Self::OthersThreshold => Some(DuckKey::THRESHOLD_RANGE.into_inner()),
            Self::OthersHysteresis => Some(DuckKey::HYSTERESIS_RANGE.into_inner()),
            Self::OthersAttack | Self::OthersHold | Self::OthersRelease => {
                Some(DuckKey::TIME_RANGE.into_inner())
            }
            // As far as one is played.
            Self::Crossfade => Some((0.0, 10.0)),
            _ => None,
        }
    }
}

impl Kind {
    /// What a part of an effect can be.
    fn of(part: EffectPart) -> Self {
        use jq_show::EffectValue as V;
        match part {
            EffectPart::Whole
            | EffectPart::BandOn(_)
            | EffectPart::PingPong
            | EffectPart::Swap
            | EffectPart::InvertLeft
            | EffectPart::InvertRight => Self::Switch,
            EffectPart::Mode => Self::Words(&["gate", "exp2", "exp3", "exp4"]),
            EffectPart::Source => Self::Words(&["both", "left", "right"]),
            EffectPart::Shape(_) => {
                Self::Words(&["low-cut", "low-shelf", "bell", "notch", "high-shelf", "high-cut"])
            }
            EffectPart::SideChain => Self::Name,
            EffectPart::Slope(_) => Self::Words(&["6", "12", "18", "24", "36", "48"]),
            EffectPart::Value(value) => match value {
                V::BandGain { .. } | V::Threshold | V::Range | V::Knee | V::Gain | V::Ceiling => {
                    Self::Decibels
                }
                V::BandFreq { .. } | V::LowCut | V::HighCut | V::SampleRate => Self::Frequency,
                V::BitDepth => Self::Bits,
                V::BandQ { .. } | V::Ratio => Self::Factor,
                V::Feedback
                | V::Size
                | V::Damping
                | V::Drive
                | V::Noise
                | V::Crackle
                | V::Width
                | V::Dry
                | V::Wet => Self::Percent,
                V::Time | V::Decay | V::PreDelay | V::Attack | V::Hold | V::Release => Self::Time,
            },
        }
    }

    /// The units its numbers can have, but for times.
    pub(super) fn units(self) -> &'static [&'static str] {
        match self {
            Self::Decibels => &["db"],
            Self::Pan | Self::Percent => &["%"],
            Self::Semitones => &["st"],
            Self::Frequency => &["khz", "k", "hz"],
            Self::Bits => &["bits", "bit"],
            Self::Factor => &[":1"],
            _ => &[],
        }
    }

    pub(super) fn is_time(self) -> bool {
        matches!(self, Self::Time | Self::SignedTime)
    }

    /// Whether it can be changed by a step.
    pub(super) fn steps(self) -> bool {
        self.is_time() || !self.units().is_empty()
    }
}

impl Verb {
    /// What it can be done to.
    pub fn fields(self) -> impl Iterator<Item = Field> {
        use Field as F;
        const EFFECTS: &[Field] = &[
            first(EffectType::Eq),
            first(EffectType::Delay),
            first(EffectType::Reverb),
            first(EffectType::Compressor),
            first(EffectType::Gate),
            first(EffectType::Limiter),
            first(EffectType::Lofi),
            first(EffectType::Stereo),
        ];
        const LIVE: &[Field] = &[F::Volume, F::Pan, F::Rate, F::Transpose];
        const ITEMS: &[Field] = &[
            F::Volume,
            F::Pan,
            F::Rate,
            F::Transpose,
            F::PreservePitch,
            F::FadeIn,
            F::FadeOut,
            F::StartPoint,
            F::EndPoint,
            F::Parts,
        ];
        const LISTS: &[Field] = &[F::Marks, F::Vamps, F::Bus, F::Effects, F::Targets, F::Messages];
        let some = match self {
            Self::Set => None,
            Self::Live => Some(LIVE),
            Self::Items => Some(ITEMS),
            Self::BusSet => Some(&[F::Volume, F::Effects][..]),
            Self::BusLive => Some(&[F::Volume][..]),
            Self::BusAdd | Self::BusRemove => Some(&[F::Effects][..]),
            Self::Add | Self::Remove => Some(LISTS),
        };
        // Those have commands of their own.
        let own = |field: &Field| matches!(field, F::Flag | F::FlagNote | F::Armed);
        let all = Field::all().filter(move |field| some.is_none() && !own(field));
        let effects = match self {
            Self::Live | Self::BusSet | Self::BusLive => EFFECTS,
            _ => &[],
        };
        some.unwrap_or_default().iter().chain(effects).copied().chain(all)
    }
}

/// Where a jump goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Leap {
    To(f64),
    By(f64),
    /// From 1.
    Mark(usize),
    NextMark,
    PreviousMark,
    /// Just before the end.
    End,
    /// Of a playlist.
    NextItem,
}

/// What a property is set to, or is. Numbers are in the unit they are typed in: pan in percent, all times in seconds.
#[derive(Clone, Debug, PartialEq)]
pub enum Given {
    /// One of its words, or `none`.
    Word(&'static str),
    /// `start` or `end` and the seconds from there, below 0 before it.
    By(&'static str, f64),
    /// −∞ dB is silence.
    Number(f64),
    /// By so much.
    Step(f64),
    /// On or off, whatever it is not; only as typed: `settle` says which.
    Toggle,
    Times(Vec<f64>),
    Ranges(Vec<(f64, f64)>),
    /// A sound cue's parts as typed: ranges of the file with how often each plays (at full level), and silences.
    Parts(Vec<Material>),
    Text(String),
    Texts(Vec<String>),
    Jump(Leap),
    /// As typed; `settle` finds what has it.
    Name(String),
    Named {
        id: String,
        name: String,
    },
    /// The fader of a bus, as typed and as found.
    FaderName(String),
    Fader {
        id: String,
        name: String,
    },
    /// The effects of a bus themselves, as the target of an effect cue; as typed and as found.
    BusEffectsName(String),
    BusEffects {
        id: String,
        name: String,
    },
    /// What makes up a chain of effects, as typed.
    Chain(Vec<ChainPart>),
    /// The chain there is, without the ids of its effects.
    Effects(Vec<Effect>),
    /// The busses a cue goes to, or a volume cue fades the level to.
    Sends(Vec<SendTo>),
    /// Without a domain it is of what has none (pan, rate) or, as typed, the shape's own (`curve_of`). A drawn one
    /// or one with a `preset` is typed by the preset's name.
    Curve {
        domain: Option<FadeDomain>,
        shape: FadeShape,
        preset: Option<CurveRef>,
    },
    /// As typed, likewise.
    Picked(Pick),
    Cues(Vec<CueId>),
    /// Added to those there, or (not `add`) taken out of them.
    Among {
        add: bool,
        those: Box<Given>,
    },
    /// The cues differ, or have it but leave it alone.
    Unset,
}

/// A bus a cue goes to, or a volume cue fades the level to.
#[derive(Clone, Debug, PartialEq)]
pub struct SendTo {
    /// Empty as typed; `settle` finds the bus by its name.
    pub id: String,
    pub name: String,
    /// dB, [`jq_show::SILENCE_DB`] for silence, as typed −∞. `None`: not said, which is 0 for a bus the cue does not have yet.
    pub level_db: Option<f64>,
    /// The level is the step of a volume cue that goes by one. Not known as typed: that depends on the cue.
    pub step: bool,
}

/// A property and what it is to be.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub field: Field,
    pub to: Given,
}

pub type Words<T> = &'static [(&'static str, T)];

const ON_OFF: Words<bool> = &[("on", true), ("off", false)];
const SECOND: Words<SecondTrigger> = &[
    ("ignore", SecondTrigger::Ignore),
    ("pause", SecondTrigger::Pause),
    ("stop", SecondTrigger::Stop),
    ("fade", SecondTrigger::FadeOut),
    ("restart", SecondTrigger::Restart),
    ("next-item", SecondTrigger::NextItem),
];
/// How the start of a timecode cue is typed that sends the local time.
pub(super) const TIME_OF_DAY: &str = "time-of-day";
const OTHERS: Words<OthersAction> =
    &[("none", OthersAction::None), ("fade", OthersAction::FadeOut), ("duck", OthersAction::Duck)];
const ON_PASS: Words<OnPass> = &[("jump-back", OnPass::JumpBack), ("run-on", OnPass::RunOn)];
const DUCK_MODES: Words<bool> = &[("static", false), ("level", true)];
const SCOPES: Words<OthersScope> =
    &[("all", OthersScope::All), ("bus", OthersScope::Bus), ("board", OthersScope::Board)];
/// What a fade is even in.
pub const DOMAINS: Words<FadeDomain> =
    &[("fader", FadeDomain::Fader), ("db", FadeDomain::Decibel), ("amplitude", FadeDomain::Amplitude)];
/// The made shapes of a fade; the last two only where one curve is for both ways ([`Field::Curve`]).
pub const SHAPES: Words<FadeShape> = &[
    ("linear", FadeShape::Linear),
    ("s-curve", FadeShape::SCurve),
    ("ease-in", FadeShape::EaseIn),
    ("ease-out", FadeShape::EaseOut),
    ("slow-top", FadeShape::SlowTop),
];
const PLAYLIST_LOOPS: Words<bool> = &[("forever", true), ("off", false)];
const SHUFFLES: Words<Shuffle> =
    &[("off", Shuffle::Off), ("start", Shuffle::PerStart), ("pass", Shuffle::PerPass)];
const FADES: Words<VolumeAction> = &[
    ("fade-out", VolumeAction::FadeOut),
    ("fade-to", VolumeAction::FadeTo),
    ("fade-by", VolumeAction::FadeBy),
];
/// What a pan or rate cue does: whether it goes by a step, or to a value.
const STEPS: Words<bool> = &[("set", false), ("step", true)];
const STARTS: Words<StartStopAction> = &[("start", StartStopAction::Start), ("stop", StartStopAction::Stop)];
const PAUSES: Words<PauseAction> =
    &[("pause", PauseAction::Pause), ("resume", PauseAction::Resume), ("toggle", PauseAction::Toggle)];
const WATCHES: Words<StopwatchAction> = &[
    ("start", StopwatchAction::Start),
    ("stop", StopwatchAction::Stop),
    ("reset", StopwatchAction::Reset),
    ("restart", StopwatchAction::Restart),
];
/// What a go-to does: whether it starts its target too, or only moves the playhead.
const GO_TOS: Words<bool> = &[("move", false), ("go", true)];
const EXITS: Words<ExitMode> =
    &[("loop-end", ExitMode::LoopEnd), ("mark", ExitMode::NextMark), ("now", ExitMode::Immediate)];
const LEVELS: Words<LoopLevel> = &[("innermost", LoopLevel::Innermost), ("all", LoopLevel::All)];
const START_FADES: Words<StartFade> = &[("here", StartFade::Here), ("file", StartFade::File)];
const MODES: Words<GroupMode> = &[("all", GroupMode::All), ("sequence", GroupMode::Sequence)];
const TYPES: Words<ControlKind> = &[
    ("start", ControlKind::StartStop),
    ("pause", ControlKind::Pause),
    ("volume", ControlKind::Volume),
    ("pan", ControlKind::Pan),
    ("rate", ControlKind::Rate),
    ("position", ControlKind::Position),
    ("exit-loop", ControlKind::ExitLoop),
    ("reset", ControlKind::Reset),
    ("stopwatch", ControlKind::Stopwatch),
    ("effects", ControlKind::Effect),
];
const MSC: Words<MscCommand> =
    &[("go", MscCommand::Go), ("stop", MscCommand::Stop), ("resume", MscCommand::Resume)];

impl Setting {
    /// With the bus, input, device or stopwatch a name means, and the cues that were typed.
    pub(super) fn resolved(&self, scene: &Scene) -> Result<Self, Problem> {
        let show = scene.show;
        let to = match &self.to {
            Given::Name(typed) => {
                let name = typed.clone();
                if self.field.kind() == Kind::Curve {
                    let FadeCurve { domain, shape, preset } = library_curve(scene.curves, typed)?.clone();
                    let to = Given::Curve { domain: Some(domain), shape, preset };
                    return Ok(Self { field: self.field, to });
                }
                let (id, name) = match self.field {
                    Field::Device => devices(show)
                        .find(|(_, name)| same_name(name, typed))
                        .ok_or(Problem::NoDevice { name })?,
                    Field::Stopwatch => {
                        let watch = stopwatch_named(show, typed).ok_or(Problem::NoStopwatch { name })?;
                        (&watch.id, &watch.name)
                    }
                    Field::Input => {
                        let input = input_named(show, typed).ok_or(Problem::NoInput { name })?;
                        (&input.id, &input.name)
                    }
                    _ => {
                        let bus = find_bus(show, typed)?;
                        (&bus.id, &bus.name)
                    }
                };
                Given::Named { id: id.clone(), name: name.clone() }
            }
            Given::FaderName(typed) => {
                let Bus { id, name, .. } = find_bus(show, typed)?.clone();
                Given::Fader { id, name }
            }
            Given::BusEffectsName(typed) => {
                let Bus { id, name, .. } = find_bus(show, typed)?.clone();
                Given::BusEffects { id, name }
            }
            Given::Chain(parts) => {
                let found = |part: &ChainPart| match part {
                    ChainPart::Own { name, .. } => {
                        let chain = library_chain(scene.chains, name)?.chain.clone();
                        Ok(ChainPart::Own { name: chain.name.clone(), chain: Some(Box::new(chain)) })
                    }
                    part => Ok(part.clone()),
                };
                Given::Chain(parts.iter().map(found).collect::<Result<_, _>>()?)
            }
            Given::Sends(sends) => {
                let found = |send: &SendTo| {
                    let Bus { id, name, .. } = find_bus(show, &send.name)?.clone();
                    Ok(SendTo { id, name, ..send.clone() })
                };
                Given::Sends(sends.iter().map(found).collect::<Result<_, _>>()?)
            }
            Given::Picked(pick) => Given::Cues(pick.cues(scene, false)?),
            Given::Among { add, those } => {
                let those = Self { field: self.field, to: (**those).clone() }.resolved(scene)?.to;
                Given::Among { add: *add, those: Box::new(those) }
            }
            to => to.clone(),
        };
        Ok(Self { field: self.field, to })
    }

    /// `cue` with it, `lengths` giving the lengths of its files; `None` if it has no such property, or it cannot be
    /// this.
    pub fn on(&self, cue: &Cue, show: &Show, lengths: Lengths) -> Option<Cue> {
        let mut after = cue.clone();
        access(self.field, &mut after, show, lengths, Some(&self.to))?;
        Some(after)
    }

    /// The same for an item of `playlist`, whose file is `file_secs` long (unknown: infinite).
    fn on_item(&self, item: &PlaylistItem, playlist: &PlaylistCue, file_secs: f64) -> Option<PlaylistItem> {
        let mut after = item.clone();
        of_item(self.field, &mut after, playlist, file_secs, Some(&self.to))?;
        Some(after)
    }
}

/// The length of file `index` of a cue (a sound cue's one file is 0, a playlist's items are in order), seconds, where
/// it is known.
pub type Lengths<'a> = &'a dyn Fn(CueId, usize) -> Option<f64>;

/// A curve of a cue library, by which a command can name it.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryCurve {
    /// The library's name.
    pub library: String,
    /// With the note of where it is from, which has its name.
    pub curve: FadeCurve,
}

impl LibraryCurve {
    pub fn name(&self) -> &str {
        self.curve.preset.as_ref().map_or("", |preset| &preset.name)
    }

    /// Its name as it is typed: with the library's before it where another library has one of the same name.
    pub fn typed(&self, all: &[Self]) -> String {
        typed_name(&self.library, self.name(), all.iter().map(Self::name))
    }
}

/// `name` of something in `library`, with the library's name before it where it is in `all` more than once.
fn typed_name<'a>(library: &str, name: &str, all: impl Iterator<Item = &'a str>) -> String {
    let same = all.filter(|other| same_name(other, name)).count();
    if same > 1 { format!("{library}/{name}") } else { name.to_owned() }
}

/// A chain of effects of a cue library, by which a command can name it.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryChain {
    /// The library's name.
    pub library: String,
    /// With the note of where it is from, which has its name. A cue or bus that takes it gets a copy.
    pub chain: ChainRef,
}

impl LibraryChain {
    pub fn name(&self) -> &str {
        &self.chain.name
    }

    /// Its name as it is typed, as [`LibraryCurve::typed`].
    pub fn typed(&self, all: &[Self]) -> String {
        typed_name(&self.library, self.name(), all.iter().map(Self::name))
    }
}

/// What `word` alone stands for as a curve, if anything.
pub(super) fn curve_word(word: &str) -> Option<Given> {
    let of = |domain, shape| Some(Given::Curve { domain, shape, preset: None });
    if let Some((_, domain)) = DOMAINS.iter().find(|(name, _)| *name == word) {
        return of(Some(*domain), FadeShape::Linear);
    }
    SHAPES.iter().find(|(name, _)| *name == word).and_then(|(_, shape)| of(None, shape.clone()))
}

/// Whether one curve is for fades up and down.
pub(super) fn both_ways(field: Field) -> bool {
    field == Field::Curve
}
