//! Where the level, pan, speed and sends of each voice are on their ways, reckoned by the clock from what the engine is
//! told: it reports a voice's values, but not what moves them. For [`crate::mirror::Snapshot`].

use std::time::{Duration, Instant};

use jq_engine::{
    Controller, Curve, EngineError, Held, LoopExit, Ramp, Sends, VoiceId, plain_curve, sane_gain, sane_pan,
    sane_rate,
};

use super::active::Active;
use crate::forward::Voices;

/// A value on its way, or at rest.
#[derive(Clone, Copy, Debug)]
pub(super) struct Course {
    pub(super) ramp: Ramp,
    /// The cue that moves it is paused.
    pub(super) held: bool,
}

impl Course {
    pub(super) fn resting(at: f32) -> Self {
        Self { ramp: Ramp::constant(at), held: false }
    }

    fn start(&mut self, to: f32, frames: u32, curve: Curve) {
        self.ramp.start(to, frames, curve);
        self.held = false;
    }

    fn freeze(&mut self) {
        *self = Self::resting(self.ramp.value());
    }

    fn pass(&mut self, frames: u64) {
        if !self.held {
            self.ramp.skip(frames);
        }
    }
}

/// How the file's fade-in lies in a voice: output frames, and the frame of the file it begins at.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct FadeIn {
    pub(super) frames: u32,
    pub(super) at: usize,
}

/// How a voice was told to leave the loops it has not left yet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Leaving {
    /// The one it was in then at the next mark.
    pub(super) at_mark: bool,
    pub(super) stop: bool,
}

/// What moves one voice.
#[derive(Clone, Debug)]
pub(super) struct Ways {
    voice: VoiceId,
    /// Up to when it is reckoned.
    at: Instant,
    paused: bool,
    /// The envelope, without the trim.
    pub(super) gain: Course,
    /// It ends with that.
    pub(super) stop: bool,
    pub(super) pan: Course,
    pub(super) rate: Course,
    pub(super) pitch: Course,
    /// Where the sends that are not in `sends` are.
    base: Sends,
    /// Those moved so far, by slot.
    pub(super) sends: Vec<(usize, Course)>,
    pub(super) fade_in: FadeIn,
    pub(super) leaving: Leaving,
}

impl Ways {
    pub(super) fn new(
        voice: VoiceId,
        gain: f32,
        pan: f32,
        speed: (f32, f32),
        base: Sends,
        paused: bool,
        now: Instant,
    ) -> Self {
        Self {
            voice,
            at: now,
            paused,
            gain: Course::resting(sane_gain(gain)),
            stop: false,
            pan: Course::resting(sane_pan(pan)),
            rate: Course::resting(sane_rate(speed.0)),
            pitch: Course::resting(sane_rate(speed.1)),
            base,
            sends: Vec::new(),
            fade_in: FadeIn::default(),
            leaving: Leaving::default(),
        }
    }

    pub(super) fn of_voice(self, voice: VoiceId) -> Self {
        Self { voice, ..self }
    }

    pub(super) fn send(&self, slot: usize) -> Option<Course> {
        self.sends.iter().find(|(of, _)| *of == slot).map(|(_, course)| *course)
    }

    /// Brings it to `now`.
    pub(super) fn bring_to(&mut self, now: Instant, rate: u32) {
        let gone = now.saturating_duration_since(self.at);
        let frames = (gone.as_secs_f64() * f64::from(rate)) as u64;
        // (What is less than a frame counts the next time.)
        self.at += Duration::from_secs_f64(frames as f64 / f64::from(rate));
        if self.paused {
            return;
        }
        let courses = [&mut self.gain, &mut self.pan, &mut self.rate, &mut self.pitch];
        courses.into_iter().chain(self.sends.iter_mut().map(|(_, course)| course)).for_each(|course| {
            course.pass(frames);
        });
    }
}

/// The ways of the voices that play.
#[derive(Default)]
pub(super) struct AllWays(Vec<Ways>);

impl AllWays {
    pub(super) fn begin(&mut self, ways: Ways) {
        self.0.push(ways);
    }

    pub(super) fn of(&self, voice: VoiceId) -> Option<&Ways> {
        self.0.iter().find(|ways| ways.voice == voice)
    }

    /// Forgets those of voices that are gone.
    pub(super) fn tidy(&mut self, active: &[Active], tails: &[Active]) {
        if self.0.len() > active.len() + tails.len() {
            self.0.retain(|ways| active.iter().chain(tails).any(|a| a.voice == ways.voice));
        }
    }
}

/// The engine, with a note of whatever moves something.
pub(super) struct Noted<'a> {
    pub(super) engine: &'a mut Controller,
    pub(super) ways: &'a mut AllWays,
    pub(super) now: Instant,
}

impl Noted<'_> {
    /// Notes something of the voice, with the frames `time` has there: a paused one gets where it goes at once.
    fn note(&mut self, id: VoiceId, time: Duration, what: impl FnOnce(&mut Ways, u32)) {
        let rate = self.engine.config().sample_rate;
        if let Some(ways) = self.ways.0.iter_mut().find(|ways| ways.voice == id) {
            ways.bring_to(self.now, rate);
            let frames = if ways.paused { 0 } else { self.engine.frames(time) };
            what(ways, frames);
        }
    }
}

const AT_ONCE: Duration = Duration::ZERO;

impl Voices for Noted<'_> {
    fn ramp(
        &mut self,
        id: VoiceId,
        gain: f32,
        d: Duration,
        curve: Curve,
        stop: bool,
    ) -> Result<(), EngineError> {
        self.note(id, d, |ways, frames| {
            ways.gain.start(sane_gain(gain), frames, curve);
            ways.stop = stop;
        });
        self.engine.ramp(id, gain, d, curve, stop)
    }
    fn set_trim(&mut self, id: VoiceId, gain: f32) -> Result<(), EngineError> {
        self.engine.set_trim(id, gain)
    }
    fn pan_to(&mut self, id: VoiceId, pan: f32, d: Duration, curve: Curve) -> Result<(), EngineError> {
        self.note(id, d, |ways, frames| ways.pan.start(sane_pan(pan), frames, plain_curve(curve)));
        self.engine.pan_to(id, pan, d, curve)
    }
    fn speed_to(
        &mut self,
        id: VoiceId,
        rate: f32,
        pitch: f32,
        d: Duration,
        curve: Curve,
    ) -> Result<(), EngineError> {
        self.note(id, d, |ways, frames| {
            ways.rate.start(sane_rate(rate), frames, plain_curve(curve));
            ways.pitch.start(sane_rate(pitch), frames, plain_curve(curve));
        });
        self.engine.speed_to(id, rate, pitch, d, curve)
    }
    fn hold_speed(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        self.note(id, AT_ONCE, |ways, _| (ways.rate.held, ways.pitch.held) = (held, held));
        self.engine.hold_speed(id, held)
    }
    fn hold_fade(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        self.note(id, AT_ONCE, |ways, _| ways.gain.held = held);
        self.engine.hold_fade(id, held)
    }
    fn hold_pan(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        self.note(id, AT_ONCE, |ways, _| ways.pan.held = held);
        self.engine.hold_pan(id, held)
    }
    fn send_to(
        &mut self,
        id: VoiceId,
        slot: usize,
        gain: f32,
        d: Duration,
        curve: Curve,
    ) -> Result<(), EngineError> {
        self.note(id, d, |ways, frames| {
            let known = ways.sends.iter().position(|(of, _)| *of == slot);
            let at = known.unwrap_or_else(|| {
                ways.sends.push((slot, Course::resting(ways.base.gain(slot))));
                ways.sends.len() - 1
            });
            ways.sends[at].1.start(sane_gain(gain), frames, curve);
        });
        self.engine.send_to(id, slot, gain, d, curve)
    }
    fn hold_send(&mut self, id: VoiceId, slot: usize, held: bool) -> Result<(), EngineError> {
        self.note(id, AT_ONCE, |ways, _| {
            ways.sends.iter_mut().filter(|(of, _)| *of == slot).for_each(|(_, course)| course.held = held);
        });
        self.engine.hold_send(id, slot, held)
    }
    fn freeze(&mut self, id: VoiceId, ramp: Held) -> Result<(), EngineError> {
        self.note(id, AT_ONCE, |ways, _| match ramp {
            Held::Gain => {
                ways.gain.freeze();
                ways.stop = false;
            }
            Held::Pan => ways.pan.freeze(),
            Held::Speed => {
                ways.rate.freeze();
                ways.pitch.freeze();
            }
            Held::Send(slot) => {
                let of = ways.sends.iter_mut().filter(|(of, _)| *of == slot);
                of.for_each(|(_, course)| course.freeze());
            }
        });
        self.engine.freeze(id, ramp)
    }
    fn stop(&mut self, id: VoiceId) -> Result<(), EngineError> {
        self.engine.stop(id)
    }
    fn stop_all(&mut self) -> Result<(), EngineError> {
        self.engine.stop_all()
    }
    fn fade_all(&mut self, d: Duration, curve: Curve) -> Result<(), EngineError> {
        for voice in self.ways.0.iter().map(|ways| ways.voice).collect::<Vec<_>>() {
            self.note(voice, d, |ways, frames| {
                // (What ends sooner keeps its fade.)
                if !(ways.stop && !ways.gain.held && ways.gain.ramp.left() <= frames) {
                    ways.gain.start(0.0, frames, curve);
                    ways.stop = true;
                }
            });
        }
        self.engine.fade_all(d, curve)
    }
    fn exit_loop(&mut self, id: VoiceId, exit: LoopExit, all: bool, stop: bool) -> Result<(), EngineError> {
        self.engine.exit_loop(id, exit, all, stop)
    }
    fn hold_loops(&mut self, id: VoiceId, from: usize) -> Result<(), EngineError> {
        self.engine.hold_loops(id, from)
    }
    fn pause(&mut self, id: VoiceId) -> Result<(), EngineError> {
        self.note(id, AT_ONCE, |ways, _| ways.paused = true);
        self.engine.pause(id)
    }
    fn resume(&mut self, id: VoiceId) -> Result<(), EngineError> {
        self.note(id, AT_ONCE, |ways, _| ways.paused = false);
        self.engine.resume(id)
    }
    fn seek(&mut self, id: VoiceId, frame: usize, crossfade_frames: u32) -> Result<(), EngineError> {
        self.engine.seek(id, frame, crossfade_frames)
    }
    fn seek_rearming(&mut self, id: VoiceId, frame: usize, crossfade_frames: u32) -> Result<(), EngineError> {
        self.engine.seek_rearming(id, frame, crossfade_frames)
    }
}

impl AllWays {
    /// All sends of the voice were set at once: those that change so are on their way no more.
    pub(super) fn set_sends(&mut self, voice: VoiceId, sends: Sends) {
        if let Some(ways) = self.0.iter_mut().find(|ways| ways.voice == voice) {
            ways.sends.retain(|(slot, course)| course.ramp.target() == sends.gain(*slot));
            ways.base = sends;
        }
    }

    /// The voice was told to leave a loop.
    pub(super) fn leave(&mut self, voice: VoiceId, leaving: Leaving) {
        if let Some(ways) = self.0.iter_mut().find(|ways| ways.voice == voice) {
            ways.leaving = leaving;
        }
    }
}
