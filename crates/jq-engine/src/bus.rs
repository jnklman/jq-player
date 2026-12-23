//! The busses between the voices and the device: stereo strips, each a sum of what the voices send to it, with a fader
//! and a mute, and the matrix that lays them onto the device's channels.
//!
//! The strips and their buffers are made with the engine; nothing here allocates or frees on the audio thread. The
//! device's buffer is worked through in blocks of at most [`BLOCK_FRAMES`], in each of which every gain moves sample by
//! sample, so the length of a block is never heard.
//!
//! A bus nothing was sent to in a block is skipped: only its ramps go on.
//!
//! Each bus is metered behind its fader and mute: it keeps its peak until the mixer has reported it.

use std::collections::BTreeMap;

use crate::ramp::{Curve, Ramp};
use crate::voice::{MAX_GAIN, sane_gain, sane_sample};

/// Busses the engine has, by slot from 0 on.
pub const MAX_BUSSES: usize = 64;

/// Frames rendered at a time. Small enough that the busses in use stay in the processor's cache.
pub(crate) const BLOCK_FRAMES: usize = 256;

/// One stereo frame.
pub(crate) type Frame = [f32; 2];

/// Where a voice goes.
// Boxing the sends would free memory on the audio thread.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VoiceOut {
    /// To busses, each at a gain of its own.
    Busses(Sends),
    /// Straight to the device's stereo pair from this channel on, past busses and matrix (previews).
    Direct(usize),
}

/// The gains (linear) at which a voice goes to the busses, by slot; 0 for a bus it does not go to.
///
/// One gain per slot, without a limit on how many a voice may use: 260 bytes, copied into the command queue and the
/// voice. That is a few hundred kilobytes for the whole queue and no work the audio thread would notice, while a list
/// of any length would have to be freed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sends {
    gains: [f32; MAX_BUSSES],
    max: f32,
}

impl Default for Sends {
    fn default() -> Self {
        Self::NONE
    }
}

impl Sends {
    /// To no bus: the voice plays, but is not heard.
    pub const NONE: Self = Self { gains: [0.0; MAX_BUSSES], max: MAX_GAIN };

    /// To the bus in `slot` alone.
    pub fn to(slot: usize, gain: f32) -> Self {
        Self::NONE.with(slot, gain)
    }

    /// These and the bus in `slot` at `gain` (in place of an earlier gain for it). A slot from [`MAX_BUSSES`] on is
    /// ignored.
    #[must_use]
    pub fn with(mut self, slot: usize, gain: f32) -> Self {
        if let Some(send) = self.gains.get_mut(slot) {
            *send = sane_gain(gain);
        }
        self
    }

    /// The most the voice's level times a send may come to (linear; +24 dB unless set): a louder send counts only as
    /// far as that. The level is the envelope times the trim; what lowers it further (duck, pause, the fades at the
    /// file's edges) keeps its full effect on a send held back.
    #[must_use]
    pub fn with_max(mut self, gain: f32) -> Self {
        self.max = sane_gain(gain);
        self
    }

    /// The gain for the bus in `slot`.
    pub fn gain(&self, slot: usize) -> f32 {
        self.gains.get(slot).copied().unwrap_or(0.0)
    }

    /// A bit for each slot with a gain.
    fn slots(&self) -> u64 {
        self.gains.iter().enumerate().fold(0, |bits, (slot, &g)| bits | u64::from(g > 0.0) << slot)
    }
}

/// `share` (0…1) of the way between two gains, at its end exactly the second.
#[inline]
fn between(from: f32, to: f32, share: f32) -> f32 {
    if share >= 1.0 { to } else { from + (to - from) * share }
}

/// A ramp from 0 to 1: how much of a change is done.
fn progress(frames: u32) -> Ramp {
    let mut share = Ramp::constant(0.0);
    share.start(1.0, frames, Curve::LINEAR);
    share
}

/// A voice's sends as they move to new ones, all together.
pub(crate) struct SendRamp {
    from: Sends,
    to: Sends,
    share: Ramp,
    /// Slots with a gain in `from` or `to`.
    slots: u64,
}

impl SendRamp {
    pub(crate) fn new(sends: Sends) -> Self {
        Self { from: sends, to: sends, share: Ramp::constant(1.0), slots: sends.slots() }
    }

    /// Moves to `to` over `frames`, from where the sends are now.
    pub(crate) fn start(&mut self, to: Sends, frames: u32) {
        let share = self.share.value();
        for (from, to) in self.from.gains.iter_mut().zip(&self.to.gains) {
            *from = between(*from, *to, share);
        }
        self.from.max = between(self.from.max, self.to.max, share);
        self.to = to;
        self.share = progress(frames);
        self.slots = self.from.slots() | to.slots();
    }

    /// Adds the voice's `frames` to its busses and steps the sends ahead by as many. `levels` is the voice's level at
    /// each frame, which with the send may not exceed the maximum.
    ///
    /// Bad samples (NaN, infinite, far above any real level) are made harmless first, so that a bus only ever holds
    /// real numbers: one bad file silences neither the other voices of its bus nor, later, an effect with a memory.
    pub(crate) fn add(&mut self, strips: &mut [Strip], frames: &mut [Frame], levels: &[f32]) {
        if frames.is_empty() {
            return;
        }
        for frame in frames.iter_mut() {
            *frame = frame.map(sane_sample);
        }
        let loudest = levels.iter().copied().fold(0.0, f32::max);
        let steady = self.share.is_done();
        let mut left = self.slots;
        while left != 0 {
            let slot = left.trailing_zeros() as usize;
            left &= left - 1;
            let Some(strip) = strips.get_mut(slot) else { continue };
            let bus = strip.open().iter_mut().zip(frames.iter());
            let (from, to) = (self.from.gains[slot], self.to.gains[slot]);
            if steady && loudest * to <= self.to.max {
                for (sum, frame) in bus {
                    sum[0] += frame[0] * to;
                    sum[1] += frame[1] * to;
                }
                continue;
            }
            let mut share = self.share;
            for ((sum, frame), &level) in bus.zip(levels) {
                let share = share.tick();
                let (gain, max) = (between(from, to, share), between(self.from.max, self.to.max, share));
                let gain = if level * gain > max { max / level } else { gain };
                sum[0] += frame[0] * gain;
                sum[1] += frame[1] * gain;
            }
        }
        if !steady {
            self.share.skip(frames.len() as u64);
            if self.share.is_done() {
                self.slots = self.to.slots();
            }
        }
    }
}

/// The loudest sample of each side, by its size.
///
/// Four frames are compared side by side, which the compiler turns into vector instructions; it may not reorder one
/// running maximum of floats by itself.
fn peak_of(frames: &[Frame]) -> Frame {
    // (Never NaN, which no comparison takes over.)
    let louder = |peak: Frame, frame: Frame| {
        let [l, r] = frame.map(f32::abs);
        [if l > peak[0] { l } else { peak[0] }, if r > peak[1] { r } else { peak[1] }]
    };
    let mut peaks = [[0.0; 2]; 4];
    let (fours, rest) = frames.as_chunks::<4>();
    for four in fours {
        for (peak, frame) in peaks.iter_mut().zip(four) {
            *peak = louder(*peak, *frame);
        }
    }
    peaks.iter().chain(rest).copied().fold([0.0; 2], louder)
}

/// One bus: the sum of its voices, then its fader and mute.
pub(crate) struct Strip {
    /// [`BLOCK_FRAMES`] frames; what they hold counts only while `fed`.
    buffer: Box<[Frame]>,
    fader: Ramp,
    /// The fader stands still (a paused volume cue) until it is let go or moved anew.
    held: bool,
    /// The fader was frozen and [`crate::Event::BusFrozen`] is not sent yet.
    frozen: bool,
    mute: Ramp,
    /// The loudest behind fader and mute since the last report.
    peak: Frame,
    /// The last report was of a signal, so one of silence has to follow it.
    reported: bool,
    /// Something was sent to it in this block (between two callbacks: in the last one).
    fed: bool,
}

impl Strip {
    fn new() -> Self {
        Self {
            buffer: vec![[0.0; 2]; BLOCK_FRAMES].into(),
            fader: Ramp::constant(1.0),
            held: false,
            frozen: false,
            mute: Ramp::constant(1.0),
            peak: [0.0; 2],
            reported: false,
            fed: false,
        }
    }

    /// The sum to add to, silent at the start of a block.
    fn open(&mut self) -> &mut [Frame] {
        if !self.fed {
            self.buffer.fill([0.0; 2]);
            self.fed = true;
        }
        &mut self.buffer
    }

    /// From the sum of a block of `frames` to what leaves the bus.
    fn finish(&mut self, frames: usize) {
        if !self.fed {
            if !self.held {
                self.fader.skip(frames as u64);
            }
            self.mute.skip(frames as u64);
            return;
        }
        let Some(buffer) = self.buffer.get_mut(..frames) else { return };
        // Effects belong here, on the sum before the fader. One with a tail has to keep the bus `fed` until it is over.
        let still = self.held || self.fader.is_done();
        let level = self.fader.value();
        if still && self.mute.is_done() {
            let gain = level * self.mute.value();
            if gain != 1.0 {
                buffer.iter_mut().for_each(|frame| *frame = frame.map(|s| s * gain));
            }
        } else {
            for frame in buffer.iter_mut() {
                let gain = if still { level } else { self.fader.tick() } * self.mute.tick();
                *frame = frame.map(|s| s * gain);
            }
        }
        self.peak = peak_of(&[self.peak, peak_of(buffer)]);
    }

    /// The peak since the last call; `None` if it was silence and that is known already.
    fn take_peak(&mut self) -> Option<Frame> {
        let peak = std::mem::take(&mut self.peak);
        let sounds = peak != [0.0; 2];
        let due = sounds || self.reported;
        self.reported = sounds;
        due.then_some(peak)
    }
}

/// A side of a stereo bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    Left,
    Right,
}

/// One side of a bus on a channel of the device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crosspoint {
    pub slot: usize,
    pub side: Side,
    /// Channel of the device, from 0; one it does not have is silent.
    pub channel: usize,
    /// Linear gain.
    pub gain: f32,
}

/// Which bus plays on which channels of the device: the crosspoints with a gain.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Matrix {
    points: Vec<Point>,
}

/// A crosspoint and the gain it comes from while the matrix takes over from the one before.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    slot: usize,
    side: Side,
    channel: usize,
    from: f32,
    gain: f32,
}

impl Matrix {
    /// Of a crosspoint given twice the last counts; those without a gain and of slots from [`MAX_BUSSES`] on are left
    /// out.
    pub fn new(points: impl IntoIterator<Item = Crosspoint>) -> Self {
        let gains: BTreeMap<_, _> = points
            .into_iter()
            .filter(|p| p.slot < MAX_BUSSES)
            .map(|p| ((p.slot, p.side, p.channel), sane_gain(p.gain)))
            .collect();
        let points = gains
            .into_iter()
            .filter(|&(_, gain)| gain > 0.0)
            .map(|((slot, side, channel), gain)| Point { slot, side, channel, from: 0.0, gain })
            .collect();
        Self { points }
    }

    /// The bus in `slot` on the device's pair from `channel` on, left and right at 0 dB.
    pub fn pair(slot: usize, channel: usize) -> [Crosspoint; 2] {
        [(Side::Left, channel), (Side::Right, channel.saturating_add(1))].map(|(side, channel)| Crosspoint {
            slot,
            side,
            channel,
            gain: 1.0,
        })
    }

    /// This matrix with every crosspoint coming from its gain in `before`, those only `before` has going to silence.
    pub(crate) fn taking_over(&self, before: &Matrix) -> Self {
        let key = |p: &Point| (p.slot, p.side, p.channel);
        let mut points: BTreeMap<_, _> =
            before.points.iter().map(|p| (key(p), Point { from: p.gain, gain: 0.0, ..*p })).collect();
        for p in &self.points {
            points.entry(key(p)).or_insert(*p).gain = p.gain;
        }
        Self { points: points.into_values().collect() }
    }
}

/// All busses and the way from them to the device.
pub(crate) struct Busses {
    pub(crate) strips: Box<[Strip]>,
    matrix: Box<Matrix>,
    /// How far `matrix` has taken over from the one before.
    share: Ramp,
    /// The one before, on its way back to the control thread.
    before: Option<Box<Matrix>>,
}

impl Busses {
    pub(crate) fn new() -> Self {
        Self {
            strips: (0..MAX_BUSSES).map(|_| Strip::new()).collect(),
            matrix: Box::default(),
            share: Ramp::constant(1.0),
            before: None,
        }
    }

    /// Moves the fader in `slot`, also one that is held.
    pub(crate) fn set_fader(&mut self, slot: usize, gain: f32, frames: u32, curve: Curve) {
        if let Some(strip) = self.strips.get_mut(slot) {
            strip.fader.start(sane_gain(gain), frames, curve);
            (strip.held, strip.frozen) = (false, false);
        }
    }

    /// Holds the fader in `slot` where it is, or lets its move go on.
    pub(crate) fn hold_fader(&mut self, slot: usize, held: bool) {
        if let Some(strip) = self.strips.get_mut(slot) {
            strip.held = held;
        }
    }

    /// Ends the move of the fader in `slot` where it is.
    pub(crate) fn freeze_fader(&mut self, slot: usize) {
        if let Some(strip) = self.strips.get_mut(slot) {
            strip.fader = Ramp::constant(strip.fader.value());
            (strip.held, strip.frozen) = (false, true);
        }
    }

    /// Slot and gain of the faders frozen and not reported yet. Each counts as reported once the iterator gives it.
    pub(crate) fn take_frozen(&mut self) -> impl Iterator<Item = (usize, f32)> {
        let strips = self.strips.iter_mut().enumerate();
        strips.filter_map(|(slot, s)| std::mem::take(&mut s.frozen).then(|| (slot, s.fader.value())))
    }

    /// Slot and peak of the busses with something to report (see [`crate::Event::BusPeak`]). Each counts as reported
    /// once the iterator gives it; the others keep their peak.
    pub(crate) fn take_peaks(&mut self) -> impl Iterator<Item = (usize, Frame)> {
        let strips = self.strips.iter_mut().enumerate();
        strips.filter_map(|(slot, strip)| strip.take_peak().map(|peak| (slot, peak)))
    }

    /// Mutes the bus in `slot` or opens it again, over `frames`; at once if it was silent.
    pub(crate) fn mute(&mut self, slot: usize, muted: bool, frames: u32) {
        if let Some(strip) = self.strips.get_mut(slot) {
            let frames = if strip.fed { frames } else { 0 };
            strip.mute.start(if muted { 0.0 } else { 1.0 }, frames, Curve::LINEAR);
        }
    }

    /// Takes over `matrix` over `frames`; at once if all busses were silent.
    pub(crate) fn set_matrix(&mut self, matrix: Box<Matrix>, frames: u32) {
        let sounding = self.strips.iter().any(|strip| strip.fed);
        self.share = progress(if sounding { frames } else { 0 });
        let before = std::mem::replace(&mut self.matrix, matrix);
        // The controller sends none before the last one is back. Were there one, leaking it is better than freeing it
        // here.
        if let Some(lost) = self.before.replace(before) {
            std::mem::forget(lost);
        }
    }

    /// The matrix before the current one, once that has taken over.
    pub(crate) fn take_replaced(&mut self) -> Option<Box<Matrix>> {
        if self.share.is_done() { self.before.take() } else { None }
    }

    /// Before the voices of a block are added.
    pub(crate) fn begin_block(&mut self) {
        self.strips.iter_mut().for_each(|strip| strip.fed = false);
    }

    /// Adds the busses to `out`, a block of the device's buffer with `channels` samples per frame.
    pub(crate) fn finish_block(&mut self, out: &mut [f32], channels: usize) {
        let frames = out.len() / channels.max(1);
        self.strips.iter_mut().for_each(|strip| strip.finish(frames));
        let steady = self.share.is_done();
        for p in &self.matrix.points {
            let Some(strip) = self.strips.get(p.slot).filter(|strip| strip.fed) else { continue };
            if p.channel >= channels || (steady && p.gain == 0.0) {
                continue;
            }
            let side = match p.side {
                Side::Left => 0,
                Side::Right => 1,
            };
            let samples =
                out.iter_mut().skip(p.channel).step_by(channels).zip(strip.buffer.iter().take(frames));
            if steady || p.from == p.gain {
                samples.for_each(|(out, frame)| *out += frame[side] * p.gain);
            } else {
                let mut share = self.share;
                samples.for_each(|(out, frame)| *out += frame[side] * between(p.from, p.gain, share.tick()));
            }
        }
        self.share.skip(frames as u64);
    }
}
