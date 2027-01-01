//! A voice: one buffer played through its gains, its rate or stretcher and its sends. It runs on the audio thread.

use std::sync::Arc;

use jq_stretch::CHANNELS;
use rtrb::Producer;

use crate::buffer::AudioBuffer;
use crate::bus::{Frame, SendRamps, Sends, VoiceOut};
use crate::duck::{DuckLinks, Ducks, Link};
use crate::fx::{Chain, EffectChange, EffectId, EffectPart, KeyAt, Tap};
use crate::messages::Event;
use crate::pool::{BLOCK, Heard, StretchUnit};
use crate::ramp::{Curve, Ramp};
use crate::resample::{Band, HALF_MAX, Resampler, Spot};
use crate::timecode::{Pulse, VoiceTimecode};

mod head;
mod params;
mod triggers;

use head::Head;
pub use params::{
    LoopExit, LoopPass, LoopRegion, VoiceId, VoiceParams, plain_curve, sane_gain, sane_pan, sane_rate,
};
pub(crate) use params::{MAX_GAIN, MAX_RATE, sane_sample};
pub(crate) use triggers::{PER_CALLBACK as TRIGGERS_PER_CALLBACK, Track};
pub use triggers::{Trigger, TriggerCursor, Triggers};

/// A voice's duck from its own and that of the slots it obeys (at most 1): the stronger of the two. One of its own that
/// raises it is no duck to choose from: it is lowered from there.
#[inline]
fn ducked(own: f32, slots: f32) -> f32 {
    own.max(1.0) * own.min(slots)
}

/// What the stretcher and the per-frame mixing need from the mixer.
#[derive(Clone, Copy)]
pub(crate) struct Context<'a> {
    /// Kernel of the varispeed interpolation.
    pub(crate) table: &'a [f32],
    /// Pre-roll a voice may compute per output frame of a callback.
    pub(crate) prime_ratio: u32,
    /// The callback's first frame, of all the engine has given out, and up to which one triggers are told in it.
    pub(crate) now: u64,
    pub(crate) triggers_until: u64,
    /// What its effects can hear of the busses in this block.
    pub(crate) keys: KeyAt<'a>,
}

/// Most that a voice is read faster or slower than its rate, to follow another clock: 2.6 cents.
pub const MAX_CORRECTION: f32 = 0.0015;

/// A correction that ends is let go of within so much of a frame, which is far below what can be heard.
const SETTLED: f32 = 1e-4;

/// The head, optionally read through the varispeed interpolation.
#[derive(Clone, Copy)]
struct Feed {
    head: Head,
    resampler: Resampler,
    resampled: bool,
}

impl Feed {
    /// The next frame of the head (resampled at `rate`, as wide as `band`); `None` once all of
    /// it was delivered.
    #[inline]
    fn pull(
        &mut self,
        buffer: &AudioBuffer,
        loops: &[LoopRegion],
        table: &[f32],
        rate: f64,
        band: &Band,
    ) -> Option<(f32, f32)> {
        if !self.resampled {
            return self.head.prepare(loops).then(|| self.head.read(buffer));
        }
        for _ in 0..self.resampler.wanted() {
            if self.head.prepare(loops) {
                let spot = self.head.spot(loops);
                let frame = self.head.read(buffer);
                self.resampler.push(frame, spot);
            } else {
                self.resampler.push_end(self.head.spot(loops));
            }
        }
        (!self.resampler.drained()).then(|| self.resampler.next_in(table, rate, band))
    }

    /// File position of what this feed delivers next.
    fn position(&self) -> usize {
        self.spot().map_or(self.head.pos, |spot| spot.pos)
    }

    /// Seeks made before what this feed delivers next.
    fn seeks(&self) -> u32 {
        self.spot().map_or(self.head.seeks, |spot| spot.seeks)
    }

    /// The loop that is in, and the pass through it. (Around a jump back the head is on the next one already.)
    fn loop_pass(&self, loops: &[LoopRegion]) -> Option<LoopPass> {
        match self.spot() {
            Some(spot) => self.head.pass_at(loops, spot),
            None => self.head.loop_pass(loops),
        }
    }

    /// In the silence between two passes: file frames left of it there.
    fn loop_gap(&self) -> Option<usize> {
        self.spot().map_or(self.head.gap, |spot| (spot.gap > 0).then_some(spot.gap as usize))
    }

    /// How far the time that runs on through loops is ahead of the position there.
    fn repeated(&self, loops: &[LoopRegion]) -> i64 {
        self.spot().map_or_else(|| self.head.repeated(loops), |spot| spot.repeated)
    }

    /// The place of what the resampler delivers next, which the head has passed; `None` where that is the head's own.
    fn spot(&self) -> Option<Spot> {
        self.resampler.spot().filter(|_| self.resampled)
    }

    /// File frames this feed still delivers; `None` while a loop that still
    /// repeats lies ahead. The resampler's head is ahead of what it delivers:
    /// those frames count too, also across a jump back.
    fn left(&self, loops: &[LoopRegion]) -> Option<usize> {
        let ahead = if self.resampled { self.resampler.ahead() } else { 0 };
        (!self.head.loops.loop_ahead(loops)).then(|| ahead + self.head.left(loops))
    }
}

/// How the voice is heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Path {
    /// Straight from the head, at rate 1 (bit-exact).
    Direct,
    /// Through the varispeed interpolation.
    Resampled,
    /// Through a stretcher (rate and pitch apart).
    Stretched,
}

/// A voice on its way to the stretcher: the stretcher is fed from a copy
/// of the feed and pre-rolled until its output lines up with what is heard,
/// then the voice blends over to it.
#[derive(Clone, Copy)]
struct Switch {
    feed: Feed,
    /// Output frames the stretcher still has to compute (and throw away)
    /// before its next one is the one to hear now.
    behind: i64,
    /// Blend frames left once lined up (`None` before).
    fade_left: Option<u32>,
    /// Nothing is heard: the voice starts on the stretcher, or is paused.
    from_silence: bool,
    /// What lies before the position is the stretcher's pre-roll, so the
    /// first frames are those of a voice that played on.
    history: bool,
}

/// Where a voice goes, as the mixer follows it.
// Boxing the sends would free memory on the audio thread.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Out {
    Busses(SendRamps),
    /// The first channel of a stereo pair of the device.
    Direct(usize),
}

/// A move of rate and pitch.
#[derive(Clone, Copy, Debug)]
struct SpeedMove {
    rate: f32,
    pitch: f32,
    frames: u32,
    curve: Curve,
}

/// Goes along with the rate and its moves from now on, to tell when a place in the file is come to.
struct Pace {
    rate: Ramp,
    /// The rate's move stands still.
    held: bool,
    correction: Ramp,
    /// File and output frames gone.
    place: f64,
    frames: i64,
}

impl Pace {
    fn speed(&self) -> f64 {
        self.rate.value() as f64 * (1.0 + self.correction.value() as f64)
    }

    /// Output frames until the first one at or past the place `file` frames ahead; to be asked in order.
    fn until(&mut self, file: f64) -> i64 {
        // (Rounding must not make it a frame more.)
        let file = file - 1e-6;
        while file > self.place {
            let speed = self.speed();
            if (self.held || self.rate.is_done()) && self.correction.is_done() {
                return self.frames + ((file - self.place) / speed).ceil() as i64;
            }
            self.place += speed;
            self.frames += 1;
            if !self.held {
                self.rate.tick();
            }
            self.correction.tick();
        }
        self.frames
    }
}

/// What the control thread has made of a voice's params, where it is freed as well.
pub(crate) struct Made {
    pub(crate) chain: Option<Box<Chain>>,
    pub(crate) triggers: Option<Box<Track>>,
}

/// How far the source of a voice with effects may be read in a block, before its level is worked out.
#[derive(Clone, Copy)]
struct Reading {
    /// Frames until nothing more is heard.
    limit: usize,
    /// The frame at which a loop exit stops the voice.
    stop_at: Option<usize>,
}

pub(crate) struct Voice {
    pub(crate) id: VoiceId,
    /// Position slot in a streamed buffer; `None` in memory or if all were taken.
    pub(crate) slot: Option<usize>,
    pub(crate) buffer: Arc<AudioBuffer>,
    // Travel back with the buffer, so nothing is freed in the audio thread.
    pub(crate) loops: Arc<[LoopRegion]>,
    pub(crate) marks: Arc<[usize]>,
    /// Its triggers, if it has any.
    pub(crate) triggers: Option<Box<Track>>,
    /// Frames until it begins ([`VoiceParams::begin_at`]), from the callback's first one on; 0 once it has.
    begins_in: u64,
    /// The input slot it plays instead of a file.
    pub(crate) live: Option<usize>,
    /// The stretcher lent from the pool; goes back when the voice ends.
    pub(crate) stretch: Option<StretchUnit>,
    feed: Feed,
    path: Path,
    switch: Option<Switch>,
    /// Rate and pitch heard (or wanted): file frames per output frame and
    /// the frequency factor.
    rate: Ramp,
    pitch: Ramp,
    /// A paused rate cue holds both where they are.
    speed_held: bool,
    /// How much faster than at its rate it is read (0.001: by a thousandth), see [`crate::Controller::set_correction`].
    correction: Ramp,
    /// The correction has ended but for the rest of a frame, see [`Voice::settle`].
    settling: bool,
    /// The resampler's rate while stretched (fixed from the switch on); the
    /// stretcher does the rest.
    base_rate: f64,
    /// A move waiting for the switch to the stretcher.
    pending: Option<SpeedMove>,
    /// Rate or pitch were set while paused: what the stretcher holds is still
    /// of the old ones.
    outdated: bool,
    /// The pool was empty when a stretcher was needed (reported once).
    no_stretcher: bool,
    /// Output frames this voice has produced (pauses left out).
    clock: i64,
    /// Output frame at which the stretcher's output number 0 is (was) heard.
    origin: i64,
    /// Stretcher output frames computed since the switch began.
    produced: i64,
    /// Output frame (on `clock`) at which the stretcher has played out the
    /// end of the file.
    end_heard_at: Option<i64>,
    /// What is heard now while stretched.
    heard: Option<Heard>,
    /// Loop exits passed on to the mixer.
    delivered: u64,
    ready: u32,
    ready_last: bool,
    /// Fade envelope: the level and the fades of cues (the fade-in and end
    /// fade are the head's, see [`super::Edges`]).
    gain: Ramp,
    /// Live level correction on top of the envelope, so edits never disturb a fade.
    trim: Ramp,
    /// Lowering while another cue ducks this one, independent of fades and trim.
    duck: Ramp,
    /// The duck slots it feeds and obeys.
    pub(crate) links: DuckLinks,
    /// Pause blend: fades to 0 on pause, back to 1 on resume.
    hold: Ramp,
    /// Pause requested; once `hold` is down the voice stands still.
    paused: bool,
    /// Stop requested; the voice ends once `hold` is down.
    stopping: bool,
    /// Length of the blend of a stop, against clicks.
    stop_frames: u32,
    /// Length of the blend over to the stretcher.
    switch_frames: u32,
    /// The envelope stands still (a paused fade cue) until a new fade or
    /// the end fade takes over.
    envelope_held: bool,
    /// The pan move stands still (a paused pan cue) until a new one.
    pan_held: bool,
    stop_after_ramp: bool,
    /// It was started in the middle of such a fade, which is to be heard, however long it takes to start.
    starts_fading: bool,
    end_blend: u32,
    /// How long before the end that begins: less if the last loop was only released within it.
    blend_from: usize,
    /// A loop that still repeats lay ahead at the last frame.
    looped: bool,
    /// Its level at the last frame, from where it comes back up after a seek out of it.
    blended: f32,
    pan: Ramp,
    pub(crate) out: Out,
    /// It plays in this callback (not waiting for a stream or the stretcher).
    playing: bool,
    /// Output frames played in this callback.
    played: i64,
    finished: bool,
    /// Its effects, before its level. With them a block takes three passes: the source, the effects, the level.
    pub(crate) chain: Option<Box<Chain>>,
    reading: Reading,
    /// With effects: what it plays is over, only their tail is heard.
    source_ended: bool,
    /// [`crate::Event::SourceEnded`] is sent.
    source_end_sent: bool,
    /// A tail that had to make room for a new voice: it does not count for the limit any more.
    pub(crate) gave_way: bool,
    notify_before_end: Option<usize>,
    near_end_sent: bool,
    /// Waiting for the start chunk of a stream, at most `wait_left` frames more.
    waiting: bool,
    wait_left: usize,
    /// See [`VoiceParams::wait_frames`].
    wait_frames: usize,
    /// [`crate::Event::Started`] is sent.
    started_sent: bool,
    /// See [`VoiceParams::begin_at`].
    begin_at: u64,
    /// What it sends, see [`VoiceParams::timecode`].
    pub(crate) timecode: Option<VoiceTimecode>,
}

/// Exits of the stretched feed waiting to be heard: when, how many in all
/// by then, the last flag and a stop at the exit.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Pending {
    pub(crate) at: i64,
    pub(crate) total: u64,
    pub(crate) last: bool,
    pub(crate) stop: bool,
}

impl Voice {
    /// Builds a voice from params already validated by the controller; a
    /// voice whose pitch does not follow its rate takes a stretcher from
    /// `pool` (without one it plays varispeed and reports that).
    pub(crate) fn new(
        id: VoiceId,
        p: VoiceParams,
        slot: Option<usize>,
        made: Made,
        stop_frames: u32,
        switch_frames: u32,
        pool: &mut Vec<StretchUnit>,
    ) -> Self {
        let end = p.end_frame();
        let gain = Ramp::constant(sane_gain(p.gain));
        let (rate, pitch) = (sane_rate(p.rate), sane_rate(p.pitch));
        let head = Head::new(&p);
        let Made { chain, mut triggers } = made;
        if let Some(track) = &mut triggers {
            track.begin(&head, &p.loops, p.start);
        }
        let mut voice = Self {
            id,
            slot,
            triggers,
            // (Its first callback says how many.)
            begins_in: p.begin_at.unwrap_or(0),
            stretch: None,
            feed: Feed { head, resampler: Resampler::new(), resampled: false },
            path: Path::Direct,
            switch: None,
            rate: Ramp::constant(rate),
            pitch: Ramp::constant(pitch),
            speed_held: false,
            correction: Ramp::constant(0.0),
            settling: false,
            base_rate: 1.0,
            pending: None,
            outdated: false,
            no_stretcher: false,
            clock: 0,
            origin: 0,
            produced: 0,
            end_heard_at: None,
            heard: None,
            delivered: 0,
            ready: 0,
            ready_last: false,
            gain,
            trim: Ramp::constant(sane_gain(p.trim)),
            duck: Ramp::constant(sane_gain(p.duck)),
            links: DuckLinks::new(p.feeds, p.obeys),
            hold: Ramp::constant(if p.paused { 0.0 } else { 1.0 }),
            paused: p.paused,
            stopping: false,
            stop_frames,
            switch_frames,
            envelope_held: false,
            pan_held: false,
            stop_after_ramp: false,
            starts_fading: false,
            end_blend: p.end_blend_frames,
            blend_from: p.end_blend_frames as usize,
            looped: false,
            blended: 1.0,
            pan: Ramp::constant(sane_pan(p.pan)),
            out: match p.out {
                VoiceOut::Busses(sends) => Out::Busses(SendRamps::new(sends)),
                VoiceOut::Direct(channel) => Out::Direct(channel),
            },
            playing: false,
            played: 0,
            finished: p.start >= end && chain.is_none(),
            reading: Reading { limit: 0, stop_at: None },
            source_ended: p.start >= end && chain.is_some(),
            source_end_sent: false,
            gave_way: false,
            chain,
            notify_before_end: p.notify_before_end,
            near_end_sent: false,
            waiting: p.wait_frames > 0 && !p.buffer.is_ready_at(p.start),
            wait_left: p.wait_frames,
            wait_frames: p.wait_frames,
            started_sent: false,
            begin_at: p.begin_at.unwrap_or(0),
            timecode: p.timecode,
            live: p.buffer.live_slot(),
            buffer: p.buffer,
            loops: p.loops,
            marks: p.marks,
        };
        if voice.source_ended {
            return voice;
        }
        if pitch != rate {
            match pool.pop() {
                Some(unit) => voice.begin_switch(unit, true, false),
                None => {
                    voice.no_stretcher = true;
                    voice.pitch = Ramp::constant(rate);
                    voice.resample();
                }
            }
        } else if rate != 1.0 {
            voice.resample();
        }
        voice
    }

    /// From direct playback to the varispeed interpolation, seamlessly: the
    /// frames heard so far are in the resampler already.
    fn resample(&mut self) {
        if !self.feed.resampled {
            self.feed.resampler.engage();
            self.feed.resampled = true;
        }
        if self.path == Path::Direct {
            self.path = Path::Resampled;
        }
    }

    /// Starts the way over to the stretcher from where the voice is now (see
    /// [`Switch`] for `from_silence` and `history`).
    fn begin_switch(&mut self, mut unit: StretchUnit, from_silence: bool, history: bool) {
        // The resampler (if any) keeps its rate; the stretcher does the rest.
        self.base_rate = if self.feed.resampled { self.rate.value() as f64 } else { 1.0 };
        if !from_silence {
            self.rate.freeze();
            self.pitch.freeze();
        }
        let stretch_rate = self.read_rate() / self.base_rate;
        unit.stretcher.reset();
        unit.stretcher.set_pitch((self.pitch.value() as f64 / self.base_rate) as f32);
        unit.carry = 0.0;
        unit.used = BLOCK;
        unit.clear(self.feed.head.loops.exit_total);
        if history {
            // What was heard before, straight from the file.
            let at = self.feed.position();
            let n = unit.history_frames();
            for i in 0..n {
                let frame = (at + i).checked_sub(n).filter(|&f| f < self.buffer.frames());
                let (l, r) = frame.map_or((0.0, 0.0), |f| self.buffer.frame(f));
                unit.history[i * CHANNELS] = sane_sample(l);
                unit.history[i * CHANNELS + 1] = sane_sample(r);
            }
            unit.stretcher.seek(&unit.history, stretch_rate);
        }
        let behind = unit.latency(stretch_rate) as i64;
        self.origin = self.clock - behind;
        self.produced = 0;
        self.end_heard_at = None;
        self.heard = None;
        self.outdated = false;
        self.switch = Some(Switch { feed: self.feed, behind, fade_left: None, from_silence, history });
        self.stretch = Some(unit);
    }

    /// A seek or loop exit during the switch: start it again from there.
    fn restart_switch(&mut self) {
        if let Some(sw) = self.switch.take()
            && let Some(unit) = self.stretch.take()
        {
            self.begin_switch(unit, sw.from_silence, !sw.from_silence);
        }
    }

    /// Paused and blended out: nothing is heard until a resume.
    fn silent(&self) -> bool {
        self.paused && self.hold.is_done()
    }

    /// Takes over a rate and pitch set while paused once the voice is silent:
    /// the stretcher starts afresh with them where the voice stands, so they
    /// hold from the first frame heard after the resume.
    fn take_over_speed(&mut self) {
        // (A pre-roll from silence would end a fade to a stop at once.)
        if !self.silent() || self.stopping || self.stop_after_ramp {
            return;
        }
        if let Some(m) = self.pending.filter(|m| m.frames == 0)
            && let Some(sw) = self.switch.take()
            && let Some(unit) = self.stretch.take()
        {
            self.pending = None;
            self.start_speed(m);
            self.begin_switch(unit, true, sw.history);
        } else if std::mem::take(&mut self.outdated)
            // The feed is ahead of what is heard; across a jump it plays out.
            && let Some(heard) = self.heard_now()
            && self.feed.head.step_back(heard)
            && let Some(unit) = self.stretch.take()
        {
            if let Some(track) = &mut self.triggers {
                track.drop_unheard(self.clock);
            }
            self.feed.resampler.restart();
            self.begin_switch(unit, true, true);
        }
    }

    /// File position heard now.
    pub(crate) fn position(&self) -> usize {
        let Some(heard) = self.heard_now() else { return self.feed.position() };
        self.stretch.as_ref().map_or(heard.pos, |unit| unit.within(heard, self.clock))
    }

    /// How many seeks are heard: with a stretcher a new one only once what that holds is played.
    pub(crate) fn seeks(&self) -> u32 {
        self.heard_now().map_or_else(|| self.feed.seeks(), |heard| heard.seeks)
    }

    /// What the stretcher plays now, its feed being ahead of that; `None`
    /// while the voice is heard another way or nothing came out yet.
    fn heard_now(&self) -> Option<Heard> {
        self.heard.filter(|_| self.path == Path::Stretched)
    }

    /// Level of the voice: envelope times trim and duck (its own or that of the
    /// slots). The pause blend is left out, so a paused voice still reports the
    /// level it plays on at.
    pub(crate) fn gain(&self, ducks: &Ducks) -> f32 {
        let duck = ducked(self.duck.value(), self.links.gain(ducks));
        self.gain.value() * self.trim.value() * duck * self.feed.head.edge
    }

    /// Fade envelope alone.
    pub(crate) fn envelope(&self) -> f32 {
        self.gain.value()
    }

    /// Balance as it is now (−1 … +1).
    pub(crate) fn pan(&self) -> f32 {
        self.pan.value()
    }

    /// The gain for the bus in `slot` as it is now; 0 for a voice straight to the device.
    pub(crate) fn send(&self, slot: usize) -> f32 {
        match &self.out {
            Out::Busses(sends) => sends.gain(slot),
            Out::Direct(_) => 0.0,
        }
    }

    /// Rate and pitch as they are now.
    pub(crate) fn speed(&self) -> (f32, f32) {
        (self.rate.value(), self.pitch.value())
    }

    /// True once if the voice needed a stretcher and the pool had none.
    pub(crate) fn take_no_stretcher(&mut self) -> bool {
        std::mem::take(&mut self.no_stretcher)
    }

    /// Frames from a paused voice's settings: changes to a voice that is
    /// paused apply at once, so nothing is left pending for the resume; while
    /// it still blends out, by the end of that.
    fn now_if_paused(&self, frames: u32) -> u32 {
        if self.paused { frames.min(self.hold.left()) } else { frames }
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    /// Pre-rolling a voice that has not been heard yet.
    fn starting(&self) -> bool {
        self.switch.as_ref().is_some_and(|s| s.from_silence)
    }

    /// It has not come to the frame it begins at.
    fn is_early(&self) -> bool {
        self.begins_in > 0
    }

    /// Frames of the next `frames`, within a callback in which it begins, that lie before that.
    pub(crate) fn take_early(&mut self, frames: usize) -> usize {
        if !self.playing || self.begins_in == 0 {
            return 0;
        }
        let early = usize::try_from(self.begins_in).unwrap_or(usize::MAX).min(frames);
        self.begins_in -= early as u64;
        early
    }

    /// True once when playback starts (after waiting for its frame, a stream's first
    /// chunk and the stretcher's pre-roll), or when the voice ends without
    /// ever playing.
    pub(crate) fn take_started(&mut self) -> bool {
        let ready = !self.waiting && !self.starting() && !self.is_early();
        let due = !self.started_sent && (ready || self.finished);
        self.started_sent |= due;
        due
    }

    /// Whether what it plays is over and only its effects' tail is left.
    pub(crate) fn is_tail(&self) -> bool {
        self.source_ended && !self.finished
    }

    /// Whether [`crate::Event::SourceEnded`] is still to be sent.
    pub(crate) fn owes_source_end(&self) -> bool {
        self.source_ended && !self.source_end_sent
    }

    pub(crate) fn source_end_told(&mut self) {
        self.source_end_sent = true;
    }

    /// Ends the voice at once, for a new one to take its place.
    pub(crate) fn give_way(&mut self) {
        self.gave_way = true;
        self.stop();
    }

    /// Lets an effect be looked at (see [`Chain::set_tap`]); gives back what is to be freed.
    pub(crate) fn set_tap(&mut self, effect: EffectId, tap: Option<Box<Tap>>) -> Option<Box<Tap>> {
        match &mut self.chain {
            Some(chain) => chain.set_tap(effect, tap),
            None => tap,
        }
    }

    /// Takes another chain, which takes over from the one before over `frames`; gives back what is to be freed.
    pub(crate) fn set_effects(&mut self, mut chain: Box<Chain>, frames: u32) -> Option<Box<Chain>> {
        let frames = self.now_if_unheard(frames);
        chain.take_over(self.chain.as_deref_mut(), frames);
        self.chain.replace(chain)
    }

    pub(crate) fn change_effect(&mut self, effect: EffectId, mut change: EffectChange) {
        if let EffectChange::Set { frames, fade, .. } = &mut change {
            // (Nothing takes its time while it is paused.)
            *fade &= !self.silent();
            *frames = if *fade { self.now_if_paused(*frames) } else { self.now_if_unheard(*frames) };
        }
        if let Some(chain) = &mut self.chain {
            chain.change(effect, change);
        }
    }

    /// See [`crate::Event::EffectFrozen`]. Each counts as told once the iterator gives it.
    pub(crate) fn take_frozen_effects(&mut self) -> impl Iterator<Item = (EffectId, EffectPart, f32)> {
        self.chain.as_mut().into_iter().flat_map(|chain| chain.take_frozen())
    }

    /// Effect and dB (see [`crate::Event::Reduction`]). Each counts as reported once the iterator gives it.
    pub(crate) fn take_reductions(&mut self) -> impl Iterator<Item = (EffectId, f32)> {
        self.chain.as_mut().into_iter().flat_map(|chain| chain.take_reductions())
    }

    /// None of `frames` while nothing is heard of its effects, so there is nothing to blend from.
    fn now_if_unheard(&self, frames: u32) -> u32 {
        if self.clock == 0 || self.silent() { 0 } else { frames }
    }

    /// Waits for the chunk at the position while `wait_left` lasts; true
    /// while it still does. Paused, the wait stands still too.
    fn wait_for_data(&mut self, frames: usize) -> bool {
        if !self.waiting {
            return false;
        }
        // Nothing was heard yet: a stop or fade to a stop ends it at once.
        if self.ends_unheard() {
            self.finished = true;
            return true;
        }
        if self.buffer.is_ready_at(self.feed.head.pos) || self.wait_left == 0 {
            self.waiting = false;
            return false;
        }
        if !self.paused {
            // (Not before it is to begin.)
            let early = usize::try_from(self.begins_in).unwrap_or(usize::MAX);
            self.wait_left = self.wait_left.saturating_sub(frames.saturating_sub(early));
        }
        true
    }

    /// The loop playback is inside and the pass through it, also on the
    /// last pass (released or out of repeats); `None` between loops.
    pub(crate) fn loop_pass(&self) -> Option<LoopPass> {
        self.heard_now().map_or_else(|| self.feed.loop_pass(&self.loops), |h| h.pass)
    }

    /// In the silence between two passes: file frames until the next starts.
    pub(crate) fn loop_gap(&self) -> Option<usize> {
        self.heard_now().map_or_else(|| self.feed.loop_gap(), |h| h.gap)
    }

    /// How far the time that runs on through loops is ahead of the position heard, file frames (see
    /// [`VoiceParams::repeated`]).
    pub(crate) fn repeated(&self) -> i64 {
        self.heard_now().map_or_else(|| self.feed.repeated(&self.loops), |heard| heard.repeated)
    }

    /// What its timecode is at after a block of which it has played `played` frames, `now` being the frame of the output
    /// after those; `None` if it has none to send: before its first frame, and once only a tail is left.
    pub(crate) fn pulse(&self, played: usize, now: u64) -> Option<Pulse> {
        let timecode = self.timecode.as_ref().filter(|_| self.clock > 0 && !self.source_ended)?;
        if self.finished && played == 0 {
            return None;
        }
        let gap = self.loop_gap().is_some();
        timecode.pulse(self.buffer.sample_rate(), played, now, || {
            (self.position(), self.repeated(), self.read_rate(), gap)
        })
    }

    /// True while playback is inside a loop that will still jump back.
    pub(crate) fn is_looping(&self) -> bool {
        self.feed.head.is_looping(&self.loops)
    }

    /// A fade on a paused voice would never be heard: with `stop` it ends
    /// at once, otherwise the target is set at once.
    pub(crate) fn ramp(&mut self, gain: f32, frames: u32, curve: Curve, stop: bool) {
        let frames = self.now_if_paused(frames);
        // A fade of 0 s to a stop is a stop, with its short blend.
        if stop && frames == 0 {
            self.stop();
            return;
        }
        self.gain.start(sane_gain(gain), frames, curve);
        self.envelope_held = false;
        (self.stop_after_ramp, self.starts_fading) = (stop, false);
    }

    /// It is to end though nothing of it was heard yet.
    fn ends_unheard(&self) -> bool {
        self.stopping || (self.stop_after_ramp && !self.starts_fading)
    }

    /// Frames until it ends by a fade-out or stop already under way, if that is within `frames`.
    pub(crate) fn ends_within(&self, frames: u32) -> Option<u32> {
        let left = if self.stopping {
            self.hold.left()
        } else if self.stop_after_ramp && !self.envelope_held && !self.paused {
            self.gain.left()
        } else {
            return None;
        };
        (left <= frames).then_some(left)
    }

    /// The envelope from `ramp` on, as it is (see [`crate::Controller::set_envelope`]).
    pub(crate) fn set_envelope(&mut self, ramp: Ramp, stop: bool) {
        self.gain = ramp;
        self.envelope_held = false;
        (self.stop_after_ramp, self.starts_fading) = (stop, !ramp.is_done());
    }

    pub(crate) fn set_trim(&mut self, gain: f32, frames: u32) {
        self.trim.start(sane_gain(gain), self.now_if_paused(frames), Curve::LINEAR);
    }

    /// Moves the gains for the busses that are not on their way to those of `sends` already; a voice straight to the
    /// device stays there.
    pub(crate) fn set_sends(&mut self, sends: Sends, frames: u32) {
        let frames = self.now_if_paused(frames);
        if let Out::Busses(ramps) = &mut self.out {
            ramps.set(sends, frames);
        }
    }

    /// Moves the gain for the bus in `slot` alone.
    pub(crate) fn move_send(&mut self, slot: usize, gain: f32, frames: u32, curve: Curve) {
        let frames = self.now_if_paused(frames);
        if let Out::Busses(ramps) = &mut self.out {
            ramps.move_to(slot, gain, frames, curve);
        }
    }

    /// The gain for the bus in `slot` from `ramp` on, as it is (see [`crate::Controller::set_send_ramp`]).
    pub(crate) fn set_send_ramp(&mut self, slot: usize, ramp: Ramp) {
        if let Out::Busses(ramps) = &mut self.out {
            ramps.put(slot, ramp);
        }
    }

    pub(crate) fn set_pan(&mut self, pan: f32, frames: u32, curve: Curve) {
        self.pan.start(sane_pan(pan), self.now_if_paused(frames), plain_curve(curve));
        self.pan_held = false;
    }

    pub(crate) fn set_duck(&mut self, gain: f32, frames: u32, curve: Curve) {
        self.duck.start(sane_gain(gain), self.now_if_paused(frames), curve);
    }

    /// Changes the duck slots it feeds and obeys. Nothing to blend from in a voice not heard yet.
    pub(crate) fn set_links(&mut self, feeds: u64, obeys: u64, frames: u32, ducks: &Ducks) {
        let frames = if self.clock == 0 { 0 } else { self.now_if_paused(frames) };
        self.links.set(feeds, obeys, frames, ducks);
    }

    /// Moves rate and pitch over `frames`. A pitch apart from the rate needs
    /// a stretcher from `pool`; the move then starts once the voice is heard
    /// through it, on a paused voice at once (see [`Voice::take_over_speed`]).
    /// Without one left, rate and pitch move together. A live input has neither.
    pub(crate) fn set_speed(
        &mut self,
        rate: f32,
        pitch: f32,
        frames: u32,
        curve: Curve,
        pool: &mut Vec<StretchUnit>,
    ) {
        if self.live.is_some() || self.source_ended {
            return;
        }
        let mut m = SpeedMove {
            rate: sane_rate(rate),
            pitch: sane_rate(pitch),
            frames: if self.paused { 0 } else { frames },
            curve: plain_curve(curve),
        };
        self.speed_held = false;
        if self.switch.is_some() {
            self.pending = Some(m);
            return;
        }
        if self.path != Path::Stretched && m.pitch != m.rate {
            if let Some(unit) = pool.pop() {
                self.begin_switch(unit, false, true);
                self.pending = Some(m);
                return;
            }
            self.no_stretcher = true;
            m.pitch = m.rate;
        }
        if self.path == Path::Direct && (m.rate != 1.0 || self.rate.value() != 1.0) {
            self.resample();
        }
        self.outdated = self.path == Path::Stretched && self.paused;
        self.start_speed(m);
    }

    /// Reads the file by `share` faster than at the voice's rate, gliding there over `frames`; everything that goes by
    /// the rate goes on by the rate alone. A voice played directly goes over to the varispeed interpolation, where it
    /// stays: once the correction is over, every frame comes out unchanged there too (see [`Voice::settle`]).
    pub(crate) fn set_correction(&mut self, share: f32, frames: u32) {
        if self.live.is_some() || self.source_ended {
            return;
        }
        let share = if share.is_nan() { 0.0 } else { share.clamp(-MAX_CORRECTION, MAX_CORRECTION) };
        let unheard = self.clock == 0 || self.silent();
        self.settling = false;
        let now = self.correction.value();
        if share == 0.0 && now != 0.0 && self.path == Path::Resampled && self.is_at_own_speed() {
            if unheard {
                self.correction = Ramp::constant(0.0);
                self.feed.resampler.settle(1.0);
            } else {
                self.settling = true;
                self.correction.start(SETTLED.copysign(now), frames, Curve::LINEAR);
            }
            return;
        }
        if share != 0.0 && self.path == Path::Direct {
            self.resample();
        }
        self.correction.start(share, if unheard { 0 } else { frames }, Curve::LINEAR);
    }

    /// At a rate of exactly 1, which nothing moves.
    fn is_at_own_speed(&self) -> bool {
        self.rate.value() == 1.0 && self.rate.target() == 1.0 && self.switch.is_none()
    }

    /// The end of a correction: once the position comes past a whole frame it is that frame, and from then on every
    /// frame is heard as it is in the file.
    #[inline]
    fn settle(&mut self) {
        if !self.is_at_own_speed() {
            self.settling = false;
            self.correction.start(0.0, self.switch_frames, Curve::LINEAR);
        } else if self.correction.is_done() && self.feed.resampler.settle(f64::from(SETTLED)) {
            self.settling = false;
            self.correction = Ramp::constant(0.0);
        }
    }

    /// File frames read per output frame.
    #[inline]
    fn read_rate(&self) -> f64 {
        self.rate.value() as f64 * (1.0 + self.correction.value() as f64)
    }

    /// Plays on `by` file frames from where it is, crossfading, with all else as it was (see [`Head::shift`]). Not while
    /// the voice is starting, stands or ends.
    pub(crate) fn shift(&mut self, by: i64, crossfade: u32) {
        let starts = self.clock == 0 || self.waiting || self.switch.is_some();
        let ends = self.source_ended || self.finished || self.stopping || self.end_heard_at.is_some();
        if starts || ends || self.paused || self.live.is_some() || self.feed.resampler.is_ending() {
            return;
        }
        self.feed.head.shift(&self.loops, by, crossfade, &self.buffer);
    }

    fn start_speed(&mut self, m: SpeedMove) {
        self.rate.start(m.rate, m.frames, m.curve);
        self.pitch.start(m.pitch, m.frames, m.curve);
    }

    /// Holds the move of rate and pitch where it is, or lets it go on.
    pub(crate) fn hold_speed(&mut self, held: bool) {
        self.speed_held = held;
    }

    /// Holds the envelope (a running fade) where it is, or lets it go on.
    pub(crate) fn hold_envelope(&mut self, held: bool) {
        self.envelope_held = held;
    }

    /// Holds the pan move where it is, or lets it go on.
    pub(crate) fn hold_pan(&mut self, held: bool) {
        self.pan_held = held;
    }

    /// Holds the move of the send in `slot` where it is, or lets it go on.
    pub(crate) fn hold_send(&mut self, slot: usize, held: bool) {
        if let Out::Busses(ramps) = &mut self.out {
            ramps.hold(slot, held);
        }
    }

    /// Ends a running fade where it is, also one to a stop (the fade-in and
    /// end fade go on: they are the file's).
    pub(crate) fn freeze_envelope(&mut self) -> bool {
        self.gain.freeze();
        (self.envelope_held, self.stop_after_ramp) = (false, false);
        true
    }

    /// Ends the pan move where it is.
    pub(crate) fn freeze_pan(&mut self) -> bool {
        self.pan.freeze();
        self.pan_held = false;
        true
    }

    /// Ends the move of the send in `slot` where it is; false if the voice has no such send to move.
    pub(crate) fn freeze_send(&mut self, slot: usize) -> bool {
        match &mut self.out {
            Out::Busses(ramps) => ramps.freeze(slot),
            Out::Direct(_) => false,
        }
    }

    /// Ends the move of rate and pitch where it is; one still waiting for the
    /// stretcher does not begin.
    pub(crate) fn freeze_speed(&mut self) -> bool {
        self.pending = None;
        self.rate.freeze();
        self.pitch.freeze();
        self.speed_held = false;
        true
    }

    /// Blends out over `frames`, then stands still: position, loops, fades,
    /// trim and pan keep their state until [`Voice::resume`].
    pub(crate) fn pause(&mut self, frames: u32) {
        if self.stopping {
            return;
        }
        self.paused = true;
        self.hold.start(0.0, if self.is_early() { 0 } else { frames }, Curve::LINEAR);
    }

    /// Plays on where the pause stopped, blending in from the current pause
    /// level (a resume during the pause blend turns it around).
    pub(crate) fn resume(&mut self, frames: u32) {
        if self.stopping {
            return;
        }
        if self.silent()
            && let Some(chain) = &mut self.chain
        {
            chain.begin(frames);
        }
        (self.paused, self.outdated) = (false, false);
        self.hold.start(1.0, if self.is_early() { 0 } else { frames }, Curve::LINEAR);
    }

    /// Ends the voice after a short blend (`stop_frames`), so a hard stop
    /// does not click; a paused voice is silent already and ends at once
    /// (during the pause blend, the stop blend takes it down from where it is).
    pub(crate) fn stop(&mut self) {
        if self.silent() || self.stop_frames == 0 || self.starting() || self.is_early() {
            self.finished = true;
            self.stopping = true;
        } else if !self.stopping {
            self.stopping = true;
            self.hold.start(0.0, self.stop_frames, Curve::LINEAR);
        }
    }

    /// Output frames left until the end is heard, at the rate of now (without a correction, so that what goes by it comes
    /// at the same place in the file); `None`
    /// while a loop that still repeats lies ahead (of what is read, which is
    /// ahead of what is heard).
    fn remaining(&self) -> Option<usize> {
        let file = self.feed.left(&self.loops)?;
        let rate = self.rate.value() as f64;
        let output = (file as f64 / rate).round();
        Some(match (self.path, &self.stretch) {
            (Path::Direct, _) => file,
            (Path::Stretched, Some(unit)) => {
                let end = self.end_heard_at.unwrap_or_else(|| {
                    // From when the stretcher's next block is heard on.
                    let latency = unit.latency(rate / self.base_rate) as i64;
                    self.origin + self.produced + latency + output as i64
                });
                usize::try_from(end - self.clock).unwrap_or(0)
            }
            _ => output as usize,
        })
    }

    /// True once when the voice is within `notify_before_end` of its end on
    /// the last pass, or ends by itself before that; never while paused or
    /// after a stop. Checked once per block.
    pub(crate) fn take_near_end(&mut self) -> bool {
        let Some(lead) = self.notify_before_end else { return false };
        let unheard = self.starting() || self.is_early();
        if self.near_end_sent || self.stopping || self.stop_after_ramp || self.paused || unheard {
            return false;
        }
        let due = self.finished || self.source_ended || self.remaining().is_some_and(|left| left <= lead);
        self.near_end_sent = due;
        due
    }

    /// Released loops left (as heard) since the last call, and whether the
    /// last of them was the last one released (or the voice stops there).
    pub(crate) fn take_loop_exits(&mut self) -> (u32, bool) {
        let taken = (self.ready, self.ready_last);
        self.ready = 0;
        taken
    }

    /// Passes on exits the heard head made (direct and resampled playback
    /// hear them at once).
    fn collect_exits(&mut self, head: Head) {
        if head.loops.exit_total > self.delivered {
            self.ready += (head.loops.exit_total - self.delivered) as u32;
            self.ready_last = head.loops.exit_last;
            self.delivered = head.loops.exit_total;
        }
    }

    /// Passes on the stretched feed's exits whose time has come.
    fn deliver_pending(&mut self) {
        self.deliver_pending_until(self.clock);
    }

    /// Passes on the stretched feed's exits heard by output frame `until`.
    fn deliver_pending_until(&mut self, until: i64) {
        let Some(unit) = self.stretch.as_mut() else { return };
        let mut stop = false;
        while let Some(p) = unit.pending.first().copied().filter(|p| p.at <= until) {
            unit.pending.remove(0);
            if p.total > self.delivered {
                self.ready += (p.total - self.delivered) as u32;
                self.ready_last = p.last;
                self.delivered = p.total;
            }
            stop |= p.stop;
        }
        if stop {
            self.stop();
        }
    }

    /// With `all`, every loop after the one left is released as well; with
    /// `stop` the voice ends at the exit (after the stop blend).
    pub(crate) fn exit_loop(&mut self, exit: LoopExit, all: bool, stop: bool) {
        if self.source_ended {
            return;
        }
        self.feed.head.exit_loop(&self.loops, &self.marks, exit, all, stop);
        self.restart_switch();
    }

    /// Takes exits back: the loops from index `from` on hold again, as far as they were not left yet.
    pub(crate) fn hold_loops(&mut self, from: usize) {
        if !self.source_ended {
            let reads = self.reads();
            self.feed.head.hold_loops(from);
            if let Some(track) = &mut self.triggers {
                track.recall(reads);
                track.hold(&self.feed.head, &self.loops);
            }
            self.restart_switch();
        }
    }

    /// Moves playback to `to` (rehearsal jumps, position cues). Loops
    /// before it count as passed; with `rearm`, those from it on hold again
    /// even if released before. The fade-in and end fade are heard as they
    /// are at `to`. Too late once only the tail of the effects is left.
    pub(crate) fn seek(&mut self, to: usize, crossfade: u32, rearm: bool) {
        if self.source_ended {
            return;
        }
        let to = to.min(self.feed.head.loops.end);
        // A paused voice, or one not heard yet, has nothing to crossfade from.
        let unheard = self.waiting || self.starting() || self.is_early();
        let crossfade = if unheard { 0 } else { self.now_if_paused(crossfade) };
        // Nothing is heard: what was computed ahead from the old position
        // (the lookahead, the stretcher's content) is dropped, so the voice
        // stands at `to` now and plays on from there.
        let silent = self.silent() || self.is_early();
        let reads = self.reads();
        self.feed.head.seek(&self.loops, to, crossfade, rearm, &self.buffer, self.wait_frames);
        if let Some(track) = &mut self.triggers {
            track.recall(reads);
            if silent {
                track.drop_unheard(self.clock);
            }
            track.seek(&self.feed.head, &self.loops, to);
        }
        if crossfade == 0 {
            self.blended = 1.0;
        }
        if silent {
            self.feed.resampler.restart();
            // The old place does not ring into the new one.
            if let Some(chain) = &mut self.chain {
                chain.clear();
            }
        } else {
            // The head may deliver again after its end.
            self.feed.resampler.resume_delivery();
        }
        self.restart_switch();
        if self.path == Path::Stretched && self.switch.is_none() {
            self.end_heard_at = None;
            // (A pre-roll from silence would end a fade to a stop at once.)
            if silent && !self.stop_after_ramp {
                // Exits made before the seek but not heard yet: better early than never.
                self.deliver_pending_until(i64::MAX);
                if let Some(unit) = self.stretch.take() {
                    self.begin_switch(unit, true, false);
                }
            }
        }
    }

    /// Level of the end blend with `left` output frames to the end (`None`
    /// while a loop that still repeats lies ahead). It follows the position;
    /// after a seek back it comes up as fast as it goes down.
    #[inline]
    fn end_blend(&mut self, left: Option<usize>) -> f32 {
        let looped = std::mem::replace(&mut self.looped, left.is_none());
        let whole = self.end_blend as usize;
        let wanted = match left {
            Some(left) if left < whole => {
                if looped {
                    self.blend_from = left;
                }
                if left < self.blend_from { left as f32 / self.blend_from as f32 } else { 1.0 }
            }
            _ => {
                self.blend_from = whole;
                1.0
            }
        };
        if wanted > self.blended {
            self.blended = wanted.min(self.blended + 1.0 / self.end_blend.max(1) as f32);
        } else {
            self.blended = wanted;
        }
        self.blended
    }

    /// Computes the stretcher's next block from `feed` (the switch's while
    /// it runs), noting the heard position and the exits it passes.
    fn produce(&mut self, table: &[f32], switching: bool) {
        let rate = self.read_rate();
        let (base, origin, produced) = (self.base_rate, self.origin, self.produced);
        let pitch = self.pitch.value() as f64 / base;
        let (Some(unit), feed) = (
            self.stretch.as_mut(),
            match (switching, self.switch.as_mut()) {
                (true, Some(sw)) => &mut sw.feed,
                _ => &mut self.feed,
            },
        ) else {
            return;
        };
        let stretch_rate = rate / base;
        unit.carry += BLOCK as f64 * stretch_rate;
        let take = (unit.carry as usize).min(unit.input_frames());
        unit.carry -= take as f64;
        let band = Band::of(base);
        let from = Heard {
            pos: feed.position(),
            pass: feed.loop_pass(&self.loops),
            gap: feed.loop_gap(),
            section: feed.head.section(),
            seeks: feed.seeks(),
            repeated: feed.repeated(&self.loops),
        };
        let (behind, step) = if feed.resampled { (feed.resampler.behind(), base) } else { (0.0, 1.0) };
        let first = (feed.resampler.pushed() + unit.fed) as f64 - behind;
        if !feed.resampled {
            unit.fed += take;
        }
        let mut ended = None;
        for i in 0..take {
            let (l, r) = match feed.pull(&self.buffer, &self.loops, table, base, &band) {
                Some(frame) => frame,
                None => {
                    ended = ended.or(Some(i));
                    (0.0, 0.0)
                }
            };
            unit.input[i * CHANNELS] = sane_sample(l);
            unit.input[i * CHANNELS + 1] = sane_sample(r);
        }
        unit.stretcher.set_pitch(pitch as f32);
        let (input, output) = (&unit.input[..take * CHANNELS], &mut unit.output);
        unit.stretcher.process(input, output);
        unit.used = 0;
        let heard_at = origin + produced + unit.latency(stretch_rate) as i64;
        unit.note(heard_at, from);
        if let Some(track) = &mut self.triggers {
            track.fed(first, step, take, heard_at, BLOCK);
        }
        let mut overflow = None;
        if feed.head.loops.exit_total > unit.queued || feed.head.loops.stop_request {
            overflow = unit.queue(Pending {
                at: heard_at,
                total: feed.head.loops.exit_total,
                last: feed.head.loops.exit_last,
                stop: feed.head.loops.stop_request,
            });
            unit.queued = feed.head.loops.exit_total;
            feed.head.loops.stop_request = false;
        }
        if let Some(p) = overflow {
            // Better early than never.
            self.ready += p.total.saturating_sub(self.delivered) as u32;
            self.ready_last = p.last;
            self.delivered = self.delivered.max(p.total);
            if p.stop {
                self.stop();
            }
        }
        if let Some(i) = ended
            && self.end_heard_at.is_none()
        {
            self.end_heard_at = Some(heard_at + (i * BLOCK / take) as i64);
        }
        self.produced += BLOCK as i64;
    }

    /// Pre-rolls the stretcher by up to `budget` output frames.
    fn prime(&mut self, table: &[f32], mut budget: usize) {
        while let Some(behind) = self.switch.as_ref().map(|sw| sw.behind)
            && behind > 0
            && budget > 0
        {
            self.produce(table, true);
            let discard = behind.min(BLOCK as i64);
            if let Some(unit) = self.stretch.as_mut() {
                unit.used = discard as usize;
            }
            if let Some(sw) = self.switch.as_mut() {
                sw.behind -= discard;
            }
            budget = budget.saturating_sub(BLOCK);
        }
        if let Some(sw) = self.switch.as_mut()
            && sw.behind <= 0
            && sw.fade_left.is_none()
        {
            sw.fade_left = Some(if sw.from_silence { 0 } else { self.switch_frames });
        }
        self.finish_switch();
    }

    /// Hands over to the stretcher once the blend is done.
    fn finish_switch(&mut self) {
        if let Some(sw) = &self.switch
            && sw.fade_left == Some(0)
        {
            self.feed = sw.feed;
            self.switch = None;
            self.path = Path::Stretched;
            // The feed is ahead now: report what is heard (also while paused).
            if let Some(unit) = self.stretch.as_mut() {
                self.heard = unit.heard_at(self.clock).or(self.heard);
            }
            if std::mem::take(&mut self.settling) {
                self.correction.start(0.0, self.switch_frames, Curve::LINEAR);
            }
            if let Some(m) = self.pending.take() {
                self.start_speed(m);
            }
        }
    }

    /// The stretcher's next output frame.
    #[inline]
    fn stretched_frame(&mut self, table: &[f32], switching: bool) -> (f32, f32) {
        if self.stretch.as_ref().is_some_and(|u| u.used >= BLOCK) {
            self.produce(table, switching);
        }
        let Some(unit) = self.stretch.as_mut() else { return (0.0, 0.0) };
        let i = unit.used * CHANNELS;
        unit.used += 1;
        (unit.output[i], unit.output[i + 1])
    }

    /// What comes once per callback, before its blocks: `frames` is the length of the whole callback, so waiting and
    /// pre-rolling do not depend on the blocks it is rendered in.
    pub(crate) fn begin(&mut self, frames: usize, ctx: &Context) {
        (self.playing, self.played) = (false, 0);
        self.begins_in = self.begin_at.saturating_sub(ctx.now);
        if let Some(track) = self.triggers.as_mut().filter(|_| !self.finished) {
            // (A frame that never comes must not overflow.)
            let begins = i64::try_from(ctx.now.saturating_add(self.begins_in)).unwrap_or(i64::MAX);
            track.origin = begins.min(i64::MAX / 4) - self.clock;
        }
        let (end_blend, rate) = (self.end_blend, self.rate.value().max(self.rate.target()));
        for feed in [Some(&mut self.feed), self.switch.as_mut().map(|sw| &mut sw.feed)].into_iter().flatten()
        {
            feed.head.limit(self.buffer.frames());
            feed.head.blend_end(end_blend, rate);
            feed.head.follow_data(&self.buffer);
        }
        if self.source_ended {
            // (Also paused, where nothing would run it out.)
            self.finished |= !self.chain.as_ref().is_some_and(|chain| chain.rings());
            self.playing = !self.finished;
            return;
        }
        if self.wait_for_data(frames) {
            // The reader loads what it waits for (a seek may have moved that).
            self.report_position();
            return;
        }
        self.take_over_speed();
        self.note_triggers(frames, ctx);
        if self.starting() {
            if self.ends_unheard() {
                self.finished = true;
                return;
            }
            self.prime(ctx.table, frames * ctx.prime_ratio as usize);
            if self.starting() {
                return;
            }
        }
        if self.is_early() {
            if self.ends_unheard() {
                self.finished = true;
                return;
            }
            if self.begins_in >= frames as u64 {
                // (A seek may have moved where.)
                self.report_position();
                return;
            }
        }
        self.playing = true;
    }

    /// Frames its head has read so far, or more: of two places the later one has the higher count.
    fn reads(&self) -> usize {
        // (A switch reads ahead on its own until it is done.)
        let stretched =
            self.stretch.as_ref().filter(|_| self.path == Path::Stretched && self.switch.is_none());
        self.feed.resampler.pushed() + stretched.map_or(0, |unit| unit.fed)
    }

    /// Notes the triggers it comes to, at least as far as its head reads in this callback of `frames` and as they are to
    /// be told by now.
    fn note_triggers(&mut self, frames: usize, ctx: &Context) {
        let reads = self.reads();
        let Some(track) = self.triggers.as_mut().filter(|_| !self.finished) else { return };
        track.until = ctx.triggers_until as i64;
        let unit = self.stretch.as_ref();
        let base = self.base_rate;
        let latency = |speed: f64| unit.map_or(0, |unit| unit.latency(speed / base));
        let mut pace = Pace {
            rate: self.rate,
            held: self.speed_held,
            correction: self.correction,
            place: 0.0,
            frames: 0,
        };
        let fastest = self.pending.map_or(0.0, |m| m.rate).max(self.rate.value()).max(self.rate.target());
        let fastest = f64::from(fastest * (1.0 + MAX_CORRECTION));
        // A switch ends with the head ahead by the stretcher's latency.
        let read_ahead = if self.switch.is_some() { latency(pace.speed()) } else { 0 };
        let read = ((frames + 2 * BLOCK + read_ahead) as f64 * fastest) as usize + 2 * HALF_MAX + 2;
        let told = ctx.triggers_until.saturating_sub(ctx.now + self.begins_in) as f64 * fastest;
        let most = read.max(told as usize + 1);
        // What the resampler has of the file, and the stretcher of its next block, comes before what the head reads next.
        let behind = if self.feed.resampled { self.feed.resampler.behind() } else { 0.0 };
        let stretched = unit.filter(|_| self.path == Path::Stretched && self.switch.is_none());
        let clock = self.clock;
        let next_block = self.origin + self.produced;
        let again = (clock, stretched.is_none());
        track.look_ahead(self.feed.head, &self.loops, reads, most, again, |ahead| {
            let ahead = behind + ahead as f64;
            match stretched {
                None => clock + pace.until(ahead),
                Some(unit) => {
                    let read = pace.until(ahead - unit.carry * base);
                    next_block + read + latency(pace.speed()) as i64
                }
            }
        });
    }

    /// Tells the triggers heard soon. Not while it stands, where those of the pause's blend wait for the resume, nor once
    /// it goes to a stop, where they are passed over.
    pub(crate) fn tell_triggers(&mut self, given_out: u64, events: &mut Producer<Event>) {
        let waits = self.paused || self.waiting || self.starting();
        let ends = self.stopping || self.stop_after_ramp;
        let Some(track) = &mut self.triggers else { return };
        if ends {
            track.pass_over(self.clock);
        } else if !waits {
            track.tell(self.id, given_out, events);
        }
    }

    /// Whether it came to its end with triggers still to be told, more than a callback tells.
    pub(crate) fn owes_triggers(&self) -> bool {
        let ends = self.stopping || self.stop_after_ramp;
        !ends && self.triggers.as_ref().is_some_and(|track| track.owes(self.clock))
    }

    /// How far it has told its triggers.
    pub(crate) fn triggers_told(&self) -> Option<TriggerCursor> {
        self.triggers.as_ref().map(|track| track.told)
    }

    /// Renders the next block into `out`, the voice's level at each frame (see [`Voice::mix`]) into `levels`. Gives
    /// how many frames it played, from the first on; what lies behind them in both is left as it was. `links` counts
    /// only for a voice with duck slots: it holds their gain at each frame and takes what they hear. `input` is this block
    /// of the input slot a live voice plays, `None` while that is silent.
    pub(crate) fn render(
        &mut self,
        out: &mut [Frame],
        levels: &mut [f32],
        links: &mut [Link],
        input: Option<&[Frame]>,
        ctx: &Context,
    ) -> usize {
        if !self.playing {
            return 0;
        }
        let frames = if self.chain.is_some() {
            self.render_chained(out, levels, links, input, ctx)
        } else {
            self.render_source::<false>(out, levels, links, input, ctx)
        };
        self.played += frames as i64;
        frames
    }

    /// What the voice plays, at its level; with effects (`CHAINED`) as it is, for them to take (see
    /// [`Voice::render_chained`]).
    fn render_source<const CHAINED: bool>(
        &mut self,
        out: &mut [Frame],
        levels: &mut [f32],
        links: &mut [Link],
        input: Option<&[Frame]>,
        ctx: &Context,
    ) -> usize {
        match self.path {
            _ if self.live.is_some() => self.render_live::<CHAINED>(out, levels, links, input),
            Path::Direct if self.switch.is_none() => self.render_direct::<CHAINED>(out, levels, links),
            _ => self.render_through::<CHAINED>(out, levels, links, ctx),
        }
    }

    /// A block with effects: first the source, no further than it is heard, then the effects, then the level. What the
    /// source leaves of the block once it is over is silence, for the tail.
    fn render_chained(
        &mut self,
        out: &mut [Frame],
        levels: &mut [f32],
        links: &mut [Link],
        input: Option<&[Frame]>,
        ctx: &Context,
    ) -> usize {
        self.reading = Reading { limit: self.audible(out.len()), stop_at: None };
        let read =
            if self.source_ended { 0 } else { self.render_source::<true>(out, levels, links, input, ctx) };
        let mut frames = read;
        if self.source_ended {
            frames = self.reading.limit.clamp(read, out.len());
            self.clock += (frames - read) as i64;
            if !self.speed_held {
                self.rate.skip((frames - read) as u64);
                self.pitch.skip((frames - read) as u64);
            }
        }
        let block = out.len();
        let out = &mut out[..frames];
        for frame in &mut out[..read] {
            *frame = frame.map(sane_sample);
        }
        out[read..].fill([0.0; 2]);
        if let Some(chain) = &mut self.chain {
            chain.run_source(out, read, ctx.keys);
            chain.attend(block - frames, ctx.keys.from(frames));
        }
        let mut played = 0;
        for ((frame, level), link) in out.iter_mut().zip(levels).zip(links) {
            if self.finished {
                break;
            }
            if self.reading.stop_at == Some(played) {
                self.stop();
            }
            let [l, r] = *frame;
            (*frame, *level) = self.mix(l, r, link);
            played += 1;
        }
        if self.source_ended && !self.chain.as_ref().is_some_and(|chain| chain.rings()) {
            self.finished = true;
        }
        played
    }

    /// How many of the next `frames` are heard before a pause, a stop or a fade to one is done, as [`Voice::mix`] will
    /// find.
    fn audible(&self, frames: usize) -> usize {
        let mut left = u32::try_from(frames).unwrap_or(u32::MAX);
        if self.paused {
            left = left.min(self.hold.left());
        }
        if self.stopping {
            left = left.min(self.hold.left().max(1));
        }
        if self.stop_after_ramp && (self.gain.is_done() || !self.envelope_held) {
            left = left.min(self.gain.left().max(1));
        }
        left as usize
    }

    /// Whether nothing is read after `played` frames of a block: the voice is over or silent, or with effects will be by
    /// then.
    #[inline]
    fn is_read_out<const CHAINED: bool>(&self, played: usize) -> bool {
        if CHAINED {
            self.source_ended || self.finished || played >= self.reading.limit
        } else {
            self.finished || self.silent()
        }
    }

    /// What it plays is over, and with it the voice, but for the tail of its effects.
    #[inline]
    fn end_source<const CHAINED: bool>(&mut self, played: usize) {
        if CHAINED {
            // (An exit to stop at just there.)
            self.stop_if_requested::<CHAINED>(played);
            self.source_ended = true;
            self.switch = None;
        } else {
            self.finished = true;
        }
    }

    /// The next frame of the source: at its level, or only counted if the effects come first.
    #[inline]
    fn take_frame<const CHAINED: bool>(
        &mut self,
        l: f32,
        r: f32,
        (frame, level, link): (&mut Frame, &mut f32, &mut Link),
    ) {
        if !self.speed_held {
            self.rate.tick();
            self.pitch.tick();
        }
        if !self.correction.is_done() {
            self.correction.tick();
        }
        if CHAINED {
            *frame = [l, r];
        } else {
            (*frame, *level) = self.mix(l, r, link);
        }
        self.clock += 1;
    }

    /// What comes once per callback of `frames`, after its blocks.
    pub(crate) fn end(&mut self, frames: usize, ctx: &Context) {
        if !self.playing {
            return;
        }
        if self.path != Path::Stretched {
            self.collect_exits(self.feed.head);
        } else if self.source_ended {
            self.deliver_pending_until(i64::MAX);
        }
        if let Some(sw) = self.switch.as_mut()
            && sw.fade_left.is_none()
        {
            sw.behind += self.played;
            self.prime(ctx.table, frames * ctx.prime_ratio as usize);
        }
        self.deliver_pending();
        self.report_position();
    }

    /// Tells a stream's reader where the voice is.
    fn report_position(&self) {
        if let Some(slot) = self.slot {
            self.buffer.report_position(slot, self.position());
        }
    }

    /// Stops the voice if its head has left a loop that ends it, `played` frames into the block. With effects this
    /// waits for the level, and the source is read as far as the blend goes.
    #[inline]
    fn stop_if_requested<const CHAINED: bool>(&mut self, played: usize) {
        if !std::mem::take(&mut self.feed.head.loops.stop_request) {
            return;
        }
        if !CHAINED {
            self.stop();
        } else if !self.stopping && self.reading.stop_at.is_none() {
            self.reading.stop_at = Some(played);
            // (In place of a pause that is blending, as `stop` does it.)
            self.reading.limit = played + self.stop_frames.max(1) as usize;
        }
    }

    /// Before the next frame straight from the head; false at its end, where the voice is finished.
    #[inline]
    fn prepare_direct<const CHAINED: bool>(&mut self, played: usize) -> bool {
        if !self.feed.head.prepare(&self.loops) {
            self.end_source::<CHAINED>(played);
            return false;
        }
        self.stop_if_requested::<CHAINED>(played);
        true
    }

    /// The next frame straight from the head, which the resampler gets as well, for a later switch.
    #[inline]
    fn read_direct(&mut self) -> (f32, f32) {
        let spot = self.feed.head.spot(&self.loops);
        let frame = self.feed.head.read(&self.buffer);
        self.feed.resampler.push(frame, spot);
        frame
    }

    /// Direct playback: per frame exactly what the engine did before rates
    /// existed (the bit-identical path), keeping the resampler's frames up
    /// to date for a later switch.
    fn render_direct<const CHAINED: bool>(
        &mut self,
        out: &mut [Frame],
        levels: &mut [f32],
        links: &mut [Link],
    ) -> usize {
        let mut played = 0;
        for ((frame, level), link) in out.iter_mut().zip(levels).zip(links) {
            if self.is_read_out::<CHAINED>(played) {
                break;
            }
            if !self.prepare_direct::<CHAINED>(played) {
                break;
            }
            let head = &self.feed.head;
            let left = (!head.loops.loop_ahead(&self.loops)).then(|| head.left(&self.loops));
            let blend = self.end_blend(left);
            let (l, r) = self.read_direct();
            self.take_frame::<CHAINED>(l * blend, r * blend, (frame, level, link));
            played += 1;
        }
        played
    }

    /// A live input: the block of its slot, from the first frame on, as every voice begins with a block and only ever
    /// leaves off within one. Only the time elapsed is counted, so nothing of the input is ever kept.
    fn render_live<const CHAINED: bool>(
        &mut self,
        out: &mut [Frame],
        levels: &mut [f32],
        links: &mut [Link],
        input: Option<&[Frame]>,
    ) -> usize {
        let mut played = 0;
        for ((frame, level), link) in out.iter_mut().zip(levels).zip(links) {
            if self.is_read_out::<CHAINED>(played) {
                break;
            }
            if !self.feed.head.prepare(&self.loops) {
                self.end_source::<CHAINED>(played);
                break;
            }
            let head = &mut self.feed.head;
            let left = head.left(&self.loops);
            let edge = head.pass();
            let edge = edge * self.end_blend(Some(left));
            let [l, r] = input.and_then(|input| input.get(played)).copied().unwrap_or_default();
            self.take_frame::<CHAINED>(l * edge, r * edge, (frame, level, link));
            played += 1;
        }
        played
    }

    /// Resampled or stretched playback, and the way over to the stretcher.
    fn render_through<const CHAINED: bool>(
        &mut self,
        out: &mut [Frame],
        levels: &mut [f32],
        links: &mut [Link],
        ctx: &Context,
    ) -> usize {
        let mut played = 0;
        for ((frame, level), link) in out.iter_mut().zip(levels).zip(links) {
            if self.is_read_out::<CHAINED>(played) {
                break;
            }
            let left = if self.end_blend > 0 { self.remaining() } else { None };
            let blend = self.end_blend(left);
            let (mut l, mut r) = match self.path {
                Path::Stretched => {
                    if self.end_heard_at.is_some_and(|at| self.clock >= at) {
                        self.end_source::<CHAINED>(played);
                        break;
                    }
                    let frame = self.stretched_frame(ctx.table, false);
                    if let Some(unit) = self.stretch.as_mut() {
                        self.heard = unit.heard_at(self.clock).or(self.heard);
                    }
                    frame
                }
                Path::Direct => {
                    // While switching.
                    if !self.prepare_direct::<CHAINED>(played) {
                        break;
                    }
                    self.read_direct()
                }
                Path::Resampled => {
                    if self.settling {
                        self.settle();
                    }
                    let (rate, band) = (self.read_rate(), Band::of(self.rate.value() as f64));
                    match self.feed.pull(&self.buffer, &self.loops, ctx.table, rate, &band) {
                        Some(frame) => {
                            self.stop_if_requested::<CHAINED>(played);
                            frame
                        }
                        None => {
                            self.end_source::<CHAINED>(played);
                            break;
                        }
                    }
                }
            };
            // The blend over to the stretcher, once it lines up.
            if let Some(left) = self.switch.as_ref().and_then(|sw| sw.fade_left)
                && left > 0
            {
                let (sl, sr) = self.stretched_frame(ctx.table, true);
                let w = 1.0 - left as f32 / self.switch_frames.max(1) as f32;
                l = l * (1.0 - w) + sl * w;
                r = r * (1.0 - w) + sr * w;
                if let Some(sw) = self.switch.as_mut() {
                    sw.fade_left = Some(left - 1);
                }
            }
            self.take_frame::<CHAINED>(l * blend, r * blend, (frame, level, link));
            played += 1;
            self.finish_switch();
        }
        played
    }

    /// The output stage: one frame at envelope, trim, duck, pause blend and
    /// pan, and the voice's level the sends are limited by: envelope and trim
    /// (and a duck that raises). What only lowers it is left out, so it lowers
    /// a send held back at the maximum by its full amount: so do the duck slots
    /// it obeys. Those it feeds hear it before pan and any duck.
    #[inline]
    fn mix(&mut self, l: f32, r: f32, link: &mut Link) -> (Frame, f32) {
        let envelope = if self.envelope_held { self.gain.value() } else { self.gain.tick() };
        let level = envelope * self.trim.tick();
        let own = self.duck.tick();
        let hold = self.hold.tick();
        let mut duck = own;
        if self.links.is_active() {
            link.key = [l * level * hold, r * level * hold];
            duck = ducked(own, self.links.next(link.gain));
        }
        let g = level * duck * hold;
        let pan = if self.pan_held { self.pan.value() } else { self.pan.tick() };
        let frame = [l * g * (1.0 - pan).clamp(0.0, 1.0), r * g * (1.0 + pan).clamp(0.0, 1.0)];
        if (self.stop_after_ramp && self.gain.is_done()) || (self.stopping && self.hold.is_done()) {
            self.finished = true;
        }
        (frame, level * own.max(1.0))
    }
}
