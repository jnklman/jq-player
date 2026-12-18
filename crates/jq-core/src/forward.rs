//! The fast-forward of a load or start at a time: the runner plays a cue's first seconds without sound, as if its GO
//! had been that long ago, on a virtual engine that knows only where its voices are. It follows the engine's read head
//! (loops, vamps and their exits, gaps and overlaps between passes, marks, seeks) and what moves a voice's position or
//! ends it (the rate and its moves, fades to a stop, the end fade), from one point where something happens to the
//! next instead of frame by frame. What it reports is what the engine reports at those points (a voice's end, its near
//! end, a left loop, a frozen move), so the runner goes on as it would have. At the end each voice is handed over
//! ([`Handover`]) to start on the real engine where the virtual one is.
//!
//! Left out, as too short to matter for a rehearsal: the blends of a stop, a pause and a loop's crossfade, and the
//! latency of a stretcher. A voice handed over in the silence between two passes starts the next pass at once.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use jq_engine::{
    Controller, Curve, EngineError, Event, Held, LoopExit, LoopRegion, PARAM_SMOOTHING, Ramp, VoiceId,
    VoiceParams,
};

/// What the runner tells a playing voice, on the live engine or on the virtual one of a fast-forward.
pub(crate) trait Voices {
    fn ramp(
        &mut self,
        id: VoiceId,
        gain: f32,
        d: Duration,
        curve: Curve,
        stop: bool,
    ) -> Result<(), EngineError>;
    fn fade_out(&mut self, id: VoiceId, d: Duration, curve: Curve) -> Result<(), EngineError> {
        self.ramp(id, 0.0, d, curve, true)
    }
    fn set_trim(&mut self, id: VoiceId, gain: f32) -> Result<(), EngineError>;
    fn set_pan(&mut self, id: VoiceId, pan: f32) -> Result<(), EngineError> {
        self.pan_to(id, pan, PARAM_SMOOTHING, Curve::Linear)
    }
    fn pan_to(&mut self, id: VoiceId, pan: f32, d: Duration, curve: Curve) -> Result<(), EngineError>;
    fn speed_to(
        &mut self,
        id: VoiceId,
        rate: f32,
        pitch: f32,
        d: Duration,
        curve: Curve,
    ) -> Result<(), EngineError>;
    fn set_speed(&mut self, id: VoiceId, rate: f32, pitch: f32) -> Result<(), EngineError> {
        self.speed_to(id, rate, pitch, PARAM_SMOOTHING, Curve::Linear)
    }
    fn hold_speed(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError>;
    fn hold_fade(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError>;
    fn hold_pan(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError>;
    fn freeze(&mut self, id: VoiceId, ramp: Held) -> Result<(), EngineError>;
    fn stop(&mut self, id: VoiceId) -> Result<(), EngineError>;
    fn stop_all(&mut self) -> Result<(), EngineError>;
    fn fade_all(&mut self, d: Duration, curve: Curve) -> Result<(), EngineError>;
    fn exit_loop(&mut self, id: VoiceId, exit: LoopExit, all: bool, stop: bool) -> Result<(), EngineError>;
    fn pause(&mut self, id: VoiceId) -> Result<(), EngineError>;
    fn resume(&mut self, id: VoiceId) -> Result<(), EngineError>;
    fn set_duck(&mut self, id: VoiceId, gain: f32, d: Duration, curve: Curve) -> Result<(), EngineError>;
    fn seek(&mut self, id: VoiceId, frame: usize, crossfade_frames: u32) -> Result<(), EngineError>;
    fn seek_rearming(&mut self, id: VoiceId, frame: usize, crossfade_frames: u32) -> Result<(), EngineError>;
}

impl Voices for Controller {
    fn ramp(
        &mut self,
        id: VoiceId,
        gain: f32,
        d: Duration,
        curve: Curve,
        stop: bool,
    ) -> Result<(), EngineError> {
        Controller::ramp(self, id, gain, d, curve, stop)
    }
    fn set_trim(&mut self, id: VoiceId, gain: f32) -> Result<(), EngineError> {
        Controller::set_trim(self, id, gain)
    }
    fn set_pan(&mut self, id: VoiceId, pan: f32) -> Result<(), EngineError> {
        Controller::set_pan(self, id, pan)
    }
    fn pan_to(&mut self, id: VoiceId, pan: f32, d: Duration, curve: Curve) -> Result<(), EngineError> {
        Controller::pan_to(self, id, pan, d, curve)
    }
    fn speed_to(
        &mut self,
        id: VoiceId,
        rate: f32,
        pitch: f32,
        d: Duration,
        curve: Curve,
    ) -> Result<(), EngineError> {
        Controller::speed_to(self, id, rate, pitch, d, curve)
    }
    fn set_speed(&mut self, id: VoiceId, rate: f32, pitch: f32) -> Result<(), EngineError> {
        Controller::set_speed(self, id, rate, pitch)
    }
    fn hold_speed(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        Controller::hold_speed(self, id, held)
    }
    fn hold_fade(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        Controller::hold_fade(self, id, held)
    }
    fn hold_pan(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        Controller::hold_pan(self, id, held)
    }
    fn freeze(&mut self, id: VoiceId, ramp: Held) -> Result<(), EngineError> {
        Controller::freeze(self, id, ramp)
    }
    fn stop(&mut self, id: VoiceId) -> Result<(), EngineError> {
        Controller::stop(self, id)
    }
    fn stop_all(&mut self) -> Result<(), EngineError> {
        Controller::stop_all(self)
    }
    fn fade_all(&mut self, d: Duration, curve: Curve) -> Result<(), EngineError> {
        Controller::fade_all(self, d, curve)
    }
    fn exit_loop(&mut self, id: VoiceId, exit: LoopExit, all: bool, stop: bool) -> Result<(), EngineError> {
        Controller::exit_loop(self, id, exit, all, stop)
    }
    fn pause(&mut self, id: VoiceId) -> Result<(), EngineError> {
        Controller::pause(self, id)
    }
    fn resume(&mut self, id: VoiceId) -> Result<(), EngineError> {
        Controller::resume(self, id)
    }
    fn set_duck(&mut self, id: VoiceId, gain: f32, d: Duration, curve: Curve) -> Result<(), EngineError> {
        Controller::set_duck(self, id, gain, d, curve)
    }
    fn seek(&mut self, id: VoiceId, frame: usize, crossfade_frames: u32) -> Result<(), EngineError> {
        Controller::seek(self, id, frame, crossfade_frames)
    }
    fn seek_rearming(&mut self, id: VoiceId, frame: usize, crossfade_frames: u32) -> Result<(), EngineError> {
        Controller::seek_rearming(self, id, frame, crossfade_frames)
    }
}

/// Virtual voices are numbered from here, apart from the engine's, until they are handed over.
const FIRST_ID: u64 = 1 << 62;

/// Output frames a rate move is followed in at most: where it is, the position moves at the rate of its middle.
const RATE_STEP: u64 = 64;

/// The engine of a fast-forward: voices that only know where they are. Time is counted in output frames from the
/// fast-forward's start.
pub(crate) struct VirtualEngine {
    sample_rate: f64,
    /// When the fast-forward's GO was.
    start: Instant,
    clock: u64,
    voices: Vec<VirtualVoice>,
    events: Vec<Event>,
    next_id: u64,
}

impl VirtualEngine {
    pub(crate) fn new(sample_rate: u32, start: Instant) -> Self {
        Self {
            sample_rate: f64::from(sample_rate),
            start,
            clock: 0,
            voices: Vec::new(),
            events: Vec::new(),
            next_id: FIRST_ID,
        }
    }

    /// Voices it plays.
    pub(crate) fn voice_count(&self) -> usize {
        self.voices.len()
    }

    /// The time it has got to.
    pub(crate) fn now(&self) -> Instant {
        self.start + self.duration_of(self.clock)
    }

    /// Output frames since the start.
    pub(crate) fn clock(&self) -> u64 {
        self.clock
    }

    fn frames(&self, d: Duration) -> u32 {
        (d.as_secs_f64() * self.sample_rate).round() as u32
    }

    /// Output frames in `d`, as the clock counts them (rounded up: a time between two frames is reached at the later).
    pub(crate) fn frames_in(&self, d: Duration) -> u64 {
        (d.as_secs_f64() * self.sample_rate).ceil() as u64
    }

    /// The time `frames` stand for.
    pub(crate) fn duration_of(&self, frames: u64) -> Duration {
        Duration::from_secs_f64(frames as f64 / self.sample_rate)
    }

    /// Starts a voice, playing from `file` (the runner's resolved path, for the handover).
    pub(crate) fn play(&mut self, params: VoiceParams, file: PathBuf) -> VoiceId {
        let id = VoiceId(self.next_id);
        self.next_id += 1;
        self.events.push(Event::Started(id));
        self.voices.push(VirtualVoice::new(id, params, file));
        self.collect();
        id
    }

    /// What happened since the last call, as the engine reports it.
    pub(crate) fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Plays on to output frame `limit`, or less: up to the first frame at which a voice reports something, not at
    /// all while something reported waits to be taken. Returns the frame reached.
    pub(crate) fn advance_until(&mut self, limit: u64) -> u64 {
        // What a command made a voice report (an end, a loop left) is taken first, at the time it came.
        if !self.events.is_empty() {
            return self.clock;
        }
        let mut reached = limit.max(self.clock);
        for v in &self.voices {
            let mut ahead = v.clone();
            let (played, event) = ahead.run(reached - self.clock);
            if event {
                reached = reached.min(self.clock + played);
            }
        }
        let frames = reached - self.clock;
        for v in &mut self.voices {
            v.run(frames);
            self.events.append(&mut v.events);
        }
        self.voices.retain(|v| !v.finished);
        // Where each voice is now, as the engine reports it, for what the runner reads from it (passes, positions).
        self.events.extend(self.voices.iter().map(VirtualVoice::position));
        self.clock = reached;
        reached
    }

    /// Something reported is still to be taken (see [`VirtualEngine::take_events`]).
    pub(crate) fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    /// The voices still playing, ready to go on on the real engine.
    pub(crate) fn hand_over(self) -> Vec<Handover> {
        self.voices.into_iter().map(VirtualVoice::hand_over).collect()
    }

    fn voice(&mut self, id: VoiceId) -> Option<&mut VirtualVoice> {
        self.voices.iter_mut().find(|v| v.id == id)
    }

    fn with(&mut self, id: VoiceId, f: impl FnOnce(&mut VirtualVoice, u32), frames: u32) {
        if let Some(v) = self.voice(id) {
            let frames = if v.paused { 0 } else { frames };
            f(v, frames);
        }
    }
}

impl Voices for VirtualEngine {
    fn ramp(
        &mut self,
        id: VoiceId,
        gain: f32,
        d: Duration,
        curve: Curve,
        stop: bool,
    ) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.with(id, |v, frames| v.ramp(gain, frames, curve, stop), frames);
        self.collect();
        Ok(())
    }
    fn set_trim(&mut self, id: VoiceId, gain: f32) -> Result<(), EngineError> {
        let frames = self.frames(PARAM_SMOOTHING);
        self.with(id, |v, frames| v.trim.start(sane_gain(gain), frames, Curve::Linear), frames);
        Ok(())
    }
    fn pan_to(&mut self, id: VoiceId, pan: f32, d: Duration, curve: Curve) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.with(
            id,
            |v, frames| {
                v.pan.start(sane_pan(pan), frames, plain_curve(curve));
                (v.pan_curve, v.pan_held) = (plain_curve(curve), false);
            },
            frames,
        );
        Ok(())
    }
    fn speed_to(
        &mut self,
        id: VoiceId,
        rate: f32,
        pitch: f32,
        d: Duration,
        curve: Curve,
    ) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.with(
            id,
            |v, frames| {
                v.rate.start(sane_rate(rate), frames, plain_curve(curve));
                v.pitch.start(sane_rate(pitch), frames, plain_curve(curve));
                (v.speed_curve, v.speed_held) = (plain_curve(curve), false);
            },
            frames,
        );
        Ok(())
    }
    fn hold_speed(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        self.with(id, |v, _| v.speed_held = held, 0);
        Ok(())
    }
    fn hold_fade(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        self.with(id, |v, _| v.envelope_held = held, 0);
        Ok(())
    }
    fn hold_pan(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError> {
        self.with(id, |v, _| v.pan_held = held, 0);
        Ok(())
    }
    fn freeze(&mut self, id: VoiceId, ramp: Held) -> Result<(), EngineError> {
        let Some(v) = self.voice(id) else { return Ok(()) };
        let frozen = match ramp {
            Held::Gain if v.end_fading => false,
            Held::Gain => {
                v.gain = Ramp::constant(v.gain.value());
                (v.envelope_held, v.stop_after_ramp) = (false, false);
                true
            }
            Held::Pan => {
                (v.pan, v.pan_held) = (Ramp::constant(v.pan.value()), false);
                true
            }
            Held::Speed => {
                v.rate = Ramp::constant(v.rate.value());
                v.pitch = Ramp::constant(v.pitch.value());
                v.speed_held = false;
                true
            }
        };
        if frozen {
            let (envelope, pan, rate, pitch) =
                (v.gain.value(), v.pan.value(), v.rate.value(), v.pitch.value());
            self.events.push(Event::Frozen { id, ramp, envelope, pan, rate, pitch });
        }
        Ok(())
    }
    fn stop(&mut self, id: VoiceId) -> Result<(), EngineError> {
        self.with(id, |v, _| v.stop(), 0);
        self.collect();
        Ok(())
    }
    fn stop_all(&mut self) -> Result<(), EngineError> {
        self.voices.iter_mut().for_each(VirtualVoice::stop);
        self.collect();
        Ok(())
    }
    fn fade_all(&mut self, d: Duration, curve: Curve) -> Result<(), EngineError> {
        let frames = self.frames(d);
        for v in &mut self.voices {
            let frames = if v.paused { 0 } else { frames };
            v.ramp(0.0, frames, curve, true);
        }
        self.collect();
        Ok(())
    }
    fn exit_loop(&mut self, id: VoiceId, exit: LoopExit, all: bool, stop: bool) -> Result<(), EngineError> {
        if let Some(v) = self.voice(id) {
            let (loops, marks) = (v.params.loops.clone(), v.params.marks.clone());
            v.head.exit_loop(&loops, &marks, exit, all, stop);
            v.settle();
        }
        self.collect();
        Ok(())
    }
    fn pause(&mut self, id: VoiceId) -> Result<(), EngineError> {
        self.with(id, |v, _| v.paused |= !v.stopping, 0);
        Ok(())
    }
    fn resume(&mut self, id: VoiceId) -> Result<(), EngineError> {
        self.with(id, |v, _| v.paused &= v.stopping, 0);
        Ok(())
    }
    fn set_duck(&mut self, id: VoiceId, gain: f32, d: Duration, curve: Curve) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.with(
            id,
            |v, frames| {
                v.duck.start(sane_gain(gain), frames, curve);
                v.duck_curve = curve;
            },
            frames,
        );
        Ok(())
    }
    fn seek(&mut self, id: VoiceId, frame: usize, _: u32) -> Result<(), EngineError> {
        self.with(id, |v, _| v.seek(frame, false), 0);
        self.collect();
        Ok(())
    }
    fn seek_rearming(&mut self, id: VoiceId, frame: usize, _: u32) -> Result<(), EngineError> {
        self.with(id, |v, _| v.seek(frame, true), 0);
        self.collect();
        Ok(())
    }
}

impl VirtualEngine {
    /// Passes on what a command made the voices report at once (a stop, a loop left), and lets ended voices go.
    fn collect(&mut self) {
        for v in &mut self.voices {
            self.events.append(&mut v.events);
        }
        self.voices.retain(|v| !v.finished);
    }
}

/// A voice of the virtual engine: where its read head is, and what moves it.
struct VirtualVoice {
    id: VoiceId,
    params: VoiceParams,
    file: PathBuf,
    head: Head,
    gain: Ramp,
    envelope_held: bool,
    stop_after_ramp: bool,
    end_fading: bool,
    /// The level the end fade began at, once it has (a seek back before it brings it back).
    end_fade_from: Option<f32>,
    trim: Ramp,
    duck: Ramp,
    duck_curve: Curve,
    pan: Ramp,
    pan_curve: Curve,
    pan_held: bool,
    rate: Ramp,
    pitch: Ramp,
    speed_curve: Curve,
    speed_held: bool,
    paused: bool,
    stopping: bool,
    finished: bool,
    near_end_sent: bool,
    /// Loops left so far that were reported.
    delivered: u64,
    events: Vec<Event>,
}

impl Clone for VirtualVoice {
    /// Without what it has to report (passed on before it is copied to look ahead).
    fn clone(&self) -> Self {
        Self { params: self.params.clone(), file: self.file.clone(), events: Vec::new(), ..*self }
    }
}

impl VirtualVoice {
    fn new(id: VoiceId, params: VoiceParams, file: PathBuf) -> Self {
        let level = sane_gain(params.gain);
        let mut gain = Ramp::constant(if params.fade_in_frames > 0 { 0.0 } else { level });
        gain.start(level, params.fade_in_frames, params.fade_curve);
        let head = Head::new(&params);
        let at_end = params.start >= head.end;
        let mut voice = Self {
            id,
            file,
            head,
            gain,
            envelope_held: false,
            stop_after_ramp: false,
            end_fading: false,
            end_fade_from: None,
            trim: Ramp::constant(1.0),
            duck: Ramp::constant(1.0),
            duck_curve: Curve::Linear,
            pan: Ramp::constant(sane_pan(params.pan)),
            pan_curve: Curve::Linear,
            pan_held: false,
            rate: Ramp::constant(sane_rate(params.rate)),
            pitch: Ramp::constant(sane_rate(params.pitch)),
            speed_curve: Curve::Linear,
            speed_held: false,
            paused: params.paused,
            stopping: false,
            finished: false,
            near_end_sent: false,
            delivered: 0,
            events: Vec::new(),
            params,
        };
        // Nothing to play: it ends at once, as on the engine, and says so.
        if at_end {
            voice.finish();
        }
        voice
    }

    fn ramp(&mut self, gain: f32, frames: u32, curve: Curve, stop: bool) {
        if stop && frames == 0 {
            self.stop();
            return;
        }
        self.gain.start(sane_gain(gain), frames, curve);
        (self.envelope_held, self.end_fading, self.stop_after_ramp) = (false, false, stop);
    }

    /// Ends at once (the engine's short blend is left out).
    fn stop(&mut self) {
        if !self.finished {
            self.stopping = true;
            self.finish();
        }
    }

    fn finish(&mut self) {
        self.finished = true;
        if self.params.notify_before_end.is_some()
            && !self.near_end_sent
            && !self.stopping
            && !self.stop_after_ramp
        {
            self.near_end_sent = true;
            self.events.push(Event::NearEnd(self.id));
        }
        self.events.push(Event::Finished {
            id: self.id,
            buffer: self.params.buffer.clone(),
            loops: self.params.loops.clone(),
            marks: self.params.marks.clone(),
        });
    }

    fn seek(&mut self, frame: usize, rearm: bool) {
        let loops = self.params.loops.clone();
        self.head.seek(&loops, frame, rearm);
        self.near_end_sent &= self.params.notify_before_end.is_none();
        // Back before the end fade: the level it began at again.
        let span = f64::from(self.params.end_fade_frames) * self.rate_now();
        if let Some(level) = self.end_fade_from
            && frame as f64 + span < self.head.end as f64
            && !self.stop_after_ramp
        {
            (self.end_fade_from, self.end_fading, self.gain) = (None, false, Ramp::constant(level));
        }
        self.settle();
    }

    /// The rate the position moves at now.
    fn rate_now(&self) -> f64 {
        f64::from(self.rate.value()).max(0.01)
    }

    /// Plays up to `frames` output frames, stopping right after the first frame at which it reports something.
    /// Returns the frames played and whether it reported something.
    fn run(&mut self, frames: u64) -> (u64, bool) {
        let mut played = 0;
        if self.faded_out() {
            return (0, true);
        }
        while played < frames && !self.finished {
            if self.paused {
                return (frames, false);
            }
            let moving = !self.speed_held && !self.rate.is_done();
            let rate = if moving {
                // The middle of the step, which is at most `RATE_STEP` long.
                let step = RATE_STEP.min(u64::from(self.rate.left())).max(1);
                let mut mid = self.rate;
                mid.skip(step / 2);
                f64::from(mid.value()).max(0.01)
            } else {
                self.rate_now()
            };
            let mut step = frames - played;
            if moving {
                step = step.min(RATE_STEP.min(u64::from(self.rate.left())).max(1));
            }
            if self.stop_after_ramp && !self.envelope_held {
                step = step.min(u64::from(self.gain.left()).max(1));
            }
            // Whole passes of a vamp at once: a long time in a short loop would else take a step each.
            if moving || !self.skip_passes(step, rate) {
                if let Some(file) = self.to_boundary(rate) {
                    step = step.min((file / rate).ceil().max(1.0) as u64);
                }
                self.head.advance(step as f64 * rate);
            }
            for (ramp, held) in [
                (&mut self.gain, self.envelope_held),
                (&mut self.trim, false),
                (&mut self.duck, false),
                (&mut self.pan, self.pan_held),
                (&mut self.rate, self.speed_held),
                (&mut self.pitch, self.speed_held),
            ] {
                if !held {
                    ramp.skip(step);
                }
            }
            played += step;
            self.settle();
            if self.faded_out() || !self.events.is_empty() {
                return (played, true);
            }
        }
        (played, !self.events.is_empty())
    }

    /// Ends it if a fade to a stop is done; true then. Checked right after each step, so the end comes at the frame
    /// the fade ends and not a step later.
    fn faded_out(&mut self) -> bool {
        if !self.finished && self.stop_after_ramp && !self.envelope_held && self.gain.is_done() {
            self.finish();
            return true;
        }
        false
    }

    /// Plays `frames` output frames at `rate` at once if it is inside a vamp (a loop without a count, not released)
    /// that they take through at least one whole pass, nothing else lying ahead in the loop; true then. Passes are
    /// counted, and it lands where they leave it: in a pass, or in the silence after one.
    fn skip_passes(&mut self, frames: u64, rate: f64) -> bool {
        let loops = &self.params.loops;
        let h = &mut self.head;
        let Some(l) = h.current_loop(loops) else { return false };
        if h.released > h.current || h.loops_left.is_some() || h.jump_at.is_some() || l.end <= l.start {
            return false;
        }
        let len = (l.end - l.start) as f64;
        let (gap, overlap) = (l.gap() as f64, l.overlap(self.params.loop_crossfade_frames) as f64);
        // A pass and the silence after it, or up to where the next one starts under it.
        let period = len + gap - overlap;
        // How far into the period it is.
        let into = match h.gap {
            Some(left) => len + gap - left,
            None if h.pos >= l.start as f64 => h.pos - l.start as f64,
            None => return false,
        };
        let to = into + frames as f64 * rate;
        if period <= 0.0 || into >= period || to < period {
            return false;
        }
        let passes = (to / period).floor();
        let into = to - passes * period;
        h.pass = h.pass.saturating_add(passes.min(f64::from(u32::MAX)) as u32);
        (h.pos, h.gap) = match into < len - overlap || gap == 0.0 {
            true => (l.start as f64 + into, None),
            false => (l.end as f64, Some(len + gap - into)),
        };
        true
    }

    /// File frames from the position to the next point where something happens, if one lies ahead.
    fn to_boundary(&self, rate: f64) -> Option<f64> {
        let h = &self.head;
        if let Some(gap) = h.gap {
            return Some(gap.max(0.0));
        }
        let loops = &self.params.loops;
        let mut points: Vec<f64> = vec![h.end as f64];
        if let Some((at, _)) = h.jump_at {
            points.push(at as f64);
        }
        if let Some(l) = h.current_loop(loops) {
            points.push(l.end as f64);
            let overlap = l.overlap(self.params.loop_crossfade_frames);
            if h.released <= h.current && overlap > 0 {
                points.push((l.end - overlap) as f64);
            }
        }
        if !h.loop_ahead(loops) {
            if self.params.end_fade_frames > 0 && self.end_fade_from.is_none() {
                points.push(h.end as f64 - f64::from(self.params.end_fade_frames) * rate);
            }
            if let Some(lead) = self.params.notify_before_end.filter(|_| !self.near_end_sent) {
                points.push(h.end as f64 - lead as f64 * rate);
            }
        }
        points.into_iter().map(|p| p - h.pos).filter(|d| *d > 1e-9).reduce(f64::min)
    }

    /// Takes what lies at the position: jumps, loops left or passed, the end fade, the near end, the end.
    fn settle(&mut self) {
        if self.finished {
            return;
        }
        let loops = self.params.loops.clone();
        self.head.prepare(&loops, self.params.loop_crossfade_frames);
        if self.head.exit_total > self.delivered {
            for i in self.delivered..self.head.exit_total {
                let last = self.head.exit_last && i + 1 == self.head.exit_total;
                self.events.push(Event::LoopExited { id: self.id, last });
            }
            self.delivered = self.head.exit_total;
        }
        if std::mem::take(&mut self.head.stop_request) {
            self.stop();
            return;
        }
        let h = &self.head;
        let ahead = h.loop_ahead(&loops);
        // Output frames to the end, at the rate of now (the end fade counts in them, as the near end does).
        let left = (h.end as f64 - h.pos).max(0.0) / self.rate_now();
        let end_fade = self.params.end_fade_frames;
        if end_fade > 0
            && self.end_fade_from.is_none()
            && !self.stop_after_ramp
            && !ahead
            && h.gap.is_none()
            && left <= f64::from(end_fade) + 1e-9
        {
            self.end_fade_from = Some(self.gain.target());
            self.gain.start(0.0, left.round() as u32, self.params.fade_curve);
            (self.end_fading, self.envelope_held) = (true, false);
        }
        if h.gap.is_none() && h.pos >= h.end as f64 - 1e-9 {
            self.finish();
            return;
        }
        if let Some(lead) = self.params.notify_before_end
            && !self.near_end_sent
            && !self.stopping
            && !self.stop_after_ramp
            && !ahead
            && left <= lead as f64 + 1e-9
        {
            self.near_end_sent = true;
            self.events.push(Event::NearEnd(self.id));
        }
    }

    /// Where it is, as the engine reports it ([`Event::Position`]).
    fn position(&self) -> Event {
        let (h, loops) = (&self.head, &self.params.loops);
        let looping = h.released <= h.current
            && h.current_loop(loops).is_some_and(|l| (l.start as f64..=l.end as f64).contains(&h.pos));
        Event::Position {
            id: self.id,
            frame: (h.pos.round().max(0.0) as usize).min(h.end),
            gain: self.gain.value() * self.trim.value() * self.duck.value(),
            looping,
            pass: h.loop_pass(loops),
            gap: h.gap.map(|left| left.max(0.0).round() as usize),
            pan: self.pan.value(),
            rate: self.rate.value(),
            pitch: self.pitch.value(),
        }
    }

    /// What the real engine needs to go on where this voice is.
    fn hand_over(mut self) -> Handover {
        let loops = self.params.loops.clone();
        // In the silence between two passes: the next pass begins.
        if self.head.gap.is_some()
            && let Some(l) = self.head.current_loop(&loops)
        {
            self.head.gap = None;
            self.head.pos = l.start as f64;
            self.head.count_pass();
        }
        let h = self.head;
        let mut regions: Vec<LoopRegion> = loops.to_vec();
        let repeats =
            if h.released > h.current && h.current >= h.exit_released { Some(0) } else { h.loops_left };
        if let Some(l) = regions.get_mut(h.current) {
            l.repeats = repeats;
        }
        // Loops a devamp released and the voice has not left yet: released again on the real one, from the first it
        // holds (the one it is in, unless that has no repeats left: that one is released by itself).
        let held_from = h.current + usize::from(repeats == Some(0) && h.current < loops.len());
        let exits = h.exit_released.saturating_sub(held_from);
        let first_exit = match h.jump_at {
            Some((_, crossfade_frames)) => LoopExit::AtNextMark { crossfade_frames },
            None => LoopExit::AtLoopEnd,
        };
        let mut params = self.params.clone();
        params.start = (h.pos.round() as usize).min(h.end);
        params.loops = regions.into();
        params.pass = h.pass;
        params.gain = self.gain.value();
        params.fade_in_frames = 0;
        params.pan = self.pan.value();
        (params.rate, params.pitch) = (self.rate.value(), self.pitch.value());
        params.paused = self.paused;
        let moving = |r: &Ramp| (!r.is_done()).then(|| (r.target(), r.left()));
        Handover {
            id: self.id,
            file: self.file,
            params,
            envelope: self.gain,
            stop: self.stop_after_ramp,
            end_fade_from: self.end_fade_from,
            envelope_held: self.envelope_held,
            trim: self.trim.target(),
            duck: (self.duck.value(), moving(&self.duck), self.duck_curve),
            pan: moving(&self.pan).map(|m| (m, self.pan_curve)),
            pan_held: self.pan_held,
            speed: moving(&self.rate).map(|(rate, left)| (rate, self.pitch.target(), left, self.speed_curve)),
            speed_held: self.speed_held,
            exits: (0..exits).map(|i| if i == 0 { first_exit } else { LoopExit::AtLoopEnd }).collect(),
            stop_on_exit: h.stop_on_exit,
            pass: h.loop_pass(&loops),
        }
    }
}

/// A voice of a fast-forward, to start on the real engine where it is.
pub(crate) struct Handover {
    /// Its virtual id, which the runner's records still name.
    pub id: VoiceId,
    pub file: PathBuf,
    /// From where it is, with the passes and loops it has left; the buffer is still the virtual one.
    pub params: VoiceParams,
    /// The fade envelope as it is, part-way through a fade (see [`Controller::set_envelope`]); `stop`: a fade to a
    /// stop.
    pub envelope: Ramp,
    pub stop: bool,
    /// The envelope is the end fade, begun at this level.
    pub end_fade_from: Option<f32>,
    pub envelope_held: bool,
    /// Trim as it is set.
    pub trim: f32,
    /// Duck as it is, the rest of its move (target, frames) and its curve.
    pub duck: (f32, Option<(f32, u32)>, Curve),
    /// The rest of a pan move: target, frames, and its curve.
    pub pan: Option<((f32, u32), Curve)>,
    pub pan_held: bool,
    /// The rest of a move of rate and pitch: targets, frames, and its curve.
    pub speed: Option<(f32, f32, u32, Curve)>,
    pub speed_held: bool,
    /// Loops a devamp released that it is still in or before, to release again in this order.
    pub exits: Vec<LoopExit>,
    pub stop_on_exit: bool,
    /// The loop and pass it is in, as the engine would report it.
    pub pass: Option<jq_engine::LoopPass>,
}

/// The engine's read head ([`jq_engine`]'s `Head`), on a fractional position, without crossfades.
#[derive(Clone, Copy, Debug)]
struct Head {
    pos: f64,
    end: usize,
    current: usize,
    released: usize,
    loops_left: Option<u32>,
    jump_at: Option<(usize, u32)>,
    /// In the silence after a pass: file frames left of it.
    gap: Option<f64>,
    exit_released: usize,
    stop_on_exit: bool,
    exit_total: u64,
    exit_last: bool,
    stop_request: bool,
    pass: u32,
}

impl Head {
    fn new(p: &VoiceParams) -> Self {
        let end = p.end.unwrap_or(p.buffer.frames()).min(p.buffer.frames());
        let current = p.loops.iter().position(|l| l.end > p.start).unwrap_or(p.loops.len());
        let mut head = Self {
            pos: p.start as f64,
            end,
            current,
            released: current,
            loops_left: None,
            jump_at: None,
            gap: None,
            exit_released: 0,
            stop_on_exit: false,
            exit_total: 0,
            exit_last: false,
            stop_request: false,
            pass: 1,
        };
        head.enter_loop(&p.loops);
        if p.loops.get(current).is_some_and(|l| l.start <= p.start) {
            head.pass = p.pass.max(1);
        }
        head
    }

    fn enter_loop(&mut self, loops: &[LoopRegion]) {
        let Some(l) = loops.get(self.current) else { return };
        self.pass = 1;
        self.loops_left = l.repeats;
        if l.repeats == Some(0) {
            self.released = self.released.max(self.current + 1);
        }
    }

    fn current_loop(&self, loops: &[LoopRegion]) -> Option<LoopRegion> {
        let mut l = loops.get(self.current).copied()?;
        if self.end > l.start {
            l.end = l.end.min(self.end);
        }
        Some(l)
    }

    fn loop_pass(&self, loops: &[LoopRegion]) -> Option<jq_engine::LoopPass> {
        self.current_loop(loops)
            .filter(|l| (l.start as f64..=l.end as f64).contains(&self.pos))
            .map(|_| jq_engine::LoopPass { index: self.current, pass: self.pass })
    }

    fn loop_ahead(&self, loops: &[LoopRegion]) -> bool {
        self.released < loops.len()
    }

    fn exit_loop(&mut self, loops: &[LoopRegion], marks: &[usize], exit: LoopExit, all: bool, stop: bool) {
        let target = self.released;
        let Some(l) = loops.get(target).copied() else { return };
        self.released = if all { loops.len() } else { target + 1 };
        self.exit_released = self.released;
        self.stop_on_exit = stop;
        if target != self.current || !(l.start as f64..l.end as f64).contains(&self.pos) {
            return;
        }
        match exit {
            LoopExit::AtLoopEnd => {}
            LoopExit::Immediate { .. } => self.jump(l.end as f64),
            LoopExit::AtNextMark { crossfade_frames } => {
                let next = marks.partition_point(|&m| (m as f64) <= self.pos);
                if let Some(&mark) = marks.get(next).filter(|&&m| m < l.end) {
                    self.jump_at = Some((mark, crossfade_frames));
                }
            }
        }
    }

    fn seek(&mut self, loops: &[LoopRegion], to: usize, rearm: bool) {
        self.jump(to as f64);
        self.jump_at = None;
        let current = loops.iter().position(|l| l.end > to).unwrap_or(loops.len());
        let within_counted = current == self.current
            && loops.get(current).is_some_and(|l| l.repeats.is_some() && l.start <= to);
        let before_current = current == self.current && loops.get(current).is_some_and(|l| to < l.start);
        if rearm && within_counted && self.loops_left == Some(0) {
            self.released = current + 1;
            self.exit_released = self.exit_released.min(current);
        } else if rearm && self.released > current {
            self.current = current;
            self.released = current;
            self.exit_released = self.exit_released.min(current);
            if !within_counted {
                self.enter_loop(loops);
            }
        } else if current != self.current {
            self.current = current;
            self.released = self.released.max(current);
            self.enter_loop(loops);
        } else if before_current {
            self.enter_loop(loops);
        }
    }

    fn jump(&mut self, to: f64) {
        self.gap = None;
        self.pos = to;
    }

    fn count_pass(&mut self) {
        self.pass = self.pass.saturating_add(1);
        if let Some(n) = self.loops_left.as_mut() {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.released = self.current + 1;
            }
        }
    }

    /// Moves on by `file` frames: through the silence after a pass first.
    fn advance(&mut self, file: f64) {
        match self.gap.as_mut() {
            Some(gap) => *gap -= file,
            None => self.pos += file,
        }
    }

    /// The engine's `Head::prepare`, for a position that may have gone past the point it takes (the rest is carried
    /// over), until nothing more is due.
    fn prepare(&mut self, loops: &[LoopRegion], crossfade: u32) {
        for _ in 0..64 {
            let mut moved = false;
            if let Some((at, _)) = self.jump_at
                && self.pos >= at as f64
            {
                self.jump_at = None;
                if let Some(l) = self.current_loop(loops) {
                    self.pos = l.end as f64 + (self.pos - at as f64);
                    moved = true;
                }
            }
            if let Some(l) = self.current_loop(loops)
                && self.released <= self.current
                && self.gap.is_none()
                && let overlap = l.overlap(crossfade)
                && overlap > 0
                && self.pos >= (l.end - overlap) as f64
            {
                self.pos = l.start as f64 + (self.pos - (l.end - overlap) as f64);
                self.count_pass();
                moved = true;
            }
            if let Some(l) = self.current_loop(loops)
                && (self.pos >= l.end as f64 || self.gap.is_some())
            {
                if self.released > self.current {
                    if self.gap.take().is_some() {
                        self.pos = l.end as f64;
                    }
                    if self.current < self.exit_released {
                        self.exit_total += 1;
                        self.exit_last = self.stop_on_exit || self.current + 1 >= self.exit_released;
                        self.stop_request |= self.stop_on_exit;
                    }
                    self.current += 1;
                    self.enter_loop(loops);
                    moved = true;
                } else if l.gap() > 0 {
                    match self.gap {
                        None => {
                            self.gap = Some(l.gap() as f64 - (self.pos - l.end as f64));
                            self.pos = l.end as f64;
                            moved = true;
                        }
                        Some(gap) if gap <= 1e-9 => {
                            self.gap = None;
                            self.pos = l.start as f64 - gap;
                            self.count_pass();
                            moved = true;
                        }
                        Some(_) => {}
                    }
                } else {
                    self.pos = l.start as f64 + (self.pos - l.end as f64);
                    self.count_pass();
                    moved = true;
                }
            }
            if !moved || self.stop_request {
                return;
            }
        }
    }
}

fn sane_gain(gain: f32) -> f32 {
    if gain.is_nan() { 0.0 } else { gain.clamp(0.0, 16.0) }
}

fn sane_pan(pan: f32) -> f32 {
    if pan.is_nan() { 0.0 } else { pan.clamp(-1.0, 1.0) }
}

fn sane_rate(rate: f32) -> f32 {
    if rate.is_finite() { rate.clamp(0.25, 4.0) } else { 1.0 }
}

fn plain_curve(curve: Curve) -> Curve {
    if curve == Curve::SCurve { curve } else { Curve::Linear }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use jq_engine::{AudioBuffer, stream::StreamData};

    use super::*;

    const RATE: u32 = 1000;

    fn params(frames: usize) -> VoiceParams {
        VoiceParams::new(Arc::new(AudioBuffer::streamed(RATE, Arc::new(StreamData::new(frames)))))
    }

    fn engine_with(p: VoiceParams) -> (VirtualEngine, VoiceId) {
        let mut e = VirtualEngine::new(RATE, Instant::now());
        let id = e.play(p, PathBuf::from("a.wav"));
        e.take_events();
        (e, id)
    }

    /// The frames at which `e` reports something, up to `limit`, with what.
    fn timeline(e: &mut VirtualEngine, limit: u64) -> Vec<(u64, String)> {
        let mut seen = Vec::new();
        while e.clock() < limit {
            let at = e.advance_until(limit);
            for event in e.take_events() {
                let what = match event {
                    Event::Position { .. } => continue,
                    Event::Finished { .. } => "end".to_owned(),
                    Event::NearEnd(_) => "near".to_owned(),
                    Event::LoopExited { last, .. } => format!("exit {last}"),
                    other => format!("{other:?}"),
                };
                seen.push((at, what));
            }
        }
        seen
    }

    #[test]
    fn a_voice_ends_with_its_range_at_its_rate() {
        let mut p = params(1000);
        (p.start, p.end, p.rate, p.pitch) = (100, Some(900), 2.0, 2.0);
        p.notify_before_end = Some(50);
        let (mut e, _) = engine_with(p);
        assert_eq!(timeline(&mut e, 2000), [(350, "near".to_owned()), (400, "end".to_owned())]);
    }

    /// A counted loop jumps back as often as it was told, with its silence between passes; a vamp until it is left.
    #[test]
    fn loops_and_vamps_run_as_in_the_engine() {
        let mut p = params(1000);
        p.loops = Arc::from([LoopRegion { start: 100, end: 200, repeats: Some(2), delay: 50 }]);
        let (mut e, _) = engine_with(p);
        // 200 + 2 × (50 gap + 100) + 800 to the end.
        assert_eq!(timeline(&mut e, 5000), [(1300, "end".to_owned())]);

        let mut p = params(1000);
        p.loops = Arc::from([LoopRegion { start: 100, end: 200, repeats: None, delay: 0 }]);
        let (mut e, id) = engine_with(p);
        assert!(timeline(&mut e, 1050).is_empty(), "still in the vamp");
        e.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
        // At 1050 the pass is half through (pass 10 began at 1000): its end at 1100, then 800 more.
        assert_eq!(timeline(&mut e, 5000), [(1100, "exit true".to_owned()), (1900, "end".to_owned())]);
    }

    /// A rate move changes how fast the position moves while it runs.
    #[test]
    fn a_rate_move_is_followed() {
        let p = params(1000);
        let (mut e, id) = engine_with(p);
        e.speed_to(id, 2.0, 2.0, Duration::from_millis(200), Curve::Linear).unwrap();
        // 200 output frames from 1 to 2: 300 file frames; then 700 at 2: 350.
        let end = timeline(&mut e, 2000);
        assert_eq!(end.len(), 1);
        assert!((549..=551).contains(&end[0].0), "{end:?}");
    }

    /// A fade to a stop ends the voice with the fade; handed over halfway, the envelope is halfway and goes on.
    #[test]
    fn a_fade_to_a_stop_ends_it_and_is_handed_over_part_way() {
        let (mut e, id) = engine_with(params(10_000));
        e.fade_out(id, Duration::from_millis(400), Curve::Linear).unwrap();
        e.advance_until(100);
        let over = e.hand_over();
        assert_eq!(over.len(), 1);
        assert_eq!((over[0].params.start, over[0].stop), (100, true));
        assert!((over[0].envelope.value() - 0.75).abs() < 1e-6);
        assert_eq!(over[0].envelope.left(), 300);

        let (mut e, id) = engine_with(params(10_000));
        e.fade_out(id, Duration::from_millis(400), Curve::Linear).unwrap();
        assert_eq!(timeline(&mut e, 1000), [(400, "end".to_owned())]);
    }

    /// Handed over in a counted loop, the voice keeps its pass and the jumps back it has left.
    #[test]
    fn a_voice_in_a_loop_is_handed_over_with_its_passes() {
        let mut p = params(1000);
        p.loops = Arc::from([LoopRegion { start: 100, end: 200, repeats: Some(3), delay: 0 }]);
        let (mut e, _) = engine_with(p);
        e.advance_until(450);
        let over = e.hand_over();
        // 200, then passes at 200–300 (2), 300–400 (3), 400–450 into pass 4: at 150, no jump left.
        assert_eq!(over[0].params.start, 150);
        assert_eq!(over[0].params.pass, 4);
        assert_eq!(over[0].params.loops[0].repeats, Some(0));
    }

    /// A long time in a short vamp is taken in whole passes at once and lands where pass for pass would: in a pass
    /// or in the silence after one.
    #[test]
    fn a_long_time_in_a_vamp_lands_where_it_would() {
        let position = |at: u64| {
            let mut p = params(1000);
            p.loops = Arc::from([LoopRegion { start: 0, end: 100, repeats: None, delay: 30 }]);
            let (mut e, _) = engine_with(p);
            e.advance_until(at);
            e.take_events().into_iter().rev().find_map(|event| match event {
                Event::Position { frame, pass, gap, .. } => Some((frame, pass.map(|p| p.pass), gap)),
                _ => None,
            })
        };
        // A pass and its silence take 130 frames: 769 of them by 99 970.
        assert_eq!(position(100_045), Some((75, Some(770), None)));
        assert_eq!(position(100_080), Some((100, Some(770), Some(20))));
        assert_eq!(position(100_110), Some((10, Some(771), None)));
        let started = std::time::Instant::now();
        assert!(position(86_400_000).is_some());
        assert!(started.elapsed() < Duration::from_secs(1), "a day in a vamp takes no time");
    }

    /// A counted loop out of repeats is released by itself: a devamp then releases the next loop, and only that one
    /// is released again on the real engine.
    #[test]
    fn a_devamp_after_the_last_pass_is_handed_over_once() {
        let mut p = params(1000);
        p.loops = Arc::from([
            LoopRegion { start: 0, end: 100, repeats: Some(1), delay: 0 },
            LoopRegion { start: 200, end: 300, repeats: None, delay: 0 },
        ]);
        let (mut e, id) = engine_with(p);
        e.advance_until(150);
        e.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
        let over = e.hand_over();
        assert_eq!((over[0].params.start, over[0].params.pass), (50, 2));
        assert_eq!(over[0].params.loops[0].repeats, Some(0));
        assert_eq!(over[0].exits, [LoopExit::AtLoopEnd], "the vamp after it, not one more");
    }

    /// The end fade counts in output frames, at the voice's rate, as on the engine.
    #[test]
    fn the_end_fade_counts_at_the_rate() {
        let mut p = params(1000);
        (p.rate, p.pitch, p.end_fade_frames) = (2.0, 2.0, 100);
        let (mut e, _) = engine_with(p);
        // The end at 500 output frames; the fade from 400 on.
        e.advance_until(450);
        let over = e.hand_over();
        assert_eq!(over[0].params.start, 900);
        assert!((over[0].envelope.value() - 0.5).abs() < 0.02, "{}", over[0].envelope.value());
        assert_eq!(over[0].envelope.left(), 50);
    }
}
