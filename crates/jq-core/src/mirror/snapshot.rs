//! All that runs in a runner at one moment ([`Snapshot`]), for one on another computer to compare itself with or to become
//! the same: cues, voices and busses by their names, times in seconds from that moment, moves as far as they have come.
//! It comes from outside: whoever takes a number out of it brings it into its range (see [`Snapshot::sane`]).

use std::time::Duration;

use jq_engine::{Curve, Domain, Ramp, RampParts, Shape, TriggerCursor, db_to_gain, gain_to_db};
use jq_show::{CueId, PageId, Repeat, SILENCE_DB, StartFade};
use serde::{Deserialize, Serialize};

use super::{Playhead, VoiceName};
use crate::effects::live::ToldEffects;
use crate::runner::{VoiceTrigger, secs};

/// Counts above it (GOs, commands) are taken as nonsense.
pub(super) const MOST: u64 = 1 << 53;
/// The same for the steps of a playlist: its order is kept for each.
pub(super) const MOST_STEPS: usize = 1_000_000;
/// Entries of one kind at most.
const MOST_ENTRIES: usize = 4096;
/// Seconds that what a trigger has started may still have to wait for its moment: far more than it is told ahead.
const LONGEST_WAIT: f64 = 5.0;
/// Seconds that a voice has run through its loops, or frames of timecode: far more than years.
const MOST_SECS: f64 = 1e11;
/// Values a drawn curve is told by.
const DRAWN: usize = 64;

/// What runs, as [`crate::Runner::snapshot`] gives it. What only rings on is not in it: it dies away by itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The number of the last [`super::Told`] whose doing is in it.
    pub number: u64,
    /// Seconds after which what the engine gives out is heard; `None`: that is not known.
    pub(crate) latency: Option<f64>,
    pub(crate) voices: Vec<ToldVoice>,
    pub(crate) timers: Vec<ToldTimer>,
    pub(crate) fades: Vec<ToldFade>,
    pub(crate) groups: Vec<ToldGroup>,
    /// In the order they started.
    pub(crate) ducks: Vec<ToldDuck>,
    pub(crate) busses: Vec<ToldBus>,
    /// Seconds, and whether it runs.
    pub(crate) watches: Vec<(String, f64, bool)>,
    pub(crate) playhead: Option<Playhead>,
    pub(crate) page: Option<PageId>,
    pub(crate) load: Option<ToldLoad>,
    pub(crate) orders: Vec<ToldOrder>,
    pub(crate) begun: Vec<(CueId, u64)>,
    pub(crate) held: Vec<CueId>,
    pub(crate) releases: Vec<CueId>,
    pub(crate) last_go: u64,
    pub(crate) roots: Vec<(u64, CueId, bool)>,
    /// Seconds for which another panic stops at once.
    pub(crate) panic: Option<f64>,
    pub(crate) oops: Option<(u64, f64)>,
    pub(crate) oops_faded: Vec<CueId>,
    /// The local time there, in seconds since midnight, by which timecode cues go.
    #[serde(default)]
    pub(crate) time_of_day: Option<f64>,
}

impl Snapshot {
    /// Without what no runner could have told.
    pub(crate) fn sane(mut self) -> Self {
        let go = |go: &u64| *go <= MOST;
        self.latency = self.latency.filter(|latency| (0.0..=1.0).contains(latency));
        self.voices.retain(|voice| go(&voice.go) && voice.name.1.is_none_or(|step| step < MOST_STEPS));
        self.timers.retain(|timer| {
            go(&timer.go) && !matches!(timer.kind, ToldKind::Item { step, .. } if step >= MOST_STEPS)
        });
        self.fades.retain(|fade| go(&fade.go));
        self.groups.retain(|group| go(&group.go));
        self.ducks.retain(|duck| go(&duck.go));
        self.orders.retain(|order| {
            let steps = [order.from, order.files.len(), order.count];
            go(&order.start) && steps.iter().all(|steps| *steps < MOST_STEPS) && order.count > 0
        });
        self.begun.retain(|(_, begun)| go(begun));
        self.roots.retain(|(of, ..)| go(of));
        self.time_of_day = self.time_of_day.filter(|time| (0.0..=86_400.0).contains(time));
        (self.last_go, self.number) = (self.last_go.min(MOST), self.number.min(MOST));
        self.load = self.load.filter(|load| go(&load.go));
        self.oops = self.oops.filter(|(of, _)| go(of));
        if let Some(playhead) = &mut self.playhead {
            playhead.repeat_done = playhead.repeat_done.min(1 << 30);
            playhead.go = playhead.go.filter(|(of, _)| go(of));
        }
        for (_, elapsed, _) in &mut self.watches {
            *elapsed = number(*elapsed);
        }
        for timer in &mut self.timers {
            timer.left = number(timer.left);
        }
        for fade in &mut self.fades {
            (fade.elapsed, fade.duration) = (number(fade.elapsed), number(fade.duration));
        }
        for group in &mut self.groups {
            (group.wait, group.since) = (number(group.wait), number(group.since));
        }
        for voice in &mut self.voices {
            voice.at.secs = number(voice.at.secs);
            voice.at.gap = voice.at.gap.map(number);
            voice.elapsed = voice.elapsed.map(number);
            voice.runs = voice.runs.filter(|secs| secs.abs() <= MOST_SECS);
            voice.timecode = voice.timecode.take().filter(ToldTimecode::is_sane);
            voice.at.pass = voice.at.pass.map(|(index, pass)| (index, pass.clamp(1, 1 << 30)));
            voice.item = voice.item.filter(|item| item.count > 0);
            voice.sends.truncate(MOST_ENTRIES);
            voice.next.on_exit.truncate(MOST_ENTRIES);
            voice.begins = voice.begins.filter(|begins| (0.0..=LONGEST_WAIT).contains(begins));
            voice.triggers.make_sane();
        }
        self.voices.truncate(MOST_ENTRIES);
        self.timers.truncate(MOST_ENTRIES);
        self.fades.truncate(MOST_ENTRIES);
        self.groups.truncate(MOST_ENTRIES);
        self.ducks.truncate(MOST_ENTRIES);
        self.roots.truncate(MOST_ENTRIES);
        self.orders.truncate(MOST_ENTRIES);
        self
    }

    /// The voice of this name.
    pub(crate) fn voice(&self, name: VoiceName) -> Option<&ToldVoice> {
        self.voices.iter().find(|voice| voice.name == name)
    }
}

/// A time that is none is 0.
fn number(secs: f64) -> f64 {
    if secs.is_finite() { secs } else { 0.0 }
}

/// Where a voice is in its file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Spot {
    /// The loop it is in and the pass through it, from 1.
    pub pass: Option<(usize, u32)>,
    /// In cue time.
    pub secs: f64,
    /// In the silence after that pass: seconds of the file until the next.
    pub gap: Option<f64>,
}

/// What of its file a voice plays, in seconds: of a cue edited since it was started, that is not what the show says.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldRange {
    pub start: f64,
    pub end: f64,
    pub repeat: Repeat,
    /// Between two passes.
    pub gap: f64,
    pub vamps: Vec<(f64, f64)>,
    pub fade_out: f64,
}

impl ToldRange {
    /// Up to 2 ms apart in each, as the files of the two may have another rate.
    pub fn is_like(&self, other: &Self) -> bool {
        let numbers = |range: &Self| {
            let vamps = range.vamps.iter().flat_map(|(start, end)| [*start, *end]);
            [range.start, range.end, range.gap, range.fade_out].into_iter().chain(vamps).collect::<Vec<_>>()
        };
        let (one, other_numbers) = (numbers(self), numbers(other));
        self.repeat == other.repeat
            && one.len() == other_numbers.len()
            && one.iter().zip(&other_numbers).all(|(one, other)| (one - other).abs() <= 0.002)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldVoice {
    pub name: VoiceName,
    pub go: u64,
    pub item: Option<ToldItem>,
    /// Nothing for a live cue.
    pub range: Option<ToldRange>,
    pub at: Spot,
    /// Seconds of cue time it has played, counted on through loops; `None`: it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timecode: Option<ToldTimecode>,
    /// Loops it was told to leave so far, and whether a counted one was cut short.
    pub exits: usize,
    pub cut_short: bool,
    /// Of the loops still to be left: the first at its next mark; then it stops.
    pub at_mark: bool,
    pub stop_on_exit: bool,
    /// Seconds it counts as having run; `None`: it does not play yet.
    pub elapsed: Option<f64>,
    /// Seconds until it begins, of what a trigger has started ahead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub begins: Option<f64>,
    pub paused: bool,
    #[serde(default, skip_serializing_if = "ToldTriggers::is_empty")]
    pub triggers: ToldTriggers,
    /// The cue volume that something set, and the way of its whole gain.
    pub level: Option<f64>,
    pub gain: ToldWay,
    /// On its way to a stop; `ends`: the gain ends it when it is there.
    pub stopping: bool,
    pub ends: bool,
    pub excluded: bool,
    /// What the file's fade-in takes, and where in the file it begins, in seconds.
    pub fade_in: (f64, f64),
    pub pan_set: Option<f64>,
    pub pan_offset: bool,
    pub pan: ToldWay,
    /// Rate (percent) and transposition that something set.
    pub speed_set: (Option<f64>, Option<f64>),
    pub rate_offset: bool,
    pub speed_moved: bool,
    pub rate: ToldWay,
    pub pitch: ToldWay,
    /// It keeps its pitch no more, as there was no stretcher left.
    pub unstretched: bool,
    pub sends: Vec<ToldSend>,
    pub effects: ToldEffects,
    /// Reverbs that are off, as there was no room for them.
    pub dry: Vec<crate::effects::live::Which>,
    pub next: ToldNext,
    /// Of a live cue: its input.
    pub input: Option<String>,
}

/// The timecode a voice sends, beside what its cue says.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldTimecode {
    /// Of those that run the one with the highest sends.
    pub order: u64,
    /// Of one that sends the time of day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ToldClock>,
}

/// The time of day that a voice sends.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldClock {
    /// In seconds since midnight, as it would be by the clock.
    pub time: f64,
    /// The frame of timecode it has come to.
    pub address: Option<f64>,
}

impl ToldTimecode {
    fn is_sane(&self) -> bool {
        let fits = |clock: ToldClock| {
            (0.0..=86_400.0).contains(&clock.time)
                && clock.address.is_none_or(|address| address.abs() <= MOST_SECS)
        };
        self.order <= MOST && self.clock.is_none_or(fits)
    }
}

/// The triggers of a voice as it was started with them, and how far they are told: a voice that takes its place somewhere
/// else goes on from there, so none is told twice.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldTriggers {
    pub list: Vec<VoiceTrigger>,
    /// `None`: up to where it is.
    pub cursor: Option<ToldCursor>,
}

/// A [`TriggerCursor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct ToldCursor {
    part: u32,
    pass: u32,
    next: u32,
    /// `None`: nothing is left of the pass before.
    before: Option<u32>,
}

impl ToldTriggers {
    fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    fn make_sane(&mut self) {
        self.list.retain(|trigger| trigger.at.is_finite() && trigger.at >= 0.0);
        self.list.truncate(MOST_ENTRIES);
        self.list.sort_by(|left, right| left.at.total_cmp(&right.at));
        if let Some(cursor) = &mut self.cursor {
            cursor.pass = cursor.pass.clamp(1, 1 << 30);
        }
    }
}

impl ToldCursor {
    pub fn of(cursor: TriggerCursor) -> Self {
        let number = |index: usize| u32::try_from(index).ok();
        let (part, next) = (number(cursor.part), number(cursor.next));
        Self {
            part: part.unwrap_or(u32::MAX),
            pass: cursor.pass,
            next: next.unwrap_or(u32::MAX),
            before: number(cursor.before),
        }
    }

    pub fn cursor(&self) -> TriggerCursor {
        let mut cursor = TriggerCursor::new((self.part as usize, self.pass), self.next as usize);
        if let Some(before) = self.before {
            cursor.before = before as usize;
        }
        cursor
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldItem {
    pub file: usize,
    pub count: usize,
    pub removed: bool,
}

/// What comes after a voice.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldNext {
    /// The cue at its end, and seconds after that.
    pub follow: Option<(CueId, f64)>,
    /// The cue some seconds before it.
    pub near_end: Option<(CueId, f64)>,
    pub on_exit: Vec<ToldExit>,
    /// The next item, and whether that was called off.
    pub continues: bool,
    pub continued: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldExit {
    pub exit: CueId,
    pub next: CueId,
    pub all: bool,
    pub go: u64,
}

/// A send that a cue has set or is moving.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldSend {
    pub bus: String,
    /// Its live level; `None`: the cue's own.
    pub level_db: Option<f64>,
    pub way: ToldWay,
}

/// A value on its way, or at rest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldWay {
    pub from: f32,
    pub to: f32,
    /// Seconds it takes, and those of them gone.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub time: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub done: f64,
    #[serde(default, skip_serializing_if = "ToldCurve::is_plain")]
    pub curve: ToldCurve,
    /// What moves it is paused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
}

fn is_zero(secs: &f64) -> bool {
    *secs == 0.0
}

impl ToldWay {
    /// The way `ramp` goes, its values times `factor`.
    pub fn of(ramp: Ramp, held: bool, factor: f32, rate: u32) -> Self {
        let to = ramp.target() * factor;
        if ramp.is_done() {
            return Self::resting(to);
        }
        let RampParts { from, to: _, curve, frames, done } = ramp.into();
        let secs = |frames: u32| f64::from(frames) / f64::from(rate);
        let curve = ToldCurve::of(curve);
        Self { from: from * factor, to, time: secs(frames), done: secs(done), curve, held }
    }

    pub fn resting(at: f32) -> Self {
        Self { from: at, to: at, time: 0.0, done: 0.0, curve: ToldCurve::default(), held: false }
    }

    /// Where it is `age` after it was told.
    pub fn now(&self, age: Duration) -> f32 {
        const STEPS: u32 = 10_000;
        if self.left(age).is_zero() {
            return self.to;
        }
        let mut ramp = Ramp::constant(self.from);
        ramp.start(self.to, STEPS, self.curve.curve());
        let gone = 1.0 - self.left(age).as_secs_f64() / secs(self.time).as_secs_f64();
        ramp.skip((gone * f64::from(STEPS)) as u64);
        ramp.value()
    }

    /// The time it has left `age` after it was told.
    pub fn left(&self, age: Duration) -> Duration {
        let age = if self.held { Duration::ZERO } else { age };
        secs(self.time).saturating_sub(secs(self.done)).saturating_sub(age)
    }

    /// As it was told, with each end brought into its range by `sane`, in frames of `rate` a second.
    pub fn ramp(&self, rate: u32, sane: impl Fn(f32) -> f32) -> Ramp {
        let frames = |time: f64| (secs(time).as_secs_f64() * f64::from(rate)).min(f64::from(u32::MAX)) as u32;
        let (from, to, curve) = (sane(self.from), sane(self.to), self.curve.curve());
        RampParts { from, to, curve, frames: frames(self.time), done: frames(self.done) }.into()
    }

    /// Both come to the same (within `near`) at the same time, and stand or go alike.
    pub fn is_like(&self, theirs: &Self, age: Duration, near: impl Fn(f32, f32) -> bool, late: f64) -> bool {
        let (mine, there) = (self.left(Duration::ZERO).as_secs_f64(), theirs.left(age).as_secs_f64());
        let stands = self.held != theirs.held && mine.max(there) > late;
        near(self.to, theirs.to) && (mine - there).abs() <= late && !stands
    }
}

/// Two gains nobody could tell apart.
pub(crate) fn same_gain(one: f32, other: f32) -> bool {
    let db = |gain: f32| f64::from(gain_to_db(gain)).max(SILENCE_DB);
    same_level(db(one), db(other))
}

pub(crate) fn same_level(one: f64, other: f64) -> bool {
    const SILENT: f64 = -90.0;
    (one - other).abs() <= 0.1 || (one <= SILENT && other <= SILENT)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldCurve {
    domain: ToldDomain,
    shape: ToldShape,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
enum ToldDomain {
    #[default]
    Amplitude,
    /// With the floor, in dB.
    Decibel(f32),
    Fader(f32),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
enum ToldShape {
    #[default]
    Linear,
    S,
    EaseIn,
    EaseOut,
    SlowTop,
    /// The share of the way at even steps of the time.
    Drawn(Vec<f32>),
}

impl ToldCurve {
    fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    pub fn of(curve: Curve) -> Self {
        let domain = match curve.domain {
            Domain::Amplitude => ToldDomain::Amplitude,
            Domain::Decibel { floor } => ToldDomain::Decibel(gain_to_db(floor)),
            Domain::Fader { floor } => ToldDomain::Fader(gain_to_db(floor)),
        };
        let shape = match curve.shape {
            Shape::Linear => ToldShape::Linear,
            Shape::S => ToldShape::S,
            Shape::EaseIn => ToldShape::EaseIn,
            Shape::EaseOut => ToldShape::EaseOut,
            Shape::SlowTop => ToldShape::SlowTop,
            Shape::Custom(_) => {
                let at = |step: usize| curve.shape.at(step as f32 / DRAWN as f32, true);
                ToldShape::Drawn((0..=DRAWN).map(at).collect())
            }
        };
        Self { domain, shape }
    }

    pub fn curve(&self) -> Curve {
        let shape = match &self.shape {
            ToldShape::Linear => Shape::Linear,
            ToldShape::S => Shape::S,
            ToldShape::EaseIn => Shape::EaseIn,
            ToldShape::EaseOut => Shape::EaseOut,
            ToldShape::SlowTop => Shape::SlowTop,
            ToldShape::Drawn(steps) if steps.len() < 2 => Shape::Linear,
            ToldShape::Drawn(steps) => {
                let last = steps.len() - 1;
                Shape::custom(|share| {
                    let at = share * last as f64;
                    let step = (at as usize).min(last - 1);
                    let (from, to) = (f64::from(steps[step]), f64::from(steps[step + 1]));
                    from + (to - from) * (at - step as f64)
                })
            }
        };
        let domain = match self.domain {
            ToldDomain::Amplitude => Domain::Amplitude,
            ToldDomain::Decibel(floor) => Domain::Decibel { floor: db_to_gain(floor) },
            ToldDomain::Fader(floor) => Domain::Fader { floor: db_to_gain(floor) },
        };
        Curve { domain, shape }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldTimer {
    pub cue: CueId,
    pub owner: CueId,
    pub go: u64,
    pub kind: ToldKind,
    /// Seconds.
    pub left: f64,
    pub paused: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum ToldKind {
    Fire {
        direct: bool,
        /// See `StartFrom`.
        from: Option<(f64, StartFade, Option<f64>)>,
        /// What starts with it is there already.
        followed: bool,
    },
    Follow,
    Trigger,
    Item {
        step: usize,
        carry: Box<ToldCarry>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldCarry {
    pub level: Option<f64>,
    pub pan: Option<f64>,
    pub pan_by: Option<f64>,
    pub speed: (Option<f64>, Option<f64>),
    pub rate_by: Option<f64>,
    pub sends: Vec<(String, f64)>,
    pub effects: ToldEffects,
}

/// A cue that moves something, or waits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldFade {
    pub cue: CueId,
    pub go: u64,
    pub elapsed: f64,
    pub duration: f64,
    pub paused: bool,
    pub moves: Vec<ToldMove>,
    /// The bus whose fader it moves, and whether it still does; it does nothing yet in a load.
    pub bus: Option<(String, bool)>,
    /// The chains in which it moves effects, with the number of the move there.
    pub chains: Vec<(ToldChain, u64)>,
    pub loaded: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldMove {
    pub voice: VoiceName,
    pub what: ToldRamp,
    pub over: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum ToldRamp {
    Gain,
    Pan,
    Speed,
    Send(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum ToldChain {
    Voice(VoiceName),
    Bus(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldGroup {
    pub group: CueId,
    pub next: CueId,
    pub wait: f64,
    pub go: u64,
    /// Seconds since something in it started or ended.
    pub since: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldDuck {
    pub by: CueId,
    pub go: u64,
    pub held: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldBus {
    pub bus: String,
    /// The live level it has or goes to; `None`: the saved one.
    pub level_db: Option<f64>,
    pub muted: bool,
    /// Of its gain.
    pub way: ToldWay,
    pub effects: ToldEffects,
}

/// A load that waits for its GO.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldLoad {
    pub go: u64,
    pub cue: CueId,
    pub secs: f64,
}

/// The playing order of start number `start` of a playlist, from step `from` on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldOrder {
    pub cue: CueId,
    pub start: u64,
    pub count: usize,
    pub per_pass: bool,
    pub from: usize,
    pub files: Vec<usize>,
}

/// What a runner did to come to what another one is ([`crate::Runner::compare`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Compared {
    /// Both had heard of the same, so that differences count.
    pub judged: bool,
    /// Much was different: all of it was set right at once.
    pub whole: bool,
    pub repairs: Vec<Repair>,
    /// How far the cues that run on both are apart.
    pub offsets: Vec<Offset>,
    /// What runs there and cannot here: the show has no such cue, or its file cannot be read.
    pub lacks: Vec<CueId>,
}

/// Something that was set right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repair {
    /// The cue it was about, if it was one.
    pub cue: Option<CueId>,
    pub what: Repaired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repaired {
    /// It was missing, and plays from where it had to be.
    Started,
    /// It played here only.
    Stopped,
    /// It was elsewhere, or paused on one alone.
    Moved,
    Level,
    Pan,
    Speed,
    Sends,
    Effects,
    /// What comes after it: a follow, a wait, the next item.
    Next,
    /// A cue that moves something or waits.
    Fade,
    Ducking,
    Bus,
    Stopwatch,
    Playhead,
    Page,
    Load,
}

/// How far a voice is from the same one on the other computer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Offset {
    pub cue: CueId,
    /// The step of a playlist.
    pub step: Option<usize>,
    /// Seconds by which it is ahead here (behind: negative).
    pub secs: f64,
    /// Both play at the same constant speed, so it stays the same by itself.
    pub steady: bool,
    pub paused: bool,
}
