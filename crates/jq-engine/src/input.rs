//! Live inputs: slots that turn what a capture thread delivers into blocks at the engine's rate, for any number of
//! voices ([`crate::AudioBuffer::live`]).
//!
//! The way in is a queue of stereo frames ([`input_queue`]): its [`InputWriter`] belongs to the thread that captures,
//! its [`InputReader`] goes to a slot ([`crate::Controller::connect_input`]). A connected slot reads on whether or not
//! a voice uses it, so one that starts is live at once, and nothing that came before can ever be heard.
//!
//! **Fill.** The two sides run on clocks of their own and in chunks of their own. What counts is how much is left in
//! hand once a callback has been read, as that does not depend on the callback's length: it is kept at a target (the
//! *reserve* of [`InputSettings`] and what the slot itself needs) by reading slightly faster or slower ([`Clock`]).
//! While nothing drifts, an input at the engine's rate is not interpolated at all: every sample comes out as it is.
//!
//! **Gaps.** So much is always in hand that the slot can still blend to silence with the real signal when nothing more
//! comes ([`INPUT_BLEND`]). It then waits until the target is reached again, drops what is older, and blends back in.
//! The same way it drops back to the target after the output stood still, and changes over to another connection.
//!
//! The slots are made with the engine; nothing here allocates or frees on the audio thread. A connection given up
//! travels back to the control thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rtrb::{Consumer, Producer, RingBuffer};

use crate::bus::{BLOCK_FRAMES, Frame, peak_of};
use crate::ramp::{Curve, Ramp};
use crate::resample::{Band, Resampler};
use crate::voice::{sane_gain, sane_sample};

/// Input slots the engine has, from 0 on: as many stereo sources as a large desk has inputs, far beyond what a show
/// captures at once, and all of them together take only some 200 KB.
pub const MAX_INPUTS: usize = 32;

/// Blend of an input to silence and back where its signal has a gap. Short, as so much is always held in reserve.
pub(crate) const INPUT_BLEND: Duration = Duration::from_millis(2);

/// What is kept against late packets by [`InputSettings::new`].
const LATE: Duration = Duration::from_millis(3);

/// What the queue holds beyond its fill: a callback of the output, and what comes while that stands still for a moment.
const ROOM: Duration = Duration::from_millis(500);

/// How long an input has to deliver without a gap before it is reported as live again, and how long a new one may take
/// for its first frames before it is reported as dry.
const SETTLED: Duration = Duration::from_millis(500);

/// Ratios of the input's to the engine's rate that are played; what lies beyond is taken as the nearest.
const RATIOS: std::ops::RangeInclusive<f64> = 1.0 / 32.0..=8.0;

/// What the capture side knows of its signal. All in frames at `sample_rate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputSettings {
    /// Nominal rate of the frames delivered (8 to 192 kHz; the engine converts it).
    pub sample_rate: u32,
    /// How many frames usually come at once.
    pub packet: usize,
    /// How many frames are held in reserve on average, at least half a packet. What goes beyond a packet is what one
    /// may be late. More is safer, and later by as much.
    pub reserve: usize,
}

impl InputSettings {
    /// With the least reserve that is safe for a capture thread of high priority: 3 ms for late packets, and a whole
    /// packet. The fill swings by half of one around its average, but where the packets of both devices are as long,
    /// or multiples, the swing only shows once a packet begins to miss its callback: then all of it is missing at once.
    pub fn new(sample_rate: u32, packet: usize) -> Self {
        Self { sample_rate, packet, reserve: packet.saturating_add(frames_of(LATE, sample_rate) as usize) }
    }

    /// With values a slot can use.
    fn sane(self) -> Self {
        let sample_rate = self.sample_rate.max(1);
        // (No more than a second, or a mistaken value would reserve memory without end.)
        let packet = self.packet.clamp(1, sample_rate as usize);
        let reserve = self.reserve.clamp(packet.div_ceil(2), (sample_rate as usize).max(packet));
        Self { sample_rate, packet, reserve }
    }
}

fn frames_of(d: Duration, sample_rate: u32) -> f64 {
    (d.as_secs_f64() * f64::from(sample_rate)).round()
}

/// Makes the two ends of a new connection (control thread: allocates).
pub fn input_queue(settings: InputSettings) -> (InputWriter, InputReader) {
    let settings = settings.sane();
    let room = frames_of(ROOM, settings.sample_rate) as usize + settings.reserve + 4 * settings.packet;
    let (producer, consumer) = RingBuffer::new(room);
    let lost = Arc::new(AtomicU64::new(0));
    (
        InputWriter { frames: producer, lost: lost.clone() },
        InputReader { frames: consumer, lost, seen: 0, settings },
    )
}

/// The capture thread's end of a connection. Nothing in it blocks, allocates or takes a lock, so a device's audio
/// callback can use it.
#[derive(Debug)]
pub struct InputWriter {
    frames: Producer<Frame>,
    lost: Arc<AtomicU64>,
}

impl InputWriter {
    /// Delivers interleaved stereo samples (a trailing odd one is left out). Gives how many frames did not fit: the
    /// queue holds half a second, so only while the output stands still.
    pub fn push(&mut self, samples: &[f32]) -> usize {
        let (frames, _) = samples.as_chunks::<2>();
        let (_, rest) = self.frames.push_partial_slice(frames);
        self.note_lost(rest.len())
    }

    /// Delivers frames as they are made (say, two channels picked from a device's buffer), else as
    /// [`InputWriter::push`].
    pub fn push_frames(&mut self, frames: impl ExactSizeIterator<Item = [f32; 2]>) -> usize {
        let count = frames.len();
        let fits = count.min(self.frames.slots());
        let written = self.frames.write_chunk_uninit(fits).map_or(0, |chunk| chunk.fill_from_iter(frames));
        self.note_lost(count - written.min(count))
    }

    fn note_lost(&self, frames: usize) -> usize {
        if frames > 0 {
            // After what did fit, so a reader that sees the count finds all from before the gap in the queue.
            self.lost.fetch_add(frames as u64, Ordering::Release);
        }
        frames
    }

    /// How many frames did not fit so far.
    pub fn lost(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }

    /// False once the engine has given the connection up and it was freed: there is no one left to deliver to.
    pub fn is_connected(&self) -> bool {
        !self.frames.is_abandoned()
    }
}

/// The engine's end of a connection, for [`crate::Controller::connect_input`]. It comes back in
/// [`crate::Event::InputClosed`].
#[derive(Debug)]
pub struct InputReader {
    frames: Consumer<Frame>,
    lost: Arc<AtomicU64>,
    /// The lost frames known already.
    seen: u64,
    settings: InputSettings,
}

impl InputReader {
    pub fn settings(&self) -> InputSettings {
        self.settings
    }

    fn drop_frames(&mut self, frames: usize) {
        if let Ok(chunk) = self.frames.read_chunk(frames.min(self.frames.slots())) {
            chunk.commit_all();
        }
    }

    /// Whether frames were lost since the last call: what lies in the queue has a gap somewhere, and what comes before
    /// that is old.
    fn take_gap(&mut self) -> bool {
        let lost = self.lost.load(Ordering::Acquire);
        std::mem::replace(&mut self.seen, lost) != lost
    }
}

/// The most the reading speed is corrected by: 0.15 % or 2.6 cents, less than a trained ear can tell. Clocks of real
/// devices differ by less than a tenth of that.
const MAX_CORRECTION: f64 = 1500e-6;
/// How fast the correction moves, per second: 0.35 cents.
const SLEW: f64 = 500e-6;
/// Time constant of the average the fill is judged by, in seconds.
const AVERAGE: f64 = 0.3;
/// How quickly the control loop answers (its natural frequency, in 1/s, critically damped): it starts at 1/`EAGER`, to
/// learn the drift within seconds, and calms down to `PACE` as it gets on, so that packets are not heard in the pitch.
const PACE: f64 = 0.05;
const EAGER: f64 = 3.0;
/// Within this of the target nothing is corrected, as long as nothing was before, in seconds.
const BAND: f64 = 0.000_5;
/// A drift below this counts as none (the fill then leaves the band after three minutes at the earliest).
const NO_DRIFT: f64 = 3e-6;
/// The correction with which the interpolation is brought back to whole frames, at most a second long.
const HOMING: f64 = 20e-6;

/// How the reading follows an input that is at its nominal rate or interpolated already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Follow {
    /// Frame by frame, nothing is corrected.
    Whole,
    Corrected,
    /// Nothing is left to correct: back to whole frames.
    Homing,
}

/// The control loop: how much faster or slower than nominal to read, from how far the fill is off its target. A
/// proportional and an integral part, which learns the drift between the two clocks.
#[derive(Clone, Copy, Debug)]
struct Clock {
    /// The input has the engine's nominal rate, so it can be read frame by frame.
    same_rate: bool,
    sample_rate: f64,
    follow: Follow,
    /// How far the fill is above its target on average, in input frames.
    off: f64,
    drift: f64,
    correction: f64,
    /// Seconds since the input was joined.
    age: f64,
}

impl Clock {
    fn new(sample_rate: f64, same_rate: bool) -> Self {
        let follow = if same_rate { Follow::Whole } else { Follow::Corrected };
        Self { same_rate, sample_rate, follow, off: 0.0, drift: 0.0, correction: 0.0, age: 0.0 }
    }

    /// Joined anew: the fill is at its target. The drift is what it was.
    fn rejoin(&mut self) {
        (self.off, self.age) = (0.0, 0.0);
        if self.follow == Follow::Whole {
            return;
        }
        self.correction = self.drift;
        // (Reading starts at a whole frame.)
        if self.same_rate && self.drift.abs() < NO_DRIFT {
            self.settle();
        }
    }

    /// From here on frame by frame.
    fn settle(&mut self) {
        (self.follow, self.drift, self.correction) = (Follow::Whole, 0.0, 0.0);
    }

    /// Once per callback: the fill will be `off` its target after the next `seconds`.
    fn update(&mut self, off: f64, seconds: f64) {
        self.age += seconds;
        self.off += (off - self.off) * seconds / (seconds + AVERAGE);
        let band = BAND * self.sample_rate;
        let within = self.off.abs() <= band;
        if self.follow == Follow::Whole {
            if within {
                return;
            }
            self.follow = Follow::Corrected;
        }
        let pace = (1.0 / (self.age + EAGER)).max(PACE);
        // Seconds of signal too many.
        let ahead = self.off / self.sample_rate;
        let wanted = self.drift + 2.0 * pace * ahead;
        // At its limit the correction cannot follow; learning on would overshoot.
        if wanted.abs() < MAX_CORRECTION || wanted * ahead < 0.0 {
            let learnt = self.drift + pace * pace * ahead * seconds;
            self.drift = learnt.clamp(-MAX_CORRECTION, MAX_CORRECTION);
        }
        let calm = self.off.abs() <= band / 2.0 && self.drift.abs() < NO_DRIFT;
        let homing = self.same_rate && (calm || (within && self.follow == Follow::Homing));
        self.follow = if homing { Follow::Homing } else { Follow::Corrected };
        let wanted = if homing { HOMING } else { wanted.clamp(-MAX_CORRECTION, MAX_CORRECTION) };
        let step = SLEW * seconds;
        self.correction += (wanted - self.correction).clamp(-step, step);
    }
}

/// What a slot is doing with its connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Silent until there is enough to go on with.
    Filling,
    Live,
    /// Live for so many more frames, then blending to silence, as there is nothing after that.
    Ending(usize),
    /// Blending to silence, then on as [`Slot::blended_out`] says.
    BlendingOut,
}

/// What follows once a connection is blended out.
#[derive(Debug)]
enum Next {
    /// The same goes on.
    Same,
    Other(InputReader),
    Nothing,
}

struct Slot {
    source: Option<InputReader>,
    next: Next,
    state: State,
    /// Blend at gaps.
    blend: Ramp,
    /// [`INPUT_BLEND`] in the engine's frames.
    blend_frames: u32,
    /// Input frames per output frame while nothing is corrected.
    ratio: f64,
    band: Band,
    clock: Clock,
    resampler: Resampler,
    /// Frames of this callback still to be read, and all of them.
    rest: usize,
    callback: usize,
    /// All that lies in the queue is old.
    stale: bool,
    gain: Ramp,
    block: [Frame; BLOCK_FRAMES],
    /// The block holds something else than silence.
    sounds: bool,
    /// The loudest behind the gain since the last report.
    peak: Frame,
    /// The last report was of a signal, so one of silence has to follow it.
    reported: bool,
    /// Frames come in, and for how many output frames that has been so (or not).
    delivers: bool,
    since: usize,
    /// How many output frames it has been waiting for enough, for whatever reason.
    silent_for: usize,
    /// What was told of that ([`crate::Event::InputLive`]).
    told: Option<bool>,
}

impl Slot {
    fn new(blend_frames: u32) -> Self {
        Self {
            source: None,
            next: Next::Same,
            state: State::Filling,
            blend: Ramp::constant(0.0),
            blend_frames,
            ratio: 1.0,
            band: Band::of(1.0),
            clock: Clock::new(1.0, true),
            resampler: Resampler::new(),
            rest: 0,
            callback: 0,
            stale: false,
            gain: Ramp::UNITY,
            block: [[0.0; 2]; BLOCK_FRAMES],
            sounds: false,
            peak: [0.0; 2],
            reported: false,
            delivers: false,
            since: 0,
            silent_for: 0,
            told: None,
        }
    }

    /// Takes `source` in place of the one before, which it gives back. The slot is silent.
    fn take_over(&mut self, source: Option<InputReader>, engine_rate: u32) -> Option<InputReader> {
        if let Some(source) = &source {
            let rate = source.settings.sample_rate;
            let ratio = f64::from(rate) / f64::from(engine_rate.max(1));
            self.ratio = ratio.clamp(*RATIOS.start(), *RATIOS.end());
            self.band = Band::of(self.ratio);
            self.clock = Clock::new(f64::from(rate), rate == engine_rate);
        }
        (self.state, self.stale) = (State::Filling, false);
        (self.delivers, self.since, self.silent_for, self.told) = (false, 0, 0, None);
        std::mem::replace(&mut self.source, source)
    }

    /// Input frames per output frame now.
    fn speed(&self) -> f64 {
        if self.clock.follow == Follow::Whole {
            self.ratio
        } else {
            self.ratio * (1.0 + self.clock.correction)
        }
    }

    /// Input frames that must be left in hand: those the interpolation looks ahead to, and a blend to silence.
    fn least(&self) -> f64 {
        self.lookahead() + f64::from(self.blend_frames) * self.ratio
    }

    fn lookahead(&self) -> f64 {
        (self.band.half + 2) as f64
    }

    /// What is to be left in hand on average once a callback is read, in input frames.
    fn target(&self, settings: &InputSettings) -> f64 {
        self.least() + settings.reserve as f64
    }

    /// Before a callback of `frames`: goes on, or finds that it cannot.
    fn begin(&mut self, frames: usize, engine_rate: u32) {
        (self.rest, self.callback) = (frames, frames);
        self.since = self.since.saturating_add(frames);
        let Some(source) = self.source.as_mut() else { return };
        if frames == 0 {
            return;
        }
        self.stale |= source.take_gap();
        let settings = source.settings;
        self.silent_for =
            if self.state == State::Filling { self.silent_for.saturating_add(frames) } else { 0 };
        let in_hand = (source.frames.slots() + self.resampler.ahead()) as f64;
        match self.state {
            State::Filling => self.join(),
            State::Live => {
                let left = in_hand - frames as f64 * self.speed();
                let target = self.target(&settings);
                // Up to here late packets and short stalls are worked off by the clock.
                let most = target + (2 * settings.packet) as f64 + f64::from(settings.sample_rate) * 0.01;
                if self.stale || left > most {
                    self.blend_out();
                } else if left < self.least() {
                    let playable = ((in_hand - self.lookahead()) / self.speed()).max(0.0) as usize;
                    self.state = State::Ending(playable.saturating_sub(self.blend_frames as usize));
                    (self.delivers, self.since) = (false, 0);
                } else {
                    self.clock.update(left - target, frames as f64 / f64::from(engine_rate.max(1)));
                }
            }
            State::Ending(_) | State::BlendingOut => {}
        }
    }

    fn blend_out(&mut self) {
        self.blend.start(0.0, self.blend_frames, Curve::LINEAR);
        self.state = State::BlendingOut;
    }

    /// Silent now: gives back a connection that is over, and goes on at once if there is enough.
    fn blended_out(&mut self, engine_rate: u32) -> Option<InputReader> {
        self.state = State::Filling;
        let old = match std::mem::replace(&mut self.next, Next::Same) {
            Next::Same => None,
            Next::Other(source) => self.take_over(Some(source), engine_rate),
            Next::Nothing => self.take_over(None, engine_rate),
        };
        self.join();
        old
    }

    /// Begins to read if the fill then stays at its target, at the newest frames for which it does.
    fn join(&mut self) {
        self.resampler.restart();
        let Some(source) = self.source.as_mut() else { return };
        if std::mem::take(&mut self.stale) {
            source.drop_frames(usize::MAX);
        }
        let settings = source.settings;
        let there = source.frames.slots();
        // Packets longer than a callback: one came just now, so the fill is at the top of its swing.
        let swing = (settings.packet as f64 - self.callback as f64 * self.ratio).max(0.0) / 2.0;
        let needed = (self.rest as f64 * self.ratio + self.target(&settings) + swing).ceil() as usize;
        let Some(old) = there.checked_sub(needed) else { return };
        if let Some(source) = self.source.as_mut() {
            source.drop_frames(old);
        }
        (self.state, self.silent_for) = (State::Live, 0);
        self.blend = Ramp::constant(0.0);
        self.blend.start(1.0, self.blend_frames, Curve::LINEAR);
        self.clock.rejoin();
        if !self.delivers {
            (self.delivers, self.since) = (true, 0);
        }
    }

    /// Reads the next `frames` (at most [`BLOCK_FRAMES`]) for the voices. Gives back a connection that is over (at most
    /// one, as the next begins with a blend of its own).
    fn read(&mut self, frames: usize, table: &[f32], engine_rate: u32) -> Option<InputReader> {
        self.sounds = false;
        let mut given_up = None;
        for i in 0..frames.min(BLOCK_FRAMES) {
            if self.state == State::Filling {
                // Nothing changes before the next callback.
                self.rest = self.rest.saturating_sub(frames - i);
                self.block[i..].fill([0.0; 2]);
                break;
            }
            self.sounds = true;
            if self.state == State::Ending(0) {
                self.blend_out();
            } else if let State::Ending(left) = &mut self.state {
                *left -= 1;
            }
            for _ in 0..self.resampler.wanted_by(&self.band) {
                // (There is always one: see `begin`.)
                let frame = self.source.as_mut().and_then(|s| s.frames.pop().ok()).unwrap_or_default();
                self.resampler.push((sane_sample(frame[0]), sane_sample(frame[1])), 0);
            }
            if self.clock.follow == Follow::Homing && self.resampler.snap(HOMING) {
                self.clock.settle();
            }
            let (l, r) = self.resampler.next_in(table, self.speed(), &self.band);
            let level = self.blend.tick() * self.gain.tick();
            self.block[i] = [l * level, r * level];
            self.rest = self.rest.saturating_sub(1);
            if self.state == State::BlendingOut && self.blend.is_done() {
                given_up = self.blended_out(engine_rate).or(given_up);
            }
        }
        if self.sounds
            && let Some(block) = self.block.get(..frames)
        {
            self.peak = peak_of(&[self.peak, peak_of(block)]);
        }
        given_up
    }

    fn report(&mut self) -> Option<Frame> {
        let peak = std::mem::take(&mut self.peak);
        let sounds = peak != [0.0; 2];
        let due = sounds || self.reported;
        self.reported = sounds;
        due.then_some(peak)
    }

    /// Whether it delivers, if that has to be told.
    fn news(&mut self, settled: usize) -> Option<bool> {
        self.source.as_ref()?;
        if self.delivers && self.silent_for >= settled {
            (self.delivers, self.since) = (false, 0);
        }
        let due = match self.told {
            None => self.delivers || self.since >= settled,
            Some(true) => !self.delivers,
            Some(false) => self.delivers && self.since >= settled,
        };
        due.then(|| *self.told.insert(self.delivers))
    }
}

/// All input slots.
pub(crate) struct Inputs {
    slots: Box<[Slot]>,
    /// A bit for each slot with a connection; only those are read.
    used: u32,
    engine_rate: u32,
    /// [`SETTLED`] in the engine's frames.
    settled: usize,
    /// Connections on their way back to the control thread, by slot; never grows past its capacity.
    given_up: Vec<(usize, InputReader)>,
}

impl Inputs {
    pub(crate) fn new(engine_rate: u32) -> Self {
        let blend_frames = frames_of(INPUT_BLEND, engine_rate).max(1.0) as u32;
        Self {
            slots: (0..MAX_INPUTS).map(|_| Slot::new(blend_frames)).collect(),
            used: 0,
            engine_rate,
            settled: frames_of(SETTLED, engine_rate) as usize,
            given_up: Vec::with_capacity(2 * MAX_INPUTS),
        }
    }

    /// Whether [`Inputs::connect`] may be called: what it gives up has a place, and so has what every slot still
    /// blends out.
    pub(crate) fn can_connect(&self) -> bool {
        self.given_up.len() < MAX_INPUTS
    }

    fn give_up(&mut self, slot: usize, source: Option<InputReader>) {
        let Some(source) = source else { return };
        if self.given_up.len() < self.given_up.capacity() {
            self.given_up.push((slot, source));
        } else {
            // It cannot come to this (see `can_connect`). Leaking it is better than freeing it here.
            std::mem::forget(source);
        }
    }

    /// Changes `slot` over to `source` (or to nothing), once what it plays is blended out.
    pub(crate) fn connect(&mut self, slot: usize, source: Option<InputReader>) {
        let Some(s) = self.slots.get_mut(slot) else { return self.give_up(slot, source) };
        let old = if s.state == State::Filling {
            s.take_over(source, self.engine_rate)
        } else {
            if s.state != State::BlendingOut {
                s.blend_out();
            }
            match std::mem::replace(&mut s.next, source.map_or(Next::Nothing, Next::Other)) {
                Next::Other(skipped) => Some(skipped),
                Next::Same | Next::Nothing => None,
            }
        };
        self.used |= 1 << slot;
        self.give_up(slot, old);
    }

    /// Moves the gain of `slot` over `frames`; at once while nothing comes from it.
    pub(crate) fn set_gain(&mut self, slot: usize, gain: f32, frames: u32) {
        if let Some(s) = self.slots.get_mut(slot) {
            let frames = if s.state == State::Filling { 0 } else { frames };
            s.gain.start(sane_gain(gain), frames, Curve::LINEAR);
        }
    }

    fn in_use(&mut self) -> impl Iterator<Item = (usize, &mut Slot)> {
        let used = self.used;
        self.slots.iter_mut().enumerate().filter(move |(slot, _)| used & 1 << slot != 0)
    }

    /// Before the blocks of a callback of `frames`.
    pub(crate) fn begin(&mut self, frames: usize) {
        if self.used == 0 {
            return;
        }
        let engine_rate = self.engine_rate;
        let mut used = 0;
        for (slot, s) in self.in_use() {
            s.begin(frames, engine_rate);
            // What was disconnected in the last callback is silent from here on.
            s.sounds = false;
            used |= u32::from(s.source.is_some()) << slot;
        }
        self.used = used;
    }

    /// Reads the next block of `frames` (at most [`BLOCK_FRAMES`]), before the voices are rendered.
    pub(crate) fn read(&mut self, frames: usize, table: &[f32]) {
        let mut left = self.used;
        while left != 0 {
            let slot = left.trailing_zeros() as usize;
            left &= left - 1;
            let old = self.slots.get_mut(slot).and_then(|s| s.read(frames, table, self.engine_rate));
            self.give_up(slot, old);
        }
    }

    /// What `slot` plays in this block; `None` for silence.
    pub(crate) fn block(&self, slot: usize) -> Option<&[Frame]> {
        self.slots.get(slot).filter(|s| s.sounds).map(|s| s.block.as_slice())
    }

    /// The next connection to go back to the control thread.
    pub(crate) fn take_given_up(&mut self) -> Option<(usize, InputReader)> {
        self.given_up.pop()
    }

    /// Slot and peak of the inputs with something to report (see [`crate::Event::InputPeak`]). Each counts as reported
    /// once the iterator gives it; the others keep their peak.
    pub(crate) fn take_peaks(&mut self) -> impl Iterator<Item = (usize, Frame)> {
        self.slots.iter_mut().enumerate().filter_map(|(slot, s)| s.report().map(|peak| (slot, peak)))
    }

    /// Slots that began or ceased to deliver (see [`crate::Event::InputLive`]). Each counts as told once the iterator
    /// gives it.
    pub(crate) fn take_news(&mut self) -> impl Iterator<Item = (usize, bool)> {
        let settled = self.settled;
        self.in_use().filter_map(move |(slot, s)| s.news(settled).map(|live| (slot, live)))
    }
}
