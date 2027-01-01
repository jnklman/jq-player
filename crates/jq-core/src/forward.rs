//! The fast-forward of a load or start at a time: the runner plays a cue's first seconds without sound, as if its GO
//! had been that long ago, on a virtual engine that knows only where its voices are. It follows the engine's read head
//! (loops, vamps and their exits, gaps and overlaps between passes, marks, seeks) and what moves a voice's position or
//! ends it (the rate and its moves, fades to a stop), where its fade-in and end fade are (part of the file, see
//! [`Edges`]) and how its sends to the busses move, from one point where something happens to the
//! next instead of frame by frame. What it reports is what the engine reports at those points (a voice's end, its near
//! end, a left loop, a frozen move), so the runner goes on as it would have. At the end each voice is handed over
//! ([`Handover`]) to start on the real engine where the virtual one is. Its triggers are told when it is there, not ahead,
//! and none of them again by the engine.
//!
//! Left out, as too short to matter for a rehearsal: the blends of a stop, a pause and a loop's crossfade, and the
//! latency of a stretcher. Ducking is left to the handover: a cue ducks only those of other GOs, so nothing in a
//! fast-forward, which is one GO, ducks anything else in it.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use jq_engine::{
    Controller, Curve, Edges, EngineError, Event, Held, LoopExit, LoopRegion, LoopState, MAX_BUSSES,
    PARAM_SMOOTHING, Ramp, Trigger, TriggerCursor, VoiceId, VoiceOut, VoiceParams, plain_curve, sane_gain,
    sane_pan, sane_rate,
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
        self.pan_to(id, pan, PARAM_SMOOTHING, Curve::LINEAR)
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
        self.speed_to(id, rate, pitch, PARAM_SMOOTHING, Curve::LINEAR)
    }
    fn hold_speed(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError>;
    fn hold_fade(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError>;
    fn hold_pan(&mut self, id: VoiceId, held: bool) -> Result<(), EngineError>;
    fn send_to(
        &mut self,
        id: VoiceId,
        slot: usize,
        gain: f32,
        d: Duration,
        curve: Curve,
    ) -> Result<(), EngineError>;
    fn hold_send(&mut self, id: VoiceId, slot: usize, held: bool) -> Result<(), EngineError>;
    fn freeze(&mut self, id: VoiceId, ramp: Held) -> Result<(), EngineError>;
    fn stop(&mut self, id: VoiceId) -> Result<(), EngineError>;
    fn stop_all(&mut self) -> Result<(), EngineError>;
    fn fade_all(&mut self, d: Duration, curve: Curve) -> Result<(), EngineError>;
    fn exit_loop(&mut self, id: VoiceId, exit: LoopExit, all: bool, stop: bool) -> Result<(), EngineError>;
    fn hold_loops(&mut self, id: VoiceId, from: usize) -> Result<(), EngineError>;
    fn pause(&mut self, id: VoiceId) -> Result<(), EngineError>;
    fn resume(&mut self, id: VoiceId) -> Result<(), EngineError>;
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
    fn send_to(
        &mut self,
        id: VoiceId,
        slot: usize,
        gain: f32,
        d: Duration,
        curve: Curve,
    ) -> Result<(), EngineError> {
        Controller::send_to(self, id, slot, gain, d, curve)
    }
    fn hold_send(&mut self, id: VoiceId, slot: usize, held: bool) -> Result<(), EngineError> {
        Controller::hold_send(self, id, slot, held)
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
    fn hold_loops(&mut self, id: VoiceId, from: usize) -> Result<(), EngineError> {
        Controller::hold_loops(self, id, from)
    }
    fn pause(&mut self, id: VoiceId) -> Result<(), EngineError> {
        Controller::pause(self, id)
    }
    fn resume(&mut self, id: VoiceId) -> Result<(), EngineError> {
        Controller::resume(self, id)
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
        let mut told = Vec::new();
        for v in &mut self.voices {
            v.run(frames);
            told.append(&mut v.events);
        }
        self.voices.retain(|v| !v.finished);
        // Where each voice is now, as the engine reports it, for what the runner reads from it (passes, positions).
        // First, as what is set off by the rest may go by it (a jump by some seconds).
        self.events.extend(self.voices.iter().map(VirtualVoice::position));
        self.events.append(&mut told);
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

    /// Puts a voice just started where `placed` says, and lets it play on for `frames` output frames, but not up to
    /// anything it would report: that is for the engine it is handed to.
    pub(crate) fn place(&mut self, id: VoiceId, placed: Placed, frames: u64) {
        self.events.clear();
        if let Some(voice) = self.voices.iter_mut().find(|voice| voice.id == id) {
            voice.place(placed);
            // (Whoever played it has done what they start.)
            voice.passes_triggers = true;
            let (played, event) = voice.clone().run(frames);
            let on = if event { played.saturating_sub(1) } else { frames };
            if on > 0 {
                voice.run(on);
            }
            voice.passes_triggers = false;
            voice.events.clear();
        }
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
        self.with(id, |v, frames| v.trim.start(sane_gain(gain), frames, Curve::LINEAR), frames);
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
    fn send_to(
        &mut self,
        id: VoiceId,
        slot: usize,
        gain: f32,
        d: Duration,
        curve: Curve,
    ) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.with(
            id,
            |v, frames| {
                if let Some(send) = v.send(slot) {
                    send.gain.start(sane_gain(gain), frames, curve);
                    send.held = false;
                }
            },
            frames,
        );
        Ok(())
    }
    fn hold_send(&mut self, id: VoiceId, slot: usize, held: bool) -> Result<(), EngineError> {
        // (One that was never moved has nothing to hold.)
        let moved = |v: &mut VirtualVoice, _| {
            v.sends.iter_mut().filter(|send| send.slot == slot).for_each(|send| send.held = held);
        };
        self.with(id, moved, 0);
        Ok(())
    }
    fn freeze(&mut self, id: VoiceId, ramp: Held) -> Result<(), EngineError> {
        let Some(v) = self.voice(id) else { return Ok(()) };
        let mut send = 0.0;
        let frozen = match ramp {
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
            Held::Send(slot) => match v.send(slot) {
                Some(moved) => {
                    send = moved.gain.value();
                    (moved.gain, moved.held) = (Ramp::constant(send), false);
                    true
                }
                None => false,
            },
        };
        if frozen {
            let (envelope, pan, rate, pitch) =
                (v.gain.value(), v.pan.value(), v.rate.value(), v.pitch.value());
            self.events.push(Event::Frozen { id, ramp, envelope, pan, rate, pitch, send });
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
            let from = v.head.pos;
            v.head.exit_loop(&loops, &marks, exit, all, stop);
            if v.head.pos != from {
                v.leave_out_triggers(&loops);
            }
            v.settle();
        }
        self.collect();
        Ok(())
    }
    fn hold_loops(&mut self, id: VoiceId, from: usize) -> Result<(), EngineError> {
        if let Some(v) = self.voice(id) {
            v.head.loops.hold_again(from);
            let VirtualVoice { told, head, params, .. } = v;
            told.hold(&head.loops, &params.loops, |at| Trigger::first_from(&params.triggers, at));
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
    fn seek(&mut self, id: VoiceId, frame: usize, _: u32) -> Result<(), EngineError> {
        self.leave_out_triggers(id);
        self.with(id, |v, _| v.seek(frame, false), 0);
        self.collect();
        Ok(())
    }
    fn seek_rearming(&mut self, id: VoiceId, frame: usize, _: u32) -> Result<(), EngineError> {
        self.leave_out_triggers(id);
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

    /// The voice jumps on before it plays from where it jumped to just now: the triggers there are not heard, and told
    /// again at each of several jumps at once they would become more and more.
    fn leave_out_triggers(&mut self, jumps: VoiceId) {
        self.events.retain(|event| !matches!(event, Event::TriggerAhead { id, .. } if *id == jumps));
    }
}

/// The gain of a voice for the bus in `slot`, moved apart from its others.
#[derive(Clone, Copy)]
pub(crate) struct MovedSend {
    pub slot: usize,
    /// The way it goes, as far as it has come.
    pub gain: Ramp,
    /// It stands on that way (a paused volume cue).
    pub held: bool,
}

/// Where a voice is that plays elsewhere, for [`VirtualEngine::place`].
pub(crate) struct Placed {
    /// The frame, or in the silence after a pass (`gap`: file frames left of it) the start of its loop.
    pub start: usize,
    pub gap: usize,
    /// Which pass of the loop there it is on, and how often it still goes back (`None`: until it is released).
    pub pass: u32,
    pub repeats: Option<u32>,
    /// How far the time that runs on through loops is ahead (see [`VoiceParams::repeated`]).
    pub repeated: i64,
    /// Loops it was told to leave, those passed among them: the first of the rest `first`.
    pub exits: usize,
    pub first: LoopExit,
    pub stop_on_exit: bool,
    /// The file's fade-in: output frames, and where in the file it begins.
    pub fade_in: (u32, usize),
    pub gain: Ramp,
    pub gain_held: bool,
    pub stop: bool,
    pub pan: Ramp,
    pub pan_curve: Curve,
    pub pan_held: bool,
    pub rate: Ramp,
    pub pitch: Ramp,
    pub speed_curve: Curve,
    pub speed_held: bool,
    pub sends: Vec<MovedSend>,
    pub paused: bool,
    /// How far it has told its triggers; `None`: up to where it is.
    pub triggers_from: Option<TriggerCursor>,
}

/// A trigger still to be told: its index, the place it lies in, and where the head is when it is heard.
type Upcoming = (usize, (usize, u32), f64);

/// A voice of the virtual engine: where its read head is, and what moves it.
struct VirtualVoice {
    id: VoiceId,
    params: VoiceParams,
    file: PathBuf,
    head: Head,
    gain: Ramp,
    envelope_held: bool,
    stop_after_ramp: bool,
    /// The fade-in and end fade, and whether the latter counts where it is (as the engine's head has them).
    edges: Edges,
    last_pass: Option<bool>,
    /// The end fade began part-way, here (a loop released inside it).
    end_from: Option<f64>,
    trim: Ramp,
    pan: Ramp,
    pan_curve: Curve,
    pan_held: bool,
    rate: Ramp,
    pitch: Ramp,
    speed_curve: Curve,
    speed_held: bool,
    /// The sends moved so far; the others are as in `params`.
    sends: Vec<MovedSend>,
    paused: bool,
    stopping: bool,
    finished: bool,
    near_end_sent: bool,
    /// Loops left so far that were reported.
    delivered: u64,
    /// How far its triggers are told.
    told: TriggerCursor,
    /// It passes them without telling.
    passes_triggers: bool,
    events: Vec<Event>,
}

impl Clone for VirtualVoice {
    /// Without what it has to report (passed on before it is copied to look ahead).
    fn clone(&self) -> Self {
        Self {
            params: self.params.clone(),
            file: self.file.clone(),
            sends: self.sends.clone(),
            events: Vec::new(),
            ..*self
        }
    }
}

impl VirtualVoice {
    fn new(id: VoiceId, params: VoiceParams, file: PathBuf) -> Self {
        let gain = Ramp::constant(sane_gain(params.gain));
        let head = Head::new(&params);
        let at_end = params.start >= head.loops.end;
        let first = Trigger::first_from(&params.triggers, params.start);
        let told = TriggerCursor::starting(params.triggers_from, head.place(&params.loops), first);
        let mut voice = Self {
            id,
            file,
            head,
            gain,
            envelope_held: false,
            stop_after_ramp: false,
            edges: Edges::new(&params),
            last_pass: None,
            end_from: params.end_fade_from.map(|from| from as f64),
            trim: Ramp::constant(1.0),
            pan: Ramp::constant(sane_pan(params.pan)),
            pan_curve: Curve::LINEAR,
            pan_held: false,
            rate: Ramp::constant(sane_rate(params.rate)),
            pitch: Ramp::constant(sane_rate(params.pitch)),
            speed_curve: Curve::LINEAR,
            speed_held: false,
            sends: Vec::new(),
            paused: params.paused,
            stopping: false,
            finished: false,
            near_end_sent: false,
            delivered: 0,
            told,
            passes_triggers: false,
            events: Vec::new(),
            params,
        };
        // Nothing to play: it ends at once, as on the engine, and says so.
        if at_end {
            voice.finish();
        }
        voice
    }

    fn place(&mut self, placed: Placed) {
        let mut params = self.params.clone();
        params.start = placed.start.min(params.end_frame().saturating_sub(1));
        (params.gap, params.pass, params.paused) = (placed.gap, placed.pass.max(1), placed.paused);
        (params.fade_in_frames, params.fade_in_at) = placed.fade_in;
        params.triggers_from = placed.triggers_from;
        params.repeated = placed.repeated;
        let current = params.loops.iter().position(|region| region.end > params.start);
        if let Some(i) = current.filter(|i| params.loops[*i].start <= params.start) {
            let mut regions = params.loops.to_vec();
            // How far the fade-in is ahead by the passes before.
            let len = regions[i].end.min(params.end_frame()) - regions[i].start;
            let step = len.saturating_sub(regions[i].overlap(params.loop_crossfade_frames)) as i64;
            params.fade_in_ahead = i64::from(params.pass - 1).saturating_mul(step);
            regions[i].repeats = placed.repeats;
            params.loops = regions.into();
        }
        let mut voice = Self::new(self.id, params, std::mem::take(&mut self.file));
        let (loops, marks) = (voice.params.loops.clone(), voice.params.marks.clone());
        for i in voice.head.loops.current..placed.exits.min(loops.len()) {
            let exit = if i == voice.head.loops.current { placed.first } else { LoopExit::AtLoopEnd };
            voice.head.exit_loop(&loops, &marks, exit, false, placed.stop_on_exit);
        }
        (voice.gain, voice.envelope_held, voice.stop_after_ramp) =
            (placed.gain, placed.gain_held, placed.stop);
        (voice.pan, voice.pan_curve, voice.pan_held) = (placed.pan, placed.pan_curve, placed.pan_held);
        (voice.rate, voice.pitch) = (placed.rate, placed.pitch);
        (voice.speed_curve, voice.speed_held) = (placed.speed_curve, placed.speed_held);
        voice.sends = placed.sends;
        *self = voice;
    }

    fn ramp(&mut self, gain: f32, frames: u32, curve: Curve, stop: bool) {
        if stop && frames == 0 {
            self.stop();
            return;
        }
        self.gain.start(sane_gain(gain), frames, curve);
        (self.envelope_held, self.stop_after_ramp) = (false, stop);
    }

    /// The send to the bus in `slot`, to be moved; `None` where the engine has none.
    fn send(&mut self, slot: usize) -> Option<&mut MovedSend> {
        let VoiceOut::Busses(sends) = &self.params.out else { return None };
        if slot >= MAX_BUSSES {
            return None;
        }
        let known = self.sends.iter().position(|send| send.slot == slot);
        let index = known.unwrap_or_else(|| {
            self.sends.push(MovedSend { slot, gain: Ramp::constant(sends.gain(slot)), held: false });
            self.sends.len() - 1
        });
        self.sends.get_mut(index)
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
            effects: None,
            triggers: None,
        });
    }

    fn seek(&mut self, frame: usize, rearm: bool) {
        let loops = self.params.loops.clone();
        self.head.seek(&loops, frame, rearm);
        self.near_end_sent &= self.params.notify_before_end.is_none();
        // The fades as they are there.
        (self.last_pass, self.end_from) = (None, None);
        let to = Trigger::first_from(&self.params.triggers, frame.min(self.head.loops.end));
        self.told = TriggerCursor::new(self.head.place(&loops), to);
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
        // (Those where it starts, unless it was paused or stopped right away.)
        self.tell_triggers();
        if !self.events.is_empty() {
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
                (&mut self.pan, self.pan_held),
                (&mut self.rate, self.speed_held),
                (&mut self.pitch, self.speed_held),
            ] {
                if !held {
                    ramp.skip(step);
                }
            }
            for send in self.sends.iter_mut().filter(|send| !send.held) {
                send.gain.skip(step);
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
        let Some(l) = h.loops.current_loop(loops) else { return false };
        if !h.loops.holds() || h.loops.loops_left.is_some() || h.loops.jump_at.is_some() || l.end <= l.start {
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
        // (Of the pass before, too, which may still be heard under this one.)
        let pass = h.loops.pass;
        let to_come = |trigger: &Trigger| match &trigger.passes {
            None => true,
            Some(passes) => passes.iter().any(|on| *on >= pass.saturating_sub(1)),
        };
        let inside = |trigger: &&Trigger| (l.start..l.end).contains(&trigger.at);
        if self.params.triggers.iter().filter(inside).any(to_come) {
            return false;
        }
        let passes = (to / period).floor();
        let into = to - passes * period;
        h.loops.pass = h.loops.pass.saturating_add(passes.min(f64::from(u32::MAX)) as u32);
        h.ahead += passes * (len - overlap);
        h.repeated += passes * period;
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
        let mut points: Vec<f64> = vec![h.loops.end as f64];
        if let Some((at, _)) = h.loops.jump_at {
            points.push(at as f64);
        }
        if let Some(l) = h.loops.current_loop(loops) {
            points.push(l.end as f64);
            let overlap = l.overlap(self.params.loop_crossfade_frames);
            if h.loops.holds() && overlap > 0 {
                points.push((l.end - overlap) as f64);
            }
        }
        if !h.loops.loop_ahead(loops)
            && !self.near_end_sent
            && !self.stopping
            && !self.stop_after_ramp
            && let Some(lead) = self.params.notify_before_end
        {
            let near = h.loops.end as f64 - lead as f64 * rate;
            // Past it already (a short cue, a jump): it says so at once.
            if near <= h.pos {
                return Some(0.0);
            }
            points.push(near);
        }
        points.extend(self.next_triggers().into_iter().flatten().map(|(_, _, at)| at));
        points.into_iter().map(|p| p - h.pos).filter(|d| *d > 1e-9).reduce(f64::min)
    }

    /// Takes what lies at the position: jumps, loops left or passed, which fades count, the near end, the end.
    fn settle(&mut self) {
        if self.finished {
            return;
        }
        let loops = self.params.loops.clone();
        // (A few at most: a loop shorter than a step would go on for ever.)
        for _ in 0..64 {
            self.tell_triggers();
            if self.head.loops.jump_at.is_some_and(|(at, _)| self.head.pos >= at as f64) {
                self.leave_out_triggers(&loops);
            }
            if !self.head.prepare(&loops, self.params.loop_crossfade_frames) {
                break;
            }
            let place = self.head.place(&loops);
            let start = TriggerCursor::start_of(place, &loops);
            self.told.enter(place, Trigger::first_from(&self.params.triggers, start));
            if self.head.loops.stop_request {
                break;
            }
        }
        if self.head.loops.exit_total > self.delivered {
            for i in self.delivered..self.head.loops.exit_total {
                let last = self.head.loops.exit_last && i + 1 == self.head.loops.exit_total;
                self.events.push(Event::LoopExited { id: self.id, last });
            }
            self.delivered = self.head.loops.exit_total;
        }
        if std::mem::take(&mut self.head.loops.stop_request) {
            self.stop();
            return;
        }
        self.update_edges(&loops);
        let h = &self.head;
        let ahead = h.loops.loop_ahead(&loops);
        // Output frames to the end, at the rate of now (the near end counts in them).
        let left = (h.loops.end as f64 - h.pos).max(0.0) / self.rate_now();
        if h.gap.is_none() && h.pos >= h.loops.end as f64 - 1e-9 {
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

    /// The next trigger of the pass that ends under this one, and of this one.
    fn next_triggers(&self) -> [Option<Upcoming>; 2] {
        let (h, loops) = (&self.head, &self.params.loops);
        if self.params.triggers.is_empty() || h.gap.is_some() {
            return [None; 2];
        }
        let here = h.loops.current_loop(loops);
        let next = |place, before: usize, ahead: f64| {
            let index = self.told.next_at(place);
            let at = self.params.triggers.get(index).map(|trigger| trigger.at).filter(|at| *at < before)?;
            Some((index, place, at as f64 - ahead))
        };
        let (part, pass) = h.place(loops);
        let under = here.filter(|_| pass > 1).and_then(|l| {
            // So far ahead of the head the pass before is.
            let ahead = l.end - l.start - l.overlap(self.params.loop_crossfade_frames);
            next((part, pass - 1), l.end, ahead as f64)
        });
        let end = here.map_or(h.loops.end, |l| l.end.min(h.loops.end));
        let end = h.loops.jump_at.map_or(end, |(at, _)| end.min(at));
        [under, next((part, pass), end, 0.0)]
    }

    /// It jumps to the end of the loop it is in: what lies before that is not heard.
    fn leave_out_triggers(&mut self, loops: &[LoopRegion]) {
        if let Some(l) = self.head.loops.current_loop(loops) {
            let after = Trigger::first_from(&self.params.triggers, l.end);
            self.told.pass(self.head.place(loops), after);
        }
    }

    /// Tells the triggers it has come to; on its way to a stop it passes them, and paused it tells them once it plays on.
    fn tell_triggers(&mut self) {
        if self.paused {
            return;
        }
        let loops = self.params.loops.clone();
        while let Some((index, place, _)) = (self.next_triggers().into_iter().flatten())
            .filter(|(_, _, at)| *at <= self.head.pos + 1e-9)
            .min_by(|one, other| one.2.total_cmp(&other.2))
        {
            self.told.pass(place, index + 1);
            let counts = self.params.triggers[index].counts_at(place, &loops);
            if let Some(pass) = counts.filter(|_| {
                !self.stopping && !self.stop_after_ramp && !self.passes_triggers && !self.finished
            }) {
                // (When that is, who asks knows.)
                let (at, given_out, told) = (0, 0, self.told);
                self.events.push(Event::TriggerAhead { id: self.id, index, pass, at, given_out, told });
            }
        }
    }

    /// Notes which fades count where it is, as the engine's head does: a loop released inside the end fade starts it
    /// there.
    fn update_edges(&mut self, loops: &[LoopRegion]) {
        if self.edges.is_none() {
            return;
        }
        let h = &self.head;
        let last = !h.loops.loop_ahead(loops);
        if !last {
            self.end_from = None;
        } else if self.last_pass == Some(false)
            && self.end_from.is_none()
            && self.edges.in_end_fade(h.pos, h.loops.end as f64)
        {
            self.end_from = Some(h.pos);
        }
        self.last_pass = Some(last);
    }

    /// The level of the fade-in and end fade where it is.
    fn edge(&self) -> f32 {
        let end = self.head.loops.end as f64;
        let fade = (self.last_pass == Some(true))
            .then(|| (self.end_from.unwrap_or_else(|| self.edges.end_fade_from(end)), end));
        self.edges.level(self.head.pos, self.head.ahead, fade)
    }

    /// Where it is, as the engine reports it ([`Event::Position`]).
    fn position(&self) -> Event {
        let (h, loops) = (&self.head, &self.params.loops);
        Event::Position {
            id: self.id,
            // (Who asks knows when that is.)
            at: 0,
            frame: (h.pos.round().max(0.0) as usize).min(h.loops.end),
            // (Its seeks are done at once, and nobody counts them.)
            seeks: 0,
            gain: self.gain.value() * self.trim.value() * self.edge(),
            looping: h.loops.is_looping(loops, h.pos),
            pass: h.loops.loop_pass(loops, h.pos),
            gap: h.gap.map(|left| left.max(0.0).round() as usize),
            repeated: h.repeated(loops).round() as i64,
            pan: self.pan.value(),
            rate: self.rate.value(),
            pitch: self.pitch.value(),
            triggers: (!self.params.triggers.is_empty()).then_some(self.told),
        }
    }

    /// What the real engine needs to go on where this voice is.
    fn hand_over(mut self) -> Handover {
        let loops = self.params.loops.clone();
        let h = self.head;
        let mut regions: Vec<LoopRegion> = loops.to_vec();
        let repeats = if !h.loops.holds() && h.loops.current >= h.loops.exit_released {
            Some(0)
        } else {
            h.loops.loops_left
        };
        if let Some(l) = regions.get_mut(h.loops.current) {
            l.repeats = repeats;
        }
        // Loops an exit released and the voice has not left yet: released again on the real one, from the first it
        // holds (the one it is in, unless that has no repeats left: that one is released by itself).
        let held_from = h.loops.current + usize::from(repeats == Some(0) && h.loops.current < loops.len());
        let exits = h.loops.exit_released.saturating_sub(held_from);
        let first_exit = match h.loops.jump_at {
            Some((_, crossfade_frames)) => LoopExit::AtNextMark { crossfade_frames },
            None => LoopExit::AtLoopEnd,
        };
        let mut params = self.params.clone();
        params.start = (h.pos.round() as usize).min(h.loops.end);
        params.gap = h.gap.map_or(0, |left| left.round() as usize);
        if params.gap > 0
            && let Some(l) = h.loops.current_loop(&loops)
        {
            // In the silence after a pass: the loop is told by a place in it.
            params.start = l.start;
        }
        params.loops = regions.into();
        params.pass = h.loops.pass;
        // (In a silence `start` is no place to count from.)
        params.repeated = h.repeated(&loops).round() as i64;
        params.triggers_from = (!params.triggers.is_empty()).then_some(self.told);
        params.gain = self.gain.value();
        params.pan = self.pan.value();
        if let VoiceOut::Busses(sends) = &mut params.out {
            *sends = self.sends.iter().fold(*sends, |sends, send| sends.with(send.slot, send.gain.value()));
        }
        self.sends.retain(|send| !send.gain.is_done());
        // The fades over the same file frames at the rate of now.
        let rescale = |frames: u32| {
            (f64::from(frames) * f64::from(sane_rate(self.params.rate))
                / f64::from(sane_rate(self.rate.value())))
            .round() as u32
        };
        params.fade_in_frames = rescale(params.fade_in_frames);
        params.fade_in_ahead = h.ahead.round() as i64;
        params.end_fade_frames = rescale(params.end_fade_frames);
        params.end_fade_from = self.end_from.map(|from| from.round() as usize);
        (params.rate, params.pitch) = (self.rate.value(), self.pitch.value());
        params.paused = self.paused;
        let moving = |r: &Ramp| (!r.is_done()).then(|| (r.target(), r.left()));
        Handover {
            id: self.id,
            file: self.file,
            params,
            envelope: self.gain,
            stop: self.stop_after_ramp,
            envelope_held: self.envelope_held,
            trim: self.trim.target(),
            pan: moving(&self.pan).map(|m| (m, self.pan_curve)),
            pan_held: self.pan_held,
            speed: moving(&self.rate).map(|(rate, left)| (rate, self.pitch.target(), left, self.speed_curve)),
            speed_held: self.speed_held,
            sends: self.sends,
            exits: (0..exits).map(|i| if i == 0 { first_exit } else { LoopExit::AtLoopEnd }).collect(),
            stop_on_exit: h.loops.stop_on_exit,
            pass: h.loops.loop_pass(&loops, h.pos),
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
    pub envelope_held: bool,
    /// Trim as it is set.
    pub trim: f32,
    /// The rest of a pan move: target, frames, and its curve.
    pub pan: Option<((f32, u32), Curve)>,
    pub pan_held: bool,
    /// The rest of a move of rate and pitch: targets, frames, and its curve.
    pub speed: Option<(f32, f32, u32, Curve)>,
    pub speed_held: bool,
    /// The sends still on their way (see [`Controller::set_send_ramp`]); `params` has where each is.
    pub sends: Vec<MovedSend>,
    /// Loops an exit released that it is still in or before, to release again in this order.
    pub exits: Vec<LoopExit>,
    pub stop_on_exit: bool,
    /// The loop and pass it is in, as the engine would report it.
    pub pass: Option<jq_engine::LoopPass>,
}

/// What is over of the silence after a pass with `left` still to come.
fn gap_over(l: &LoopRegion, left: f64) -> f64 {
    l.gap() as f64 - left
}

/// The engine's read head ([`jq_engine`]'s `Head`), on a fractional position, without crossfades.
#[derive(Clone, Copy, Debug)]
struct Head {
    pos: f64,
    loops: LoopState,
    /// In the silence after a pass: file frames left of it.
    gap: Option<f64>,
    /// How far the fade-in is ahead of the file by the loops played (see [`VoiceParams::fade_in_ahead`]).
    ahead: f64,
    /// How far the time that runs on through loops is ahead of it (see [`VoiceParams::repeated`]), without what is over of
    /// the silence it is in.
    repeated: f64,
}

impl Head {
    fn new(p: &VoiceParams) -> Self {
        let loops = LoopState::new(p);
        let silent = loops.starts_in_gap(p);
        let gap = silent.map(|_| p.gap as f64);
        let over = gap.and_then(|left| Some(gap_over(&loops.current_loop(&p.loops)?, left)));
        Self {
            pos: silent.unwrap_or(p.start) as f64,
            loops,
            gap,
            ahead: p.fade_in_ahead as f64,
            repeated: p.repeated as f64 - over.unwrap_or(0.0),
        }
    }

    /// As the engine tells it: with what is over of the silence it is in.
    fn repeated(&self, loops: &[LoopRegion]) -> f64 {
        let over = self.gap.and_then(|left| Some(gap_over(&self.loops.current_loop(loops)?, left)));
        self.repeated + over.unwrap_or(0.0)
    }

    fn exit_loop(&mut self, loops: &[LoopRegion], marks: &[usize], exit: LoopExit, all: bool, stop: bool) {
        let repeated = self.repeated(loops);
        if let Some((to, _)) = self.loops.exit_loop(loops, marks, exit, all, stop, self.pos) {
            self.repeated = repeated;
            self.jump(to);
        }
    }

    fn seek(&mut self, loops: &[LoopRegion], to: usize, rearm: bool) {
        let repeated = self.repeated;
        self.jump(to);
        self.loops.seek(loops, to, rearm);
        self.repeated = repeated;
        if !self.loops.is_later_pass(loops, self.pos) {
            (self.ahead, self.repeated) = (0.0, 0.0);
        }
    }

    fn jump(&mut self, to: usize) {
        self.gap = None;
        self.go_to(to as f64);
    }

    /// Moves to `to`, where the fade-in goes on.
    fn go_to(&mut self, to: f64) {
        self.ahead += self.pos - to;
        self.repeated += self.pos - to;
        self.pos = to;
    }

    /// As the engine's head has it.
    fn place(&self, loops: &[LoopRegion]) -> (usize, u32) {
        (self.loops.current, if self.loops.current < loops.len() { self.loops.pass } else { 1 })
    }

    /// Moves on by `file` frames: through the silence after a pass first.
    fn advance(&mut self, file: f64) {
        match self.gap.as_mut() {
            Some(gap) => *gap -= file,
            None => self.pos += file,
        }
    }

    /// The engine's `Head::prepare`, for a position that may have gone past the point it takes (the rest is carried
    /// over). Returns whether it moved, and there may be more to do.
    fn prepare(&mut self, loops: &[LoopRegion], crossfade: u32) -> bool {
        let mut moved = false;
        if let Some((at, _)) = self.loops.jump_at
            && self.pos >= at as f64
        {
            self.loops.jump_at = None;
            if let Some(l) = self.loops.current_loop(loops) {
                self.go_to(l.end as f64 + (self.pos - at as f64));
                moved = true;
            }
        }
        if let Some(l) = self.loops.current_loop(loops)
            && self.loops.holds()
            && self.gap.is_none()
            && let overlap = l.overlap(crossfade)
            && overlap > 0
            && self.pos >= (l.end - overlap) as f64
        {
            self.go_to(l.start as f64 + (self.pos - (l.end - overlap) as f64));
            self.loops.count_pass();
            moved = true;
        }
        if let Some(l) = self.loops.current_loop(loops)
            && (self.pos >= l.end as f64 || self.gap.is_some())
        {
            if !self.loops.holds() {
                if let Some(left) = self.gap.take() {
                    self.pos = l.end as f64;
                    self.repeated += gap_over(&l, left);
                }
                self.loops.leave_loop(loops);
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
                        self.repeated += l.gap() as f64;
                        self.go_to(l.start as f64);
                        self.pos -= gap;
                        self.loops.count_pass();
                        moved = true;
                    }
                    Some(_) => {}
                }
            } else {
                self.go_to(l.start as f64 + (self.pos - l.end as f64));
                self.loops.count_pass();
                moved = true;
            }
        }
        moved
    }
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

    /// Nearer to its end than it is to say so from the start on, or after a jump: said at once, as by the engine.
    #[test]
    fn a_near_end_that_is_past_is_said_at_once() {
        let mut p = params(300);
        p.notify_before_end = Some(400);
        let (mut e, _) = engine_with(p);
        assert_eq!(timeline(&mut e, 2000), [(1, "near".to_owned()), (300, "end".to_owned())]);

        let mut p = params(1000);
        p.notify_before_end = Some(400);
        let (mut e, id) = engine_with(p);
        e.advance_until(100);
        e.take_events();
        e.seek(id, 800, 0).unwrap();
        assert_eq!(timeline(&mut e, 2000), [(100, "near".to_owned()), (300, "end".to_owned())]);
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
        e.speed_to(id, 2.0, 2.0, Duration::from_millis(200), Curve::LINEAR).unwrap();
        // 200 output frames from 1 to 2: 300 file frames; then 700 at 2: 350.
        let end = timeline(&mut e, 2000);
        assert_eq!(end.len(), 1);
        assert!((549..=551).contains(&end[0].0), "{end:?}");
    }

    /// A fade to a stop ends the voice with the fade; handed over halfway, the envelope is halfway and goes on.
    #[test]
    fn a_fade_to_a_stop_ends_it_and_is_handed_over_part_way() {
        let (mut e, id) = engine_with(params(10_000));
        e.fade_out(id, Duration::from_millis(400), Curve::LINEAR).unwrap();
        e.advance_until(100);
        let over = e.hand_over();
        assert_eq!(over.len(), 1);
        assert_eq!((over[0].params.start, over[0].stop), (100, true));
        assert!((over[0].envelope.value() - 0.75).abs() < 1e-6);
        assert_eq!(over[0].envelope.left(), 300);

        let (mut e, id) = engine_with(params(10_000));
        e.fade_out(id, Duration::from_millis(400), Curve::LINEAR).unwrap();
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

    /// Handed over in the silence between two passes, it is silent for the rest of that.
    #[test]
    fn a_voice_in_a_gap_is_handed_over_in_it() {
        let mut p = params(1000);
        p.loops = Arc::from([LoopRegion { start: 100, end: 200, repeats: Some(3), delay: 50 }]);
        let (mut e, _) = engine_with(p);
        // 200, the silence up to 250, pass 2 up to 350, 20 of its silence.
        e.advance_until(370);
        let over = e.hand_over().remove(0).params;
        assert_eq!((over.start, over.gap, over.pass, over.loops[0].repeats), (100, 30, 2, Some(2)));
        let (mut e, _) = engine_with(over);
        // 30, two passes with the silence between, and the 800 after the loop.
        assert_eq!(timeline(&mut e, 5000), [(1080, "end".to_owned())]);
    }

    /// A fade-in goes on through the passes of a loop: handed over behind it or in it, it is as far as it was heard.
    #[test]
    fn a_fade_in_longer_than_its_loop_is_handed_over_as_far_as_it_is() {
        for (repeats, start) in [(Some(1), 200), (None, 0)] {
            let mut p = params(1000);
            p.fade_in_frames = 600;
            p.loops = Arc::from([LoopRegion { start: 0, end: 100, repeats, delay: 0 }]);
            let (mut e, _) = engine_with(p);
            e.advance_until(300);
            let over = &e.hand_over()[0].params;
            assert_eq!(
                (over.start, over.fade_in_frames, over.fade_in_ahead),
                (start, 600, 300 - start as i64)
            );
        }

        // Without a loop it goes on.
        let mut p = params(1000);
        p.fade_in_frames = 600;
        let (mut e, _) = engine_with(p);
        e.advance_until(300);
        assert_eq!(e.hand_over()[0].params.fade_in_frames, 600);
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

    /// A counted loop out of repeats is released by itself: an exit then releases the next loop, and only that one
    /// is released again on the real engine.
    #[test]
    fn an_exit_after_the_last_pass_is_handed_over_once() {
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

    /// The level reported last, as the engine reports it.
    fn reported_gain(e: &mut VirtualEngine) -> f32 {
        let gains = e.take_events().into_iter().filter_map(|event| match event {
            Event::Position { gain, .. } => Some(gain),
            _ => None,
        });
        gains.last().expect("a position")
    }

    /// The end fade is part of the file: at the voice's rate it spans the file frames it would on the engine, the
    /// level reported follows it, and it is handed over as the voice's fade, the envelope untouched.
    #[test]
    fn the_end_fade_counts_at_the_rate() {
        let mut p = params(1000);
        (p.rate, p.pitch, p.end_fade_frames) = (2.0, 2.0, 100);
        let (mut e, _) = engine_with(p);
        // The end at 500 output frames; the fade from 400 on (file frame 800).
        e.advance_until(450);
        assert!((reported_gain(&mut e) - 0.5).abs() < 0.02);
        let over = e.hand_over();
        assert_eq!(over[0].params.start, 900);
        assert_eq!(over[0].envelope.value(), 1.0);
        assert_eq!((over[0].params.end_fade_frames, over[0].params.end_fade_from), (100, None));
    }

    /// A vamp released inside the end fade starts it there, from full level; the voice handed over carries it on.
    /// One handed over at another rate keeps its fades over the same file frames.
    #[test]
    fn a_vamp_released_inside_the_end_fade_hands_its_start_over() {
        let mut p = params(1000);
        p.end_fade_frames = 400;
        p.loops = Arc::from([LoopRegion { start: 700, end: 800, repeats: None, delay: 0 }]);
        let (mut e, id) = engine_with(p);
        e.advance_until(750);
        assert_eq!(reported_gain(&mut e), 1.0, "vamping: no end fade");
        e.exit_loop(id, LoopExit::Immediate { crossfade_frames: 0 }, false, false).unwrap();
        e.speed_to(id, 2.0, 2.0, Duration::ZERO, Curve::LINEAR).unwrap();
        e.take_events();
        e.advance_until(800);
        // From 800 at full level to 1000: at 900, half way.
        assert!((reported_gain(&mut e) - 0.5).abs() < 0.02);
        let over = e.hand_over();
        assert_eq!((over[0].params.start, over[0].params.end_fade_from), (900, Some(800)));
        assert_eq!(over[0].params.end_fade_frames, 200, "400 file frames at rate 2");
    }

    /// Of a trigger: which, on which pass, and when.
    type Told = (usize, u32, u64);

    /// Something done to the voice at a frame.
    #[derive(Clone, Copy, Debug)]
    enum Step {
        /// As the runner jumps back.
        Seek(usize),
        Exit(LoopExit),
        Rate(f32),
    }

    fn take(voices: &mut dyn Voices, id: VoiceId, step: Step) {
        match step {
            Step::Seek(to) => voices.seek_rearming(id, to, 0),
            Step::Exit(exit) => voices.exit_loop(id, exit, false, false),
            Step::Rate(rate) => voices.speed_to(id, rate, rate, Duration::ZERO, Curve::LINEAR),
        }
        .unwrap();
    }

    fn told_by_the_engine(p: &VoiceParams, steps: &[(u64, Step)], frames: u64) -> Vec<Told> {
        let (mut engine, mut mixer) = jq_engine::engine(jq_engine::EngineConfig::new(RATE, 2));
        let samples = vec![0.0; p.buffer.frames() * 2];
        let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples));
        let id = engine.play(VoiceParams { buffer, ..p.clone() }).unwrap();
        let mut told = Vec::new();
        let mut at = 0;
        while at < frames {
            for (_, step) in steps.iter().filter(|(when, _)| *when == at) {
                take(&mut engine, id, *step);
            }
            let next = steps.iter().map(|(when, _)| *when).filter(|when| *when > at).min();
            let run = next.unwrap_or(frames).min(at + 10) - at;
            mixer.process(&mut vec![0.0; run as usize * 2]);
            at += run;
            told.extend(engine.poll_events().filter_map(|event| match event {
                Event::TriggerAhead { index, pass, at, .. } => Some((index, pass, at)),
                _ => None,
            }));
        }
        told.retain(|(_, _, at)| *at < frames);
        told
    }

    /// The same of a fast-forward; at `over` it is handed over to the engine, which plays on.
    fn told_by_the_forward(p: &VoiceParams, steps: &[(u64, Step)], frames: u64, over: u64) -> Vec<Told> {
        let mut told = Vec::new();
        let mut note = |e: &mut VirtualEngine| {
            for event in e.take_events() {
                if let Event::TriggerAhead { index, pass, .. } = event {
                    told.push((index, pass, e.clock()));
                }
            }
        };
        let mut e = VirtualEngine::new(RATE, Instant::now());
        let id = e.play(p.clone(), PathBuf::from("a.wav"));
        note(&mut e);
        for until in steps.iter().map(|(at, _)| *at).filter(|at| *at < over).chain([over]) {
            while e.clock() < until {
                e.advance_until(until);
                note(&mut e);
            }
            for (_, step) in steps.iter().filter(|(at, _)| *at == until && until < over) {
                take(&mut e, id, *step);
                note(&mut e);
            }
        }
        let Some(handed) = e.hand_over().pop() else { return told };
        let exits: Vec<_> = handed.exits.iter().map(|exit| (0, Step::Exit(*exit))).collect();
        let rest = steps.iter().filter(|(at, _)| *at >= over).map(|(at, step)| (at - over, *step));
        let steps: Vec<_> = exits.into_iter().chain(rest).collect();
        let rest = told_by_the_engine(&handed.params, &steps, frames - over);
        told.extend(rest.into_iter().map(|(index, pass, at)| (index, pass, at + over)));
        told
    }

    /// A voice with any loops and triggers, and what is done to it when, such that the engine and a fast-forward compare
    /// frame by frame.
    fn any_voice(rng: &mut fastrand::Rng) -> (VoiceParams, Vec<(u64, Step)>) {
        let mut p = params(1000);
        let mut at = 0;
        let mut loops = Vec::new();
        for _ in 0..rng.usize(0..3) {
            // (All of it even and the steps at odd frames: what is due just there may come before or after.)
            let start = at + rng.usize(0..75) * 2;
            let end = start + rng.usize(30..125) * 2;
            at = end;
            let delay = *rng.choice(&[0, 0, 40, -30]).unwrap();
            loops.push(LoopRegion { start, end, repeats: rng.bool().then(|| rng.u32(0..4)), delay });
        }
        p.loops = loops.clone().into();
        // (Released in the blend into a silence, the engine goes on from there.)
        let silences = loops.iter().any(|l| l.delay > 0);
        p.loop_crossfade_frames = if silences || rng.bool() { 0 } else { 4 };
        let mut places: Vec<usize> = (0..rng.usize(1..7)).map(|_| rng.usize(0..1000)).collect();
        places.extend(loops.iter().flat_map(|l| [l.start, l.end]).filter(|_| rng.bool()));
        places.sort_unstable();
        let trigger = |at| Trigger {
            at,
            passes: rng.bool().then(|| (1..6).filter(|_| rng.bool()).collect::<Vec<u32>>().into()),
        };
        p.triggers = places.into_iter().map(trigger).collect();
        // (Set down where passes overlap, the engine plays the pass to its end first, and a fast-forward does not.)
        let crossfade = p.loop_crossfade_frames;
        let anywhere = |rng: &mut fastrand::Rng, most| loop {
            let at = rng.usize(0..most);
            if !loops.iter().any(|l| (l.end - l.overlap(crossfade)..l.end).contains(&at)) {
                return at;
            }
        };
        p.start = if rng.bool() { 0 } else { anywhere(rng, 500) / 2 * 2 };
        // (At another rate the engine reads some frames ahead, which are still heard after a jump: not both.)
        let rates = rng.usize(0..4) == 0;
        let mut steps: Vec<(u64, Step)> = Vec::new();
        for _ in 0..rng.usize(0..3) {
            let step = match rng.usize(0..3) {
                _ if rates => Step::Rate(*rng.choice(&[1.0, 2.0]).unwrap()),
                0 => Step::Seek(anywhere(rng, 900) | 1),
                1 => Step::Exit(LoopExit::Immediate { crossfade_frames: 0 }),
                _ => Step::Exit(LoopExit::AtLoopEnd),
            };
            steps.push((rng.u64(1..750) * 2 + 1, step));
        }
        steps.sort_by_key(|(at, _)| *at);
        steps.dedup_by_key(|(at, _)| *at);
        let left = steps.iter().position(|(_, step)| matches!(step, Step::Exit(LoopExit::Immediate { .. })));
        steps.truncate(left.map_or(steps.len(), |left| left + 1));
        (p, steps)
    }

    /// A fast-forward tells the triggers a voice passes as the engine does, frame by frame, and the engine it is handed
    /// over to goes on with the next.
    #[test]
    fn triggers_are_told_as_by_the_engine() {
        let mut rng = fastrand::Rng::with_seed(7);
        let mut compared = 0;
        for round in 0..3000 {
            let (p, steps) = any_voice(&mut rng);
            let loops = p.loops.to_vec();
            let frames = 2000;
            let engine = told_by_the_engine(&p, &steps, frames);
            // What the engine told ahead of a step, which then changed it, does not compare.
            let near =
                |at: u64| at >= frames || steps.iter().any(|(step, _)| (*step..step + 40).contains(&at));
            let clear = |told: &[Told]| -> Vec<Told> {
                let mut told: Vec<Told> = told.iter().copied().filter(|(_, _, at)| !near(*at)).collect();
                told.sort_by_key(|(index, pass, at)| (*at, *index, *pass));
                told
            };
            let whole = told_by_the_forward(&p, &steps, frames, frames);
            assert_eq!(clear(&whole), clear(&engine), "{round}: {p:?}\n{steps:?}");
            compared += clear(&whole).len();
            // Handed over somewhere: nothing is lost and nothing told twice. (What of a pass still plays under the
            // next one is not handed over.)
            // (Jumps back after that count the passes anew.)
            let overlaps = loops.iter().any(|l| l.overlap(p.loop_crossfade_frames) > 0);
            let over = rng.u64(1..1500);
            let later = |(at, step): &(u64, Step)| *at >= over && !matches!(step, Step::Rate(_));
            if !overlaps && !steps.iter().any(|step| later(step) || step.0 == over) {
                let handed = told_by_the_forward(&p, &steps, frames, over);
                assert_eq!(clear(&handed), clear(&engine), "{round}, over at {over}: {p:?}\n{steps:?}");
            }
        }
        assert!(compared > 5000, "{compared}");
    }

    /// Where a voice is at a frame: in the file, and by the time that runs on through its loops.
    type There = (u64, i64, i64);

    /// What the engine reports of the voice it is given at `from`, until `frames`.
    fn places_by_the_engine(p: &VoiceParams, steps: &[(u64, Step)], from: u64, frames: u64) -> Vec<There> {
        let config = jq_engine::EngineConfig { report_rate_hz: 50, ..jq_engine::EngineConfig::new(RATE, 2) };
        let (mut engine, mut mixer) = jq_engine::engine(config);
        let samples = vec![0.0; p.buffer.frames() * 2];
        let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples));
        let id = engine.play(VoiceParams { buffer, ..p.clone() }).unwrap();
        let mut places = Vec::new();
        let mut at = from;
        while at < frames {
            for (_, step) in steps.iter().filter(|(when, _)| *when == at) {
                take(&mut engine, id, *step);
            }
            let next = steps.iter().map(|(when, _)| *when).filter(|when| *when > at).min();
            let run = next.unwrap_or(frames).min(at + 10) - at;
            mixer.process(&mut vec![0.0; run as usize * 2]);
            at += run;
            places.extend(engine.poll_events().filter_map(|event| match event {
                Event::Position { at, frame, repeated, .. } => {
                    Some((at + from, frame as i64, frame as i64 + repeated))
                }
                _ => None,
            }));
        }
        places
    }

    /// Goes on to `until` with the `steps` before that; returns the rest of them.
    fn walk<'s>(
        e: &mut VirtualEngine,
        id: VoiceId,
        mut steps: &'s [(u64, Step)],
        until: u64,
    ) -> &'s [(u64, Step)] {
        loop {
            let step = steps.first().filter(|(at, _)| *at < until);
            let to = step.map_or(until, |(at, _)| *at);
            while e.clock() < to {
                e.advance_until(to);
                e.take_events();
            }
            let Some((_, step)) = step else { return steps };
            take(e, id, *step);
            steps = &steps[1..];
        }
    }

    /// The time that runs on through loops, by which timecode goes that does, is the same in a fast-forward as in the engine,
    /// which goes on with it where it is handed over.
    #[test]
    fn time_runs_on_through_loops_as_in_the_engine() {
        const FRAMES: u64 = 2000;
        let mut rng = fastrand::Rng::with_seed(11);
        let (mut compared, mut ahead) = (0, 0);
        for round in 0..1000 {
            let (mut p, steps) = any_voice(&mut rng);
            p.triggers = Default::default();
            // (Just after a step the engine may still be on its way, as it is where passes meet.)
            let near = |at: u64| steps.iter().any(|(step, _)| (*step..step + 40).contains(&at));
            let overlaps = p.loops.iter().any(|l| l.overlap(p.loop_crossfade_frames) > 0);
            let engine = places_by_the_engine(&p, &steps, 0, FRAMES);
            let mut forward = VirtualEngine::new(RATE, Instant::now());
            let id = forward.play(p.clone(), PathBuf::from("a.wav"));
            let over = rng.u64(1..1500);
            let whats = |at: u64| format!("{round} at {at}: {p:?}\n{steps:?}");
            let mut next = &steps[..];
            for &(at, file, runs) in &engine {
                next = walk(&mut forward, id, next, at);
                let event = forward.voices.first().map(VirtualVoice::position);
                let Some(Event::Position { frame, repeated, .. }) = event else { break };
                if near(at) {
                    continue;
                }
                let (there, run) = (frame as i64, frame as i64 + repeated);
                // (Where passes meet or one ends, the engine may be there a frame earlier.)
                assert!((run - runs).abs() <= 3, "{run}, not {runs} ({there}, {file}), {}", whats(at));
                compared += 1;
                ahead += usize::from(run != there);
            }
            let mut forward = VirtualEngine::new(RATE, Instant::now());
            let id = forward.play(p.clone(), PathBuf::from("a.wav"));
            walk(&mut forward, id, &steps, over);
            let Some(handed) = forward.hand_over().pop().filter(|_| !overlaps) else { continue };
            let later = |(at, step): &(u64, Step)| *at >= over && !matches!(step, Step::Rate(_));
            let moved = |(at, step): &(u64, Step)| later(&(*at, *step)) || *at == over;
            if steps.iter().any(|step| moved(step) || matches!(step.1, Step::Rate(_))) {
                continue;
            }
            let exits = handed.exits.iter().map(|exit| (over, Step::Exit(*exit)));
            let rest = steps.iter().filter(|(at, _)| *at >= over).copied();
            let steps: Vec<_> = exits.chain(rest).collect();
            for (at, _, runs) in places_by_the_engine(&handed.params, &steps, over, FRAMES) {
                let same = engine.iter().min_by_key(|(then, ..)| then.abs_diff(at));
                let Some(&(then, _, was)) = same.filter(|(then, ..)| then.abs_diff(at) < 20) else {
                    continue;
                };
                if near(at) || near(then) {
                    continue;
                }
                let gone = at as i64 - then as i64;
                assert!((runs - was - gone).abs() <= 3, "over at {over}: {runs}, not {was}, {}", whats(at));
            }
        }
        assert!(compared > 15_000 && ahead > 3_000, "{compared}, {ahead}");
    }

    /// Whole passes are only jumped over where no trigger is to come.
    #[test]
    fn a_long_time_in_a_vamp_tells_its_triggers() {
        let mut p = params(1000);
        p.loops = Arc::from([LoopRegion { start: 0, end: 100, repeats: None, delay: 0 }]);
        p.triggers = vec![Trigger { at: 50, passes: Some([3, 700].into()) }];
        let told = told_by_the_forward(&p, &[], 100_000, 100_000);
        assert_eq!(told, [(0, 3, 250), (0, 700, 69_950)]);
        p.triggers[0].passes = None;
        assert_eq!(told_by_the_forward(&p, &[], 100_000, 100_000).len(), 1000);
    }

    /// Put where a voice is elsewhere, what it passes on its way to now is done, and nothing is told of it.
    #[test]
    fn a_voice_put_somewhere_passes_its_triggers() {
        let mut p = params(1000);
        p.triggers = [100, 200, 300].map(Trigger::new).to_vec();
        let resting = Ramp::constant(1.0);
        let placed = |told: usize| Placed {
            start: 150,
            gap: 0,
            pass: 1,
            repeats: None,
            repeated: 0,
            exits: 0,
            first: LoopExit::AtLoopEnd,
            stop_on_exit: false,
            fade_in: (0, 0),
            gain: resting,
            gain_held: false,
            stop: false,
            pan: Ramp::constant(0.0),
            pan_curve: Curve::LINEAR,
            pan_held: false,
            rate: resting,
            pitch: resting,
            speed_curve: Curve::LINEAR,
            speed_held: false,
            sends: Vec::new(),
            paused: false,
            triggers_from: Some(TriggerCursor::new((0, 1), told)),
        };
        // The last one was told ahead there or not.
        for (told, next, comes) in [(1, 2, vec![(2, 1, 50)]), (3, 3, vec![])] {
            let (mut e, id) = engine_with(p.clone());
            e.place(id, placed(told), 100);
            assert!(!e.has_events());
            let params = e.hand_over().remove(0).params;
            assert_eq!((params.start, params.triggers_from.unwrap().next), (250, next));
            assert_eq!(told_by_the_engine(&params, &[], 500), comes);
        }
    }
}
