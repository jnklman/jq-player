//! Playing at the same places as another computer whose clocks are not quite the same: what [`Runner::compare`] finds of how
//! far voices are apart goes to [`Drift`], which says how fast each is to be read, and a voice that is too far off for that
//! is shifted. Waits, fades and stopwatches are brought in line along with it. Neither tells anybody: the other computer
//! plays as ever, and [`Runner::snapshot`] says nothing of it.

use std::time::{Duration, Instant};

use jq_engine::VoiceId;
use jq_show::CueId;

use super::active::Active;
use super::drift::{Drift, FAR, GLIDE, MOST, PULL};
use super::repair::{LATE, TimerName, same_timers, timer_names};
use super::{Runner, secs};
use crate::mirror::{Offset, Snapshot, ToldKind, VoiceName};

/// The crossfade of a shift.
const SHIFT_CROSSFADE: Duration = Duration::from_millis(15);
/// What has to lie between a voice and the end of a loop or of the file for a shift: it is read ahead of what is heard, a
/// stretched one by more.
const ROOM: f64 = 0.05;
const ROOM_STRETCHED: f64 = 0.3;
/// How long it takes to get back to the own speed when nobody is followed any more.
const LETS_GO: Duration = Duration::from_secs(1);
/// So far apart times stay as they are (seconds). The rest comes closer as slowly as a voice does, or what follows a wait and
/// what follows a voice of the same GO would change places.
const NEAR: f64 = 0.001;
/// Two reports have to agree so well (seconds) for a time to jump.
const AGREE: f64 = 0.015;

/// Something with a time of its own.
#[derive(Clone, PartialEq)]
enum Timed {
    Timer(TimerName),
    Fade(CueId),
    Voice(VoiceName),
    Watch(String),
}

pub(super) struct Following {
    origin: Instant,
    drift: Drift,
    /// The times the last report found too far off to come closer slowly, and by how much.
    far: Vec<(Timed, f64)>,
    /// When the times were last brought closer.
    kept: Option<f64>,
    /// Nothing is followed (for tests of all the rest).
    #[cfg(test)]
    off: bool,
}

impl Following {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            origin: now,
            drift: Drift::default(),
            far: Vec::new(),
            kept: None,
            #[cfg(test)]
            off: false,
        }
    }

    fn time(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.origin).as_secs_f64()
    }
}

/// How much closer times come with a report.
struct Closer {
    /// Seconds since the one before.
    since: f64,
    before: Vec<(Timed, f64)>,
    far: Vec<(Timed, f64)>,
}

impl Closer {
    /// How much closer `own` comes to `there`.
    fn by(&mut self, what: Timed, own: f64, there: f64) -> Option<f64> {
        let apart = there - own;
        if !(NEAR..=LATE).contains(&apart.abs()) {
            return None;
        }
        if apart.abs() <= FAR {
            let most = MOST * self.since;
            return Some((apart * self.since / PULL).clamp(-most, most));
        }
        let agrees = |(of, before): &(Timed, f64)| *of == what && (apart - before).abs() < AGREE;
        if self.before.iter().any(agrees) {
            return Some(apart);
        }
        self.far.push((what, apart));
        None
    }
}

/// `at`, by `by` seconds later (earlier if below 0).
fn moved(at: Instant, by: f64) -> Instant {
    if by >= 0.0 { at + secs(by) } else { at.checked_sub(secs(-by)).unwrap_or(at) }
}

impl Runner {
    /// How long after the engine has given it out a frame is heard, as far as the output knows (`None`: it does not).
    /// Call it regularly.
    pub fn set_output_latency(&mut self, latency: Option<Duration>, now: Instant) {
        self.clock.set_latency(latency, now);
    }

    /// A voice has just been started in the engine: if another computer is followed, it is read from its first frame on as
    /// fast as the clocks need it.
    pub(super) fn follow_from_start(&mut self, voice: VoiceId, stretched: bool) {
        let time = self.following.time(self.now);
        let share = self.following.drift.begin(voice, stretched, time);
        if share != 0.0 {
            let _ = self.engine.set_correction(voice, share as f32, Duration::ZERO);
        }
    }

    /// The voice was moved to another place, or stands.
    pub(super) fn no_longer_there(&mut self, voice: VoiceId) {
        self.following.drift.moved(voice);
    }

    /// Something was heard of the computer that is followed, though not compared.
    pub(super) fn still_follows(&mut self, now: Instant) {
        let time = self.following.time(now);
        self.following.drift.hears(time);
    }

    /// Brings the voices closer to where they are there.
    pub(crate) fn follow(&mut self, offsets: &[Offset], now: Instant) {
        #[cfg(test)]
        if self.following.off {
            return;
        }
        self.still_follows(now);
        let time = self.following.time(now);
        for offset in offsets {
            let Some(i) = self.voice_there((offset.cue, offset.step)) else { continue };
            let a = &self.active[i];
            let (voice, stretched) = (a.voice, a.stretched);
            // (What is further off is another matter, see `super::repair`.)
            let near = offset.secs.abs() <= super::repair::FAR;
            if !offset.steady || offset.paused || !near {
                self.following.drift.moved(voice);
                continue;
            }
            let wanted = self.following.drift.note(voice, stretched, offset.secs, time);
            if let Some(share) = wanted.share {
                let glide = Duration::from_secs_f64(GLIDE);
                self.tell_engine(|engine| engine.set_correction(voice, share as f32, glide));
            }
            if let Some(shift) = wanted.shift
                && let Some(frames) = self.room_for(i, shift, now)
            {
                self.tell_engine(|engine| engine.shift(voice, frames, SHIFT_CROSSFADE));
                self.following.drift.shifted(voice, time);
            }
        }
    }

    fn tell_engine(
        &mut self,
        what: impl FnOnce(&mut jq_engine::Controller) -> Result<(), jq_engine::EngineError>,
    ) {
        // (What does not get through is made up for by what the next reports find.)
        let _ = what(&mut self.engine);
    }

    /// The frames of the file by which a voice is to be shifted for `by` seconds of listening; `None` if it is too near to the
    /// end of a loop or of what it plays.
    fn room_for(&self, i: usize, by: f64, now: Instant) -> Option<i64> {
        let a: &Active = &self.active[i];
        let spot = self.spot(a, now);
        let rate = f64::from(self.engine.config().sample_rate);
        let speed = f64::from(a.rate_now).max(0.01);
        let (at, by) = (spot.secs * rate, by * speed * rate);
        let room = if a.stretched { ROOM_STRETCHED } else { ROOM } * speed * rate;
        let region = spot.pass.and_then(|(index, _)| a.loops.get(index));
        let next = a.loops.iter().find(|region| region.end as f64 > at);
        let from = region.map_or(a.start_frame, |region| region.start) as f64;
        let to = next.map_or(a.end_frame, |region| region.end.min(a.end_frame)) as f64;
        let fits = spot.gap.is_none() && at + by.min(0.0) >= from && at + by.max(0.0) + room <= to;
        fits.then_some(by.round() as i64)
    }

    /// Waits, fades, the times cues have run and stopwatches come a little closer to those there: what follows them follows
    /// here at the same moment.
    pub(super) fn keep_time(&mut self, theirs: &Snapshot, mine: &Snapshot, age: Duration, now: Instant) {
        #[cfg(test)]
        if self.following.off {
            return;
        }
        let aged = |time: f64, stands: bool| if stands { time } else { time + age.as_secs_f64() };
        let time = self.following.time(now);
        let since = self.following.kept.replace(time).map_or(0.0, |kept| (time - kept).clamp(0.0, 1.0));
        let before = std::mem::take(&mut self.following.far);
        let mut closer = Closer { since, before, far: Vec::new() };
        // (What a voice has started that is still to be shifted is as late as that.)
        let late = self.late(mine, theirs, age);
        let waits = |go: u64| late.of(go) > 0.0;
        let names = timer_names(&mine.timers);
        let there = same_timers(&mine.timers, &theirs.timers, age, &late);
        for (((timer, own), name), told) in self.timers.iter_mut().zip(&mine.timers).zip(&names).zip(there) {
            let Some(told) =
                told.map(|i| &theirs.timers[i]).filter(|told| told.go == own.go && told.paused == own.paused)
            else {
                continue;
            };
            if waits(own.go) {
                continue;
            }
            let same = matches!((&own.kind, &told.kind), (ToldKind::Item { .. }, ToldKind::Item { .. }))
                || own.kind == told.kind;
            // (What is left there becomes less.)
            let left = -aged(-told.left, told.paused);
            if let Some(by) = same.then(|| closer.by(Timed::Timer(*name), own.left, left)).flatten() {
                match &mut timer.paused {
                    Some(stands) => *stands = secs(stands.as_secs_f64() + by),
                    None => timer.at = moved(timer.at, by),
                }
            }
        }
        let fades = self.fading.iter_mut().filter(|fading| fading.paused_at.is_none() && !waits(fading.go));
        for fading in fades {
            let of = |told: &Snapshot| told.fades.iter().find(|fade| fade.cue == fading.cue).cloned();
            if let (Some(own), Some(there)) = (of(mine), of(theirs))
                && (own.go, there.paused, own.loaded, there.loaded) == (there.go, false, false, false)
                && let Some(by) = closer.by(Timed::Fade(fading.cue), own.elapsed, aged(there.elapsed, false))
            {
                fading.started = moved(fading.started, -by);
            }
        }
        for own in mine.voices.iter().filter(|own| !own.paused) {
            if let Some(told) = theirs.voice(own.name).filter(|told| !told.paused)
                && let (Some(elapsed), Some(there)) = (own.elapsed, told.elapsed)
                && let Some(by) = closer.by(Timed::Voice(own.name), elapsed, aged(there, false))
                && let Some(i) = self.voice_there(own.name)
            {
                let a = &mut self.active[i];
                a.started = a.started.map(|started| moved(started, -by).min(now));
            }
        }
        for (id, elapsed, runs) in &theirs.watches {
            if *runs
                && let Some(watch) = self.stopwatches.get_mut(id).filter(|watch| watch.since.is_some())
                && let Some(by) = closer.by(
                    Timed::Watch(id.clone()),
                    watch.elapsed(now).as_secs_f64(),
                    aged(*elapsed, false),
                )
            {
                *watch =
                    super::Watch { since: Some(now), total: secs(watch.elapsed(now).as_secs_f64() + by) };
            }
        }
        self.following.far = closer.far;
    }

    /// Between two reports: with none for too long, everything plays by the clock here again.
    pub(super) fn tend_following(&mut self, now: Instant) {
        if self.following.drift.has_lapsed(self.following.time(now)) {
            self.let_voices_go();
        }
        let active = &self.active;
        self.following.drift.tidy(|voice| active.iter().any(|a| a.voice == voice));
    }

    /// Nobody is followed any more: what plays glides to its own speed.
    pub(super) fn let_voices_go(&mut self) {
        for voice in self.following.drift.let_go() {
            self.tell_engine(|engine| engine.set_correction(voice, 0.0, LETS_GO));
        }
    }

    /// Leaves everything where it is from now on.
    #[cfg(test)]
    pub(crate) fn follow_nobody(&mut self) {
        self.following.off = true;
    }

    /// By how much the sound card here is known to run faster than the other one (0.0001: by 100 ppm).
    #[cfg(test)]
    pub(crate) fn known_drift(&self) -> f64 {
        self.following.drift.drift()
    }

    /// How much faster than at its rate the voice of a cue is read.
    #[cfg(test)]
    pub(crate) fn correction_of(&self, cue: CueId) -> f64 {
        self.voice_of(cue).map_or(0.0, |voice| self.following.drift.told(voice))
    }
}

const _: () = assert!(FAR < super::repair::FAR);
