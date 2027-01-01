//! The audio thread's half of the engine, and making both.

use std::sync::Arc;
use std::time::Duration;

use rtrb::{Consumer, Producer};

use crate::bus::{BLOCK_FRAMES, Busses, Frame, Matrix};
use crate::controller::Controller;
use crate::duck::{Ducks, Link};
use crate::frames_of;
use crate::fx::{Chain, ClosedTap, EffectTarget, Effects, KeyAt, Keys};
use crate::input::Inputs;
use crate::memory::{filled, queue, room_for};
use crate::messages::{Command, Event, Held};
use crate::meter::ChannelPeak;
use crate::pool::StretchUnit;
use crate::resample::kernel_table;
use crate::stream::NO_POSITION;
use crate::timecode::{Generator, Pulse};
use crate::voice::{Context, Made, Out, TRIGGERS_PER_CALLBACK, Triggers, Voice, VoiceId};

/// Blend of a hard stop (stop, STOP ALL, a fade of 0 s), against clicks.
const STOP_FADE: Duration = Duration::from_millis(10);

/// Blend at a voice's own end (end mark or end of file), against clicks
/// where the end lies in the middle of the audio. See
/// [`crate::VoiceParams::end_blend_frames`].
pub const END_BLEND: Duration = Duration::from_millis(10);

/// Blend from direct (or varispeed) playback over to the stretcher.
pub const SWITCH_FADE: Duration = Duration::from_millis(20);

/// How long before a trigger is heard it is told, beside two callbacks ([`Event::TriggerAhead`]): time to start a voice for
/// it, whatever the length of the callbacks.
pub const TRIGGER_LEAD: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, Debug)]
pub struct EngineConfig {
    pub sample_rate: u32,
    /// Channels per frame of the device stream.
    pub channels: usize,
    /// Upper bound of simultaneous voices; memory is reserved up front. Once it
    /// is reached, a new voice takes the place of the oldest of which only the
    /// tail of its effects is left.
    pub max_voices: usize,
    /// How often positions and the peaks of busses are sent, per second.
    pub report_rate_hz: u32,
    /// Voices that can be stretched at once (pitch apart from the rate);
    /// made up front.
    pub stretchers: usize,
    /// Output frames of a stretcher's pre-roll per output frame of a
    /// callback.
    pub prime_ratio: u32,
    /// Share of real time one reverb takes ([`crate::reverb_cost`]), for those who decide how many there may be; the
    /// engine plays them all. 0: not known.
    pub reverb_cost: f64,
}

impl EngineConfig {
    /// Few stretchers and a modest pre-roll; the app measures the machine
    /// and sets them, and what a reverb costs (see [`EngineConfig::measured`]).
    pub fn new(sample_rate: u32, channels: usize) -> Self {
        Self {
            sample_rate,
            channels,
            max_voices: 64,
            report_rate_hz: 30,
            stretchers: 4,
            prime_ratio: 8,
            reverb_cost: 0.0,
        }
    }

    /// With stretchers and pre-roll sized for this machine, and what a reverb costs on it (takes a few
    /// milliseconds to measure).
    pub fn measured(sample_rate: u32, channels: usize) -> Self {
        let (stretchers, prime_ratio) = crate::pool::measure(sample_rate);
        let reverb_cost = crate::pool::reverb_cost(sample_rate);
        Self { stretchers, prime_ratio, reverb_cost, ..Self::new(sample_rate, channels) }
    }
}

/// Creates the two halves of the engine: the [`Controller`] stays on the
/// control thread, the [`Mixer`] moves into the audio callback.
///
/// Every bus begins with its fader at 0 dB and unmuted, the matrix empty: until
/// [`Controller::set_matrix`] says where the busses go, only voices straight to
/// the device ([`crate::VoiceOut::Direct`]) are heard, and nothing comes out of a
/// channel it was not meant for. As long as no bus sounds, a matrix and a mute
/// take effect at once, so what is set up before the first voice holds from its
/// first sample.
pub fn engine(config: EngineConfig) -> (Controller, Mixer) {
    let commands = 1024.max(config.max_voices * 4);
    let (cmd_tx, cmd_rx) = queue(commands);
    // Beside the mixer's `reserve` (14 per voice and 16) it has room for many
    // reports of all voices and busses: with 64 of each 29, a second's worth.
    // So many of each channel beside them. (With every input in use as well 23.)
    let (evt_tx, evt_rx) = queue(commands * 4 + config.max_voices * 10 + config.channels * 29);
    // One matrix is on its way at a time, so the one before always has room.
    let (old_tx, old_rx) = queue(1);
    let report_every = (config.sample_rate / config.report_rate_hz.max(1)).max(1) as usize;
    let controller = Controller::new(config, cmd_tx, evt_rx, old_rx);
    let mixer = Mixer {
        // Beside them the tails whose place they took, for their last blend.
        voices: room_for(config.max_voices * 2),
        ended: room_for(config.max_voices * 2),
        max_voices: config.max_voices,
        commands: cmd_rx,
        events: evt_tx,
        // Every voice can start, finish, reach its end mark and the end of what
        // it plays and leave a loop in one callback, a tail end in whose place
        // it came, and a few more be rejected, and it can tell of some triggers;
        // reports (positions, peaks, frozen values) never take that room.
        reserve: config.max_voices * (6 + TRIGGERS_PER_CALLBACK) + 16,
        channels: config.channels,
        channel_peaks: filled(ChannelPeak::default(), config.channels).into(),
        report_every,
        since_report: 0,
        clock: 0,
        stop_frames: frames_of(STOP_FADE, config.sample_rate),
        switch_frames: frames_of(SWITCH_FADE, config.sample_rate),
        trigger_lead: frames_of(TRIGGER_LEAD, config.sample_rate),
        pool: (0..config.stretchers).map(|_| StretchUnit::new(config.sample_rate)).collect(),
        table: kernel_table(),
        prime_ratio: config.prime_ratio.max(1),
        busses: Busses::new(),
        old_matrices: old_tx,
        frames: filled([0.0; 2], BLOCK_FRAMES).into(),
        levels: filled(0.0, BLOCK_FRAMES).into(),
        ducks: Ducks::new(config.sample_rate),
        links: filled(Link::default(), BLOCK_FRAMES).into(),
        inputs: Inputs::new(config.sample_rate),
        keys: Keys::new(),
        timecode: Generator::new(config.sample_rate),
    };
    (controller, mixer)
}

/// Realtime half: sums the voices into the busses, and those (and the voices
/// that go past them) into the device buffer. Never allocates, locks or blocks.
pub struct Mixer {
    voices: Vec<Voice>,
    /// Of the callback at hand: those that have ended ([`Mixer::tell_of_ends`]).
    ended: Vec<VoiceId>,
    max_voices: usize,
    commands: Consumer<Command>,
    events: Producer<Event>,
    /// Event slots kept free for `Started`, `Finished`, `Rejected`, `NearEnd`,
    /// `SourceEnded`, `LoopExited`, `EffectsReplaced`, `TapClosed` and `TriggerAhead`: reports are only sent beyond them.
    reserve: usize,
    channels: usize,
    /// By channel of the device.
    channel_peaks: Box<[ChannelPeak]>,
    report_every: usize,
    since_report: usize,
    /// Frames given out so far.
    clock: u64,
    /// [`STOP_FADE`] in frames.
    stop_frames: u32,
    /// [`SWITCH_FADE`] in frames.
    switch_frames: u32,
    /// [`TRIGGER_LEAD`] in frames.
    trigger_lead: u32,
    /// Stretchers not lent to a voice; never grows past its capacity.
    pool: Vec<StretchUnit>,
    /// Kernel of the varispeed interpolation.
    table: Arc<[f32]>,
    prime_ratio: u32,
    busses: Busses,
    /// Matrices no longer in use, back to the control thread.
    old_matrices: Producer<Box<Matrix>>,
    /// A voice's block and its level at each frame, before it is mixed.
    frames: Box<[Frame]>,
    levels: Box<[f32]>,
    ducks: Ducks,
    /// What passes between that voice and its duck slots.
    links: Box<[Link]>,
    inputs: Inputs,
    /// What effects hear of the busses.
    keys: Keys,
    timecode: Generator,
}

impl Mixer {
    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn active_voices(&self) -> usize {
        self.voices.len()
    }

    /// Fills `out` (interleaved, `channels` per frame). All commands queued
    /// before this call take effect at the first frame, so voices started
    /// together run sample-synchronously.
    pub fn process(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        while let Some(cmd) = self.next_command() {
            self.apply(cmd);
        }

        let of_voices = self.voices.iter().filter_map(|v| v.chain.as_ref());
        self.keys.listen_to(of_voices.fold(self.busses.keys(), |keys, chain| keys | chain.keys()));

        let channels = self.channels.max(1);
        let frames = out.len() / channels;
        let ctx = Context {
            table: &self.table,
            prime_ratio: self.prime_ratio,
            now: self.clock,
            triggers_until: self.clock + 2 * frames as u64 + u64::from(self.trigger_lead),
            keys: KeyAt::NONE,
        };
        for v in &mut self.voices {
            v.begin(frames, &ctx);
        }
        self.inputs.begin(frames);
        let mut now = self.clock;
        for block in out.chunks_mut(BLOCK_FRAMES * channels) {
            let length = block.len() / channels;
            // Of the voices that have timecode the one whose turn it is.
            let mut pulse: Option<Pulse> = None;
            self.inputs.read(length, &self.table);
            self.busses.begin_block();
            self.ducks.begin_block(length);
            let ctx = Context { keys: self.keys.now(), ..ctx };
            for v in &mut self.voices {
                // Where in the block it begins, and what is left from there on.
                let from = v.take_early(length);
                if from == length {
                    continue;
                }
                let links = &mut self.links[..length];
                let linked = v.links.begin_block();
                if linked {
                    self.ducks.read(v.links.obeys(), links);
                }
                let input =
                    v.live.and_then(|slot| self.inputs.block(slot)).and_then(|input| input.get(from..));
                let (frames, levels) = (&mut self.frames[from..length], &mut self.levels[from..length]);
                let links = &mut links[from..];
                let ctx = Context { keys: ctx.keys.from(from), ..ctx };
                let played = v.render(frames, levels, links, input, &ctx);
                if let Some(own) = v.pulse(played, now + (from + played) as u64)
                    && pulse.as_ref().is_none_or(|other| own.order > other.order)
                {
                    pulse = Some(Pulse { from, ..own });
                }
                if linked {
                    self.ducks.feed(v.links.feeds(), from, &links[..played]);
                }
                let (frames, levels) = (&mut frames[..played], &levels[..played]);
                match &mut v.out {
                    Out::Busses(sends) => sends.add(&mut self.busses.strips, from, frames, levels),
                    Out::Direct(channel) => {
                        for (out, frame) in block.chunks_exact_mut(channels).skip(from).zip(frames) {
                            if let Some([l, r]) = out.get_mut(*channel..*channel + 2) {
                                *l += frame[0];
                                *r += frame[1];
                            }
                        }
                    }
                }
            }
            self.ducks.finish_block(length);
            self.busses.finish_block(block, channels, &mut self.keys);
            self.timecode.play(block, channels, pulse);
            now += length as u64;
        }
        self.voices.iter_mut().for_each(|v| v.end(frames, &ctx));
        for (channel, peak) in self.channel_peaks.iter_mut().enumerate() {
            peak.take(out.iter().skip(channel).step_by(channels));
        }
        // NaN (a bad float file) would pass the clamp: silence instead.
        for s in out.iter_mut() {
            *s = if s.is_nan() { 0.0 } else { s.clamp(-1.0, 1.0) };
        }

        self.tell_of_voices(self.clock + frames as u64);
        self.tell_of_ends();
        self.hand_back();
        self.since_report += frames;
        self.clock += frames as u64;
        // A control thread that has not polled for a while must not lose a
        // `Finished` (whose buffer would then be freed here) to reports.
        if self.since_report >= self.report_every && self.events.slots() > self.reserve + self.voices.len() {
            self.since_report = 0;
            self.report();
        }
    }

    /// Events the queue has room for beside those that must not be lost.
    fn room(&self) -> usize {
        self.events.slots().saturating_sub(self.reserve)
    }

    /// What happened to the voices in this callback, with which `given_out` frames are given out.
    fn tell_of_voices(&mut self, given_out: u64) {
        for v in &mut self.voices {
            if v.take_no_stretcher() {
                let _ = self.events.push(Event::NoStretcher(v.id));
            }
            if v.take_started() {
                let _ = self.events.push(Event::Started(v.id));
            }
            v.tell_triggers(given_out, &mut self.events);
            let (exits, last) = v.take_loop_exits();
            for i in 0..exits {
                let _ = self.events.push(Event::LoopExited { id: v.id, last: last && i + 1 == exits });
            }
            if v.take_near_end() {
                let _ = self.events.push(Event::NearEnd(v.id));
            }
        }
    }

    /// Tells which voices have ended, with a tail or without one, and sends those back of which nothing is left. In the
    /// order in which they were started: what the ends of one callback set off must not depend on which of them have
    /// effects, nor on the voices there were before.
    fn tell_of_ends(&mut self) {
        self.ended.clear();
        let ended = self.voices.iter().filter(|v| v.is_finished() || v.owes_source_end());
        // (There is room for all voices; more would allocate.)
        self.ended.extend(ended.map(|v| v.id).take(self.ended.capacity()));
        self.ended.sort_unstable();
        for at in 0..self.ended.len() {
            let id = self.ended[at];
            let Some(i) = self.voices.iter().position(|v| v.id == id) else { continue };
            let voice = &mut self.voices[i];
            if voice.owes_source_end() {
                // The tail needs it no more.
                if let Some(unit) = voice.stretch.take() {
                    self.pool.push(unit);
                }
                if self.events.push(Event::SourceEnded(id)).is_ok() {
                    voice.source_end_told();
                }
            }
            // With the event queue full (a control thread that has not polled
            // for very long), a finished voice waits silently for the next
            // callback, so its buffer is never freed here and its stream
            // slot comes back. So does one with triggers still to be told.
            let voice = &self.voices[i];
            let told = !voice.owes_source_end() && !voice.owes_triggers();
            if voice.is_finished() && told && self.events.slots() > 0 {
                let mut v = self.voices.swap_remove(i);
                if let Some(unit) = v.stretch.take() {
                    self.pool.push(unit);
                }
                if let Some(slot) = v.slot {
                    v.buffer.report_position(slot, NO_POSITION);
                }
                let _ = self.events.push(Event::Finished {
                    id: v.id,
                    buffer: v.buffer,
                    loops: v.loops,
                    marks: v.marks,
                    effects: v.chain.map(Effects),
                    triggers: v.triggers.map(Triggers),
                });
            }
        }
    }

    /// Sends back what is no longer in use, and tells what the control thread waits for: of all that comes later while
    /// the queue is full.
    fn hand_back(&mut self) {
        while self.room() > 0
            && let Some((slot, input)) = self.inputs.take_given_up()
        {
            let _ = self.events.push(Event::InputClosed { slot, input });
        }

        if self.old_matrices.slots() > 0
            && let Some(matrix) = self.busses.take_replaced()
        {
            let _ = self.old_matrices.push(matrix);
        }

        let room = self.room();
        for (slot, gain) in self.busses.take_frozen().take(room) {
            let _ = self.events.push(Event::BusFrozen { slot, gain });
        }

        let room = self.room();
        let of_voices = self.voices.iter_mut().flat_map(|v| {
            let target = EffectTarget::Voice(v.id);
            v.take_frozen_effects().map(move |frozen| (target, frozen))
        });
        let of_busses =
            self.busses.take_frozen_effects().map(|(slot, frozen)| (EffectTarget::Bus(slot), frozen));
        for (target, (effect, part, value)) in of_voices.chain(of_busses).take(room) {
            let _ = self.events.push(Event::EffectFrozen { target, effect, part, value });
        }

        let room = self.room();
        let used = self.ducks.used();
        for slot in self.ducks.take_free().take(room) {
            let _ = self.events.push(Event::DuckFree { slot });
        }
        if self.ducks.used() != used {
            self.voices.iter_mut().for_each(|v| v.links.keep(self.ducks.used()));
        }

        let room = self.room();
        for (slot, live) in self.inputs.take_news().take(room) {
            let _ = self.events.push(Event::InputLive { slot, live });
        }
    }

    /// Positions, peaks and duck levels.
    fn report(&mut self) {
        for v in &self.voices {
            let _ = self.events.push(Event::Position {
                id: v.id,
                at: self.clock,
                frame: v.position(),
                seeks: v.seeks(),
                gain: v.gain(&self.ducks),
                looping: v.is_looping(),
                pass: v.loop_pass(),
                gap: v.loop_gap(),
                repeated: v.repeated(),
                pan: v.pan(),
                rate: v.speed().0,
                pitch: v.speed().1,
                triggers: v.triggers_told(),
            });
        }
        let room = self.room();
        for (slot, [left, right]) in self.busses.take_peaks().take(room) {
            let _ = self.events.push(Event::BusPeak { slot, left, right });
        }
        let room = self.room();
        let due = self.channel_peaks.iter_mut().enumerate();
        let due = due.filter_map(|(channel, peak)| peak.report().map(|peak| (channel, peak)));
        for (channel, peak) in due.take(room) {
            let _ = self.events.push(Event::ChannelPeak { channel, peak });
        }
        let room = self.room();
        for (slot, level, down) in self.ducks.take_levels().take(room) {
            let _ = self.events.push(Event::DuckLevel { slot, level, down });
        }
        let room = self.room();
        for (slot, [left, right]) in self.inputs.take_peaks().take(room) {
            let _ = self.events.push(Event::InputPeak { slot, left, right });
        }
        let room = self.room();
        let of_voices = self.voices.iter_mut().flat_map(|v| {
            let target = EffectTarget::Voice(v.id);
            v.take_reductions().map(move |(effect, db)| (target, effect, db))
        });
        let of_busses =
            self.busses.take_reductions().map(|(slot, effect, db)| (EffectTarget::Bus(slot), effect, db));
        for (target, effect, db) in of_voices.chain(of_busses).take(room) {
            let _ = self.events.push(Event::Reduction { target, effect, db });
        }
    }

    /// The next command, if it can be carried out: a Play to be rejected waits
    /// for room in the event queue, like a finished voice, as its buffer
    /// would be freed here otherwise. So do other effects and taps, for those they
    /// replace, and another connection of an input while many given up could not
    /// be sent.
    fn next_command(&mut self) -> Option<Command> {
        if !self.inputs.can_connect() && matches!(self.commands.peek(), Ok(Command::ConnectInput { .. })) {
            return None;
        }
        if self.events.slots() == 0 {
            let needs_one = match self.commands.peek() {
                Ok(Command::Play { .. }) => !self.has_place(),
                Ok(Command::SetEffects { .. } | Command::SetTap { .. }) => true,
                _ => false,
            };
            if needs_one {
                return None;
            }
        }
        self.commands.pop().ok()
    }

    /// Whether as many voices play as may, leaving out the tails that gave way.
    fn is_full(&self) -> bool {
        self.voices.iter().filter(|v| !v.gave_way).count() >= self.max_voices
    }

    /// The voice begun first of those of which only the tail is left.
    fn oldest_tail(&self) -> Option<usize> {
        let tails = self.voices.iter().enumerate().filter(|(_, v)| v.is_tail() && !v.gave_way);
        tails.min_by_key(|(_, v)| v.id).map(|(i, _)| i)
    }

    /// Whether another voice can play, if need be in the place of a tail.
    fn has_place(&self) -> bool {
        self.voices.len() < self.voices.capacity() && (!self.is_full() || self.oldest_tail().is_some())
    }

    /// Changes the effects of a voice or bus over; what is not needed (any more) goes back.
    fn set_effects(&mut self, target: EffectTarget, chain: Box<Chain>, frames: u32) {
        let replaced = match target {
            EffectTarget::Voice(id) => match self.voice(id) {
                Some(v) => v.set_effects(chain, frames),
                None => Some(chain),
            },
            EffectTarget::Bus(slot) => self.busses.set_effects(slot, chain, frames),
        };
        if let Some(replaced) = replaced {
            let _ = self.events.push(Event::EffectsReplaced(Effects(replaced)));
        }
    }

    fn apply(&mut self, cmd: Command) {
        match cmd {
            Command::Play { id, mut params, slot, chain, triggers } => {
                if !self.has_place() {
                    let _ = self.events.push(Event::Rejected {
                        id,
                        buffer: params.buffer,
                        loops: params.loops,
                        marks: params.marks,
                        effects: chain.map(Effects),
                        triggers: triggers.map(Triggers),
                    });
                } else {
                    if self.is_full()
                        && let Some(tail) = self.oldest_tail()
                    {
                        self.voices[tail].give_way();
                    }
                    params.feeds &= self.ducks.used();
                    params.obeys &= self.ducks.used();
                    let v = Voice::new(
                        id,
                        params,
                        slot,
                        Made { chain, triggers },
                        self.stop_frames,
                        self.switch_frames,
                        &mut self.pool,
                    );
                    self.voices.push(v);
                }
            }
            Command::SetEffects { target, chain, frames } => self.set_effects(target, chain, frames),
            Command::ChangeEffect { target, effect, change } => match target {
                EffectTarget::Voice(id) => {
                    if let Some(v) = self.voice(id) {
                        v.change_effect(effect, change);
                    }
                }
                EffectTarget::Bus(slot) => self.busses.change_effect(slot, effect, change),
            },
            Command::SetTap { target, effect, tap } => {
                let closed = match target {
                    EffectTarget::Voice(id) => match self.voice(id) {
                        Some(v) => v.set_tap(effect, tap),
                        None => tap,
                    },
                    EffectTarget::Bus(slot) => self.busses.set_tap(slot, effect, tap),
                };
                if let Some(closed) = closed {
                    let _ = self.events.push(Event::TapClosed(ClosedTap(closed)));
                }
            }
            Command::Ramp { id, gain, frames, curve, stop } => {
                if let Some(v) = self.voice(id) {
                    v.ramp(gain, frames, curve, stop);
                }
            }
            Command::SetEnvelope { id, ramp, stop } => {
                if let Some(v) = self.voice(id) {
                    v.set_envelope(ramp, stop);
                }
            }
            Command::Stop(id) => {
                if let Some(v) = self.voice(id) {
                    v.stop();
                }
            }
            Command::StopAll => {
                self.voices.iter_mut().for_each(Voice::stop);
                self.busses.silence_effects(None, self.stop_frames, !self.voices.is_empty());
            }
            // Paused voices end at once (see `Voice::ramp`).
            Command::FadeAll { frames, curve } => {
                let (mut faded, mut longest) = (false, 0);
                for v in &mut self.voices {
                    match v.ends_within(frames) {
                        Some(left) => longest = longest.max(left),
                        None => {
                            v.ramp(0.0, frames, curve, true);
                            faded = true;
                        }
                    }
                }
                let last = frames.max(self.stop_frames);
                let least = if faded { last } else { longest };
                self.busses.fade_effects_out(last, least, self.stop_frames);
            }
            Command::ExitLoop { id, exit, all, stop } => {
                if let Some(v) = self.voice(id) {
                    v.exit_loop(exit, all, stop);
                }
            }
            Command::HoldLoops { id, from } => {
                if let Some(v) = self.voice(id) {
                    v.hold_loops(from);
                }
            }
            Command::Pause { id, frames } => {
                if let Some(v) = self.voice(id) {
                    v.pause(frames);
                }
            }
            Command::Resume { id, frames } => {
                if let Some(v) = self.voice(id) {
                    v.resume(frames);
                }
            }
            Command::Hold { id, ramp, held } => {
                if let Some(v) = self.voice(id) {
                    match ramp {
                        Held::Gain => v.hold_envelope(held),
                        Held::Pan => v.hold_pan(held),
                        Held::Speed => v.hold_speed(held),
                        Held::Send(slot) => v.hold_send(slot, held),
                    }
                }
            }
            Command::Freeze { id, ramp } => {
                // The answer leaves the events that must not be lost their room.
                let room = self.room() > 0;
                let Some(v) = self.voice(id) else { return };
                let frozen = match ramp {
                    Held::Gain => v.freeze_envelope(),
                    Held::Pan => v.freeze_pan(),
                    Held::Speed => v.freeze_speed(),
                    Held::Send(slot) => v.freeze_send(slot),
                };
                let send = if let Held::Send(slot) = ramp { v.send(slot) } else { 0.0 };
                let (envelope, pan, (rate, pitch)) = (v.envelope(), v.pan(), v.speed());
                if frozen && room {
                    let _ = self.events.push(Event::Frozen { id, ramp, envelope, pan, rate, pitch, send });
                }
            }
            Command::SetDuck { id, gain, frames, curve } => {
                if let Some(v) = self.voice(id) {
                    v.set_duck(gain, frames, curve);
                }
            }
            Command::SetDuckLinks { id, feeds, obeys, frames } => {
                let used = self.ducks.used();
                if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
                    v.set_links(feeds & used, obeys & used, frames, &self.ducks);
                }
            }
            Command::SetDuckSlot { slot, settings, frames } => self.ducks.set(slot, settings, frames),
            Command::ReleaseDuckSlot { slot } => self.ducks.let_go(slot),
            Command::Seek { id, frame, crossfade_frames, rearm } => {
                if let Some(v) = self.voice(id) {
                    v.seek(frame, crossfade_frames, rearm);
                }
            }
            Command::SetTrim { id, gain, frames } => {
                if let Some(v) = self.voice(id) {
                    v.set_trim(gain, frames);
                }
            }
            Command::SetPan { id, pan, frames, curve } => {
                if let Some(v) = self.voice(id) {
                    v.set_pan(pan, frames, curve);
                }
            }
            Command::SetSpeed { id, rate, pitch, frames, curve } => {
                if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
                    v.set_speed(rate, pitch, frames, curve, &mut self.pool);
                }
            }
            Command::SetCorrection { id, share, frames } => {
                if let Some(v) = self.voice(id) {
                    v.set_correction(share, frames);
                }
            }
            Command::Shift { id, by, crossfade_frames } => {
                if let Some(v) = self.voice(id) {
                    v.shift(by, crossfade_frames);
                }
            }
            Command::SetSends { id, sends, frames } => {
                if let Some(v) = self.voice(id) {
                    v.set_sends(sends, frames);
                }
            }
            Command::MoveSend { id, slot, gain, frames, curve } => {
                if let Some(v) = self.voice(id) {
                    v.move_send(slot, gain, frames, curve);
                }
            }
            Command::SetSendRamp { id, slot, ramp } => {
                if let Some(v) = self.voice(id) {
                    v.set_send_ramp(slot, ramp);
                }
            }
            Command::SetBus { slot, gain, frames, curve } => self.busses.set_fader(slot, gain, frames, curve),
            Command::HoldBus { slot, held } => self.busses.hold_fader(slot, held),
            Command::FreezeBus { slot } => self.busses.freeze_fader(slot),
            Command::MuteBus { slot, muted, frames } => self.busses.mute(slot, muted, frames),
            Command::SetMatrix { matrix, frames } => self.busses.set_matrix(matrix, frames),
            Command::ConnectInput { slot, input } => self.inputs.connect(slot, input),
            Command::SetInputGain { slot, gain, frames } => self.inputs.set_gain(slot, gain, frames),
            Command::SetTimecode { id, timecode } => {
                if let Some(v) = self.voice(id) {
                    v.timecode = timecode;
                }
            }
            Command::SetLtc(ltc) => self.timecode.set_out(ltc),
        }
    }

    fn voice(&mut self, id: VoiceId) -> Option<&mut Voice> {
        self.voices.iter_mut().find(|v| v.id == id)
    }
}
