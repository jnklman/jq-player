//! Coming to what another runner is that does the same ([`Snapshot`]): all at once ([`Runner::take_over_state`]), or
//! where the two have come apart ([`Runner::compare`]). A voice that is missing starts in the middle, and whatever is as
//! it should be is left alone. Nothing here starts what follows a cue, or sends a message.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{
    AudioBuffer, Curve, EffectId, Held, LoopExit, PARAM_SMOOTHING, VoiceId, db_to_gain, sane_rate,
};
use jq_show::{
    Cue, CueId, CueKind, Mark, RATE_MAX, RATE_MIN, SILENCE_DB, Shuffle, SoundCue, TRANSPOSE_MAX, Vamp,
};

use super::active::{
    Active, BusMove, Carry, ChainMove, ChainOf, FadeLeft, Fading, GroupFollow, Item, Kept, Move, Next,
    OnExit, SpeedSet, Timer, TimerKind, Way,
};
use super::busses::SendTold;
use super::follow::SHIFT_CROSSFADE;
use super::load::Placing;
use super::playlist::item_sound;
use super::snapshot::Again;
use super::standby::ready_at;
use super::start::{LOOP_CROSSFADE, StartFrom};
use super::triggers::{Begin, VoiceTrigger};
use super::{Runner, Watch, frames_of, secs};
use crate::busses::{LiveSend, send_gain};
use crate::ducks::{Reach, Way as DuckWay};
use crate::effects::{self, live::LiveEffects};
use crate::faders;
use crate::forward::{MovedSend, Placed, VirtualEngine};
use crate::mirror::{
    Call, Choice, Compared, Offset, Place, Repair, Repaired, Snapshot, ToldBus, ToldChain, ToldCursor,
    ToldFade, ToldKind, ToldOrder, ToldRamp, ToldRange, ToldTimer, ToldVoice, ToldWay, VoiceName, same_gain,
    same_level,
};
use crate::notice::{CueName, Notice};
use crate::order::{Order, Renumbering};
use crate::parts;

/// Times (of waits, fades, stopwatches) may be so many seconds apart: a command takes its time to get here.
pub(super) const LATE: f64 = 0.1;
/// So far from its place a voice is started anew there; what is less is told as an [`Offset`].
pub(super) const FAR: f64 = 0.15;
/// The same of a paused one, which is not heard.
const FAR_PAUSED: f64 = 0.05;
/// One that is so far ahead (seconds) got there by itself, not by a jump: what its triggers have started counts.
const A_LITTLE: f64 = 0.5;
/// A difference counts once two reports have it, this long after each other at least.
const LASTS: Duration = Duration::from_millis(200);
/// From so many on that count, all of them are set right at once.
const MANY: usize = 5;
/// The same thing is set right so often within [`FUTILE`] at most.
const TRIES: usize = 3;
const FUTILE: Duration = Duration::from_secs(20);
/// Once it is as it should be so long after that, setting it right has helped, and does not count any more.
const HELPED: Duration = Duration::from_secs(2);
/// Longest a voice waits for a streamed file to be read where it starts.
const READ_WAIT: Duration = Duration::from_secs(1);
/// So long after it was asked for, a file is not waited for any more, unless another report has its voice.
const GIVE_UP: Duration = Duration::from_secs(10);
/// So long waits that are over are kept: longer than from one report to the next.
const OVER: Duration = Duration::from_secs(1);
/// What was told longer ago is taken as this old.
const OLDEST: Duration = Duration::from_secs(10);

/// Something that is not as it is there.
#[derive(Clone, Debug, PartialEq)]
enum Differs {
    Load,
    Order(CueId),
    Extra(VoiceName),
    Fader(String),
    BusEffects(String),
    Duck(CueId),
    DuckOrder,
    Missing(VoiceName),
    /// In another place of its file, or paused on one alone.
    Elsewhere(VoiceName),
    Level(VoiceName),
    Pan(VoiceName),
    Speed(VoiceName),
    Send(VoiceName, String),
    Effects(VoiceName),
    Next(VoiceName),
    Timer(TimerName),
    Fade(CueId),
    Group(CueId),
    Watch(String),
    Playhead,
    Page,
}

impl Differs {
    /// Whether it is about the same: the items of a playlist may be over before two reports have the same one.
    fn is_same_matter(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Extra(one), Self::Extra(other)) | (Self::Missing(one), Self::Missing(other)) => {
                one.0 == other.0
            }
            _ => self == other,
        }
    }

    /// The playlist whose item or gap between two items it is about.
    fn list(&self) -> Option<CueId> {
        match self {
            Self::Extra((cue, Some(_))) | Self::Missing((cue, Some(_))) | Self::Timer((cue, _, Ok(_), _)) => {
                Some(*cue)
            }
            _ => None,
        }
    }

    /// Setting right the one was a try to set right the other.
    fn is_same_try(&self, other: &Self) -> bool {
        let gaps = |one: &Self, other: &Self| matches!((one, other), (Self::Timer(_), Self::Timer(_)));
        self.is_same_matter(other)
            || (gaps(self, other) && self.list().is_some() && self.list() == other.list())
    }
}

/// What a timer is there for, if it starts no step of a playlist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Due {
    Fire,
    Follow,
    Trigger,
}

/// The cue it starts, whose it is, the step of a playlist (or what else it is for), and which of several such.
pub(super) type TimerName = (CueId, CueId, Result<usize, Due>, usize);

/// What a runner keeps for coming to what another one is.
#[derive(Default)]
pub(super) struct Repairs {
    /// The last report, and when it was right.
    report: Option<(Snapshot, Instant)>,
    /// What was different then and has been since, and when it was found.
    suspects: Vec<(Differs, Instant)>,
    /// Playlists that play on one of the two only or are at quite another step, since when.
    far_lists: Vec<(CueId, Instant)>,
    /// Voices whose files are still being read.
    awaited: Vec<Awaited>,
    /// What was set right lately, and when.
    done: Vec<(Differs, Instant)>,
    /// Waits that were over here lately: a report may still have them.
    over: Vec<Over>,
    /// Nobody is followed any more: no other report comes, and what is done here counts.
    alone: bool,
}

/// A wait that is over.
struct Over {
    cue: CueId,
    owner: CueId,
    kind: Result<usize, Due>,
    go: u64,
    /// When it was due.
    at: Instant,
}

pub(super) struct Awaited {
    voice: VoiceName,
    /// The GO it belongs to.
    go: u64,
    pub(super) path: PathBuf,
    /// Where in the file it would start.
    pub(super) frame: usize,
    since: Instant,
    /// It was paused or resumed since the report.
    turned: Option<Turned>,
}

/// Where a voice that is not here yet has come to by a pause, or the end of one.
#[derive(Clone, Copy)]
struct Turned {
    paused: bool,
    /// How long it had gone on since the report, and when that was.
    gone: Duration,
    at: Instant,
}

impl Awaited {
    /// The voice as it was told and has been paused or resumed since: how old that is, and whether it stands.
    fn stands(&self, told: &ToldVoice, age: Duration, now: Instant) -> (Duration, bool) {
        match self.turned {
            Some(Turned { paused: true, gone, .. }) => (gone, true),
            Some(Turned { gone, at, .. }) => (gone + now.saturating_duration_since(at), false),
            None if told.paused => (Duration::ZERO, true),
            None => (age, false),
        }
    }
}

impl Repairs {
    /// A voice of this cue starts once its file is read.
    pub(super) fn awaits(&self, cue: CueId) -> bool {
        self.awaited.iter().any(|awaited| awaited.voice.0 == cue)
    }

    /// Those voices are not started any more: something was done to them (by cue and GO).
    pub(super) fn forget(&mut self, which: impl Fn(CueId, u64) -> bool) {
        self.awaited.retain(|awaited| !which(awaited.voice.0, awaited.go));
    }

    /// Those of the cues `hit` stand where they have come to, or go on from there.
    pub(super) fn pause(&mut self, hit: impl Fn(CueId) -> bool, pause: bool, now: Instant) {
        let Some((theirs, at)) = &self.report else { return };
        let age = now.saturating_duration_since(*at);
        for awaited in self.awaited.iter_mut().filter(|awaited| hit(awaited.voice.0)) {
            let Some(told) = theirs.voice(awaited.voice) else { continue };
            let (gone, paused) = awaited.stands(told, age, now);
            if paused != pause {
                awaited.turned = Some(Turned { paused: pause, gone, at: now });
            }
        }
    }

    /// The cues `hit` have voices that pausing (or its end) would change.
    pub(super) fn turns(&self, hit: impl Fn(CueId) -> bool, pause: bool) -> bool {
        self.awaited.iter().filter(|awaited| hit(awaited.voice.0)).any(|awaited| {
            let told = self.report.as_ref().and_then(|(theirs, _)| theirs.voice(awaited.voice));
            let paused = awaited.turned.map_or(told.is_some_and(|told| told.paused), |turned| turned.paused);
            paused != pause
        })
    }

    /// Another report says how all is: what was done here before is in it.
    fn take_report(&mut self, theirs: Snapshot, at: Instant) {
        self.awaited.iter_mut().for_each(|awaited| awaited.turned = None);
        (self.report, self.alone) = (Some((theirs, at)), false);
    }

    /// The wait `timer` is over, and what it was for begins. (Of use only while somebody is followed.)
    pub(super) fn note_over(&mut self, timer: &Timer, now: Instant) {
        self.over.retain(|over| now.saturating_duration_since(over.at) < OVER);
        if self.report.is_some() {
            let kind = match timer.kind {
                TimerKind::Item { step, .. } => Ok(step),
                TimerKind::Follow => Err(Due::Follow),
                TimerKind::Trigger => Err(Due::Trigger),
                TimerKind::Fire { .. } => Err(Due::Fire),
            };
            self.over.push(Over { cue: timer.cue, owner: timer.owner, kind, go: timer.go, at: timer.at });
        }
    }

    /// When `timer`, told `age` ago, was over here, if it is already: this one was a little ahead, or it was due before the
    /// report came.
    fn over_at(
        &self,
        name: &TimerName,
        timer: &ToldTimer,
        (age, late): (Duration, &Late),
        now: Instant,
    ) -> Option<Instant> {
        let left = timer.left - age.as_secs_f64();
        let is = |over: &&Over| {
            let gone = now.saturating_duration_since(over.at).as_secs_f64();
            (over.cue, over.owner, over.kind, over.go) == (name.0, name.1, name.2, timer.go)
                && (left + gone).abs() <= LATE + late.of(timer.go)
        };
        self.over.iter().filter(|_| !timer.paused).filter(is).map(|over| over.at).min()
    }

    /// Of each wait in the report whether it is over here already, and of each of `timers` whether it was only set after one of
    /// the same GO was: the report cannot have it yet.
    fn gone_on(
        &self,
        timers: &[Timer],
        theirs: &[ToldTimer],
        told: (Duration, &Late),
        now: Instant,
    ) -> (Vec<bool>, Vec<bool>) {
        let names = timer_names(theirs);
        let over: Vec<_> =
            names.iter().zip(theirs).map(|(name, timer)| self.over_at(name, timer, told, now)).collect();
        let after = |own: &Timer| {
            let mut ended = theirs.iter().zip(&over).filter(|(timer, _)| timer.go == own.go);
            ended.any(|(_, at)| at.zip(own.since).is_some_and(|(at, since)| since >= at))
        };
        let new = timers.iter().map(after).collect();
        (over.iter().map(Option::is_some).collect(), new)
    }

    /// The list of playlist `cue` was edited; `own`: how the steps are renumbered here, `playing`: the number of the start
    /// that plays, `heard`: see [`Order::follow`].
    pub(super) fn renumber(&mut self, cue: CueId, own: &Renumbering<'_>, playing: u64, heard: usize) {
        for over in self.over.iter_mut().filter(|over| over.cue == cue) {
            if let Ok(step) = &mut over.kind {
                *step = own.next(*step);
            }
        }
        let Some((report, _)) = &mut self.report else { return };
        // A playlist that waits for its file has its order only in the report.
        let told = report.orders.iter_mut().find(|order| (order.cue, order.start) == (cue, playing));
        let orders = told.filter(|told| told.count == own.edit.count_before()).map(|told| {
            let mut was = Order::told(told.count, told.per_pass);
            was.take(told.from, &told.files);
            let mut now = was.clone();
            now.follow(own.edit, heard);
            let first = told.from / told.count.max(1) * now.count();
            (told.count, (told.from, told.files)) = (now.count(), now.known_from(first));
            (was, now)
        });
        let steps = match &orders {
            Some((was, now)) => Renumbering { edit: own.edit, was: Some(was), now: Some(now) },
            None => *own,
        };
        let mut names = Vec::new();
        for voice in report.voices.iter_mut().filter(|voice| voice.name.0 == cue) {
            let before = voice.name;
            voice.renumber(&steps, |_| false);
            names.push((before, voice.name));
        }
        for timer in report.timers.iter_mut().filter(|timer| timer.cue == cue) {
            if let ToldKind::Item { step, .. } = &mut timer.kind {
                *step = steps.next(*step);
            }
        }
        let moves = report.fades.iter_mut().flat_map(|fade| {
            let chains = fade.chains.iter_mut().filter_map(|(chain, _)| match chain {
                ToldChain::Voice(name) => Some(name),
                ToldChain::Bus(_) => None,
            });
            fade.moves.iter_mut().map(|of| &mut of.voice).chain(chains)
        });
        for name in moves.chain(self.awaited.iter_mut().map(|awaited| &mut awaited.voice)) {
            if let Some((_, now)) = names.iter().find(|(before, _)| before == name) {
                *name = *now;
            }
        }
    }

    /// The playlists in the last report.
    pub(super) fn lists(&self) -> impl Iterator<Item = CueId> {
        let voices = self.report.iter().flat_map(|(report, _)| &report.voices);
        voices.filter(|voice| voice.name.1.is_some()).map(|voice| voice.name.0)
    }

    pub(super) fn awaited(&self) -> impl Iterator<Item = &Awaited> {
        self.awaited.iter()
    }
}

/// The numbers moves of effects have here, by those they have there.
struct Numbers {
    known: RefCell<Vec<(u64, u64)>>,
    last: RefCell<u64>,
}

impl Numbers {
    fn of(&self, there: u64) -> u64 {
        if there == 0 {
            return 0;
        }
        let mut known = self.known.borrow_mut();
        if let Some((_, here)) = known.iter().find(|(of, _)| *of == there) {
            return *here;
        }
        *self.last.borrow_mut() += 1;
        known.push((there, *self.last.borrow()));
        *self.last.borrow()
    }
}

/// By how much voices whose triggers start cues are not where they are there, by their GOs: only those that are soon to be
/// shifted ([`Runner::follow`]). What they have started is as late as they are, and has to stay so until then. Moved by
/// itself, a fade that comes round with a loop would be over before the next trigger here though not there, and the two
/// would start it in different passes from then on.
pub(super) struct Late(Vec<(u64, f64)>);

impl Late {
    /// Seconds what belongs to the GO `go` may be off by on top of [`LATE`].
    pub(super) fn of(&self, go: u64) -> f64 {
        self.0.iter().filter(|(of, _)| *of == go).map(|(_, secs)| *secs).fold(0.0, f64::max)
    }
}

/// What a voice is started with.
pub(super) struct Ready {
    pub(super) path: PathBuf,
    file: Option<Arc<AudioBuffer>>,
}

/// Whether a voice can be started.
pub(super) enum Can {
    Start(Ready),
    /// Its file is being read.
    Wait,
    /// Not here.
    Never,
}

pub(super) fn timer_names(timers: &[ToldTimer]) -> Vec<TimerName> {
    let mut names: Vec<TimerName> = Vec::new();
    for timer in timers {
        let kind = match timer.kind {
            ToldKind::Item { step, .. } => Ok(step),
            ToldKind::Follow => Err(Due::Follow),
            ToldKind::Trigger => Err(Due::Trigger),
            ToldKind::Fire { .. } => Err(Due::Fire),
        };
        let same = names.iter().filter(|name| (name.0, name.1, name.2) == (timer.cue, timer.owner, kind));
        let count = same.count();
        names.push((timer.cue, timer.owner, kind, count));
    }
    names
}

/// The playlists that play on one of the two only, or are more than a step apart: by less they are as well while one of the
/// two is a little later.
fn far_lists(mine: &Snapshot, theirs: &Snapshot) -> Vec<CueId> {
    // Two for each step: the gap before an item, and the item.
    let places = |of: &Snapshot| {
        let mut places: HashMap<CueId, usize> = HashMap::new();
        let items = of
            .voices
            .iter()
            .filter_map(|voice| Some((voice.name.0, voice.name.1?.saturating_mul(2).saturating_add(1))));
        let gaps = of.timers.iter().filter_map(|timer| match timer.kind {
            ToldKind::Item { step, .. } => Some((timer.cue, step.saturating_mul(2))),
            _ => None,
        });
        for (cue, place) in items.chain(gaps) {
            let latest = places.entry(cue).or_default();
            *latest = place.max(*latest);
        }
        places
    };
    let (mine, theirs) = (places(mine), places(theirs));
    let near = |cue: &CueId| matches!((mine.get(cue), theirs.get(cue)), (Some(own), Some(there)) if own.abs_diff(*there) <= 2);
    let mut far: Vec<CueId> = mine.keys().chain(theirs.keys()).filter(|cue| !near(cue)).copied().collect();
    far.sort_unstable();
    far.dedup();
    far
}

/// Which of `theirs` each of `mine` is, `theirs` being told `age` ago. Of several with the same name but for the last part, as
/// cues that start one another in a circle have, it is the nearest in time of the same GO: which comes first changes each
/// time one has come round. `None`: none, or it has just come round on one of the two.
pub(super) fn same_timers(
    mine: &[ToldTimer],
    theirs: &[ToldTimer],
    age: Duration,
    late: &Late,
) -> Vec<Option<usize>> {
    let what = |timers| timer_names(timers).into_iter().map(|(cue, owner, kind, _)| (cue, owner, kind));
    let (names, there): (Vec<_>, Vec<_>) = (what(mine).collect(), what(theirs).collect());
    let mut same = vec![None; mine.len()];
    let mut near = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let of_name = || there.iter().enumerate().filter(|(_, of)| *of == name).map(|(told, _)| told);
        if names.iter().filter(|of| *of == name).count() == 1 && of_name().count() <= 1 {
            same[i] = of_name().next();
            continue;
        }
        near.extend(of_name().filter_map(|told| {
            let (own, timer) = (&mine[i], &theirs[told]);
            let apart = (own.left - aged(timer.left, timer.paused, age)).abs();
            let fits = (own.go, own.paused) == (timer.go, timer.paused) && apart <= LATE + late.of(own.go);
            fits.then_some((apart, i, told))
        }));
    }
    near.sort_by(|one, other| one.0.total_cmp(&other.0));
    let mut taken = vec![false; theirs.len()];
    for (_, i, told) in near {
        if same[i].is_none() && !taken[told] {
            (same[i], taken[told]) = (Some(told), true);
        }
    }
    same
}

/// Both `None`, or both something that `near` takes as the same.
fn alike<T>(one: Option<T>, other: Option<T>, near: impl Fn(T, T) -> bool) -> bool {
    match (one, other) {
        (Some(one), Some(other)) => near(one, other),
        (None, None) => true,
        _ => false,
    }
}

/// How much later than there what is given out here is heard, as far as both know.
fn lag(mine: &Snapshot, theirs: &Snapshot) -> f64 {
    mine.latency.zip(theirs.latency).map_or(0.0, |(own, there)| own - there)
}

fn close(one: f64, other: f64) -> bool {
    (one - other).abs() <= 0.02
}

/// Both are there for the same, and what a step of a playlist takes along is alike.
fn same_kind(own: &ToldKind, there: &ToldKind, age: Duration) -> bool {
    let (ToldKind::Item { carry: own, .. }, ToldKind::Item { carry, .. }) = (own, there) else {
        return own == there;
    };
    let sends = |carry: &crate::mirror::ToldCarry| {
        let mut busses: Vec<_> = carry.sends.iter().map(|(bus, _)| bus.clone()).collect();
        busses.sort();
        busses
    };
    let rate = |one: f64, other: f64| (one - other).abs() <= 0.2;
    alike(own.level, carry.level, same_level)
        && alike(own.pan, carry.pan, close)
        && alike(own.pan_by, carry.pan_by, close)
        && alike(own.speed.0, carry.speed.0, rate)
        && alike(own.speed.1, carry.speed.1, close)
        && alike(own.rate_by, carry.rate_by, rate)
        && sends(own) == sends(carry)
        && own.effects.is_like(&carry.effects, age, LATE)
}

fn aged(left: f64, stands: bool, age: Duration) -> f64 {
    if stands { left } else { (left - age.as_secs_f64()).max(0.0) }
}

impl Runner {
    /// Compares itself with what another runner was `age` ago, which does the same and tells it all it is done to
    /// ([`Runner::obey`]). It only judges when it has obeyed as much as `theirs` had told. What is found different in two
    /// calls in a row is set right, much at once; how far voices are apart in their files is told, unless it is too much
    /// for the ear.
    pub fn compare(&mut self, theirs: &Snapshot, age: Duration, now: Instant) -> Compared {
        let age = age.min(OLDEST);
        self.now = now;
        let theirs = theirs.clone().sane();
        if theirs.number != self.mirror.number {
            self.repairs.report = None;
            self.repairs.suspects.clear();
            self.repairs.far_lists.clear();
            self.still_follows(now);
            return Compared::default();
        }
        let mine = self.snapshot(now);
        let mut found = self.differences(&mine, &theirs, age);
        let lacks = self.lacking(&theirs, &mut found);
        let offsets = self.offsets(&mine, &theirs, age);
        self.agree_quietly(&theirs, age, now);
        self.keep_time(&theirs, &mine, age, now);
        let known = std::mem::take(&mut self.repairs.suspects);
        let before = std::mem::take(&mut self.repairs.far_lists);
        let far = far_lists(&mine, &theirs).into_iter().map(|cue| {
            let since = before.iter().find(|(list, _)| *list == cue).map_or(now, |(_, since)| *since);
            (cue, since)
        });
        self.repairs.far_lists = far.collect();
        // (Of short items and gaps each report finds others that differ.)
        let lists = &self.repairs.far_lists;
        let since = |differs: &Differs| {
            let same = known.iter().find(|(is, _)| is.is_same_matter(differs)).map(|(_, since)| *since);
            let list = lists.iter().find(|(list, _)| differs.list() == Some(*list)).map(|(_, since)| *since);
            same.into_iter().chain(list).min().unwrap_or(now)
        };
        let suspects: Vec<(Differs, Instant)> =
            found.into_iter().map(|differs| (differs.clone(), since(&differs))).collect();
        let (due, rest): (Vec<_>, Vec<_>) =
            suspects.into_iter().partition(|(_, since)| now.saturating_duration_since(*since) >= LASTS);
        self.repairs.take_report(theirs, now.checked_sub(age).unwrap_or(now));
        // What does not become the same whatever is done is left as it is, rather than begun anew for ever.
        let done = &mut self.repairs.done;
        done.retain(|(before, at)| {
            let since = now.saturating_duration_since(*at);
            let differs = |(differs, _): &(Differs, Instant)| before.is_same_try(differs);
            since < HELPED || (since < FUTILE && due.iter().chain(&rest).any(differs))
        });
        let (futile, due): (Vec<_>, Vec<_>) = due.into_iter().partition(|(differs, _)| {
            done.iter().filter(|(before, _)| before.is_same_try(differs)).count() >= TRIES
        });
        done.extend(due.iter().map(|(differs, _)| (differs.clone(), now)));
        let rest: Vec<_> = rest.into_iter().chain(futile).collect();
        let whole = due.len() >= MANY;
        let mut due: Vec<Differs> = due.into_iter().map(|(differs, _)| differs).collect();
        if whole {
            due.extend(rest.into_iter().map(|(differs, _)| differs));
        } else {
            self.repairs.suspects = rest;
        }
        let repairs = self.set_right(due, whole, age, now);
        self.follow(&offsets, now);
        Compared { judged: true, whole, repairs, offsets, lacks }
    }

    /// Becomes what another runner was `age` ago, whatever runs here: when it joins that one, or has come apart from it.
    /// What is told from then on ([`super::super::Told::number`] above [`Snapshot::number`]) is to be obeyed after it. A file
    /// that is not in memory is read, and its cue then starts where it has to be by that time. For a load that waits for
    /// its GO the files' lengths have to be known ([`Runner::set_file_lengths`]).
    pub fn take_over_state(&mut self, theirs: &Snapshot, age: Duration, now: Instant) -> Compared {
        let age = age.min(OLDEST);
        self.now = now;
        let theirs = theirs.clone().sane();
        self.mirror.number = theirs.number;
        self.mirror.late_exits.clear();
        self.repairs.suspects.clear();
        self.repairs.far_lists.clear();
        // The orders of starts to come go by the numbers of the starts.
        self.mirror.begun = theirs.begun.iter().copied().collect();
        self.mirror.orders.clear();
        self.drawn.clear();
        for order in &theirs.orders {
            if order.start > self.mirror.begun.get(&order.cue).copied().unwrap_or_default()
                && let Some(told) = self.order_of_told(order)
            {
                self.mirror.orders.insert((order.cue, order.start), told);
            }
        }
        self.agree_quietly(&theirs, age, now);
        let mine = self.snapshot(now);
        let mut found = self.differences(&mine, &theirs, age);
        let lacks = self.lacking(&theirs, &mut found);
        self.repairs.take_report(theirs, now.checked_sub(age).unwrap_or(now));
        let repairs = self.set_right(found, true, age, now);
        self.arm();
        Compared { judged: true, whole: true, repairs, offsets: Vec::new(), lacks }
    }

    /// What [`Runner::compare`] would find different now, in words.
    #[cfg(test)]
    pub(crate) fn unlike(&mut self, theirs: &Snapshot, age: Duration, now: Instant) -> Vec<String> {
        self.now = now;
        let theirs = theirs.clone().sane();
        let mine = self.snapshot(now);
        let mut found = self.differences(&mine, &theirs, age);
        self.lacking(&theirs, &mut found);
        found.iter().map(|differs| format!("{differs:?}")).collect()
    }

    /// All that was told up to `number` counts as done.
    #[cfg(test)]
    pub(crate) fn pass_over_told(&mut self, number: u64) {
        self.mirror.number = number;
    }

    /// No cue moves anything any more, though all goes on the way it was going; no move of effects keeps its number.
    #[cfg(test)]
    pub(crate) fn forget_fades(&mut self) {
        self.fading.clear();
        let now = self.now;
        for a in &mut self.active {
            let told = a.live_effects.told(now);
            let own = |id| if id == 0 { 0 } else { id + 1000 };
            a.live_effects.become_told(&a.chain, &told, own, (now, Duration::ZERO), false);
        }
    }

    #[cfg(test)]
    pub(crate) fn voice_of(&self, cue: CueId) -> Option<jq_engine::VoiceId> {
        self.active.iter().find(|a| a.cue == cue).map(|a| a.voice)
    }

    /// Waits (in real time) until the loader thread has read all files asked for, and takes them.
    #[cfg(test)]
    pub(crate) fn finish_loading(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.cache.is_loading() {
            assert!(Instant::now() < deadline, "a file asked for is never read");
            if self.cache.poll() {
                self.arm();
            } else {
                std::thread::sleep(Duration::from_micros(50));
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn awaits_files(&self) -> bool {
        !self.repairs.awaited.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn offsets_to(&mut self, theirs: &Snapshot, age: Duration, now: Instant) -> Vec<Offset> {
        self.now = now;
        self.offsets(&self.snapshot(now), &theirs.clone().sane(), age)
    }

    /// Something is still to be looked at again, or to be started ([`Runner::tend_repairs`]).
    pub(super) fn repairs_wait(&self) -> bool {
        !(self.repairs.suspects.is_empty() && self.repairs.awaited.is_empty())
    }

    /// Between two reports: forgets what was different only for a moment, and starts what has waited for its file.
    pub(super) fn tend_repairs(&mut self, now: Instant) {
        if self.repairs.alone {
            return self.tend_awaited(now);
        }
        self.repairs.awaited.retain(|awaited| now.saturating_duration_since(awaited.since) < GIVE_UP);
        let Some((theirs, at)) = self.repairs.report.take() else { return };
        // (Something was told since: the next report says what is right.)
        if theirs.number == self.mirror.number {
            let age = now.saturating_duration_since(at);
            if !self.repairs.suspects.is_empty() {
                let found = self.differences(&self.snapshot(now), &theirs, age);
                self.repairs
                    .suspects
                    .retain(|(differs, _)| found.iter().any(|is| is.is_same_matter(differs)));
            }
            let numbers = self.numbers(&theirs);
            let mut started = false;
            for i in (0..self.repairs.awaited.len()).rev() {
                let name = self.repairs.awaited[i].voice;
                let old = self.voice_there(name);
                match theirs.voice(name) {
                    // (What plays elsewhere goes on until it can play where it has to be.)
                    Some(voice) if old.is_none() || self.is_elsewhere(name, &theirs, age, now) => {
                        // (Dropped while nothing of it played.)
                        if old.is_none() {
                            self.take_order(name.0, &theirs);
                        }
                        started |= self.start_there(voice, old, age, now, &numbers);
                    }
                    _ => drop(self.repairs.awaited.remove(i)),
                }
            }
            if started {
                self.end_repairs(&theirs, age, now, &numbers);
            }
        }
        self.repairs.report = Some((theirs, at));
    }

    /// Nobody is followed from now on. What was not the same is left as it is, but a cue that was to be heard here as soon
    /// as its file is read still is.
    pub(super) fn follow_no_longer(&mut self) {
        (self.repairs.suspects, self.repairs.done) = (Vec::new(), Vec::new());
        self.repairs.far_lists.clear();
        self.repairs.alone = true;
        // (One that plays already, if elsewhere, plays on.)
        let mut awaited = std::mem::take(&mut self.repairs.awaited);
        awaited.retain(|awaited| self.voice_there(awaited.voice).is_none());
        self.repairs.awaited = awaited;
    }

    /// The voices still to be started when nobody was followed any more, by the last report; what cannot be is told.
    fn tend_awaited(&mut self, now: Instant) {
        let Some((theirs, at)) = self.repairs.report.take() else { return self.repairs.awaited.clear() };
        let age = now.saturating_duration_since(at);
        let numbers = self.numbers(&theirs);
        let voices: Vec<ToldVoice> =
            self.repairs.awaited.iter().filter_map(|awaited| theirs.voice(awaited.voice).cloned()).collect();
        for mut told in voices {
            let name = told.name;
            let Some(awaited) = self.repairs.awaited.iter().find(|awaited| awaited.voice == name) else {
                continue;
            };
            let late = now.saturating_duration_since(awaited.since) >= GIVE_UP;
            let (age, stands) = awaited.stands(&told, age, now);
            // (What stands has to be brought to where it was paused first.)
            let turned = std::mem::take(&mut told.paused) != stands || awaited.turned.is_some();
            told.paused = stands && !turned;
            if self.voice_there(name).is_none() {
                self.take_order(name.0, &theirs);
                if self.start_there(&told, None, age, now, &numbers) {
                    if stands && turned {
                        self.set_paused(Some(&[name.0]), true, now);
                    }
                    self.move_with(name, &theirs, age, now, &numbers);
                    continue;
                }
                if !late && !matches!(self.can_start(&told), Can::Never) {
                    continue;
                }
                if let Some(cue) = self.show.cue(name.0) {
                    self.notices.push(Notice::NotTakenOver { cue: CueName::of(&self.show, cue) });
                }
            }
            self.repairs.awaited.retain(|awaited| awaited.voice != name);
        }
        if !self.repairs.awaited.is_empty() {
            self.repairs.report = Some((theirs, at));
        }
    }

    /// The voice `name` was started by an older report: what moved it there does so here, if that still runs.
    fn move_with(
        &mut self,
        name: VoiceName,
        theirs: &Snapshot,
        age: Duration,
        now: Instant,
        numbers: &Numbers,
    ) {
        let Some(voice) = self.voice_there(name).map(|i| self.active[i].voice) else { return };
        for fade in theirs.fades.iter().filter(|fade| !fade.loaded) {
            let there = self.fading_there(fade, age, now, numbers);
            let own = self.fading.iter_mut().find(|own| (own.cue, own.go) == (fade.cue, fade.go));
            if let Some(own) = own {
                own.moves.extend(there.moves.into_iter().filter(|of| of.voice == voice));
                let is_its = |chain: &ChainMove| matches!(chain.of, ChainOf::Voice(of) if of == voice);
                own.chains.extend(there.chains.into_iter().filter(is_its));
            }
        }
        self.last_effect_move = self.last_effect_move.max(*numbers.last.borrow());
        self.sync_effects();
        self.sync_ducks(DuckWay::SMOOTH);
        self.arm();
    }

    /// The voice plays here as well, but elsewhere in its file.
    fn is_elsewhere(&self, name: VoiceName, theirs: &Snapshot, age: Duration, now: Instant) -> bool {
        self.differences(&self.snapshot(now), theirs, age).contains(&Differs::Elsewhere(name))
    }

    /// The order the playlist `cue` plays in there.
    fn take_order(&mut self, cue: CueId, theirs: &Snapshot) {
        let begun = self.mirror.begun.get(&cue).copied();
        let told = theirs.orders.iter().find(|order| order.cue == cue && begun == Some(order.start));
        if let Some(told) = told
            && let Some(order) = self.order_of_told(told)
        {
            match self.orders.get_mut(&cue).filter(|own| own.is_like(&order)) {
                Some(own) => own.take(told.from, &told.files),
                None => drop(self.orders.insert(cue, order)),
            }
        }
    }

    /// The voice of this name, unless it is just being cut off.
    pub(super) fn voice_there(&self, name: VoiceName) -> Option<usize> {
        self.active.iter().position(|a| a.name() == name && !a.is_cut_off())
    }

    /// The cues that cannot run here, which are taken out of `found`.
    fn lacking(&self, theirs: &Snapshot, found: &mut Vec<Differs>) -> Vec<CueId> {
        let mut lacks = Vec::new();
        found.retain(|differs| {
            let Differs::Missing(name) = differs else { return true };
            let there = theirs.voice(*name).is_some_and(|voice| !matches!(self.can_start(voice), Can::Never));
            if !there && !lacks.contains(&name.0) {
                lacks.push(name.0);
            }
            there
        });
        lacks
    }

    /// What nobody hears or sees goes by them without a word.
    fn agree_quietly(&mut self, theirs: &Snapshot, age: Duration, now: Instant) {
        if let Some(time) = theirs.time_of_day {
            self.follow_time_of_day(time + age.as_secs_f64(), now);
        }
        self.agree_timecode(&theirs.voices, age, now);
        let there = |cue: &CueId| self.show.cue(*cue).is_some();
        self.held = theirs.held.iter().copied().filter(there).collect();
        self.releases = theirs.releases.iter().copied().filter(there).collect();
        self.oops_faded = theirs.oops_faded.iter().copied().filter(there).collect();
        self.last_go_id = self.last_go_id.max(theirs.last_go);
        for root in &theirs.roots {
            if !self.roots.iter().any(|(go, ..)| *go == root.0) && self.roots.len() < super::ROOTS_KEPT {
                self.roots.push(*root);
            }
        }
        let until = |left: f64| now + secs(left).saturating_sub(age);
        self.panic_until = theirs.panic.map(until);
        self.oops_until = theirs.oops.map(|(go, left)| (go, until(left)));
    }

    /// How far a voice here and there are apart as they are heard, in seconds of the file, what is given out here being heard
    /// by `lag` seconds later than there; `None`: that cannot be told.
    fn apart(
        &self,
        a: &Active,
        mine: &ToldVoice,
        theirs: &ToldVoice,
        age: Duration,
        lag: f64,
    ) -> Option<f64> {
        let rounds = self.rounds(a);
        let age = if theirs.paused { Duration::ZERO } else { age };
        let again = a.again(theirs.at.pass, theirs.exits, theirs.cut_short);
        let on = age.as_secs_f64() * f64::from(theirs.rate.now(age)).clamp(0.01, 100.0);
        let there = rounds.on(theirs.at, on, again);
        let own = a.again(mine.at.pass, mine.exits, mine.cut_short);
        let left = |again: Again, from: Option<(usize, u32)>, to: Option<(usize, u32)>| match again {
            Again::Times(times) => {
                let gone = from.zip(to).map_or(0, |(from, to)| to.1.saturating_sub(from.1));
                Again::Times(times.saturating_sub(gone))
            }
            Again::Forever => again,
        };
        let ahead = rounds.ahead(&(mine.at, own), &(there, left(again, theirs.at.pass, there.pass)))?;
        let lag = if mine.paused { 0.0 } else { lag * f64::from(a.rate_now) };
        Some(ahead - lag)
    }

    /// Its timecode counts on through loops and is not where it is there, though the voice is in the same place.
    fn runs_apart(&self, a: &Active, mine: &ToldVoice, theirs: &ToldVoice, age: Duration, lag: f64) -> bool {
        let (Some(own), Some(there)) = (mine.runs, theirs.runs) else { return false };
        if !a.counts_on() {
            return false;
        }
        let Some(apart) = self.apart(a, mine, theirs, age, lag) else { return false };
        let age = if theirs.paused { Duration::ZERO } else { age };
        let on = age.as_secs_f64() * f64::from(theirs.rate.now(age)).clamp(0.01, 100.0);
        let lag = if mine.paused { 0.0 } else { lag * f64::from(a.rate_now) };
        (own - there - on - lag - apart).abs() > FAR
    }

    /// The voices that run on both, each by its place in `self.active`.
    fn both<'a>(
        &'a self,
        mine: &'a Snapshot,
        theirs: &'a Snapshot,
    ) -> impl Iterator<Item = (&'a Active, &'a ToldVoice, &'a ToldVoice)> {
        mine.voices.iter().filter_map(|voice| {
            let a = &self.active[self.voice_there(voice.name)?];
            let there = theirs.voice(voice.name)?;
            // An item that was taken out is called by the step after it. While it still plays there and that step already
            // plays here, they are two; it will be over there in a moment.
            let removed = |voice: &ToldVoice| voice.item.is_some_and(|item| item.removed);
            (removed(voice) || !removed(there)).then_some((a, voice, there))
        })
    }

    fn offsets(&self, mine: &Snapshot, theirs: &Snapshot, age: Duration) -> Vec<Offset> {
        let lag = lag(mine, theirs);
        let of = |(a, mine, theirs): (&Active, &ToldVoice, &ToldVoice)| {
            let plays = mine.elapsed.is_some() && theirs.elapsed.is_some() && a.has_place();
            if !plays || mine.paused != theirs.paused || mine.next.continues != theirs.next.continues {
                return None;
            }
            let apart = self.apart(a, mine, theirs, age, lag)?;
            let rests = |way: &ToldWay, age| way.left(age).is_zero();
            let rate = f64::from(mine.rate.to).max(0.01);
            let steady = rests(&mine.rate, Duration::ZERO)
                && rests(&theirs.rate, age)
                && (mine.rate.to - theirs.rate.to).abs() < 1e-4
                && !mine.paused;
            let (cue, step) = mine.name;
            Some(Offset { cue, step, secs: apart / rate, steady, paused: mine.paused })
        };
        self.both(mine, theirs).filter_map(of).collect()
    }

    pub(super) fn late(&self, mine: &Snapshot, theirs: &Snapshot, age: Duration) -> Late {
        let of = |offset: Offset| {
            let a = &self.active[self.voice_there((offset.cue, offset.step))?];
            let off = offset.secs.abs();
            (!a.triggers.is_empty() && (super::drift::FAR..=FAR).contains(&off)).then_some((a.go, off))
        };
        Late(self.offsets(mine, theirs, age).into_iter().filter_map(of).collect())
    }

    /// None of the files of cue `id` could be read here. (Each start has them tried again.)
    fn is_unreadable(&self, id: CueId) -> bool {
        let fails = |file: &String| self.cache.error(&self.media.resolve(file)).is_some();
        self.show.cue(id).is_some_and(|cue| cue.media_files().into_iter().all(fails))
    }

    /// All that is not as it was there `age` ago and as it has gone on since.
    fn differences(&self, mine: &Snapshot, theirs: &Snapshot, age: Duration) -> Vec<Differs> {
        let mut found = Vec::new();
        if !alike(mine.load, theirs.load, |one, other| (one.go, one.cue) == (other.go, other.cue)) {
            let there = theirs.load.is_none_or(|load| self.show.index_of(load.cue).is_some());
            found.extend(there.then_some(Differs::Load));
        }
        let cues = theirs.begun.iter().chain(&mine.begun).map(|(cue, _)| *cue);
        for cue in cues {
            let of =
                |told: &Snapshot| told.begun.iter().find(|(of, _)| *of == cue).map_or(0, |(_, begun)| *begun);
            let differs = Differs::Order(cue);
            // (Only an order that is drawn goes by which start it is for, and one file or none has no order. A playlist without
            // any that can be read starts over with each tick in a circle of cues without waits, where the two never count
            // alike. Once one can be, the next report finds it.)
            let kind = self.show.cue(cue).map(|cue| &cue.kind);
            let drawn = matches!(kind, Some(CueKind::Playlist(list)) if list.shuffle != Shuffle::Off && list.items.len() > 1);
            if drawn && of(mine) != of(theirs) && !found.contains(&differs) && !self.is_unreadable(cue) {
                found.push(differs);
            }
        }
        for order in &theirs.orders {
            let runs = mine.begun.contains(&(order.cue, order.start));
            let fits = runs && self.order_of_told(order).is_some();
            let is = |own: &&ToldOrder| (own.cue, own.start) == (order.cue, order.start);
            let same = mine.orders.iter().find(is).is_some_and(|own| {
                let from = own.from.max(order.from);
                let of = |order: &ToldOrder| order.files.get(from - order.from..).map(<[usize]>::to_vec);
                let (Some(own_files), Some(files)) = (of(own), of(order)) else { return false };
                (own.count, own.per_pass) == (order.count, order.per_pass)
                    && (files.is_empty() || !own_files.is_empty())
                    && own_files.iter().zip(&files).all(|(one, other)| one == other)
            });
            if fits && !same && !found.contains(&Differs::Order(order.cue)) {
                found.push(Differs::Order(order.cue));
            }
        }
        for voice in &mine.voices {
            if theirs.voice(voice.name).is_none() {
                found.push(Differs::Extra(voice.name));
            }
        }
        for own in &mine.busses {
            let Some(there) = theirs.busses.iter().find(|bus| bus.bus == own.bus) else { continue };
            if own.muted != there.muted || !own.way.is_like(&there.way, age, same_gain, LATE) {
                found.push(Differs::Fader(own.bus.clone()));
            }
            if !own.effects.is_like(&there.effects, age, LATE) {
                found.push(Differs::BusEffects(own.bus.clone()));
            }
        }
        for own in &mine.ducks {
            if !theirs.ducks.contains(own) {
                found.push(Differs::Duck(own.by));
            }
        }
        for duck in &theirs.ducks {
            let is_here = mine.ducks.iter().any(|own| own.by == duck.by);
            if !is_here && self.show.cue(duck.by).is_some_and(|cue| self.effect_on_others(cue).is_some()) {
                found.push(Differs::Duck(duck.by));
            }
        }
        let own = mine.ducks.iter().filter(|duck| theirs.ducks.contains(duck));
        if !own.eq(theirs.ducks.iter().filter(|duck| mine.ducks.contains(duck))) {
            found.push(Differs::DuckOrder);
        }
        for voice in &theirs.voices {
            if mine.voice(voice.name).is_none() {
                found.push(Differs::Missing(voice.name));
            }
        }
        for (a, own, there) in self.both(mine, theirs) {
            self.voice_differs(a, own, there, (age, lag(mine, theirs)), &mut found);
        }
        let late = self.late(mine, theirs, age);
        self.timers_differ(mine, theirs, (age, &late), &mut found);
        self.fades_differ(mine, theirs, (age, &late), &mut found);
        for id in self.show.stopwatches.iter().map(|watch| &watch.id) {
            let of = |told: &Snapshot| {
                let of = told.watches.iter().find(|(watch, ..)| watch == id);
                of.map_or((0.0, false), |(_, secs, runs)| (*secs, *runs))
            };
            let ((own, runs), (there, runs_there)) = (of(mine), of(theirs));
            let there = if runs_there { there + age.as_secs_f64() } else { there };
            if runs != runs_there || (own - there).abs() > LATE {
                found.push(Differs::Watch(id.clone()));
            }
        }
        if let Some(playhead) = theirs.playhead
            && Some(playhead) != mine.playhead
            && playhead.cue.is_none_or(|cue| {
                self.show.index_of(cue).is_some_and(|i| self.show.playable_from(i) == Some(i))
            })
        {
            found.push(Differs::Playhead);
        }
        let there = theirs.page.filter(|page| self.show.page(*page).is_some());
        if there.or(self.show.soundboard.first().map(|page| page.id)) != self.page() {
            found.push(Differs::Page);
        }
        found
    }

    fn voice_differs(
        &self,
        a: &Active,
        own: &ToldVoice,
        there: &ToldVoice,
        (age, lag): (Duration, f64),
        found: &mut Vec<Differs>,
    ) {
        let name = own.name;
        let file = |voice: &ToldVoice| voice.item.filter(|item| !item.removed).map(|item| item.file);
        let plays = own.elapsed.is_some() && there.elapsed.is_some();
        let rate = f64::from(a.rate_now).max(0.01);
        let in_place = || {
            self.apart(a, own, there, age, lag).map(|apart| (apart / rate).abs()).is_some_and(|apart| {
                // (What an edit has taken the file from cannot be started anew. It is only shifted, once it goes on.)
                let stays = || matches!(self.can_start(there), Can::Never);
                apart <= FAR && (!own.paused || apart <= FAR_PAUSED || stays())
            })
        };
        let elsewhere = own.paused != there.paused
            || (file(own) != file(there) && file(there).is_some())
            || (own.input != there.input && there.input.is_some())
            || !alike(own.range.as_ref(), there.range.as_ref(), ToldRange::is_like)
            || (own.exits, own.cut_short) != (there.exits, there.cut_short)
            || (plays && a.has_place() && !in_place())
            || self.runs_apart(a, own, there, age, lag);
        if elsewhere {
            return found.push(Differs::Elsewhere(name));
        }
        // (On a paused voice everything on its way stands.)
        let age = if there.paused { Duration::ZERO } else { age };
        let mut moved = Vec::new();
        let level = |one: f64, other: f64| same_level(one.max(SILENCE_DB), other.max(SILENCE_DB));
        let state = |voice: &ToldVoice| (voice.stopping, voice.ends, voice.excluded);
        if !own.gain.is_like(&there.gain, age, same_gain, LATE)
            || state(own) != state(there)
            || !alike(own.level, there.level, level)
        {
            moved.push(Differs::Level(name));
        }
        let value = |near: f32| move |one: f32, other: f32| (one - other).abs() <= near;
        if !own.pan.is_like(&there.pan, age, value(0.01), LATE)
            || own.pan_offset != there.pan_offset
            || !alike(own.pan_set, there.pan_set, close)
        {
            moved.push(Differs::Pan(name));
        }
        // Without a stretcher the pitch is not what it was to be, on either of them.
        let pitch = own.unstretched || own.pitch.is_like(&there.pitch, age, value(0.002), LATE);
        if a.plays_file()
            && (!own.rate.is_like(&there.rate, age, value(0.002), LATE)
                || !(pitch || there.unstretched)
                || (there.unstretched && !own.unstretched)
                // (The same number of stretchers is given out on both.)
                || (self.stretchers.is_some() && own.unstretched && !there.unstretched)
                || own.rate_offset != there.rate_offset
                || !alike(own.speed_set.0, there.speed_set.0, |one, other| (one - other).abs() <= 0.2)
                || !alike(own.speed_set.1, there.speed_set.1, close))
        {
            moved.push(Differs::Speed(name));
        }
        for bus in &a.busses {
            let own_level = send_gain(bus.level_db);
            let of = |voice: &ToldVoice| {
                let send = voice.sends.iter().find(|send| send.bus == bus.bus);
                let way = send.map_or_else(|| ToldWay::resting(own_level), |send| send.way.clone());
                (way, send.is_some_and(|send| send.level_db.is_some()))
            };
            let ((way, live), (way_there, live_there)) = (of(own), of(there));
            if live != live_there || !way.is_like(&way_there, age, same_gain, LATE) {
                moved.push(Differs::Send(name, bus.bus.clone()));
            }
        }
        // One that has room there may have none here.
        let dry = there.dry.iter().any(|which| !own.dry.contains(which))
            || (own.dry.iter().any(|which| !there.dry.contains(which))
                && self.reverb_budget().allows(self.reverbs_running() + 1));
        if dry || !own.effects.is_like(&there.effects, age, LATE) {
            moved.push(Differs::Effects(name));
        }
        // What stands is put where it has to be, and nobody hears it.
        if own.paused && !moved.is_empty() {
            return found.push(Differs::Elsewhere(name));
        }
        found.append(&mut moved);
        if own.next != there.next || own.go != there.go {
            found.push(Differs::Next(name));
        }
    }

    fn timers_differ(
        &self,
        mine: &Snapshot,
        theirs: &Snapshot,
        (age, late): (Duration, &Late),
        found: &mut Vec<Differs>,
    ) {
        let (names, there) = (timer_names(&mine.timers), timer_names(&theirs.timers));
        let same = same_timers(&mine.timers, &theirs.timers, age, late);
        let (over, new) = self.repairs.gone_on(&self.timers, &theirs.timers, (age, late), self.now);
        let left = |timer: &ToldTimer| aged(timer.left, timer.paused, age);
        let alike = |own: &ToldTimer, timer: &ToldTimer| {
            (own.go, own.paused) == (timer.go, timer.paused)
                && (own.left - left(timer)).abs() <= LATE + late.of(own.go)
                && same_kind(&own.kind, &timer.kind, age)
        };
        // Those that come round again and again are due on one of the two while they have just begun anew on the other.
        let mut own: Vec<usize> = (0..names.len()).filter(|i| same[*i].is_none()).collect();
        let mut turns = |name: &TimerName, timer: &ToldTimer| {
            let turned = own.iter().position(|i| {
                let (of, own) = (&names[*i], &mine.timers[*i]);
                (of.0, of.1, of.2) == (name.0, name.1, name.2)
                    && (own.go, own.paused) == (timer.go, timer.paused)
                    && left(timer).min(own.left) <= LATE + late.of(own.go)
            });
            turned.map(|i| own.remove(i)).is_some()
        };
        // (All of a name are set right at once.)
        let mut differs = |name: &TimerName| {
            let differs = Differs::Timer((name.0, name.1, name.2, 0));
            if !found.contains(&differs) {
                found.push(differs);
            }
        };
        for (told, (name, timer)) in there.iter().zip(&theirs.timers).enumerate() {
            if self.show.cue(timer.cue).is_none() {
                continue;
            }
            let is = same.iter().position(|of| *of == Some(told)).map(|i| &mine.timers[i]);
            // (One known to be over here says nothing of another that is left, or that would never last from one report
            // to the next.)
            let same = over[told] || is.map_or_else(|| turns(name, timer), |own| alike(own, timer));
            if !same {
                differs(name);
            }
        }
        own.into_iter().filter(|i| !new[*i]).for_each(|i| differs(&names[i]));
    }

    fn fades_differ(
        &self,
        mine: &Snapshot,
        theirs: &Snapshot,
        (age, late): (Duration, &Late),
        found: &mut Vec<Differs>,
    ) {
        let moves = |fade: &ToldFade| {
            let mut moves: Vec<String> = (fade.moves.iter())
                .filter(|m| !m.over)
                .map(|m| format!("{:?} {:?}", m.voice, m.what))
                .chain(fade.chains.iter().map(|(of, _)| format!("{of:?}")))
                .chain(fade.bus.iter().map(|bus| format!("{bus:?}")))
                .collect();
            moves.sort();
            moves
        };
        let left = |fade: &ToldFade, age: Duration| {
            let left = (secs(fade.duration).saturating_sub(secs(fade.elapsed))).as_secs_f64();
            aged(left, fade.paused, age)
        };
        // As good as over on one may be over on the other, also if it was paused just then and stays like that: brought
        // here, it would have nothing left to move.
        let ends =
            |fade: &ToldFade, age: Duration| !fade.loaded && left(fade, age) <= LATE + late.of(fade.go);
        for fade in &theirs.fades {
            if self.show.cue(fade.cue).is_none() {
                continue;
            }
            let own = mine.fades.iter().find(|own| own.cue == fade.cue);
            let same = own.map_or(ends(fade, age), |own| {
                (own.go, own.paused, own.loaded) == (fade.go, fade.paused, fade.loaded)
                    && (left(own, Duration::ZERO) - left(fade, age)).abs() <= LATE + late.of(own.go)
                    && (fade.loaded || moves(own) == moves(fade))
            });
            if !same {
                found.push(Differs::Fade(fade.cue));
            }
        }
        let gone = |own: &&ToldFade| !theirs.fades.iter().any(|fade| fade.cue == own.cue);
        let extra = mine.fades.iter().filter(gone).filter(|own| !ends(own, Duration::ZERO));
        found.extend(extra.map(|own| Differs::Fade(own.cue)));
        for group in &theirs.groups {
            let same = mine.groups.iter().any(|own| {
                (own.group, own.next, own.wait, own.go) == (group.group, group.next, group.wait, group.go)
            });
            let there = |cue| self.show.cue(cue).is_some();
            if !same && there(group.group) && there(group.next) {
                found.push(Differs::Group(group.group));
            }
        }
        let gone = mine.groups.iter().filter(|own| !theirs.groups.iter().any(|of| of.group == own.group));
        found.extend(gone.map(|own| Differs::Group(own.group)));
    }

    /// The playing order that was told, if it fits its list here.
    fn order_of_told(&self, told: &ToldOrder) -> Option<Order> {
        let Some(CueKind::Playlist(list)) = self.show.cue(told.cue).map(|cue| &cue.kind) else { return None };
        let mut order = Order::told(told.count, told.per_pass);
        if told.count != list.items.len() || !order.fits(list) {
            return None;
        }
        order.take(told.from, &told.files);
        Some(order)
    }

    fn numbers(&self, theirs: &Snapshot) -> Numbers {
        let mut known = Vec::new();
        for fade in &theirs.fades {
            let own = self.fading.iter().find(|own| (own.cue, own.go) == (fade.cue, fade.go));
            let Some(own) = own.map(|own| &own.chains) else { continue };
            let is = |here: &ChainMove, there: &ToldChain| match (&here.of, there) {
                (ChainOf::Voice(voice), ToldChain::Voice(name)) => {
                    self.voice_there(*name).is_some_and(|i| self.active[i].voice == *voice)
                }
                (ChainOf::Bus(bus), ToldChain::Bus(of)) => bus == of,
                _ => false,
            };
            // (A load moves what ran already by a number of its own.)
            for (of, there) in &fade.chains {
                known.extend(own.iter().find(|here| is(here, of)).map(|here| (*there, here.id)));
            }
            // What it moves is not here yet, or no longer.
            if let (Some((_, there)), Some(here)) = (fade.chains.first(), own.first()) {
                known.push((*there, here.id));
            }
        }
        Numbers { known: RefCell::new(known), last: RefCell::new(self.last_effect_move) }
    }

    /// Sets right what differs, one after the other in the order things depend on each other.
    fn set_right(
        &mut self,
        mut found: Vec<Differs>,
        whole: bool,
        age: Duration,
        now: Instant,
    ) -> Vec<Repair> {
        if found.is_empty() {
            return Vec::new();
        }
        let Some((theirs, at)) = self.repairs.report.take() else { return Vec::new() };
        self.flush_busses();
        let numbers = self.numbers(&theirs);
        let mut repairs = Vec::new();
        if found.contains(&Differs::Load) {
            self.take_load(&theirs, now);
            repairs.push(Repair { cue: theirs.load.map(|load| load.cue), what: Repaired::Load });
            // It has started what it holds.
            let after = self.differences(&self.snapshot(now), &theirs, age);
            found.retain(|differs| after.contains(differs));
            if whole {
                found = after;
            }
        }
        for differs in found {
            let (cue, what, done) = self.set_one_right(&differs, &theirs, age, now, &numbers);
            let repair = Repair { cue, what };
            if done && !repairs.contains(&repair) {
                repairs.push(repair);
            }
        }
        self.end_repairs(&theirs, age, now, &numbers);
        self.repairs.report = Some((theirs, at));
        repairs
    }

    /// Sets `differs` right: of which cue, what that was, and whether it is done.
    fn set_one_right(
        &mut self,
        differs: &Differs,
        theirs: &Snapshot,
        age: Duration,
        now: Instant,
        numbers: &Numbers,
    ) -> (Option<CueId>, Repaired, bool) {
        let voice = |name: &VoiceName| theirs.voice(*name);
        match differs {
            Differs::Load => (None, Repaired::Load, false),
            Differs::Order(cue) => {
                match theirs.begun.iter().find(|(of, _)| of == cue) {
                    Some((_, begun)) => drop(self.mirror.begun.insert(*cue, *begun)),
                    None => drop(self.mirror.begun.remove(cue)),
                }
                self.take_order(*cue, theirs);
                (Some(*cue), Repaired::Next, true)
            }
            Differs::Extra(name) => {
                self.cut(*name);
                (Some(name.0), Repaired::Stopped, true)
            }
            Differs::Fader(id) => {
                if let Some(bus) = theirs.busses.iter().find(|bus| bus.bus == *id) {
                    self.set_fader(bus, age);
                }
                (None, Repaired::Bus, true)
            }
            Differs::BusEffects(id) => {
                self.take_effects(&ToldChain::Bus(id.clone()), theirs, age, now, numbers);
                (None, Repaired::Effects, true)
            }
            Differs::Duck(cue) => {
                self.end_ducks_of(|duck| duck.by == *cue);
                if let Some(duck) = theirs.ducks.iter().find(|duck| duck.by == *cue)
                    && let Some(own) = self.show.cue(*cue)
                    && let Some(effect) = self.effect_on_others(own)
                    && let Some(lowers) = self.lowering(&effect)
                {
                    let reach = Reach::of(&self.show, own, effect.scope);
                    self.ducks.start(reach, lowers, duck.go, duck.held, now, true);
                }
                self.order_ducks(theirs);
                (Some(*cue), Repaired::Ducking, true)
            }
            Differs::DuckOrder => {
                self.order_ducks(theirs);
                (None, Repaired::Ducking, true)
            }
            Differs::Missing(name) => {
                self.take_order(name.0, theirs);
                let done = voice(name).is_some_and(|voice| self.start_there(voice, None, age, now, numbers));
                (Some(name.0), Repaired::Started, done)
            }
            Differs::Elsewhere(name) => {
                let there = self.voice_there(*name);
                let done = voice(name).is_some_and(|voice| self.start_there(voice, there, age, now, numbers));
                (Some(name.0), Repaired::Moved, done)
            }
            Differs::Level(name) => {
                voice(name).into_iter().for_each(|voice| self.set_level(voice, age, now));
                (Some(name.0), Repaired::Level, true)
            }
            Differs::Pan(name) => {
                voice(name).into_iter().for_each(|voice| self.set_pan(voice, age));
                (Some(name.0), Repaired::Pan, true)
            }
            Differs::Speed(name) => {
                voice(name).into_iter().for_each(|voice| self.set_speed(voice, age));
                (Some(name.0), Repaired::Speed, true)
            }
            Differs::Send(name, bus) => {
                voice(name).into_iter().for_each(|voice| self.set_send(voice, bus, age));
                (Some(name.0), Repaired::Sends, true)
            }
            Differs::Effects(name) => {
                self.take_effects(&ToldChain::Voice(*name), theirs, age, now, numbers);
                (Some(name.0), Repaired::Effects, true)
            }
            Differs::Next(name) => {
                if let (Some(told), Some(i)) = (voice(name), self.voice_there(*name)) {
                    self.active[i].take_next(told);
                }
                (Some(name.0), Repaired::Next, true)
            }
            Differs::Timer(name) => {
                if name.2.is_ok() {
                    // (Dropped while nothing of it played.)
                    self.take_order(name.0, theirs);
                }
                self.set_timers(*name, theirs, age, now, numbers);
                (Some(name.0), Repaired::Next, true)
            }
            Differs::Fade(cue) => {
                self.fading.retain(|fading| fading.cue != *cue);
                if let Some(fade) = theirs.fades.iter().find(|fade| fade.cue == *cue) {
                    let fading = self.fading_there(fade, age, now, numbers);
                    self.fading.push(fading);
                    if !fade.loaded {
                        // The effects may be where they have to be, but no longer moved by it: it would be over at once.
                        fade.chains
                            .iter()
                            .for_each(|(of, _)| self.take_effects(of, theirs, age, now, numbers));
                    }
                }
                (Some(*cue), Repaired::Fade, true)
            }
            Differs::Group(cue) => {
                self.group_follows.retain(|follow| follow.group != *cue);
                if let Some(told) = theirs.groups.iter().find(|group| group.group == *cue) {
                    let last = now.checked_sub(secs(told.since) + age).unwrap_or(now);
                    let next = Next { cue: told.next, wait: secs(told.wait) };
                    self.group_follows.push(GroupFollow { group: *cue, next, go: told.go, last });
                }
                (Some(*cue), Repaired::Next, true)
            }
            Differs::Watch(id) => {
                let told = theirs.watches.iter().find(|(watch, ..)| watch == id);
                let (time, runs) = told.map_or((0.0, false), |(_, time, runs)| (*time, *runs));
                let total = secs(time) + if runs { age } else { Duration::ZERO };
                self.stopwatches.insert(id.clone(), Watch { since: runs.then_some(now), total });
                (None, Repaired::Stopwatch, true)
            }
            Differs::Playhead => {
                if let Some(playhead) = theirs.playhead {
                    self.take_playhead(playhead);
                }
                (None, Repaired::Playhead, true)
            }
            Differs::Page => {
                let first = self.show.soundboard.first().map(|page| page.id);
                let page = theirs.page.filter(|page| self.show.page(*page).is_some());
                if let Some(page) = page.or(first) {
                    self.turn_page(page, now);
                }
                (None, Repaired::Page, true)
            }
        }
    }

    /// The effects of a chain become what they are there.
    fn take_effects(
        &mut self,
        of: &ToldChain,
        theirs: &Snapshot,
        age: Duration,
        now: Instant,
        numbers: &Numbers,
    ) {
        let number = |there| numbers.of(there);
        match of {
            ToldChain::Voice(name) => {
                if let (Some(told), Some(i)) = (theirs.voice(*name), self.voice_there(*name)) {
                    let a = &mut self.active[i];
                    a.live_effects.become_told(&a.chain, &told.effects, number, (now, age), told.paused);
                    a.dry = dry_there(&a.live_effects, told);
                }
            }
            ToldChain::Bus(id) => {
                let told = theirs.busses.iter().find(|bus| bus.bus == *id);
                if let (Some(told), Some(bus)) = (told, self.show.bus(id)) {
                    let live = self.faders.effects_mut(id);
                    live.become_told(&bus.effects, &told.effects, number, (now, age), false);
                }
            }
        }
    }

    /// After voices were started and busses set: what moves them knows them again, and the engine is told the rest.
    fn end_repairs(&mut self, theirs: &Snapshot, age: Duration, now: Instant, numbers: &Numbers) {
        self.flush_busses();
        for fade in &theirs.fades {
            let Some(i) = self.fading.iter().position(|own| (own.cue, own.go) == (fade.cue, fade.go)) else {
                continue;
            };
            if fade.loaded || self.fading[i].paused_at.is_some() != fade.paused {
                continue;
            }
            let there = self.fading_there(fade, age, now, numbers);
            let own = &mut self.fading[i];
            (own.moves, own.bus, own.chains) = (there.moves, there.bus, there.chains);
        }
        self.last_effect_move = self.last_effect_move.max(*numbers.last.borrow());
        // Listed as they are there.
        let place = |a: &Active| theirs.voices.iter().position(|voice| voice.name == a.name());
        self.active.sort_by_key(|a| place(a).unwrap_or(usize::MAX));
        self.sync_effects();
        self.sync_ducks(DuckWay::SMOOTH);
        self.arm();
    }

    /// Takes on the load that waits there, or lets go of the one here.
    fn take_load(&mut self, theirs: &Snapshot, now: Instant) {
        self.drop_load();
        let Some(load) = theirs.load else { return };
        let mut choices = Vec::new();
        for order in &theirs.orders {
            let begun = theirs.begun.contains(&(order.cue, order.start));
            if begun && let Some(told) = self.order_of_told(order) {
                self.mirror.orders.insert((order.cue, order.start), told);
            }
        }
        choices.extend(theirs.begun.iter().map(|(cue, begun)| Choice::Begun(*cue, *begun)));
        self.mirror.call = Some(Call::Obeys { choices, go: Some(load.go), missed: None });
        let last_go = self.last_go_id;
        let notices = self.notices.len();
        let loaded = self.load_at(load.cue, load.secs, false, now);
        if !loaded {
            // (What it holds comes voice by voice.)
            self.notices.truncate(notices);
        }
        self.mirror.call = None;
        self.last_go_id = self.last_go_id.max(last_go);
        self.mirror.begun = theirs.begun.iter().copied().collect();
        let begun = &self.mirror.begun;
        self.mirror.orders.retain(|(cue, start), _| *start > begun.get(cue).copied().unwrap_or_default());
    }

    fn order_ducks(&mut self, theirs: &Snapshot) {
        let order: Vec<CueId> = theirs.ducks.iter().map(|duck| duck.by).collect();
        self.ducks.order_as(&order);
    }

    /// Ends the voice with the engine's short blend, and nothing follows it.
    fn cut(&mut self, name: VoiceName) {
        let Some(i) = self.voice_there(name) else { return };
        let a = self.active.remove(i);
        self.send(|e| e.stop(a.voice));
    }

    fn most_gain(&self) -> f32 {
        db_to_gain(self.show.level_limits.max_db as f32)
    }

    fn set_fader(&mut self, told: &ToldBus, age: Duration) {
        let level = told.level_db.filter(|level| super::busses::is_level(*level, false));
        let left = told.way.left(age);
        let time = (!left.is_zero()).then(|| (left.max(PARAM_SMOOTHING), told.way.curve.curve()));
        // Silent as yet, it is where it has to be at once.
        let sounds = self
            .slots
            .slot_of(&told.bus)
            .is_some_and(|slot| self.active.iter().chain(&self.tails).any(|a| a.uses_slot(slot, self.now)));
        let limits = self.show.level_limits.of_busses();
        let max = db_to_gain(limits.max_db as f32);
        let from = Some(told.way.now(age)).filter(|gain| time.is_some() && gain.is_finite());
        let from = from.map(|gain| gain.clamp(0.0, max));
        let way = faders::Move { time, from, smooth: sounds, held: told.way.held, ..faders::Move::default() };
        self.faders.set(&told.bus, level, way);
        if self.faders.get(&told.bus).muted != told.muted {
            self.faders.set_muted(&told.bus, told.muted);
        }
        self.flush_busses();
    }

    fn set_level(&mut self, told: &ToldVoice, age: Duration, now: Instant) {
        let Some(i) = self.voice_there(told.name) else { return };
        let (voice, trim) = (self.active[i].voice, db_to_gain(self.active[i].trim_db as f32));
        let left = told.gain.left(age).max(PARAM_SMOOTHING);
        let to = sane_gain(told.gain.to, self.most_gain()) / trim;
        let curve = told.gain.curve.curve();
        self.take_over(voice, Held::Gain);
        self.send(|e| {
            e.ramp(voice, to, left, curve, told.ends)?;
            if told.gain.held { e.hold_fade(voice, true) } else { Ok(()) }
        });
        self.active[i].take_level(told, age, now);
    }

    fn set_pan(&mut self, told: &ToldVoice, age: Duration) {
        let Some(i) = self.voice_there(told.name) else { return };
        let voice = self.active[i].voice;
        let (left, curve) = (told.pan.left(age).max(PARAM_SMOOTHING), told.pan.curve.curve());
        self.take_over(voice, Held::Pan);
        self.send(|e| {
            e.pan_to(voice, told.pan.to, left, curve)?;
            if told.pan.held { e.hold_pan(voice, true) } else { Ok(()) }
        });
        self.active[i].take_pan(told);
    }

    fn set_speed(&mut self, told: &ToldVoice, age: Duration) {
        let Some(i) = self.voice_there(told.name) else { return };
        let voice = self.active[i].voice;
        let left = told.rate.left(age).max(told.pitch.left(age)).max(PARAM_SMOOTHING);
        let (rate, pitch) = (sane_speed(told.rate.to), told.pitch_to());
        let curve = told.rate.curve.curve();
        self.take_over(voice, Held::Speed);
        self.send(|e| {
            e.speed_to(voice, rate, pitch, left, curve)?;
            if told.rate.held { e.hold_speed(voice, true) } else { Ok(()) }
        });
        let a = &mut self.active[i];
        a.take_speed(told);
        a.speed_moved = true;
        if pitch != rate {
            (a.stretched, a.unstretched) = (true, false);
        }
    }

    fn set_send(&mut self, told: &ToldVoice, bus: &str, age: Duration) {
        let Some(i) = self.voice_there(told.name) else { return };
        let voice = self.active[i].voice;
        let Some(own) = self.active[i].busses.iter().find(|send| send.bus == bus).cloned() else { return };
        let Some(slot) = self.slots.slot_of(bus) else { return };
        let send = told.sends.iter().find(|send| send.bus == bus);
        let way = send.map_or_else(|| ToldWay::resting(send_gain(own.level_db)), |send| send.way.clone());
        let to = sane_gain(way.to, send_gain(f64::INFINITY));
        self.move_send(voice, slot, to, way.left(age), way.curve.curve());
        if way.held {
            self.tell_send(voice, slot, SendTold::Hold(true));
        }
        let now = self.now;
        let a = &mut self.active[i];
        for of in &mut a.send_ways {
            if let (true, Way::Moves(left)) = (of.slot == slot, &mut of.way) {
                left.hold(way.held, now);
            }
        }
        a.live_sends.retain(|live| live.own.bus != bus);
        if let Some(level_db) = send.and_then(|send| send.level_db) {
            a.set_live_send(LiveSend { own, level_db: sane_level(level_db), gain: to });
        }
    }

    /// All timers of this name, whichever of several: one for the other they could take each other's place.
    fn set_timers(
        &mut self,
        (cue, owner, kind, _): TimerName,
        theirs: &Snapshot,
        age: Duration,
        now: Instant,
        numbers: &Numbers,
    ) {
        let is = |name: &TimerName| (name.0, name.1, name.2) == (cue, owner, kind);
        let mine = self.snapshot(now);
        let late = self.late(&mine, theirs, age);
        let same = same_timers(&mine.timers, &theirs.timers, age, &late);
        let (over, new) = self.repairs.gone_on(&self.timers, &theirs.timers, (age, &late), now);
        // (What has come of a wait that is over stays, and so does what is the same as one, as that comes round by itself.)
        let names = timer_names(&mine.timers);
        let stays = |i: usize| !is(&names[i]) || same[i].map_or(new[i], |told| over[told]);
        let mut stay = (0..names.len()).map(stays);
        self.timers.retain(|_| stay.next().unwrap_or(true));
        for (i, (name, told)) in timer_names(&theirs.timers).iter().zip(&theirs.timers).enumerate() {
            if is(name) && !over[i] {
                self.set_timer(told, age, now, numbers);
            }
        }
    }

    fn set_timer(&mut self, told: &ToldTimer, age: Duration, now: Instant, numbers: &Numbers) {
        let left = secs(told.left).saturating_sub(if told.paused { Duration::ZERO } else { age });
        let kind = match &told.kind {
            ToldKind::Follow => TimerKind::Follow,
            ToldKind::Trigger => TimerKind::Trigger,
            ToldKind::Fire { direct, from, followed } => TimerKind::Fire {
                direct: *direct,
                followed: *followed,
                from: from.map(|(secs, fade, fade_in)| StartFrom { secs, fade, fade_in }),
            },
            ToldKind::Item { step, carry } => {
                let cue = self.show.cue(told.cue);
                let saved = cue.and_then(|cue| cue.kind.effects()).unwrap_or_default();
                let mut effects = LiveEffects::default();
                effects.become_told(saved, &carry.effects, |there| numbers.of(there), (now, age), false);
                let busses = cue.and_then(|cue| cue.kind.busses()).unwrap_or_default();
                let busses = self.show.heard_sends(busses);
                let sends = busses.into_iter().filter_map(|own| {
                    let (_, level_db) = carry.sends.iter().find(|(bus, _)| *bus == own.bus)?;
                    let level_db = sane_level(*level_db);
                    Some(LiveSend { own, level_db, gain: send_gain(level_db) })
                });
                let kept = Kept { sends: sends.collect(), effects: effects.carried(now) };
                let number = |value: Option<f64>| value.filter(|value| value.is_finite());
                TimerKind::Item {
                    step: *step,
                    carry: Carry {
                        level: carry.level.map(sane_level),
                        pan: number(carry.pan).map(|pan| pan.clamp(-1.0, 1.0)),
                        pan_by: number(carry.pan_by),
                        speed: sane_speed_set(carry.speed),
                        rate_by: number(carry.rate_by),
                        kept,
                    },
                }
            }
        };
        let mut timer = Timer::new(now + left, told.cue, kind, told.owner, told.go);
        timer.paused = told.paused.then_some(left);
        self.timers.push(timer);
    }

    /// The running cue that moves something or waits as it is there, with what of it is here.
    fn fading_there(&self, told: &ToldFade, age: Duration, now: Instant, numbers: &Numbers) -> Fading {
        let id = |name: VoiceName| self.voice_there(name).map(|i| self.active[i].voice);
        let moves = told.moves.iter().filter_map(|of| {
            let ramp = match &of.what {
                ToldRamp::Gain => Held::Gain,
                ToldRamp::Pan => Held::Pan,
                ToldRamp::Speed => Held::Speed,
                ToldRamp::Send(bus) => Held::Send(self.slots.slot_of(bus)?),
            };
            Some(Move { voice: id(of.voice)?, ramp, over: of.over })
        });
        let bus = told.bus.as_ref().map(|(bus, moves)| {
            let last = if told.loaded { 0 } else { self.faders.get(bus).last.id };
            let id = (*moves || told.loaded).then_some(last);
            BusMove { bus: bus.clone(), id, loaded: told.loaded }
        });
        let chains = told.chains.iter().filter_map(|(of, number)| {
            let of = match of {
                ToldChain::Voice(name) => ChainOf::Voice(id(*name)?),
                ToldChain::Bus(bus) => ChainOf::Bus(bus.clone()),
            };
            Some(ChainMove { of, id: numbers.of(*number), loaded: told.loaded })
        });
        let gone = secs(told.elapsed) + if told.paused { Duration::ZERO } else { age };
        Fading {
            cue: told.cue,
            started: now.checked_sub(gone).unwrap_or(now),
            duration: secs(told.duration),
            paused_at: told.paused.then_some(now),
            moves: moves.collect(),
            bus,
            chains: chains.collect(),
            go: told.go,
        }
    }

    /// Whether this voice can be started here, and with which file.
    pub(super) fn can_start(&self, told: &ToldVoice) -> Can {
        let Some(cue) = self.show.cue(told.name.0) else { return Can::Never };
        if matches!(cue.kind, CueKind::Live(_) | CueKind::Timecode(_)) && told.name.1.is_none() {
            return Can::Start(Ready { path: PathBuf::new(), file: None });
        }
        let Some(file) = file_there(cue, told) else { return Can::Never };
        if self.active.len() + self.tails.len() >= self.engine.config().max_voices {
            return Can::Never;
        }
        let path = self.media.resolve(file);
        if self.importing.contains(&path) {
            return Can::Wait;
        }
        // Another file has come into the cue since: what plays there cannot be played here.
        let end = |file: &Arc<AudioBuffer>| {
            let parts = match &cue.kind {
                CueKind::Sound(sound) => parts::cue_buffer(sound, file.clone()),
                _ => file.clone(),
            };
            parts.frames() as f64 / f64::from(self.engine.config().sample_rate)
        };
        match self.cache.buffer(&path) {
            Some(file) if told.range.as_ref().is_some_and(|range| range.end > end(file) + 0.05) => Can::Never,
            Some(file) => Can::Start(Ready { file: Some(file.clone()), path }),
            None if self.cache.settled_error(&path).is_some() => Can::Never,
            None => Can::Wait,
        }
    }

    /// Has the file of a voice read that is to start as soon as it is there.
    fn await_file(&mut self, told: &ToldVoice, age: Duration, now: Instant) {
        let Some(cue) = self.show.cue(told.name.0) else { return };
        let files = cue.media_files();
        let Some(file) = files.get(told.item.map_or(0, |item| item.file)) else { return };
        let path = self.media.resolve(file);
        let known = self.repairs.awaited.iter().find(|awaited| awaited.voice == told.name);
        let (since, turned) = known.map_or((now, None), |awaited| (awaited.since, awaited.turned));
        let frame = self.frame_at((told.at.secs + age.as_secs_f64()).max(0.0));
        self.repairs.awaited.retain(|awaited| awaited.voice != told.name);
        self.repairs.awaited.push(Awaited { voice: told.name, go: told.go, path, frame, since, turned });
        if known_new(since, now) {
            self.arm();
        }
    }

    /// Starts a voice where it is there by now, in place of `old` if that is given; whether it plays. If its file is not in
    /// memory, that is read first ([`Runner::tend_repairs`]).
    fn start_there(
        &mut self,
        told: &ToldVoice,
        old: Option<usize>,
        age: Duration,
        now: Instant,
        numbers: &Numbers,
    ) -> bool {
        let ready = match self.can_start(told) {
            Can::Start(ready) => ready,
            Can::Wait => {
                self.await_file(told, age, now);
                return false;
            }
            Can::Never => return old.is_some_and(|old| self.jump_there(old, told, age, now)),
        };
        let Some(cue) = self.show.cue(told.name.0).cloned() else { return false };
        let sound = Self::sound_there(&cue, told);
        // Where it is to start has to be read, or it would come later still.
        if let (Some((sound, _)), Some(file)) = (&sound, &ready.file) {
            let gone = if told.paused { Duration::ZERO } else { age };
            let buffer = parts::cue_buffer(sound, file.clone());
            let a_second = f64::from(self.engine.config().sample_rate);
            let frame = frames_of(told.at.secs, a_second) + self.engine.frames(gone) as usize;
            let known = self.repairs.awaited.iter().find(|awaited| awaited.voice == told.name);
            let waits = known.is_none_or(|awaited| now.saturating_duration_since(awaited.since) < READ_WAIT);
            if waits && !ready_at(&buffer, frame) {
                self.await_file(told, age, now);
                return false;
            }
        }
        self.repairs.awaited.retain(|awaited| awaited.voice != told.name);
        let mut told = Cow::Borrowed(told);
        if let Some(old) = old {
            if let Some(cursor) = self.told_further(old, &told, age, now) {
                told.to_mut().triggers.cursor = Some(cursor);
            }
            let a = self.active.remove(old);
            self.send(|e| e.stop(a.voice));
        }
        self.start_ready(&told, &cue, sound, ready, age, now, numbers)
    }

    /// How far `self.active[old]` has told its triggers, if it is only a little ahead of where it is there: what those have
    /// started here is not to start again.
    fn told_further(&self, old: usize, told: &ToldVoice, age: Duration, now: Instant) -> Option<ToldCursor> {
        let a = &self.active[old];
        let own = self.told_voice(a, now);
        let (cursor, there) = (own.triggers.cursor?, told.triggers.cursor?);
        let ahead = self.apart(a, &own, told, age, 0.0)?;
        let same = (a.go, &own.triggers.list) == (told.go, &told.triggers.list) && own.exits == told.exits;
        (same && cursor > there && (0.0..=A_LITTLE).contains(&ahead)).then_some(cursor)
    }

    /// Starts a voice that ended here (`told`: as it was then) in the same place, without waiting: a file that is no longer
    /// in memory is read on the spot, as with a GO. Gives the new voice.
    pub(super) fn resume_voice(&mut self, told: &ToldVoice, now: Instant) -> Option<VoiceId> {
        let cue = self.show.cue(told.name.0).cloned()?;
        if matches!(self.can_start(told), Can::Wait) {
            let path = self.media.resolve(file_there(&cue, told)?);
            if self.importing.contains(&path) || self.cache.get_now(&path).is_err() {
                return None;
            }
        }
        let Can::Start(ready) = self.can_start(told) else { return None };
        let numbers = Numbers { known: RefCell::default(), last: RefCell::new(self.last_effect_move) };
        let sound = Self::sound_there(&cue, told);
        let started = self.start_ready(told, &cue, sound, ready, Duration::ZERO, now, &numbers);
        self.last_effect_move = self.last_effect_move.max(*numbers.last.borrow());
        self.active.last().filter(|_| started).map(|a| a.voice)
    }

    /// What a voice of `cue` plays there, as it was when it started; of a playlist with the item and how many there are.
    fn sound_there(cue: &Cue, told: &ToldVoice) -> Option<SoundThere> {
        let mut sound = match &cue.kind {
            CueKind::Sound(sound) => Some((sound.clone(), None)),
            CueKind::Playlist(list) => told
                .item
                .zip(told.name.1)
                .and_then(|(item, step)| Some((item_sound(list, step, item.file)?, item)))
                .map(|(sound, item)| (sound, Some((item.file, list.items.len())))),
            _ => None,
        };
        // As it was when it started there.
        if let (Some((sound, _)), Some(range)) = (&mut sound, &told.range) {
            (sound.start, sound.end, sound.fade_out) = (range.start, Some(range.end), range.fade_out);
            (sound.loop_mode, sound.loop_gap) = (range.repeat, range.gap);
            sound.vamps = range.vamps.iter().map(|&(start, end)| Vamp { start, end }).collect();
            sound.marks.retain(Mark::is_jump);
            sound.marks.extend(told.triggers.list.iter().map(VoiceTrigger::mark));
        }
        sound
    }

    /// Has voice `i` jump to where it is there by now, as it cannot be started anew: an edit has taken the file from its cue
    /// while that still plays. Only if the place is all that differs, and lies outside of loops, whose passes a jump does not
    /// set, and if nothing lies on a way back that its triggers would start again.
    fn jump_there(&mut self, i: usize, told: &ToldVoice, age: Duration, now: Instant) -> bool {
        let a = &self.active[i];
        let own = self.told_voice(a, now);
        let gone = if told.paused { Duration::ZERO } else { age };
        let again = a.again(told.at.pass, told.exits, told.cut_short);
        let on = gone.as_secs_f64() * f64::from(told.rate.now(gone)).clamp(0.01, 100.0);
        let to = self.rounds(a).on(told.at, on, again);
        let item = |voice: &ToldVoice| voice.item.map(|item| item.file);
        let same = a.plays_file()
            && (own.go, own.paused, own.exits, own.cut_short)
                == (told.go, told.paused, told.exits, told.cut_short)
            && item(&own) == item(told)
            && alike(own.range.as_ref(), told.range.as_ref(), ToldRange::is_like);
        let starts_again = a.triggers.iter().any(|trigger| (to.secs..=own.at.secs).contains(&trigger.at));
        let (true, None, None, false, Some(elapsed)) = (same, to.pass, to.gap, starts_again, told.elapsed)
        else {
            return false;
        };
        let elapsed = elapsed + gone.as_secs_f64();
        let place = Place { voice: told.name, secs: to.secs, back: false, elapsed };
        let (voice, frame) = (a.voice, self.frame_at(to.secs));
        let crossfade = self.engine.frames(SHIFT_CROSSFADE);
        self.seek_voices(&[(voice, frame, Some(place))], now, crossfade);
        true
    }

    /// [`Runner::start_there`], with its file at hand.
    #[allow(clippy::too_many_arguments)]
    fn start_ready(
        &mut self,
        told: &ToldVoice,
        cue: &Cue,
        sound: Option<SoundThere>,
        ready: Ready,
        age: Duration,
        now: Instant,
        numbers: &Numbers,
    ) -> bool {
        let rate = self.engine.config().sample_rate;
        let stands = told.paused;
        // What still waited for its moment there does so here, if the engine has told its frames already (else it begins at
        // once).
        let waited = secs(told.begins.unwrap_or(0.0));
        let gone = if stands { Duration::ZERO } else { age.saturating_sub(waited) };
        let begins = now + waited.saturating_sub(age);
        let begin = (begins > now && !stands).then(|| self.clock.frame_at(begins, rate)).flatten();
        let begin = begin.map(|frame| Begin { frame, at: begins });
        // On an engine of its own first, as in a fast-forward, where it is put where it has to be.
        let lead = told.next.near_end.map(|(_, lead)| secs(lead).as_secs_f64());
        self.forward = Some(Box::new(VirtualEngine::new(rate, now)));
        let before = self.active.len();
        let (id, name, kept) = (cue.id, CueName::of(&self.show, cue), Kept::default());
        let started = match (&cue.kind, &sound) {
            (CueKind::Live(live), _) => {
                let mut live = live.clone();
                if let Some(input) = &told.input {
                    live.input.clone_from(input);
                }
                self.start_live(id, &live, told.go, lead, None).is_ok_and(|started| started)
            }
            (CueKind::Timecode(timecode), _) => {
                self.start_timecode(id, timecode, told.go, lead, None).is_ok_and(|started| started)
            }
            (_, Some((sound, _))) => {
                let speed = SpeedSet::default();
                self.start_sound(id, sound, &name, None, speed, &kept, told.go, lead, None, None).is_ok()
            }
            _ => false,
        };
        let virtual_engine = self.forward.take();
        let (true, Some(mut virtual_engine)) = (started && self.active.len() > before, virtual_engine) else {
            self.active.truncate(before);
            return false;
        };
        let Some(mut a) = self.active.pop() else { return false };
        if let (Some((_, Some((file, count)))), Some(step)) = (&sound, told.name.1) {
            a.item = Some(Item { step, file: *file, count: *count, removed: false });
        }
        let placed = self.placed(&a, told);
        virtual_engine.place(a.voice, placed, u64::from(self.engine.frames(gone)));
        let Some(handover) = virtual_engine.hand_over().into_iter().next() else { return false };
        a.live_effects.become_told(&a.chain, &told.effects, |there| numbers.of(there), (now, age), stands);
        self.take_timecode(&mut a, told, age, now);
        let dry = dry_there(&a.live_effects, told);
        let how = Placing {
            paused: false,
            reverbs: 0,
            stretched: 0,
            dry: Some(&dry),
            blend: begin.is_none(),
            begin,
        };
        if self.place(handover, ready.file, &mut a, how).is_err() {
            return false;
        }
        debug_assert!(ready.path.as_os_str().is_empty() || a.plays_file());
        a.unstretched = told.unstretched;
        (a.exits, a.cut_short) = (told.exits.min(a.loops.len()), told.cut_short);
        // (What has only just been started there is under way by now.)
        let elapsed = if told.paused { told.elapsed } else { told.elapsed.or(Some(0.0)) };
        let elapsed = elapsed.filter(|_| begin.is_none());
        a.started = elapsed.map(|elapsed| now.checked_sub(secs(elapsed) + gone).unwrap_or(now));
        (a.begins, a.waits) = (begins, begin.is_some());
        a.paused_at = told.paused.then_some(now);
        a.go = told.go;
        a.take_level(told, gone, now);
        a.take_pan(told);
        a.take_speed(told);
        a.take_next(told);
        // Where the sends go, which the engine has on their way.
        for send in &told.sends {
            let Some(own) = a.busses.iter().find(|own| own.bus == send.bus).cloned() else { continue };
            let Some(slot) = self.slots.slot_of(&send.bus) else { continue };
            let gain = sane_gain(send.way.to, send_gain(f64::INFINITY));
            a.sends = a.sends.with(slot, gain);
            let left = send.way.left(gone);
            if !left.is_zero() {
                let since = (!send.way.held && !told.paused).then_some(now);
                a.set_send_way(slot, Some(Way::Moves(FadeLeft { left, since })));
            }
            if let Some(level_db) = send.level_db {
                a.set_live_send(LiveSend { own, level_db: sane_level(level_db), gain });
            }
        }
        self.active.push(a);
        true
    }

    /// Where the voice `a`, just started, is there.
    fn placed(&self, a: &Active, told: &ToldVoice) -> Placed {
        let rate = self.engine.config().sample_rate;
        let a_second = f64::from(rate);
        let at = told.at;
        let frame = frames_of(at.secs, a_second);
        let region = at.pass.and_then(|(index, _)| a.loops.get(index));
        let gap = at.gap.filter(|_| region.is_some()).map_or(0, |gap| frames_of(gap, a_second).max(1));
        let start = if gap > 0 { region.map_or(frame, |region| region.start) } else { frame };
        // (At the very end of its pass it is still in that one.)
        let start = region.map_or(start, |region| start.min(region.end.saturating_sub(1)));
        let around = a.loops.iter().position(|region| region.end > start);
        let same = around.is_some() && around == at.pass.map(|(index, _)| index);
        let (pass, repeats) = match at.pass.filter(|_| same) {
            Some((_, pass)) => match a.again(at.pass, 0, false) {
                Again::Forever => (pass, None),
                Again::Times(times) => (pass, Some(times)),
            },
            None => (1, around.and_then(|i| a.loops[i].repeats)),
        };
        let exits = if a.vamps || a.open_loops > 0 { told.exits } else { usize::from(told.cut_short) };
        let crossfade_frames = self.engine.frames(LOOP_CROSSFADE);
        let first =
            if told.at_mark { LoopExit::AtNextMark { crossfade_frames } } else { LoopExit::AtLoopEnd };
        let most = self.most_gain();
        let sends = told.sends.iter().filter_map(|send| {
            let slot = self.slots.slot_of(&send.bus)?;
            let gain = send.way.ramp(rate, |gain| sane_gain(gain, send_gain(f64::INFINITY)));
            Some(MovedSend { slot, gain, held: send.way.held })
        });
        let pitch = if told.unstretched { &told.rate } else { &told.pitch };
        let plain = |way: &ToldWay| -> Curve { jq_engine::plain_curve(way.curve.curve()) };
        let (fade_in, fade_in_at) = told.fade_in;
        Placed {
            start,
            gap,
            pass,
            repeats,
            // (In a silence the engine counts from the end of the loop.)
            repeated: told.runs.map_or(0, |runs| {
                let from = region.filter(|_| gap > 0).map_or(start, |region| region.end);
                (runs * a_second).round() as i64 - from as i64
            }),
            exits,
            first,
            stop_on_exit: told.stop_on_exit,
            fade_in: (self.engine.frames(secs(fade_in)), frames_of(fade_in_at, a_second)),
            gain: told.gain.ramp(rate, |gain| sane_gain(gain, most)),
            gain_held: told.gain.held,
            stop: told.ends,
            pan: told.pan.ramp(rate, jq_engine::sane_pan),
            pan_curve: plain(&told.pan),
            pan_held: told.pan.held,
            rate: told.rate.ramp(rate, sane_speed),
            pitch: pitch.ramp(rate, sane_rate),
            speed_curve: plain(&told.rate),
            speed_held: told.rate.held,
            sends: sends.collect(),
            paused: told.paused,
            triggers_from: told.triggers.cursor.map(|cursor| cursor.cursor()),
        }
    }
}

/// What a voice plays, and of a playlist the item (its index) and how many there are.
type SoundThere = (SoundCue, Option<(usize, usize)>);

/// The file (as in the show) that a voice of `cue` plays there.
pub(super) fn file_there<'a>(cue: &'a Cue, told: &ToldVoice) -> Option<&'a str> {
    match &cue.kind {
        CueKind::Sound(sound) if told.name.1.is_none() => Some(&sound.file),
        CueKind::Playlist(list) if told.name.1.is_some() => {
            let item = told.item.filter(|item| !item.removed)?;
            list.items.get(item.file).map(|item| item.file.as_str())
        }
        _ => None,
    }
}

/// Its files were not asked for before.
fn known_new(since: Instant, now: Instant) -> bool {
    since == now
}

fn sane_gain(gain: f32, most: f32) -> f32 {
    if gain.is_nan() { 0.0 } else { gain.clamp(0.0, most) }
}

fn sane_level(level_db: f64) -> f64 {
    if level_db.is_nan() { SILENCE_DB } else { level_db.clamp(SILENCE_DB, 24.0) }
}

/// A rate as a factor.
fn sane_speed(rate: f32) -> f32 {
    if rate.is_nan() { 1.0 } else { rate.clamp((RATE_MIN / 100.0) as f32, (RATE_MAX / 100.0) as f32) }
}

fn sane_speed_set((rate, transpose): (Option<f64>, Option<f64>)) -> SpeedSet {
    let number = |value: Option<f64>| value.filter(|value| !value.is_nan());
    SpeedSet {
        rate: number(rate).map(|rate| rate.clamp(RATE_MIN, RATE_MAX)),
        transpose: number(transpose).map(|semitones| semitones.clamp(-TRANSPOSE_MAX, TRANSPOSE_MAX)),
    }
}

/// The reverbs that are off there for want of room, as the engine calls them here.
fn dry_there(live: &LiveEffects, told: &ToldVoice) -> Vec<EffectId> {
    told.dry.iter().filter_map(|which| Some(effects::id_of(live.id_of(*which)?))).collect()
}

impl ToldVoice {
    /// The factor its pitch goes to.
    fn pitch_to(&self) -> f32 {
        if self.unstretched { sane_speed(self.rate.to) } else { sane_rate(self.pitch.to) }
    }
}

/// What is known of a voice beside the engine, as it is there.
impl Active {
    fn take_level(&mut self, told: &ToldVoice, age: Duration, now: Instant) {
        self.level = told.level.map(sane_level);
        (self.stopping, self.excluded) = (told.stopping, told.excluded);
        let since = (!told.gain.held && !told.paused).then_some(now);
        let left = told.gain.left(age).max(PARAM_SMOOTHING);
        self.fade_left = told.stopping.then_some(FadeLeft { left, since });
    }

    fn take_pan(&mut self, told: &ToldVoice) {
        self.pan_set = told.pan_set.filter(|pan| !pan.is_nan()).map(|pan| pan.clamp(-1.0, 1.0));
        self.pan_offset = told.pan_offset;
    }

    fn take_speed(&mut self, told: &ToldVoice) {
        self.speed_set = sane_speed_set(told.speed_set);
        (self.rate_offset, self.speed_moved) = (told.rate_offset, told.speed_moved);
        self.unstretched |= told.unstretched;
    }

    fn take_next(&mut self, told: &ToldVoice) {
        let next = &told.next;
        self.go = told.go;
        self.follow = next.follow.map(|(cue, wait)| Next { cue, wait: secs(wait) });
        self.near_end = next.near_end.map(|(cue, lead)| (cue, secs(lead).as_secs_f64()));
        self.on_exit = (next.on_exit.iter())
            .map(|of| OnExit { exit: of.exit, next: of.next, all: of.all, go: of.go })
            .collect();
        (self.continues, self.continued) = (next.continues, next.continued);
    }
}
