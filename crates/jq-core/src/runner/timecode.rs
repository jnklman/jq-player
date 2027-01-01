//! The timecode of running cues: of which each voice sends what ([`Sender`]), whose turn it is, and the test signal of the
//! settings. The engine decides by itself who sends ([`jq_engine::VoiceTimecode::order`]); [`Runner::timecode`] goes by the
//! same rule.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jq_engine::{
    AudioBuffer, Ltc, Sends, TimecodeFrom, VoiceId, VoiceOut, VoiceParams, VoiceTimecode, db_to_gain,
};
use jq_show::{
    Address, Cue, CueId, CueKind, FrameRate, OnPass, SoundCue, SoundTimecode, TimecodeCue, TimecodeStart,
};
use serde::Serialize;

use super::Runner;
use super::active::{Active, Kept, SpeedSet};
use super::start::StartFrom;
use super::state::carried_on;
use crate::mirror::{ToldClock, ToldTimecode, ToldVoice};
use crate::settings::LtcOut;

/// So often what goes by the time of day is brought in line with it, as the sound card has a clock of its own.
const CLOCK_TOLD: Duration = Duration::from_secs(1);
/// So far apart (seconds) the clocks of two computers count as the same, as what is told of them comes a little sooner or
/// later each time.
const SAME_TIME: f64 = 0.01;
const DAY: f64 = 86_400.0;

/// What a voice sends, if it is its turn.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Sender {
    /// The latest to start has the highest.
    pub(super) order: u64,
    pub(super) from: Source,
    /// As the engine was told, and when that was.
    told: Option<(VoiceTimecode, Instant)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Source {
    /// The place in the cue, which has this address at its start.
    Place(SoundTimecode),
    Time(Daytime),
}

/// A time of day that runs on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Daytime {
    /// How far it is ahead of this computer's UTC, in seconds: stays what it was at the cue's start, so that a change to
    /// summer time is no jump.
    ahead: f64,
    /// At that moment this frame of timecode was heard; `None`: to be looked at anew.
    at: Option<(Instant, f64)>,
    /// The engine had not told its frames yet, by which it was told.
    guessed: bool,
}

impl Sender {
    fn new(order: u64, from: Source) -> Self {
        Self { order, from, told: None }
    }
}

/// The time of day, of this computer or of the one that is followed.
#[derive(Debug, Default)]
pub(super) struct WallClock {
    /// How far the clock there is ahead of the one here, in seconds.
    there: f64,
    /// For tests: what it shows at a moment (seconds since 1970), and how far local time is ahead.
    #[cfg(test)]
    pub(super) pretended: Option<(Instant, f64, f64)>,
}

impl WallClock {
    /// Seconds since 1970 at `then`.
    fn utc(&self, then: Instant) -> f64 {
        #[cfg(test)]
        if let Some((at, utc, _)) = self.pretended {
            return utc + since(at, then);
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64();
        now + since(Instant::now(), then)
    }

    /// How far local time is ahead now.
    fn offset(&self) -> f64 {
        #[cfg(test)]
        if let Some((_, _, offset)) = self.pretended {
            return offset;
        }
        f64::from(jiff::ZonedDateTime::now().offset().seconds())
    }

    /// The local time of day at `then`.
    fn local(&self, then: Instant) -> f64 {
        (self.utc(then) + self.offset()).rem_euclid(DAY)
    }

    /// The clock there shows the time of day `there` at `now`.
    fn agree(&mut self, there: f64, now: Instant) {
        let ahead = nearest(there - self.local(now), DAY);
        if (ahead - self.there).abs() > SAME_TIME {
            self.there = ahead;
        }
    }

    fn let_go(&mut self) {
        self.there = 0.0;
    }
}

/// Seconds from `from` to `to`, below 0 if that was before.
fn since(from: Instant, to: Instant) -> f64 {
    to.saturating_duration_since(from).as_secs_f64() - from.saturating_duration_since(to).as_secs_f64()
}

/// `apart`, the short way round.
fn nearest(apart: f64, round: f64) -> f64 {
    (apart + round / 2.0).rem_euclid(round) - round / 2.0
}

/// Timecode as it runs now.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct TimecodeState {
    /// Of which cue; `None`: the test signal.
    pub cue: Option<CueId>,
    /// Frames since 00:00:00:00 at the show's rate, with the fraction; may be beyond a day.
    pub frame: f64,
    /// What `frame` grows by per second; 0 while it stands.
    pub per_sec: f64,
    /// It is this one that goes out.
    pub sends: bool,
}

impl TimecodeState {
    /// The address `secs` later, if nothing happens meanwhile.
    pub fn address(&self, rate: FrameRate, secs: f64) -> Address {
        // (Right at a frame it may be a little less by rounding.)
        rate.address_of((self.frame + self.per_sec * secs + 1e-6).floor() as i64)
    }
}

impl Runner {
    /// What a cue sends from now on, as it is set.
    fn source_of(&self, cue: &Cue) -> Option<Source> {
        match &cue.kind {
            CueKind::Sound(sound) => sound.timecode.map(Source::Place),
            CueKind::Timecode(TimecodeCue { start: TimecodeStart::At(start), .. }) => {
                Some(Source::Place(SoundTimecode { start: *start, on_pass: OnPass::JumpBack }))
            }
            CueKind::Timecode(_) => Some(Source::Time(Daytime {
                ahead: self.wall.offset() + self.wall.there,
                at: None,
                guessed: false,
            })),
            _ => None,
        }
    }

    /// What the voice of cue `id`, which is just being started, sends.
    pub(super) fn sender_for(&mut self, id: CueId) -> Option<Sender> {
        let from = self.source_of(self.show.cue(id)?)?;
        Some(self.next_sender(from))
    }

    fn next_sender(&mut self, from: Source) -> Sender {
        self.last_sender += 1;
        Sender::new(self.last_sender, from)
    }

    /// A timecode cue starts as part of GO `go`: a voice that is silent and only there for its time. `from` counts as
    /// elapsed already; false if its duration is over by then.
    pub(super) fn start_timecode(
        &mut self,
        id: CueId,
        timecode: &TimecodeCue,
        go: u64,
        near_end: Option<f64>,
        from: Option<StartFrom>,
    ) -> Result<bool, jq_i18n::Detail> {
        let elapsed = from.map_or(0.0, |from| from.secs.max(0.0));
        let length = timecode.length();
        if length.is_some_and(|length| elapsed >= length) {
            return Ok(false);
        }
        let rate = self.engine.config().sample_rate;
        let frames = length.map_or(AudioBuffer::ENDLESS, |secs| (secs * f64::from(rate)).round() as usize);
        let sound = SoundCue { busses: Vec::new(), end: length, ..SoundCue::placeholder() };
        let (buffer, kept) = (Arc::new(AudioBuffer::silent(rate, frames)), Kept::default());
        let (speed, path) = (SpeedSet::default(), PathBuf::new());
        self.start_voice(id, &sound, buffer, path, None, speed, &kept, go, near_end, from, None)?;
        if let Some(a) = self.active.last_mut() {
            a.silent = true;
        }
        Ok(true)
    }

    /// What the engine is to be told of what a voice sends at `now`, which begins at `start_frame` of what it plays.
    fn voice_timecode(&self, sender: &mut Sender, start_frame: usize, now: Instant) -> VoiceTimecode {
        let rate = self.show.timecode_rate;
        let Sender { order, from, told } = sender;
        let (from, run_on) = match from {
            Source::Place(SoundTimecode { start, on_pass }) => {
                let address = rate.frame_of(*start) as f64;
                (TimecodeFrom::Place { frame: start_frame, address }, *on_pass == OnPass::RunOn)
            }
            Source::Time(time) => (self.clock_timecode(time, *told, now), false),
        };
        VoiceTimecode { rate, from, run_on, order: *order }
    }

    /// The time of day by the engine's frames. What does not stay with the clock counts on by itself once it runs.
    fn clock_timecode(
        &self,
        time: &mut Daytime,
        told: Option<(VoiceTimecode, Instant)>,
        now: Instant,
    ) -> TimecodeFrom {
        let rate = self.show.timecode_rate;
        let (stays, same_rate) =
            (rate.stays_with_the_clock(), told.is_none_or(|(told, _)| told.rate == rate));
        let out = self.clock.frame_at(now, self.engine.config().sample_rate);
        if let Some((told, at)) = told
            && same_rate
            && time.at.is_some()
            && !(time.guessed && out.is_some())
            && !(stays && now.saturating_duration_since(at) >= CLOCK_TOLD)
        {
            return told.from;
        }
        let address = match time.at.filter(|_| !stays && same_rate) {
            Some((at, address)) => address + since(at, now) * rate.per_second(),
            None => rate.frame_at((self.wall.utc(now) + time.ahead).rem_euclid(DAY)),
        };
        (time.at, time.guessed) = (Some((now, address)), out.is_none());
        // (What is given out now is heard a little later.)
        let address = address + self.clock.latency().unwrap_or(0.0) * rate.per_second();
        TimecodeFrom::Clock { at: out.unwrap_or(0), address }
    }

    /// What the engine is told with the start of a voice.
    pub(super) fn first_timecode(
        &self,
        sender: &mut Sender,
        start_frame: usize,
        now: Instant,
    ) -> VoiceTimecode {
        sender.told = None;
        let timecode = self.voice_timecode(sender, start_frame, now);
        sender.told = Some((timecode, now));
        timecode
    }

    /// Tells the engine what has changed of what the voices send and where that goes. Call it after whatever may have
    /// changed it, and regularly. What it has no room for stays due.
    pub(super) fn sync_timecode(&mut self, now: Instant) {
        if self.forward.is_some() {
            return;
        }
        if self.timecode_test.is_some() && self.sending().is_some() {
            self.end_timecode_test();
        }
        let mut active = std::mem::take(&mut self.active);
        for a in &mut active {
            let Some(sender) = &mut a.timecode else { continue };
            let told = sender.told.map(|(timecode, _)| timecode);
            let wanted = self.voice_timecode(sender, a.start_frame, now);
            if Some(wanted) != told && self.engine.set_timecode(a.voice, Some(wanted)).is_ok() {
                sender.told = Some((wanted, now));
            }
        }
        self.active = active;
        let out = self.timecode_test.map_or(self.settings.ltc, |(_, out)| out);
        if self.ltc_told != Some(out) && self.engine.set_ltc(out.engine()).is_ok() {
            self.ltc_told = Some(out);
        }
    }

    /// Cue edits reach the timecode that runs: it goes on at the address the place has now.
    pub(super) fn follow_timecode_edits(&mut self) {
        if self.timecode_test.is_some_and(|(voice, _)| voice.rate != self.show.timecode_rate) {
            self.end_timecode_test();
        }
        let mut active = std::mem::take(&mut self.active);
        for a in &mut active {
            let Some(source) = self.show.cue(a.cue).map(|cue| self.source_of(cue)) else { continue };
            match (&mut a.timecode, source) {
                (Some(Sender { from: Source::Time(_), .. }), Some(Source::Time(_))) => {}
                (Some(sender), Some(source)) => sender.from = source,
                (None, Some(source)) if a.item.is_none() => a.timecode = Some(self.next_sender(source)),
                (timecode, None) if timecode.is_some() => {
                    // (Told here: afterwards nothing says that there was one.)
                    let _ = self.engine.set_timecode(a.voice, None);
                    *timecode = None;
                }
                _ => {}
            }
        }
        self.active = active;
    }

    /// What was paused sends the time of day it is by now.
    pub(super) fn timecode_goes_on(&mut self, voices: &[VoiceId]) {
        for a in self.active.iter_mut().filter(|a| voices.contains(&a.voice)) {
            if let Some(Sender { from: Source::Time(time), told, .. }) = &mut a.timecode {
                (time.at, *told) = (None, None);
            }
        }
    }

    /// What GO `go` had loaded begins to play only now, so it is the latest.
    pub(super) fn load_sends(&mut self, go: u64) {
        let of_load = |a: &&mut Active| a.go == go;
        let mut senders: Vec<&mut Sender> =
            self.active.iter_mut().filter(of_load).filter_map(|a| a.timecode.as_mut()).collect();
        senders.sort_by_key(|sender| sender.order);
        for sender in senders {
            self.last_sender += 1;
            sender.order = self.last_sender;
        }
    }

    /// The voice whose turn it is, by its place in `self.active`.
    fn sending(&self) -> Option<usize> {
        // (Not by `loaded`, which may still name a load that has played and was paused since.)
        let held = self.held_effects.as_ref().map(|held| held.go);
        let sends = |a: &Active| a.timecode.is_some() && a.started.is_some() && held != Some(a.go);
        let senders = self.active.iter().enumerate().filter(|(_, a)| sends(a));
        senders.max_by_key(|(_, a)| a.timecode.as_ref().map(|sender| sender.order)).map(|(i, _)| i)
    }

    /// The timecode of voice `i` as it is at `now`.
    pub(super) fn timecode_state(&self, i: usize, now: Instant) -> Option<TimecodeState> {
        let a = self.active.get(i)?;
        let rate = self.show.timecode_rate;
        let (a_second, speed) =
            (f64::from(self.engine.config().sample_rate), f64::from(a.rate_now).max(0.01));
        let plays = a.paused_at.is_none() && a.started.is_some();
        let (frame, per_sec) = match &a.timecode.as_ref()?.from {
            Source::Place(SoundTimecode { start, on_pass }) => {
                let (at, stands) = match on_pass {
                    OnPass::RunOn => (self.run_secs(a, now), false),
                    OnPass::JumpBack => {
                        let spot = self.spot(a, now);
                        (spot.secs, spot.gap.is_some())
                    }
                };
                let gone = at - a.start_frame as f64 / a_second;
                let per_sec = if plays && !stands { rate.per_second() * speed } else { 0.0 };
                (rate.frame_of(*start) as f64 + gone * rate.per_second(), per_sec)
            }
            Source::Time(time) => {
                let (at, address) = time.at?;
                let now = a.paused_at.unwrap_or(now);
                let per_sec = if plays { rate.per_second() } else { 0.0 };
                (address + since(at, now) * rate.per_second(), per_sec)
            }
        };
        Some(TimecodeState { cue: Some(a.cue), frame, per_sec, sends: self.sending() == Some(i) })
    }

    /// The seconds of cue time voice `a` has played by `now`, counted on through loops and the silence in them.
    pub(super) fn run_secs(&self, a: &Active, now: Instant) -> f64 {
        let plays = a.paused_at.is_none() && a.started.is_some();
        let on = if plays { carried_on(a.frame_at, now) * f64::from(a.rate_now).max(0.01) } else { 0.0 };
        (a.frame as f64 + a.repeated as f64) / f64::from(self.engine.config().sample_rate) + on
    }

    /// The timecode that goes out (`None`: none does), of a cue or the test signal; whether or not this computer has an
    /// output for it.
    pub fn timecode(&self, now: Instant) -> Option<TimecodeState> {
        if let Some(i) = self.sending() {
            return self.timecode_state(i, now);
        }
        let (voice, _) = self.timecode_test?;
        let rate = self.show.timecode_rate;
        let gone = now.saturating_duration_since(voice.since).as_secs_f64();
        let frame = rate.frame_of(Address::ONE) as f64 + gone * rate.per_second();
        Some(TimecodeState { cue: None, frame, per_sec: rate.per_second(), sends: true })
    }

    /// Sends timecode to try the output `out`, from 01:00:00:00 on, until it is called with `None`, a cue sends some or all
    /// is stopped. Nothing happens while a cue sends.
    pub fn test_timecode(&mut self, out: Option<LtcOut>, now: Instant) {
        self.now = self.now.max(now);
        match (out, self.timecode_test) {
            (None, _) => self.end_timecode_test(),
            (Some(out), Some((voice, _))) => self.timecode_test = Some((voice, out)),
            (Some(_), None) if self.sending().is_some() => {}
            (Some(out), None) => {
                let rate = self.engine.config().sample_rate;
                let mut p = VoiceParams::new(Arc::new(AudioBuffer::silent(rate, AudioBuffer::ENDLESS)));
                p.out = VoiceOut::Busses(Sends::NONE);
                let address = self.show.timecode_rate.frame_of(Address::ONE) as f64;
                p.timecode = Some(VoiceTimecode {
                    rate: self.show.timecode_rate,
                    from: TimecodeFrom::Place { frame: 0, address },
                    run_on: false,
                    order: 0,
                });
                if let Ok(id) = self.engine.play(p) {
                    self.timecode_test =
                        Some((TestVoice { id, since: now, rate: self.show.timecode_rate }, out));
                }
            }
        }
        self.sync_timecode(now);
    }

    pub(super) fn end_timecode_test(&mut self) {
        if let Some((voice, _)) = self.timecode_test.take() {
            self.send(|e| e.stop(voice.id));
        }
    }

    pub fn tests_timecode(&self) -> bool {
        self.timecode_test.is_some()
    }

    pub(super) fn told_timecode(&self, a: &Active, now: Instant) -> Option<ToldTimecode> {
        let sender = a.timecode.as_ref()?;
        let clock = match &sender.from {
            Source::Place(_) => None,
            Source::Time(time) => Some(ToldClock {
                time: (self.wall.utc(now) + time.ahead).rem_euclid(DAY),
                address: time
                    .at
                    .map(|(at, address)| address + since(at, now) * self.show.timecode_rate.per_second()),
            }),
        };
        Some(ToldTimecode { order: sender.order, clock })
    }

    /// For tests: the clock shows `utc` (seconds of a day) at `at`, and local time is `offset` ahead of it.
    #[cfg(test)]
    pub(crate) fn pretend_time(&mut self, at: Instant, utc: f64, offset: f64) {
        self.wall.pretended = Some((at, utc, offset));
    }

    /// What is told with all else of the computer that is followed.
    pub(super) fn time_of_day(&self, now: Instant) -> f64 {
        self.wall.local(now)
    }

    /// The clock there shows `time` at `now`: what starts from here on goes by it.
    pub(super) fn follow_time_of_day(&mut self, time: f64, now: Instant) {
        self.wall.agree(time, now);
    }

    pub(super) fn own_time_of_day(&mut self) {
        self.wall.let_go();
    }

    /// Whoever follows another computer has the same voices send the same: nobody hears or sees it.
    pub(super) fn agree_timecode(&mut self, voices: &[ToldVoice], age: Duration, now: Instant) {
        let rate = self.show.timecode_rate;
        for told in voices {
            let (Some(i), Some(timecode)) = (self.voice_there(told.name), &told.timecode) else { continue };
            self.last_sender = self.last_sender.max(timecode.order);
            let utc = self.wall.utc(now);
            if let Some(sender) = &mut self.active[i].timecode {
                sender.take(timecode, utc, rate, (now, age), told.paused);
            }
        }
    }

    /// A voice started in the place of the one told sends as that.
    pub(super) fn take_timecode(&mut self, a: &mut Active, told: &ToldVoice, age: Duration, now: Instant) {
        let (rate, utc) = (self.show.timecode_rate, self.wall.utc(now));
        if let (Some(sender), Some(timecode)) = (&mut a.timecode, &told.timecode) {
            self.last_sender = self.last_sender.max(timecode.order);
            sender.take(timecode, utc, rate, (now, age), told.paused);
        }
    }
}

impl Sender {
    /// Becomes what was told `age` ago.
    fn take(
        &mut self,
        told: &ToldTimecode,
        utc: f64,
        rate: FrameRate,
        (now, age): (Instant, Duration),
        paused: bool,
    ) {
        self.order = told.order;
        let (Source::Time(time), Some(clock)) = (&mut self.from, &told.clock) else { return };
        let ahead = clock.time + age.as_secs_f64() - utc;
        // (Nobody knows the day there, nor needs to.)
        if nearest(ahead - time.ahead, DAY).abs() > SAME_TIME {
            time.ahead = ahead;
            (time.at, self.told) = (None, None);
        }
        if rate.stays_with_the_clock() {
            return;
        }
        let Some(address) = clock.address else { return };
        let gone = if paused { Duration::ZERO } else { age };
        let there = address + gone.as_secs_f64() * rate.per_second();
        let own = time.at.map(|(at, address)| address + since(at, now) * rate.per_second());
        if own.is_none_or(|own| (own - there).abs() > SAME_TIME * rate.per_second()) {
            (time.at, self.told) = (Some((now, there)), None);
        }
    }
}

impl Active {
    /// It sends timecode that counts on through its loops.
    pub(super) fn counts_on(&self) -> bool {
        self.timecode.as_ref().is_some_and(|sender| {
            matches!(sender.from, Source::Place(SoundTimecode { on_pass: OnPass::RunOn, .. }))
        })
    }
}

/// The voice of the test signal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TestVoice {
    id: VoiceId,
    since: Instant,
    rate: FrameRate,
}

impl LtcOut {
    fn engine(self) -> Option<Ltc> {
        let channel = self.channel?.checked_sub(1)?;
        Some(Ltc { channel, gain: db_to_gain(self.level_db as f32) })
    }
}
