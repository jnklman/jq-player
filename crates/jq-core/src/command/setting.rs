//! The properties of a cue that a command can change: what each can be ([`Field::kind`]) and where a cue has it
//! ([`access`], which both reads and writes, so that the two cannot drift apart; [`of_item`] does the same for what an
//! item of a playlist has of its own). How a value is typed is in `value.rs`.

use std::ops::RangeInclusive;

use jq_show::{
    AllKeyword, Bus, BusSend, ControlKind, Cue, CueId, CueKind, CurveRef, DuckKey, ExitLoop, ExitMode,
    FadeCurve, FadeCurves, FadeDomain, FadeShape, Follow, FollowWhen, GroupMode, Input, LevelLimits, LiveCue,
    LoopLevel, Material, MidiMessage, MidiTrigger, MscCommand, OscArg, OscMessage, OthersAction, OthersScope,
    Part, PauseAction, PlaylistCue, PlaylistItem, PositionTo, PreviousKeyword, RATE_MAX, RATE_MIN,
    RATE_STEP_MAX, Repeat, SILENCE_DB, SecondTrigger, Show, Shuffle, SoundCue, StartFade, StartStopAction,
    StopwatchAction, TRANSPOSE_MAX, Targets, Vamp, VolumeAction, VolumeCue, sends_to,
};
use rosc::OscType;

use super::parse::{Token, tokens};
use super::pick::Pick;
use super::{MAX_SECS, Problem, Scene};
use crate::busses::bus_named;
use crate::osc::{self, same_number};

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
    Normalized,
    /// The busses it goes to, each at a level; of a volume cue, those it fades the level of its targets to. Where a
    /// line names cues of both kinds, it is for those that sound.
    Bus,
    /// What a live cue plays.
    Input,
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
    Follow,
    /// Can only be emptied.
    Nothing,
}

/// What is done to properties.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Set,
    Live,
    Add,
    Remove,
    /// [`Verb::Set`], of items of a playlist.
    Items,
    /// [`Verb::Set`] and [`Verb::Live`] of a bus.
    BusSet,
    BusLive,
}

/// In the order of [`Field`].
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
        (F::Normalized, "normalized", Kind::Switch),
        (F::Bus, "bus", Kind::Sends),
        (F::Input, "input", Kind::Name),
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

    pub fn name(self) -> &'static str {
        FIELDS[self as usize].1
    }

    pub fn kind(self) -> Kind {
        FIELDS[self as usize].2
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
                | F::Duration
                | F::Targets
                | F::Stopwatch
                | F::Device
                | F::Messages
        )
    }

    /// Whether it can be set to `none`: what that empties, and what a volume cue can leave alone.
    pub(super) fn takes_none(self) -> bool {
        self.empties() || matches!(self, Self::Volume | Self::Bus)
    }

    /// Whether it can be changed in show mode too: the flag, which has a command of its own.
    pub fn in_show_mode(self) -> bool {
        matches!(self, Self::Flag | Self::FlagNote)
    }

    /// The numbers it can be, as they are typed, where they end somewhere.
    pub(super) fn range(self) -> Option<(f64, f64)> {
        match self {
            Self::Pan => Some((-100.0, 100.0)),
            Self::Rate => Some((RATE_MIN, RATE_MAX)),
            Self::Transpose => Some((-TRANSPOSE_MAX, TRANSPOSE_MAX)),
            Self::OthersFade => Some((0.0, 600.0)),
            Self::OthersReduction => Some((-60.0, 0.0)),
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
    /// The units its numbers can have, but for times.
    pub(super) fn units(self) -> &'static [&'static str] {
        match self {
            Self::Decibels => &["db"],
            Self::Pan | Self::Percent => &["%"],
            Self::Semitones => &["st"],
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
        const LISTS: &[Field] = &[F::Marks, F::Vamps, F::Bus, F::Targets, F::Messages];
        let some = match self {
            Self::Set => None,
            Self::Live => Some(LIVE),
            Self::Items => Some(ITEMS),
            Self::BusSet | Self::BusLive => Some(&[F::Volume][..]),
            Self::Add | Self::Remove => Some(LISTS),
        };
        // Those have commands of their own.
        let own = |field: &Field| matches!(field, F::Flag | F::FlagNote | F::Armed);
        let all = Field::all().filter(move |field| some.is_none() && !own(field));
        some.unwrap_or_default().iter().copied().chain(all)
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
    /// dB, [`SILENCE_DB`] for silence, as typed −∞. `None`: not said, which is 0 for a bus the cue does not have yet.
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
const OTHERS: Words<OthersAction> =
    &[("none", OthersAction::None), ("fade", OthersAction::FadeOut), ("duck", OthersAction::Duck)];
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
                let is = |text: &str| text.trim().to_lowercase() == typed.trim().to_lowercase();
                let (id, name) = match self.field {
                    Field::Device => {
                        devices(show).find(|(_, name)| is(name)).ok_or(Problem::NoDevice { name })?
                    }
                    Field::Stopwatch => {
                        stopwatches(show).find(|(_, name)| is(name)).ok_or(Problem::NoStopwatch { name })?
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

/// What `field` is on `cue`; `None` if it has no such property.
pub fn now(field: Field, cue: &Cue, show: &Show) -> Option<Given> {
    access(field, &mut cue.clone(), show, &|_, _| None, None)
}

/// The length of file `index` of a cue (a sound cue's one file is 0, a playlist's items are in order), seconds, where
/// it is known.
pub type Lengths<'a> = &'a dyn Fn(CueId, usize) -> Option<f64>;

/// What `field` is on item `at` of `playlist`.
pub(super) fn now_of_item(field: Field, playlist: &PlaylistCue, at: usize) -> Option<Given> {
    of_item(field, &mut playlist.items.get(at)?.clone(), playlist, f64::INFINITY, None)
}

/// What several have, [`Given::Unset`] where they differ; `None` if none has it.
pub(super) fn shared(values: impl IntoIterator<Item = Option<Given>>) -> Option<Given> {
    let mut all = values.into_iter().flatten();
    let first = all.next()?;
    Some(if all.all(|other| other == first) { first } else { Given::Unset })
}

/// A property as a line changes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// With everything that was typed found in the show.
    pub setting: Setting,
    /// What the cues have in common before and after it; `None` where the line does not change the show (`live`).
    pub from: Option<Given>,
    pub to: Option<Given>,
    /// The cues that do not have it, or cannot have this.
    pub skipped: Vec<CueId>,
    /// The show's limit, dB, where a level was to go beyond it.
    pub limited: Option<f64>,
}

/// Which of the cues a line names a property is for. Where a sound plays and what a volume cue fades are different
/// things under one name ([`Field::Bus`]): with a sound or playlist cue among them it is for these only.
#[derive(Clone, Copy)]
pub(super) struct Takers {
    /// A cue that goes to busses is among them.
    sounds: bool,
}

impl Takers {
    pub(super) fn among<'a>(cues: impl IntoIterator<Item = &'a Cue>) -> Self {
        Self { sounds: cues.into_iter().any(|cue| cue.kind.busses().is_some()) }
    }

    /// Whether `field` is for `cue`, if it has it.
    pub(super) fn has(self, field: Field, cue: &Cue) -> bool {
        field != Field::Bus || !self.sounds || cue.kind.busses().is_some()
    }
}

/// On or off, as `toggle` makes several alike: off if all are on.
fn toggled(now: &[Option<Given>]) -> Given {
    let mut now = now.iter().flatten().peekable();
    on_off(now.peek().is_none() || !now.all(|now| *now == Given::Word("on")))
}

/// `settings` in the order in which they are done: as typed, but for a level and busses in one line. The level comes
/// first, as it can make a volume cue one that goes to levels, which the busses then are too; `none` comes after them,
/// as such a cue has to fade something.
fn in_order(settings: &[Setting]) -> Vec<Setting> {
    let mut settings = settings.to_vec();
    let place = |field| settings.iter().position(|setting| setting.field == field);
    if let (Some(volume), Some(bus)) = (place(Field::Volume), place(Field::Bus)) {
        let last = settings[volume].to == Given::Word("none");
        if (bus < volume) != last {
            let first = settings.remove(volume.min(bus));
            settings.insert(volume.max(bus), first);
        }
    }
    settings
}

/// What `settings` change on `cues`, one after the other ([`in_order`]): a later one finds what an earlier one set.
pub(super) fn settle(settings: &[Setting], cues: &[CueId], scene: &Scene) -> Result<Vec<Change>, Problem> {
    let show = scene.show;
    let mut states: Vec<Cue> = cues.iter().filter_map(|id| show.cue(*id)).cloned().collect();
    let takers = Takers::among(&states);
    let mut changes = Vec::new();
    for setting in in_order(settings) {
        let mut setting = setting.resolved(scene)?;
        let field = setting.field;
        let before: Vec<Option<Given>> = states.iter().map(|cue| now(field, cue, show)).collect();
        if before.iter().all(Option::is_none) {
            return Err(Problem::NoneHas { field });
        }
        if setting.to == Given::Toggle {
            setting.to = toggled(&before);
        }
        if let (Field::Number, Given::Text(number)) = (field, &setting.to) {
            let [cue] = cues else { return Err(Problem::OneCue { count: cues.len() }) };
            let mut others = show.all().into_iter().filter(|other| other.id != *cue);
            if others.any(|other| same_number(&other.number, number)) {
                return Err(Problem::NumberTaken { number: number.clone() });
            }
        }
        let (mut from, mut to, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
        let mut limited: Option<f64> = None;
        for (cue, before) in states.iter_mut().zip(before) {
            let after = takers.has(field, cue).then(|| setting.on(cue, show, scene.lengths)).flatten();
            let Some(after) = after else {
                skipped.push(cue.id);
                continue;
            };
            *cue = after;
            from.push(before);
            let after = now(field, cue, show);
            if let (Field::Volume, Given::Number(typed), Some(Given::Number(is))) =
                (field, &setting.to, &after)
                && beyond(*typed, *is)
            {
                limited = Some(limited.map_or(*is, |limit| limit.min(*is)));
            }
            to.push(after);
        }
        if from.is_empty() {
            return Err(match (field, &setting.to) {
                (Field::Bus, to) => bus_refused(to, &states),
                (Field::Volume, Given::Word("none")) if states.iter().any(can_fade_sends) => {
                    Problem::FadesNothing
                }
                (_, Given::Among { add: false, .. }) => Problem::NotAmong { field },
                (Field::Targets, Given::Fader { .. }) => Problem::NoFader,
                (Field::Targets, Given::Cues(_) | Given::Among { .. }) => Problem::NoTarget,
                (Field::Messages, Given::Texts(_) | Given::Among { .. }) => Problem::NoMessage,
                _ => Problem::CannotBe { field },
            });
        }
        changes.push(Change { setting, from: shared(from), to: shared(to), skipped, limited });
    }
    Ok(changes)
}

/// Whether a level that was to be `typed` is `is` only because the show allows no more.
fn beyond(typed: f64, is: f64) -> bool {
    is.is_finite() && typed > is
}

/// Whether `cue` is a volume cue that can fade sends.
fn can_fade_sends(cue: &Cue) -> bool {
    matches!(&cue.kind, CueKind::Volume(volume) if volume.can_fade_sends())
}

/// Why the busses of none of `cues`, some of which have busses, can be `to`; of those it is for ([`Takers`]).
fn bus_refused(to: &Given, cues: &[Cue]) -> Problem {
    let field = Field::Bus;
    let takers = Takers::among(cues);
    let for_them = cues.iter().filter(|cue| takers.has(field, cue));
    let mut having = for_them.filter_map(|cue| Some((cue, SendRule::of(&cue.kind)?)));
    let taken = match to {
        Given::Among { add: false, those } => Some(&**those),
        Given::Sends(_) | Given::Among { .. } => {
            let range = having.next().map(|(_, rule)| rule.range);
            return range.map_or(Problem::CannotBe { field }, |range| Problem::Bounds {
                field,
                min: *range.start(),
                max: *range.end(),
            });
        }
        _ => None,
    };
    // Those that would be left without any.
    let mut last = having.map(|(cue, _)| cue).filter(|cue| taken.is_none_or(|those| on_any(cue, those)));
    match last.next() {
        None => Problem::NotAmong { field },
        Some(cue) if can_fade_sends(cue) => Problem::FadesNothing,
        Some(_) => Problem::LastBus,
    }
}

/// Whether `cue` goes to any of the busses `those` names, or fades the level to one.
fn on_any(cue: &Cue, those: &Given) -> bool {
    let Given::Sends(those) = those else { return false };
    let sends = match &cue.kind {
        CueKind::Volume(volume) => volume.faded_sends(),
        kind => kind.busses().unwrap_or_default(),
    };
    those.iter().any(|send| sends_to(sends, &send.id))
}

/// What the level of `bus` is, silence as it is typed.
pub(super) fn now_of_bus(bus: &Bus, show: &Show) -> Given {
    Given::Number(if bus.level_db <= show.level_limits.of_busses().min_db {
        f64::NEG_INFINITY
    } else {
        bus.level_db
    })
}

/// What `settings` change on `bus`, and its level then.
pub(super) fn settle_bus(
    settings: &[Setting],
    bus: &Bus,
    show: &Show,
) -> Result<(Vec<Change>, f64), Problem> {
    let (mut after, mut changes) = (bus.clone(), Vec::new());
    for setting in settings {
        let from = now_of_bus(&after, show);
        let to = level(&mut after.level_db, show.level_limits.of_busses(), Some(&setting.to))
            .ok_or(Problem::CannotBe { field: setting.field })?;
        let limited = match (&setting.to, &to) {
            (Given::Number(typed), Given::Number(is)) if beyond(*typed, *is) => Some(*is),
            _ => None,
        };
        let setting = setting.clone();
        changes.push(Change { setting, from: Some(from), to: Some(to), skipped: Vec::new(), limited });
    }
    Ok((changes, after.level_db))
}

/// The bus called `typed`.
pub(super) fn find_bus<'a>(show: &'a Show, typed: &str) -> Result<&'a Bus, Problem> {
    bus_named(show, typed).ok_or_else(|| Problem::NoBus { name: typed.to_owned() })
}

/// The input called `typed`, found as [`bus_named`] finds a bus.
fn input_named<'a>(show: &'a Show, typed: &str) -> Option<&'a Input> {
    show.inputs.iter().find(|input| alike(&input.name, typed)).or_else(|| show.input(typed))
}

/// Those of `cues` that `settings` (as `settle` found them) change, as they are then.
pub fn changed(settings: &[Setting], cues: &[CueId], show: &Show, lengths: Lengths) -> Vec<Cue> {
    let takers = Takers::among(cues.iter().filter_map(|id| show.cue(*id)));
    let after = |id: &CueId| {
        let cue = show.cue(*id)?;
        let its = settings.iter().filter(|setting| takers.has(setting.field, cue));
        let after = its.fold(cue.clone(), |cue, setting| setting.on(&cue, show, lengths).unwrap_or(cue));
        (after != *cue).then_some(after)
    };
    cues.iter().filter_map(after).collect()
}

/// What `settings` change on the items of `playlist` at `places`, and the playlist with that; `length` gives the length
/// of an item's file by its place.
pub(super) fn settle_items(
    settings: &[Setting],
    playlist: &PlaylistCue,
    places: &[usize],
    length: &dyn Fn(usize) -> Option<f64>,
) -> Result<(Vec<Change>, PlaylistCue), Problem> {
    let (mut after, mut changes) = (playlist.clone(), Vec::new());
    for setting in settings {
        let mut setting = setting.clone();
        let field = setting.field;
        let before: Vec<_> = places.iter().map(|at| now_of_item(field, &after, *at)).collect();
        if setting.to == Given::Toggle {
            // What is heard, also where it is the playlist's.
            let heard = |now: &Option<Given>| match now {
                Some(Given::Word("none")) => Some(on_off(playlist.speed.preserve_pitch)),
                now => now.clone(),
            };
            setting.to = toggled(&before.iter().map(heard).collect::<Vec<_>>());
        }
        for at in places {
            let file_secs = length(*at).unwrap_or(f64::INFINITY);
            let item = after.items.get(*at).and_then(|item| setting.on_item(item, playlist, file_secs));
            after.items[*at] = item.ok_or(Problem::CannotBe { field })?;
        }
        let to = shared(places.iter().map(|at| now_of_item(field, &after, *at)));
        changes.push(Change { setting, from: shared(before), to, skipped: Vec::new(), limited: None });
    }
    Ok((changes, after))
}

fn on_off(on: bool) -> Given {
    Given::Word(if on { "on" } else { "off" })
}

/// The names `field` can be set to.
pub(super) fn names(field: Field, show: &Show) -> Vec<&String> {
    match field {
        Field::Bus => show.busses.iter().map(|bus| &bus.name).collect(),
        Field::Input => show.inputs.iter().map(|input| &input.name).collect(),
        Field::Device => devices(show).map(|(_, name)| name).collect(),
        Field::Stopwatch => stopwatches(show).map(|(_, name)| name).collect(),
        _ => Vec::new(),
    }
}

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
        let same = |other: &&Self| alike(other.name(), self.name());
        if all.iter().filter(same).count() > 1 {
            format!("{}/{}", self.library, self.name())
        } else {
            self.name().to_owned()
        }
    }
}

fn alike(one: &str, other: &str) -> bool {
    one.trim().to_lowercase() == other.trim().to_lowercase()
}

/// The curve called `typed`, or `library/typed`.
fn library_curve<'a>(all: &'a [LibraryCurve], typed: &str) -> Result<&'a FadeCurve, Problem> {
    let full = |curve: &LibraryCurve| format!("{}/{}", curve.library, curve.name());
    let mut found = all.iter().filter(|curve| alike(curve.name(), typed));
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(&one.curve),
        (Some(one), Some(_)) => Err(Problem::SeveralCurves { name: one.name().to_owned(), typed: full(one) }),
        (None, _) => (all.iter().find(|curve| alike(&full(curve), typed)))
            .map(|curve| &curve.curve)
            .ok_or_else(|| Problem::NoCurve { name: typed.to_owned() }),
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

/// The curve of a fade of levels as `to` says it. Without a domain, linear and the S-curve are in amplitude (what these
/// words have always meant), the others in dB.
fn curve_of(to: &Given) -> Option<FadeCurve> {
    let Given::Curve { domain, shape, preset } = to else { return None };
    let own = match shape {
        FadeShape::Linear | FadeShape::SCurve => FadeDomain::Amplitude,
        _ => FadeDomain::Decibel,
    };
    Some(FadeCurve { domain: domain.unwrap_or(own), shape: shape.clone(), preset: preset.clone() })
}

fn curve_given(curve: &FadeCurve) -> Given {
    let FadeCurve { domain, shape, preset } = curve.clone();
    Given::Curve { domain: Some(domain), shape, preset }
}

/// The curve of a fade of levels, read or set.
fn level_curve(slot: &mut FadeCurve, to: Option<&Given>) -> Option<Given> {
    if let Some(to) = to {
        *slot = curve_of(to)?;
    }
    Some(curve_given(slot))
}

/// The curve of a pan or rate cue, which has a shape only; of a library's curve it takes that.
fn plain_curve(slot: &mut FadeCurve, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(
            Given::Curve { domain: None, shape, preset }
            | Given::Curve { shape, preset: preset @ Some(_), .. },
        ) if *shape != FadeShape::SlowTop => {
            *slot = FadeCurve { domain: FadeDomain::Amplitude, shape: shape.clone(), preset: preset.clone() };
        }
        Some(_) => return None,
    }
    Some(Given::Curve { domain: None, shape: slot.shape.clone(), preset: slot.preset.clone() })
}

/// The curves of a cue's fade-in and fade-out: one of them, or both at once ([`Field::Curve`]).
fn fade_curves(curves: &mut FadeCurves, field: Field, to: Option<&Given>) -> Option<Given> {
    match field {
        Field::FadeInCurve => level_curve(&mut curves.fade_in, to),
        Field::FadeOutCurve => level_curve(&mut curves.fade_out, to),
        _ => {
            if let Some(to) = to {
                *curves = FadeCurves::both(curve_of(to)?);
            }
            let slow = FadeCurve { shape: FadeShape::SlowTop, ..curves.fade_in.clone() };
            let one = [curves.fade_in.clone(), slow]
                .into_iter()
                .find(|curve| FadeCurves::both(curve.clone()) == *curves);
            Some(one.map_or(Given::Unset, |curve| curve_given(&curve)))
        }
    }
}

fn devices(show: &Show) -> impl Iterator<Item = (&String, &String)> {
    show.devices.iter().map(|device| (&device.id, &device.name))
}

fn stopwatches(show: &Show) -> impl Iterator<Item = (&String, &String)> {
    show.stopwatches.iter().map(|watch| (&watch.id, &watch.name))
}

/// One of the values of `all`, read or set.
fn choice<T: Copy + PartialEq>(slot: &mut T, all: Words<T>, to: Option<&Given>) -> Option<Given> {
    if let Some(to) = to {
        let Given::Word(to) = to else { return None };
        *slot = all.iter().find(|(word, _)| word == to)?.1;
    }
    let now = all.iter().find(|(_, value)| value == slot);
    Some(now.map_or(Given::Unset, |(word, _)| Given::Word(word)))
}

/// Adds `those` to `list` (what is in it already stays once) or takes them out; `None` if none of them is in it.
fn among<T: Clone>(list: &mut Vec<T>, those: &[T], add: bool, same: impl Fn(&T, &T) -> bool) -> Option<()> {
    if add {
        for one in those {
            if !list.iter().any(|other| same(one, other)) {
                list.push(one.clone());
            }
        }
        return Some(());
    }
    let before = list.len();
    list.retain(|one| !those.iter().any(|other| same(one, other)));
    (list.len() < before).then_some(())
}

/// To the microsecond: steps of 0.1 add up to what they look like.
fn tidy(number: f64) -> f64 {
    (number * 1e6).round() / 1e6
}

/// A number, read or set; `scale`: how much of what is typed one of what is kept is.
fn amount(slot: &mut f64, (min, max): (f64, f64), scale: f64, to: Option<&Given>) -> Option<Given> {
    let now = tidy(*slot * scale);
    let new = match to {
        None => return Some(Given::Number(now)),
        Some(Given::Number(value)) => *value,
        Some(Given::Step(step)) => tidy(now + step),
        Some(_) => return None,
    };
    let new = new.clamp(min, max);
    *slot = if scale == 1.0 { new } else { tidy(new / scale) };
    Some(Given::Number(new))
}

/// Seconds, not below 0.
fn time(slot: &mut f64, to: Option<&Given>) -> Option<Given> {
    amount(slot, (0.0, MAX_SECS), 1.0, to)
}

/// A number of a field that has a [`Field::range`].
fn ranged(slot: &mut f64, field: Field, to: Option<&Given>) -> Option<Given> {
    let scale = match field {
        Field::Pan => 100.0,
        // Kept in milliseconds.
        Field::Crossfade => 0.001,
        _ => 1.0,
    };
    amount(slot, field.range()?, scale, to)
}

/// A level: at the show's minimum and below it silence, from which a step starts at the minimum.
fn level(slot: &mut f64, limits: LevelLimits, to: Option<&Given>) -> Option<Given> {
    let new = match to {
        None => None,
        Some(Given::Number(db)) => Some(*db),
        Some(Given::Step(step)) => Some(tidy(slot.max(limits.min_db) + step)),
        Some(_) => return None,
    };
    if let Some(new) = new {
        *slot = if new <= limits.min_db { SILENCE_DB } else { new.min(limits.max_db) };
    }
    Some(Given::Number(if *slot <= limits.min_db { f64::NEG_INFINITY } else { *slot }))
}

/// A number that may be missing, then typed `none`; `read` reads or sets one that is there. A step starts from `from`
/// where it is missing, if there is something to go from.
fn maybe(
    slot: &mut Option<f64>,
    from: Option<f64>,
    to: Option<&Given>,
    read: impl Fn(&mut f64, Option<&Given>) -> Option<Given>,
) -> Option<Given> {
    let mut value = match to {
        None => *slot,
        Some(Given::Word("none")) => None,
        Some(Given::Step(_)) => Some(slot.or(from)?),
        Some(_) => Some(slot.unwrap_or_default()),
    };
    let given = match &mut value {
        None => Given::Word("none"),
        Some(value) => read(value, to)?,
    };
    *slot = value;
    Some(given)
}

/// Seconds that may be missing.
fn maybe_time(slot: &mut Option<f64>, to: Option<&Given>) -> Option<Given> {
    maybe(slot, None, to, time)
}

/// A text, `none` where it is empty.
fn text(slot: &mut String, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Word("none")) => slot.clear(),
        Some(Given::Text(to)) => slot.clone_from(to),
        Some(_) => return None,
    }
    Some(if slot.is_empty() { Given::Word("none") } else { Given::Text(slot.clone()) })
}

/// Whether two times in a file are the same, to the millisecond.
fn same_time(one: f64, other: f64) -> bool {
    (one - other).abs() < 0.000_6
}

/// A time in a file to the millisecond, as marks are kept.
fn millis(secs: &f64) -> f64 {
    (secs * 1000.0).round() / 1000.0
}

/// How often, read or set: `None` is forever, `Some(0)` off.
fn times(now: Option<u32>, to: Option<&Given>) -> Option<(Option<u32>, Given)> {
    let times = match to {
        None => now,
        Some(Given::Word("off")) => Some(0),
        Some(Given::Word("forever")) => None,
        Some(Given::Number(times)) => Some(*times as u32),
        Some(_) => return None,
    };
    Some(match times {
        None => (None, Given::Word("forever")),
        Some(0 | 1) => (Some(0), Given::Word("off")),
        Some(times) => (Some(times), Given::Number(f64::from(times))),
    })
}

/// The id of one of `all` (id and name), or `none`.
fn named<'a>(
    slot: &mut Option<String>,
    all: impl Iterator<Item = (&'a String, &'a String)>,
    to: Option<&Given>,
) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Word("none")) => *slot = None,
        Some(Given::Named { id, .. }) => *slot = Some(id.clone()),
        Some(_) => return None,
    }
    Some(slot.as_ref().map_or(Given::Word("none"), |id| known(id, all)))
}

/// `id` with its name in `all`, itself where it has none.
fn known<'a>(id: &str, mut all: impl Iterator<Item = (&'a String, &'a String)>) -> Given {
    let name = all.find(|(other, _)| *other == id).map_or(id, |(_, name)| name);
    Given::Named { id: id.to_owned(), name: name.to_owned() }
}

/// Whether a cue of this kind can start the next one at `given`: as the inspector offers it.
fn follows_at(kind: &CueKind, given: &Given) -> bool {
    // Without a duration the end of a live cue is not known before.
    let open = matches!(kind, CueKind::Live(live) if live.length().is_none());
    match given {
        Given::Word("start") | Given::By("start", _) => true,
        Given::Word("fade-in") => {
            matches!(kind, CueKind::Sound(_) | CueKind::Live(_) | CueKind::Playlist(_))
        }
        Given::Word("fade-out") => matches!(kind, CueKind::Sound(_) | CueKind::Live(_)) && !open,
        Given::Word("loop-exit") => matches!(kind, CueKind::ExitLoop(_)),
        Given::By("end", secs) if *secs < 0.0 && (open || matches!(kind, CueKind::Group(_))) => false,
        Given::Word("end") | Given::By("end", _) => matches!(
            kind,
            CueKind::Sound(_)
                | CueKind::Live(_)
                | CueKind::Playlist(_)
                | CueKind::Group(_)
                | CueKind::Wait(_)
                | CueKind::Volume(_)
                | CueKind::Pan(_)
                | CueKind::Rate(_)
                | CueKind::Reset(_)
        ),
        _ => false,
    }
}

fn follow(follow: &mut Follow, kind: &CueKind, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Word("off")) => follow.active = false,
        // When it was last; at the start where this cue cannot then.
        Some(Given::Word("on")) => {
            if !follows_at(kind, &follow_at(follow.when)) {
                follow.when = FollowWhen::Start;
            }
            follow.active = true;
        }
        Some(to) => {
            if !follows_at(kind, to) {
                return None;
            }
            *follow = Follow::new(match (to, follow.when) {
                (Given::Word("fade-in"), _) => FollowWhen::AfterFadeIn,
                (Given::Word("fade-out"), _) => FollowWhen::BeforeFadeOut,
                // Keeps the cue whose loop it waits for.
                (Given::Word("loop-exit"), at @ FollowWhen::LoopExit { .. }) => at,
                (Given::Word("loop-exit"), _) => FollowWhen::LoopExit { of: None },
                (Given::By("start", secs), _) if *secs > 0.0 => FollowWhen::After { secs: *secs },
                (Given::Word("start") | Given::By("start", _), _) => FollowWhen::Start,
                (Given::By("end", secs), _) if *secs < 0.0 => FollowWhen::BeforeEnd { secs: -secs },
                (Given::By("end", secs), _) if *secs > 0.0 => FollowWhen::AfterEnd { secs: *secs },
                _ => FollowWhen::End,
            });
        }
    }
    Some(if follow.active { follow_at(follow.when) } else { Given::Word("off") })
}

/// When the next cue starts, as it is typed.
fn follow_at(at: FollowWhen) -> Given {
    match at {
        FollowWhen::Start => Given::Word("start"),
        FollowWhen::After { secs } => Given::By("start", secs),
        FollowWhen::AfterFadeIn => Given::Word("fade-in"),
        FollowWhen::End => Given::Word("end"),
        FollowWhen::BeforeFadeOut => Given::Word("fade-out"),
        FollowWhen::BeforeEnd { secs } => Given::By("end", -secs),
        FollowWhen::AfterEnd { secs } => Given::By("end", secs),
        FollowWhen::LoopExit { .. } => Given::Word("loop-exit"),
    }
}

/// `note 1 60`, `cc 1 7` or `program 1 5`: the channel from 1, then the number.
pub(super) fn midi_trigger(text: &str) -> Option<MidiTrigger> {
    let words = tokens(text);
    let [kind, channel, number] = &words[..] else { return None };
    let channel = channel.text.parse::<u8>().ok().filter(|channel| (1..=16).contains(channel))? - 1;
    let number = number.text.parse::<u8>().ok().filter(|number| *number <= 127)?;
    Some(match kind.text.to_lowercase().as_str() {
        "note" => MidiTrigger::Note { channel, note: number },
        "cc" => MidiTrigger::Cc { channel, controller: number },
        "program" => MidiTrigger::Program { channel, program: number },
        _ => return None,
    })
}

fn trigger(slot: &mut Option<MidiTrigger>, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Word("none")) => *slot = None,
        Some(Given::Text(to)) => *slot = Some(midi_trigger(to)?),
        Some(_) => return None,
    }
    let (word, channel, number) = match *slot {
        None => return Some(Given::Word("none")),
        Some(MidiTrigger::Note { channel, note }) => ("note", channel, note),
        Some(MidiTrigger::Cc { channel, controller }) => ("cc", channel, controller),
        Some(MidiTrigger::Program { channel, program }) => ("program", channel, program),
    };
    Some(Given::Text(format!("{word} {} {number}", u16::from(channel) + 1)))
}

/// What a control cue acts on. `on_board`: the cue is a soundboard button's own, where none comes before it.
fn target(cue: &mut Cue, on_board: bool, show: &Show, to: Option<&Given>) -> Option<Given> {
    let itself = cue.id;
    if let CueKind::GoTo(go) = &mut cue.kind {
        match to {
            None => {}
            Some(Given::Word("none")) => go.target = None,
            Some(Given::Cues(cues)) => {
                let [one] = cues[..] else { return None };
                let listed = show.cues.iter().any(|other| other.id == one && !other.is_scene());
                go.target = (listed && one != itself).then_some(one);
                go.target?;
            }
            Some(_) => return None,
        }
        return Some(go.target.map_or(Given::Word("none"), |cue| Given::Cues(vec![cue])));
    }
    let kind = cue.kind.control_kind()?;
    // It cannot start whatever runs.
    let starts = matches!(&cue.kind, CueKind::StartStop(c) if c.action == StartStopAction::Start);
    // Only what goes to a level or by a step can move a fader.
    let fades = matches!(&cue.kind, CueKind::Volume(c) if c.action != VolumeAction::FadeOut);
    let targets = cue.kind.targets_mut()?;
    let acts_on = |id: &CueId| *id != itself && show.cue(*id).is_some_and(|other| kind.can_act_on(other));
    match to {
        None => {}
        Some(Given::Word("none")) => *targets = Targets::Cues(Vec::new()),
        Some(Given::Word("previous")) if !on_board => {
            *targets = Targets::Previous(PreviousKeyword::Previous);
        }
        Some(Given::Word("all")) if !starts => *targets = Targets::All(AllKeyword::All),
        Some(Given::Named { id, .. }) if !starts => *targets = Targets::Bus { bus: id.clone() },
        Some(Given::Fader { id, .. }) if fades => *targets = Targets::BusFader { bus_fader: id.clone() },
        Some(Given::Cues(cues)) if cues.iter().all(acts_on) => *targets = Targets::Cues(cues.clone()),
        Some(Given::Among { add, those }) => {
            let (Targets::Cues(now), Given::Cues(cues)) = (&mut *targets, &**those) else { return None };
            if *add && !cues.iter().all(acts_on) {
                return None;
            }
            among(now, cues, *add, |one, other| one == other)?;
        }
        Some(_) => return None,
    }
    let given = match targets {
        Targets::Previous(_) => Given::Word("previous"),
        Targets::All(_) => Given::Word("all"),
        Targets::Cues(cues) if cues.is_empty() => Given::Word("none"),
        Targets::Cues(cues) => Given::Cues(cues.clone()),
        Targets::Bus { bus } => Given::Named { id: bus.clone(), name: show.bus_name(bus).to_owned() },
        Targets::BusFader { bus_fader: bus } => {
            Given::Fader { id: bus.clone(), name: show.bus_name(bus).to_owned() }
        }
    };
    if let CueKind::Volume(volume) = &mut cue.kind {
        volume.settle_sends();
    }
    Some(given)
}

fn action(kind: &mut CueKind, to: Option<&Given>) -> Option<Given> {
    match kind {
        CueKind::Volume(c) => {
            let mut action = c.action;
            let given = choice(&mut action, FADES, to)?;
            c.set_action(action);
            Some(given)
        }
        CueKind::Pan(c) => {
            let mut relative = c.relative;
            let given = choice(&mut relative, STEPS, to)?;
            c.set_relative(relative);
            Some(given)
        }
        CueKind::Rate(c) => {
            let mut relative = c.relative;
            let given = choice(&mut relative, STEPS, to)?;
            c.set_relative(relative);
            Some(given)
        }
        CueKind::StartStop(c) => {
            let given = choice(&mut c.action, STARTS, to)?;
            if to.is_some() && c.action == StartStopAction::Start && !c.targets.can_start() {
                c.targets = Targets::Previous(PreviousKeyword::Previous);
            }
            Some(given)
        }
        CueKind::Pause(c) => choice(&mut c.action, PAUSES, to),
        CueKind::Stopwatch(c) => choice(&mut c.action, WATCHES, to),
        CueKind::GoTo(c) => choice(&mut c.start, GO_TOS, to),
        _ => None,
    }
}

/// Where a position cue goes.
fn jump(place: &mut PositionTo, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Jump(leap)) => *place = position(*leap)?,
        Some(_) => return None,
    }
    Some(Given::Jump(match *place {
        PositionTo::Absolute { secs } => Leap::To(secs),
        PositionTo::Relative { secs } => Leap::By(secs),
        PositionTo::Mark { index } => Leap::Mark(index),
        PositionTo::NextMark => Leap::NextMark,
        PositionTo::PreviousMark => Leap::PreviousMark,
    }))
}

/// `leap` as a position; `None` for what only a cue that plays can do.
pub(super) fn position(leap: Leap) -> Option<PositionTo> {
    Some(match leap {
        Leap::To(secs) => PositionTo::Absolute { secs },
        Leap::By(secs) => PositionTo::Relative { secs },
        Leap::Mark(index) => PositionTo::Mark { index },
        Leap::NextMark => PositionTo::NextMark,
        Leap::PreviousMark => PositionTo::PreviousMark,
        Leap::End | Leap::NextItem => return None,
    })
}

fn osc_message(text: &str) -> Option<OscMessage> {
    let (address, args) = osc::decode_text(text.as_bytes()).pop()?;
    let args = args.into_iter().filter_map(|arg| match arg {
        OscType::Int(int) => Some(OscArg::Int(int)),
        OscType::Float(float) => Some(OscArg::Float(float)),
        OscType::String(text) => Some(OscArg::String(text)),
        _ => None,
    });
    Some(OscMessage { address, args: args.collect() })
}

fn osc_text(message: &OscMessage) -> String {
    let arg = |arg: &OscArg| match arg {
        OscArg::Int(int) => int.to_string(),
        // Always with a point, by which it is read as a float again.
        OscArg::Float(float) => format!("{float:?}"),
        OscArg::String(text) => format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")),
    };
    std::iter::once(message.address.clone()).chain(message.args.iter().map(arg)).collect::<Vec<_>>().join(" ")
}

/// `note 1 60 127`, `noteoff 1 60`, `cc 1 7 100`, `program 1 5` (channels from 1) and `msc go 12.5`, after which a cue
/// list and the receiver's device number can follow.
fn midi_message(text: &str) -> Option<MidiMessage> {
    let words = tokens(text);
    let (kind, rest) = words.split_first()?;
    let byte = |word: &Token| word.text.parse::<u8>().ok().filter(|byte| *byte <= 127);
    let kind = kind.text.to_lowercase();
    if kind == "msc" {
        let (command, rest) = rest.split_first()?;
        let command = MSC.iter().find(|(word, _)| command.text.eq_ignore_ascii_case(word))?.1;
        let text = |at: usize| rest.get(at).map(|word| word.text.clone()).unwrap_or_default();
        let device = rest.get(2).map_or(Some(127), byte)?;
        let number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.');
        let (cue, list) = (text(0), text(1));
        let fits = rest.len() <= 3 && number(&cue) && number(&list);
        return fits.then_some(MidiMessage::Msc { device, command, cue, list });
    }
    let bytes: Vec<u8> = rest.iter().map(byte).collect::<Option<_>>()?;
    let (channel, values) = bytes.split_first()?;
    let channel = channel.checked_sub(1).filter(|channel| *channel < 16)?;
    Some(match (kind.as_str(), values) {
        ("note", &[note]) => MidiMessage::NoteOn { channel, note, velocity: 127 },
        ("note", &[note, velocity]) if velocity > 0 => MidiMessage::NoteOn { channel, note, velocity },
        ("noteoff", &[note]) => MidiMessage::NoteOff { channel, note },
        ("cc", &[controller, value]) => MidiMessage::ControlChange { channel, controller, value },
        ("program", &[program]) => MidiMessage::ProgramChange { channel, program },
        _ => return None,
    })
}

fn midi_text(message: &MidiMessage) -> String {
    match message {
        MidiMessage::NoteOn { channel, note, velocity } => format!("note {} {note} {velocity}", channel + 1),
        MidiMessage::NoteOff { channel, note } => format!("noteoff {} {note}", channel + 1),
        MidiMessage::ControlChange { channel, controller, value } => {
            format!("cc {} {controller} {value}", channel + 1)
        }
        MidiMessage::ProgramChange { channel, program } => format!("program {} {program}", channel + 1),
        MidiMessage::Msc { device, command, cue, list } => {
            let command = MSC.iter().find(|(_, other)| other == command).map_or("go", |(word, _)| word);
            format!("msc {command} \"{cue}\" \"{list}\" {device}")
        }
    }
}

/// The messages of an OSC or MIDI cue, read or set.
fn sent<T: Clone + PartialEq>(
    slot: &mut Vec<T>,
    to: Option<&Given>,
    read: impl Fn(&str) -> Option<T>,
    text: impl Fn(&T) -> String,
) -> Option<Given> {
    let all = |texts: &[String]| texts.iter().map(|text| read(text)).collect::<Option<Vec<T>>>();
    match to {
        None => {}
        Some(Given::Word("none")) => slot.clear(),
        Some(Given::Texts(to)) => *slot = all(to)?,
        Some(Given::Among { add, those }) => {
            let Given::Texts(those) = &**those else { return None };
            let those = all(those)?;
            if *add {
                // One may be sent twice.
                slot.extend(those);
            } else {
                among(slot, &those, false, |one, other| one == other)?;
            }
        }
        Some(_) => return None,
    }
    Some(if slot.is_empty() { Given::Word("none") } else { Given::Texts(slot.iter().map(text).collect()) })
}

/// How an exit-loop cue leaves a loop, or a second trigger that does.
fn exit_of(cue: &mut Cue) -> Option<&mut ExitLoop> {
    match (&mut cue.kind, &mut cue.second_trigger) {
        (CueKind::ExitLoop(c), _) => Some(&mut c.exit),
        (CueKind::Sound(_) | CueKind::Playlist(_) | CueKind::Group(_), SecondTrigger::ExitLoop { exit }) => {
            Some(exit)
        }
        _ => None,
    }
}

/// What another trigger does while the cue runs. A live cue has no loop to leave.
fn second_trigger(cue: &mut Cue, to: Option<&Given>) -> Option<Given> {
    let exits = |trigger| matches!(trigger, SecondTrigger::ExitLoop { .. });
    match to {
        None => {}
        // Keeps how it leaves the loop.
        Some(Given::Word("exit-loop")) if matches!(cue.kind, CueKind::Live(_)) => return None,
        Some(Given::Word("exit-loop")) if exits(cue.second_trigger) => {}
        Some(Given::Word("exit-loop")) => {
            cue.second_trigger = SecondTrigger::ExitLoop { exit: ExitLoop::default() };
        }
        Some(Given::Word("next-item")) if !matches!(cue.kind, CueKind::Playlist(_)) => return None,
        to => {
            choice(&mut cue.second_trigger, SECOND, to)?;
        }
    }
    if exits(cue.second_trigger) {
        return Some(Given::Word("exit-loop"));
    }
    choice(&mut cue.second_trigger, SECOND, None)
}

/// What the cue does to the others, read or set; as long as nothing differs from the show's it goes on following them.
fn others(cue: &mut Cue, field: Field, show: &Show, to: Option<&Given>) -> Option<Given> {
    let shows = show.exclusive.effect();
    let mut others = cue.others.clone().unwrap_or_else(|| shows.clone());
    let given = match (field, to) {
        (Field::Others, Some(Given::Word("default"))) => {
            cue.others = None;
            return Some(Given::Word("default"));
        }
        (Field::Others, None) if cue.others.is_none() => return Some(Given::Word("default")),
        (Field::Others, to) => {
            let given = choice(&mut others.effect, OTHERS, to)?;
            // The show's curve is one of fading out; another effect keeps its own.
            if cue.others.is_none() && others.effect != OthersAction::FadeOut {
                others.curve = None;
            }
            // Said by name it is the cue's own, also where the show's is the same.
            cue.others = Some(others);
            return Some(given);
        }
        (Field::OthersFade, to) => ranged(&mut others.fade, field, to),
        (Field::OthersCurve, to) => {
            let mut curve = others.curve();
            let given = level_curve(&mut curve, to);
            if to.is_some() {
                // Left to the effect where it is that one's.
                others.curve = (curve != others.default_curve()).then_some(curve);
            }
            given
        }
        (Field::OthersReduction, to) => ranged(&mut others.duck_db, field, to),
        (Field::OthersScope, to) => choice(&mut others.scope, SCOPES, to),
        (Field::OthersMode, to) => {
            let mut level = others.key.is_some();
            let given = choice(&mut level, DUCK_MODES, to)?;
            others.key = level.then(|| others.key.unwrap_or_default());
            Some(given)
        }
        (_, to) => duck_key(&mut others.key, field, to),
    }?;
    if cue.others.is_some() || others != shows {
        cue.others = Some(others);
    }
    Some(given)
}

/// A setting of level-controlled ducking. A static duck (without a key) has none of them; setting one makes it
/// level-controlled, with the defaults for the rest. No step starts where there is none.
fn duck_key(slot: &mut Option<DuckKey>, field: Field, to: Option<&Given>) -> Option<Given> {
    let mut key = match (to, *slot) {
        (_, Some(key)) => key,
        (None, None) => return Some(Given::Unset),
        (Some(Given::Step(_)), None) => return None,
        (Some(_), None) => DuckKey::default(),
    };
    let given = match field {
        Field::OthersThreshold => ranged(&mut key.threshold_db, field, to),
        Field::OthersAttack => ranged(&mut key.attack, field, to),
        Field::OthersHold => ranged(&mut key.hold, field, to),
        Field::OthersRelease => ranged(&mut key.release, field, to),
        Field::OthersHysteresis => ranged(&mut key.hysteresis_db, field, to),
        _ => choice(&mut key.low_cut, ON_OFF, to),
    }?;
    if to.is_some() {
        *slot = Some(key);
    }
    Some(given)
}

/// Whether `cue`, one in a group, takes `field` with the group: what sounds, but a live cue has no speed and no file.
fn takes_with_group(field: Field, cue: &Cue) -> bool {
    let of_files = matches!(field, Field::Rate | Field::Transpose | Field::Normalized);
    cue.is_sounding() && !(of_files && matches!(cue.kind, CueKind::Live(_)))
}

/// Whether a group has `field` through the cues in it that sound.
fn is_of_sounds(field: Field) -> bool {
    use Field as F;
    matches!(
        field,
        F::Volume
            | F::Pan
            | F::Rate
            | F::Transpose
            | F::FadeIn
            | F::FadeOut
            | F::FadeInCurve
            | F::FadeOutCurve
            | F::Normalized
    )
}

/// Reads `field` of `cue`, or sets it to `to` and reads it then. `None`: the cue has no such property, or it cannot be
/// that (the cue may be changed in part then).
fn access(field: Field, cue: &mut Cue, show: &Show, lengths: Lengths, to: Option<&Given>) -> Option<Given> {
    use Field as F;
    let of_scenes = matches!(field, F::Title | F::Notes | F::Script | F::Color | F::Flag | F::FlagNote);
    if cue.is_scene() && !of_scenes {
        return None;
    }
    let id = cue.id;
    let listed = show.index_of(id).is_some();
    let root = listed || show.is_root(id);
    let on_board = root && !listed;
    // A button starts no next cue.
    let has = match field {
        F::Follow => !on_board,
        F::Repeat => listed,
        F::Hotkey | F::Midi => root,
        F::ReleaseTrigger => root && cue.is_sounding(),
        F::SecondTrigger
        | F::KeepLoaded
        | F::Others
        | F::OthersFade
        | F::OthersReduction
        | F::OthersScope
        | F::OthersCurve
        | F::OthersMode
        | F::OthersThreshold
        | F::OthersAttack
        | F::OthersHold
        | F::OthersRelease
        | F::OthersHysteresis
        | F::OthersLowCut => cue.is_sounding(),
        _ => true,
    };
    if !has {
        return None;
    }
    match field {
        F::Title => text(&mut cue.title, to),
        F::Number => text(&mut cue.number, to),
        F::Notes => text(&mut cue.notes, to),
        F::Script => text(&mut cue.script_ref, to),
        F::Color => {
            match to {
                None => {}
                Some(Given::Word("none")) => cue.color = None,
                Some(Given::Text(to)) => cue.color = Some(to.clone()),
                Some(_) => return None,
            }
            Some(cue.color.clone().map_or(Given::Word("none"), Given::Text))
        }
        F::Flag => {
            let mut on = cue.flag.is_some();
            let given = choice(&mut on, ON_OFF, to)?;
            // Keeps the note it has.
            let note = cue.flag.take().unwrap_or_default();
            cue.flag = on.then_some(note);
            Some(given)
        }
        F::FlagNote => {
            let mut note = cue.flag.clone().unwrap_or_default();
            let given = text(&mut note, to)?;
            // Taking a note away puts no flag up.
            if !note.is_empty() || cue.flag.is_some() {
                cue.flag = Some(note);
            }
            Some(given)
        }
        F::Armed => {
            let mut armed = !cue.disarmed;
            let given = choice(&mut armed, ON_OFF, to)?;
            cue.disarmed = !armed;
            Some(given)
        }
        F::PreWait => time(&mut cue.pre_wait, to),
        F::Follow => follow(&mut cue.follow, &cue.kind, to),
        F::Repeat => {
            let (passes, given) = times(cue.repeat.passes(), to)?;
            cue.repeat = Repeat::of_passes(passes);
            Some(given)
        }
        F::Hotkey => {
            if let Some(to) = to {
                let Given::Word("none") = to else { return None };
                cue.hotkey = None;
            }
            let Some(chord) = &cue.hotkey else { return Some(Given::Word("none")) };
            let name = if chord.label.is_empty() { &chord.code } else { &chord.label };
            Some(Given::Text(name.clone()))
        }
        F::Midi => trigger(&mut cue.midi_trigger, to),
        F::SecondTrigger => second_trigger(cue, to),
        F::ReleaseTrigger => choice(&mut cue.release_trigger, ON_OFF, to),
        F::KeepLoaded => choice(&mut cue.keep_loaded, ON_OFF, to),
        F::Others
        | F::OthersFade
        | F::OthersReduction
        | F::OthersScope
        | F::OthersCurve
        | F::OthersMode
        | F::OthersThreshold
        | F::OthersAttack
        | F::OthersHold
        | F::OthersRelease
        | F::OthersHysteresis
        | F::OthersLowCut => others(cue, field, show, to),
        F::Targets => target(cue, on_board, show, to),
        F::Exit => choice(&mut exit_of(cue)?.mode, EXITS, to),
        F::ExitLevel => choice(&mut exit_of(cue)?.level, LEVELS, to),
        F::ExitStop => choice(&mut exit_of(cue)?.stop, ON_OFF, to),
        _ => match &mut cue.kind {
            CueKind::Sound(sound) => {
                let file_secs = || lengths(id, 0).unwrap_or(f64::INFINITY);
                of_sound(field, sound, show, file_secs, to)
            }
            CueKind::Live(live) => of_live(field, live, show, to),
            CueKind::Playlist(playlist) => of_playlist(field, playlist, show, to),
            CueKind::Group(group) if is_of_sounds(field) => {
                let inside = group.cues.iter_mut().filter(|cue| takes_with_group(field, cue));
                // Collected: each takes it, also after one that differs.
                shared(inside.map(|cue| access(field, cue, show, lengths, to)).collect::<Vec<_>>())
            }
            kind => of_control(field, kind, show, to),
        },
    }
}

/// What the sends of a cue can be.
struct SendRule {
    range: RangeInclusive<f64>,
    /// They are steps, not levels.
    step: bool,
    /// It can be without any.
    none: bool,
}

impl SendRule {
    /// Of a cue that sounds, which goes to at least one bus.
    fn of_sounds() -> Self {
        Self { range: BusSend::RANGE, step: false, none: false }
    }

    /// Of a volume cue, which has none where it only fades the level of its targets.
    fn of_fade(volume: &VolumeCue) -> Self {
        let step = volume.action == VolumeAction::FadeBy;
        Self { range: volume.send_range(), step, none: volume.fades_level() }
    }

    /// `None` for a cue that has no sends.
    fn of(kind: &CueKind) -> Option<Self> {
        match kind {
            CueKind::Volume(volume) => volume.can_fade_sends().then(|| Self::of_fade(volume)),
            kind => kind.busses().map(|_| Self::of_sounds()),
        }
    }

    /// The level that is typed as `db`, if a send can have it. Below silence there is only silence, but no such step.
    fn level(&self, db: f64) -> Option<f64> {
        let db = if self.step { db } else { db.max(SILENCE_DB) };
        self.range.contains(&db).then_some(db)
    }
}

/// Adds the busses `those` to `sends`. One that is there already gets the level, if one was said.
fn add_sends(sends: &mut Vec<BusSend>, those: &[SendTo], rule: &SendRule) -> Option<()> {
    for to in those {
        let level = match to.level_db {
            Some(db) => Some(rule.level(db)?),
            None => None,
        };
        match sends.iter_mut().find(|send| send.bus == to.id) {
            Some(send) => send.level_db = level.unwrap_or(send.level_db),
            None => sends.push(BusSend { bus: to.id.clone(), level_db: level.unwrap_or(0.0) }),
        }
    }
    Some(())
}

/// The busses a cue goes to, or a volume cue fades the level to, read or set; none twice.
fn sends(sends: &mut Vec<BusSend>, show: &Show, rule: &SendRule, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Word("none")) if rule.none => sends.clear(),
        Some(Given::Sends(to)) => {
            let mut new = Vec::new();
            add_sends(&mut new, to, rule)?;
            if new.is_empty() {
                return None;
            }
            *sends = new;
        }
        Some(Given::Among { add, those }) => {
            let Given::Sends(those) = &**those else { return None };
            if *add {
                add_sends(sends, those, rule)?;
            } else {
                let mut left = sends.clone();
                left.retain(|send| !those.iter().any(|to| to.id == send.bus));
                if left.is_empty() && !rule.none || left.len() == sends.len() {
                    return None;
                }
                *sends = left;
            }
        }
        Some(_) => return None,
    }
    let send = |send: &BusSend| SendTo {
        id: send.bus.clone(),
        name: show.bus_name(&send.bus).to_owned(),
        level_db: Some(send.level_db),
        step: rule.step,
    };
    Some(if sends.is_empty() { Given::Word("none") } else { Given::Sends(sends.iter().map(send).collect()) })
}

/// [`access`] to what only a sound cue has, `file_secs` giving the length of its file (unknown: infinite).
fn of_sound(
    field: Field,
    sound: &mut SoundCue,
    show: &Show,
    file_secs: impl Fn() -> f64,
    to: Option<&Given>,
) -> Option<Given> {
    match field {
        Field::Volume => level(&mut sound.volume_db, show.level_limits, to),
        Field::Pan => ranged(&mut sound.pan, field, to),
        Field::Rate => ranged(&mut sound.speed.rate, field, to),
        Field::Transpose => ranged(&mut sound.speed.transpose, field, to),
        Field::FadeIn => time(&mut sound.fade_in, to),
        Field::FadeOut => time(&mut sound.fade_out, to),
        Field::Bus => sends(&mut sound.busses, show, &SendRule::of_sounds(), to),
        Field::StartPoint => time(&mut sound.start, zero_for_none(to)),
        Field::EndPoint => maybe_time(&mut sound.end, to),
        Field::Loop => {
            let (passes, given) = times(sound.loop_mode.passes(), to)?;
            sound.loop_mode = Repeat::of_passes(passes);
            Some(given)
        }
        Field::LoopGap => amount(&mut sound.loop_gap, (-MAX_SECS, MAX_SECS), 1.0, to),
        Field::Vamps => {
            let vamps = |ranges: &[(f64, f64)]| -> Vec<Vamp> {
                ranges.iter().map(|&(start, end)| Vamp { start, end }).collect()
            };
            match to {
                None => {}
                Some(Given::Word("none")) => sound.vamps.clear(),
                Some(Given::Ranges(to)) => sound.vamps = vamps(to),
                Some(Given::Among { add, those }) => {
                    let Given::Ranges(those) = &**those else { return None };
                    let same = |a: &Vamp, b: &Vamp| same_time(a.start, b.start) && same_time(a.end, b.end);
                    among(&mut sound.vamps, &vamps(those), *add, same)?;
                }
                Some(_) => return None,
            }
            if to.is_some() {
                sound.vamps.sort_by(|a, b| a.start.total_cmp(&b.start));
            }
            let ranges: Vec<_> = sound.vamps.iter().map(|vamp| (vamp.start, vamp.end)).collect();
            Some(if ranges.is_empty() { Given::Word("none") } else { Given::Ranges(ranges) })
        }
        Field::Marks => {
            match to {
                None => {}
                Some(Given::Word("none")) => sound.marks.clear(),
                Some(Given::Times(to)) => sound.marks = to.iter().map(millis).collect(),
                Some(Given::Among { add, those }) => {
                    let Given::Times(those) = &**those else { return None };
                    let those: Vec<f64> = those.iter().map(millis).collect();
                    among(&mut sound.marks, &those, *add, |one, other| same_time(*one, *other))?;
                }
                Some(_) => return None,
            }
            if to.is_some() {
                sound.marks.sort_by(f64::total_cmp);
                sound.marks.dedup();
            }
            let marks = sound.marks.clone();
            Some(if marks.is_empty() { Given::Word("none") } else { Given::Times(marks) })
        }
        Field::Parts => parts(sound, file_secs(), to),
        Field::EndFade => choice(&mut sound.end_fade, ON_OFF, to),
        Field::Curve | Field::FadeInCurve | Field::FadeOutCurve => fade_curves(&mut sound.curves, field, to),
        Field::PreservePitch => choice(&mut sound.speed.preserve_pitch, ON_OFF, to),
        Field::Normalized => normalized(std::iter::once(&mut sound.normalize_db), to),
        _ => None,
    }
}

/// [`access`] to what only a live cue has.
fn of_live(field: Field, live: &mut LiveCue, show: &Show, to: Option<&Given>) -> Option<Given> {
    match field {
        Field::Input => input(&mut live.input, show, to),
        Field::Duration => open_time(&mut live.duration, to),
        Field::Volume => level(&mut live.volume_db, show.level_limits, to),
        Field::Pan => ranged(&mut live.pan, field, to),
        Field::FadeIn => time(&mut live.fade_in, to),
        Field::FadeOut => time(&mut live.fade_out, to),
        Field::EndFade => choice(&mut live.end_fade, ON_OFF, to),
        Field::Bus => sends(&mut live.busses, show, &SendRule::of_sounds(), to),
        Field::Curve | Field::FadeInCurve | Field::FadeOutCurve => fade_curves(&mut live.curves, field, to),
        _ => None,
    }
}

/// The input a live cue plays; one the show does not have reads as its id.
fn input(slot: &mut String, show: &Show, to: Option<&Given>) -> Option<Given> {
    let mut id = (!slot.is_empty()).then(|| slot.clone());
    let given = named(&mut id, show.inputs.iter().map(|input| (&input.id, &input.name)), to)?;
    *slot = id.unwrap_or_default();
    Some(given)
}

/// How long a live cue plays: seconds, or `forever`, until it is stopped, from which no step goes.
fn open_time(slot: &mut Option<f64>, to: Option<&Given>) -> Option<Given> {
    const FOREVER: Given = Given::Word("forever");
    /// As the inspector has it: at no time at all nothing would be heard.
    const LEAST: f64 = 0.1;
    match to {
        Some(to) if *to == FOREVER => *slot = None,
        Some(Given::Step(_)) if slot.is_none() => return None,
        Some(Given::Number(secs)) if *secs < LEAST => return None,
        None if slot.is_none() => {}
        to => return amount(slot.get_or_insert(LEAST), (LEAST, MAX_SECS), 1.0, to),
    }
    Some(FOREVER)
}

/// The parts of `sound` (a sound cue, or a playlist item as one), read or set; its file is `file_secs` long.
fn parts(sound: &mut SoundCue, file_secs: f64, to: Option<&Given>) -> Option<Given> {
    // Marks, vamps, start and end move with their material, as the waveform's edits move them.
    match to {
        None => {}
        Some(Given::Word("none")) => {
            sound.set_parts(Vec::new(), file_secs);
        }
        // Plain parts: levels and fades are the waveform's.
        Some(Given::Parts(parts)) => {
            let parts =
                parts.iter().map(|material| Part { material: *material, fade: None, fade_before: None });
            sound.set_parts(parts.collect(), file_secs);
        }
        Some(_) => return None,
    }
    Some(match &sound.parts[..] {
        [] => Given::Word("none"),
        parts => Given::Parts(parts.iter().map(|part| plain(part.material)).collect()),
    })
}

/// A part as a command has it: without its level.
fn plain(part: Material) -> Material {
    match part {
        Material::File { from, to, times, .. } => Material::File { from, to, times, gain_db: 0.0 },
        silence => silence,
    }
}

/// `to`, `none` being 0: the start of the file, the playlist's level.
fn zero_for_none(to: Option<&Given>) -> Option<&Given> {
    if to == Some(&Given::Word("none")) { Some(&Given::Number(0.0)) } else { to }
}

/// [`access`] to what only a playlist has.
fn of_playlist(field: Field, playlist: &mut PlaylistCue, show: &Show, to: Option<&Given>) -> Option<Given> {
    match field {
        Field::Volume => level(&mut playlist.volume_db, show.level_limits, to),
        Field::Pan => ranged(&mut playlist.pan, field, to),
        Field::Rate => ranged(&mut playlist.speed.rate, field, to),
        Field::Transpose => ranged(&mut playlist.speed.transpose, field, to),
        Field::FadeIn => time(&mut playlist.fade_in, to),
        Field::FadeOut => time(&mut playlist.fade_out, to),
        Field::Bus => sends(&mut playlist.busses, show, &SendRule::of_sounds(), to),
        Field::Loop => choice(&mut playlist.looping, PLAYLIST_LOOPS, to),
        Field::Curve | Field::FadeInCurve | Field::FadeOutCurve => {
            fade_curves(&mut playlist.curves, field, to)
        }
        Field::PreservePitch => choice(&mut playlist.speed.preserve_pitch, ON_OFF, to),
        Field::Normalized => normalized(playlist.items.iter_mut().map(|item| &mut item.normalize_db), to),
        Field::Gap => time(&mut playlist.gap, to),
        Field::Shuffle => choice(&mut playlist.shuffle, SHUFFLES, to),
        _ => None,
    }
}

/// How much louder or quieter than its playlist an item can be, dB, as the inspector offers it.
pub(super) const ITEM_GAINS: (f64, f64) = (-60.0, 24.0);

/// Reads what an item of `playlist` has of its own, or sets it to `to` and reads it then; `none`: as the playlist has it.
/// Its file is `file_secs` long (unknown: infinite).
fn of_item(
    field: Field,
    item: &mut PlaylistItem,
    playlist: &PlaylistCue,
    file_secs: f64,
    to: Option<&Given>,
) -> Option<Given> {
    let own = &mut item.overrides;
    let speed = &playlist.speed;
    let number = |slot: &mut f64, to: Option<&Given>| ranged(slot, field, to);
    match field {
        Field::Volume => amount(&mut own.gain_db, ITEM_GAINS, 1.0, zero_for_none(to)),
        Field::Pan => maybe(&mut own.pan, Some(playlist.pan), to, number),
        Field::Rate => maybe(&mut own.rate, Some(speed.rate), to, number),
        Field::Transpose => maybe(&mut own.transpose, Some(speed.transpose), to, number),
        Field::PreservePitch => {
            match to {
                None => {}
                Some(Given::Word("none")) => own.preserve_pitch = None,
                to => {
                    let mut on = speed.preserve_pitch;
                    choice(&mut on, ON_OFF, to)?;
                    own.preserve_pitch = Some(on);
                }
            }
            Some(own.preserve_pitch.map_or(Given::Word("none"), on_off))
        }
        Field::FadeIn => maybe(&mut own.fade_in, Some(playlist.fade_in), to, time),
        Field::FadeOut => maybe(&mut own.fade_out, Some(playlist.fade_out), to, time),
        Field::StartPoint => time(&mut own.start, zero_for_none(to)),
        Field::EndPoint => maybe_time(&mut own.end, to),
        Field::Parts => {
            // As a sound cue's, which moves start and end along.
            let mut sound =
                SoundCue { parts: item.parts.clone(), start: own.start, end: own.end, ..SoundCue::new("") };
            let given = parts(&mut sound, file_secs, to)?;
            (item.parts, own.start, own.end) = (sound.parts, sound.start, sound.end);
            Some(given)
        }
        _ => None,
    }
}

/// Whether all files are normalized, or takes it away. `on` only says that it can be: the offsets come from the files'
/// measurements, so it is the session that puts them in.
fn normalized<'a>(offsets: impl Iterator<Item = &'a mut Option<f64>>, to: Option<&Given>) -> Option<Given> {
    if !matches!(to, None | Some(Given::Word("on" | "off"))) {
        return None;
    }
    let each = offsets.map(|offset| {
        if to == Some(&Given::Word("off")) {
            *offset = None;
        }
        Some(on_off(offset.is_some()))
    });
    let now = shared(each.collect::<Vec<_>>()).unwrap_or(Given::Word("off"));
    Some(to.cloned().unwrap_or(now))
}

/// [`access`] to what the other types have.
fn of_control(field: Field, kind: &mut CueKind, show: &Show, to: Option<&Given>) -> Option<Given> {
    use Field as F;
    match (field, &mut *kind) {
        (F::Bus, CueKind::Volume(c)) if c.can_fade_sends() => {
            let rule = SendRule::of_fade(c);
            sends(&mut c.sends, show, &rule, to)
        }
        // It leaves the level of its targets alone, which only one that fades a send can.
        (F::Volume, CueKind::Volume(c))
            if to.map_or(c.can_fade_sends() && c.keep_level, |to| *to == Given::Word("none")) =>
        {
            if to.is_some() && c.faded_sends().is_empty() {
                return None;
            }
            c.keep_level = true;
            Some(Given::Word("none"))
        }
        // A cue that goes by a step: `by` is that step, a value makes it one that goes there.
        (F::Volume, CueKind::Volume(c)) if by_step(c.action == VolumeAction::FadeBy, to) => {
            let mut step = c.volume_db.unwrap_or(0.0);
            let given = own_step(&mut step, (-VolumeCue::STEP_DB, VolumeCue::STEP_DB), 1.0, to)?;
            c.volume_db = Some(step);
            if to.is_some() {
                c.keep_level = false;
            }
            Some(given)
        }
        (F::Pan, CueKind::Pan(c)) if by_step(c.relative, to) => {
            own_step(&mut c.pan, field.range()?, 100.0, to)
        }
        (F::Rate, CueKind::Rate(c)) if by_step(c.relative, to) => {
            own_maybe_step(&mut c.rate, (-RATE_STEP_MAX, RATE_STEP_MAX), to)
        }
        (F::Transpose, CueKind::Rate(c)) if by_step(c.relative, to) => {
            own_maybe_step(&mut c.transpose, field.range()?, to)
        }
        (F::Volume, CueKind::Volume(c)) => {
            let limits = match c.fades_bus() {
                Some(_) => show.level_limits.of_busses(),
                None => show.level_limits,
            };
            // It has a level only where it fades to one, and no step starts from nothing.
            let now = c.volume_db.filter(|_| c.action == VolumeAction::FadeTo);
            let mut db = match (to, now) {
                (_, Some(db)) => db,
                (None, None) => return Some(Given::Unset),
                (Some(Given::Step(_)), None) => return None,
                (Some(_), None) => 0.0,
            };
            let given = level(&mut db, limits, to)?;
            if to.is_some() {
                c.set_action(VolumeAction::FadeTo);
                (c.volume_db, c.keep_level) = (Some(db), false);
            }
            Some(given)
        }
        (F::Pan, CueKind::Pan(c)) => {
            c.set_relative(false);
            ranged(&mut c.pan, field, to)
        }
        (F::Rate, CueKind::Rate(c)) => {
            c.set_relative(false);
            left_alone(&mut c.rate, field, to)
        }
        (F::Transpose, CueKind::Rate(c)) => {
            c.set_relative(false);
            left_alone(&mut c.transpose, field, to)
        }
        (F::StartPoint, CueKind::StartStop(c)) if c.action == StartStopAction::Start => {
            maybe_time(&mut c.from, to)
        }
        (F::StartFade, CueKind::StartStop(c)) if c.action == StartStopAction::Start => {
            choice(&mut c.start_fade, START_FADES, to)
        }
        (F::StartFadeTime, CueKind::StartStop(c)) if c.action == StartStopAction::Start => {
            maybe_time(&mut c.fade_in, to)
        }
        (F::Curve, CueKind::Volume(c)) => level_curve(&mut c.curve, to),
        (F::Curve, CueKind::Pan(c)) => plain_curve(&mut c.curve, to),
        (F::Curve, CueKind::Rate(c)) => plain_curve(&mut c.curve, to),
        (F::Duration, CueKind::Volume(c)) => maybe_time(&mut c.duration, to),
        (F::Duration, CueKind::Pan(c)) => time(&mut c.duration, to),
        (F::Duration, CueKind::Rate(c)) => time(&mut c.duration, to),
        (F::Duration, CueKind::Reset(c)) => time(&mut c.duration, to),
        (F::Duration, CueKind::Wait(c)) => time(&mut c.duration, to),
        (F::Jump, CueKind::Position(c)) => jump(&mut c.to, to),
        (F::Crossfade, CueKind::Position(c)) => ranged(&mut c.crossfade_ms, field, to),
        (F::Stopwatch, CueKind::Stopwatch(c)) => named(&mut c.stopwatch, stopwatches(show), to),
        (F::Device, CueKind::Osc(c)) => named(&mut c.device, devices(show), to),
        (F::Messages, CueKind::Osc(c)) => sent(&mut c.messages, to, osc_message, osc_text),
        (F::Messages, CueKind::Midi(c)) => sent(&mut c.messages, to, midi_message, midi_text),
        (F::GroupMode, CueKind::Group(g)) => choice(&mut g.mode, MODES, to),
        (F::Action, kind) => action(kind, to),
        (F::Type, kind) => {
            let mut now = kind.control_kind()?;
            let before = now;
            let given = choice(&mut now, TYPES, to)?;
            // Into the type it is already it would lose its level.
            if now != before {
                *kind = kind.convert(now)?;
            }
            Some(given)
        }
        _ => None,
    }
}

/// Whether a cue that goes by a step (`relative`) keeps doing so: unless it is given a value.
fn by_step(relative: bool, to: Option<&Given>) -> bool {
    relative && !matches!(to, Some(Given::Number(_)))
}

/// The step a cue changes others by, read or set; `scale` as for [`amount`].
fn own_step(slot: &mut f64, (min, max): (f64, f64), scale: f64, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Step(step)) => *slot = tidy(step.clamp(min, max) / scale),
        Some(_) => return None,
    }
    Some(Given::Step(tidy(*slot * scale)))
}

/// The same for a step that may be missing.
fn own_maybe_step(slot: &mut Option<f64>, range: (f64, f64), to: Option<&Given>) -> Option<Given> {
    if slot.is_none() && to.is_none() {
        return Some(Given::Unset);
    }
    let mut step = slot.unwrap_or(0.0);
    let given = own_step(&mut step, range, 1.0, to)?;
    *slot = Some(step);
    Some(given)
}

/// What a rate cue sets others to; it may leave it alone, and no step starts there.
fn left_alone(slot: &mut Option<f64>, field: Field, to: Option<&Given>) -> Option<Given> {
    let given = maybe(slot, None, to, |slot, to| ranged(slot, field, to))?;
    Some(if slot.is_none() { Given::Unset } else { given })
}
