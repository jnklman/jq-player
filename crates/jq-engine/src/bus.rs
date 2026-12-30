//! The busses between the voices and the device: stereo strips, each a sum of what the voices send to it, with a fader
//! and a mute, and the matrix that lays them onto the device's channels.
//!
//! The strips and their buffers are made with the engine; nothing here allocates or frees on the audio thread. The
//! device's buffer is worked through in blocks of at most [`BLOCK_FRAMES`], in each of which every gain moves sample by
//! sample, so the length of a block is never heard.
//!
//! A bus can have effects, on the sum before its fader; as long as they ring, it counts as fed. What effects listen to of
//! a bus is what leaves it ([`Keys`]).
//!
//! A bus nothing was sent to in a block is skipped: only its ramps go on.
//!
//! Each bus is metered behind its fader and mute: it keeps its peak until the mixer has reported it.

use std::collections::BTreeMap;

use crate::bits;
use crate::fx::{Chain, EffectChange, EffectId, EffectPart, KeyAt, Keys, Tap};
use crate::memory::filled;
use crate::meter::StereoPeak;
use crate::ramp::{Curve, Ramp, between, progress};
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

/// The way from a voice to one bus.
#[derive(Clone, Copy)]
struct SendRamp {
    gain: Ramp,
    /// The gain stands still (a paused volume cue) until it is let go or moved anew.
    held: bool,
}

impl SendRamp {
    /// The gain stays as it is for now.
    fn is_still(&self) -> bool {
        self.held || self.gain.is_done()
    }

    fn start(&mut self, gain: f32, frames: u32, curve: Curve) {
        self.gain.start(sane_gain(gain), frames, curve);
        self.held = false;
    }
}

/// A voice's sends, each moving by itself, and the maximum they share.
///
/// They lie in the voice, by slot (about 5 KB); only those in `slots` are looked at while it plays.
pub(crate) struct SendRamps {
    sends: [SendRamp; MAX_BUSSES],
    max: Ramp,
    /// A bit for each slot that has a gain or is on its way to or from one, also while that is held.
    slots: u64,
}

impl SendRamps {
    pub(crate) fn new(sends: Sends) -> Self {
        Self {
            sends: sends.gains.map(|gain| SendRamp { gain: Ramp::constant(gain), held: false }),
            max: Ramp::constant(sends.max),
            slots: sends.slots(),
        }
    }

    /// The gain for the bus in `slot` as it is now.
    pub(crate) fn gain(&self, slot: usize) -> f32 {
        self.sends.get(slot).map_or(0.0, |send| send.gain.value())
    }

    /// Moves to `to` over `frames`, from where the sends are now. One that is there or on its way there already is left
    /// alone, also held.
    pub(crate) fn set(&mut self, to: Sends, frames: u32) {
        for (slot, &gain) in to.gains.iter().enumerate() {
            if self.sends[slot].gain.target() != gain {
                self.move_to(slot, gain, frames, Curve::LINEAR);
            }
        }
        if self.max.target() != to.max {
            self.max.start(to.max, frames, Curve::LINEAR);
        }
    }

    /// Moves the send in `slot` alone, also one that is held.
    pub(crate) fn move_to(&mut self, slot: usize, gain: f32, frames: u32, curve: Curve) {
        if let Some(send) = self.sends.get_mut(slot) {
            send.start(gain, frames, curve);
            self.track(slot);
        }
    }

    /// Puts the send in `slot` where `ramp` is, to go on along that.
    pub(crate) fn put(&mut self, slot: usize, ramp: Ramp) {
        if let Some(send) = self.sends.get_mut(slot) {
            *send = SendRamp { gain: ramp, held: false };
            self.track(slot);
        }
    }

    /// Holds the send in `slot` where it is, or lets its move go on.
    pub(crate) fn hold(&mut self, slot: usize, held: bool) {
        if let Some(send) = self.sends.get_mut(slot) {
            send.held = held;
        }
    }

    /// Ends the move of the send in `slot` where it is; false if there is no such slot.
    pub(crate) fn freeze(&mut self, slot: usize) -> bool {
        let Some(send) = self.sends.get_mut(slot) else { return false };
        send.gain.freeze();
        send.held = false;
        self.track(slot);
        true
    }

    /// Notes whether `slot` (below [`MAX_BUSSES`]) is in use: not once it is silent for good.
    fn track(&mut self, slot: usize) {
        let gain = &self.sends[slot].gain;
        let used = !gain.is_done() || gain.target() > 0.0;
        self.slots = self.slots & !(1 << slot) | u64::from(used) << slot;
    }

    /// Adds the voice's `frames` to its busses, from frame `from` of the block on, and steps the sends ahead by as many. `levels` is the voice's level at
    /// each frame, which with the send may not exceed the maximum.
    ///
    /// Bad samples (NaN, infinite, far above any real level) are made harmless first, so that a bus only ever holds
    /// real numbers: one bad file silences neither the other voices of its bus nor, later, an effect with a memory.
    pub(crate) fn add(&mut self, strips: &mut [Strip], from: usize, frames: &mut [Frame], levels: &[f32]) {
        if frames.is_empty() {
            return;
        }
        for frame in frames.iter_mut() {
            *frame = frame.map(sane_sample);
        }
        let loudest = levels.iter().copied().fold(0.0, f32::max);
        for slot in bits(self.slots) {
            let Some(strip) = strips.get_mut(slot) else { continue };
            let Some(bus) = strip.open().get_mut(from..) else { continue };
            let bus = bus.iter_mut().zip(frames.iter());
            let send = self.sends[slot];
            let (still, gain) = (send.is_still(), send.gain.value());
            if still && self.max.is_done() && loudest * gain <= self.max.value() {
                for (sum, frame) in bus {
                    sum[0] += frame[0] * gain;
                    sum[1] += frame[1] * gain;
                }
                continue;
            }
            let (mut moving, mut max) = (send.gain, self.max);
            for ((sum, frame), &level) in bus.zip(levels) {
                let gain = if still { gain } else { moving.tick() };
                let max = max.tick();
                let gain = if level * gain > max { max / level } else { gain };
                sum[0] += frame[0] * gain;
                sum[1] += frame[1] * gain;
            }
            if !still {
                self.sends[slot].gain.skip(frames.len() as u64);
                self.track(slot);
            }
        }
        self.max.skip(frames.len() as u64);
    }
}

/// One bus: the sum of its voices, then its effects, its fader and mute.
pub(crate) struct Strip {
    /// [`BLOCK_FRAMES`] frames; what they hold counts only while `fed`.
    buffer: Box<[Frame]>,
    fader: Ramp,
    /// The fader stands still (a paused volume cue) until it is let go or moved anew.
    held: bool,
    /// The fader was frozen and [`crate::Event::BusFrozen`] is not sent yet.
    frozen: bool,
    mute: Ramp,
    /// Behind fader and mute.
    peak: StereoPeak,
    /// Something was sent to it in this block (between two callbacks: in the last one).
    fed: bool,
    chain: Option<Box<Chain>>,
    /// Frames until the tail of its effects is silenced (after a fade of all voices), and the length of that blend.
    silence_in: Option<(u32, u32)>,
}

impl Strip {
    fn new() -> Self {
        Self {
            buffer: filled([0.0; 2], BLOCK_FRAMES).into(),
            fader: Ramp::constant(1.0),
            held: false,
            frozen: false,
            mute: Ramp::constant(1.0),
            peak: StereoPeak::default(),
            fed: false,
            chain: None,
            silence_in: None,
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
    fn finish(&mut self, frames: usize, keys: KeyAt) {
        self.run_effects(frames, keys);
        if !self.fed {
            if !self.held {
                self.fader.skip(frames as u64);
            }
            self.mute.skip(frames as u64);
            return;
        }
        let Some(buffer) = self.buffer.get_mut(..frames) else { return };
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
        self.peak.take(buffer);
    }

    /// The effects on the sum of a block. While they ring the bus stays fed, with silence if nothing was sent to it.
    fn run_effects(&mut self, frames: usize, keys: KeyAt) {
        let silence_in = self.silence_in.take();
        if self.chain.is_none() {
            return;
        }
        let voices = self.fed;
        if self.chain.as_ref().is_some_and(|chain| chain.rings()) {
            self.open();
        }
        let (Some(chain), Some(buffer)) = (&mut self.chain, self.buffer.get_mut(..frames)) else { return };
        if !self.fed {
            chain.recover(frames);
            chain.skip(frames, keys);
            return;
        }
        match silence_in {
            Some((0, blend)) if !voices => chain.silence(blend),
            Some((left @ 1.., blend)) => {
                self.silence_in = Some((left.saturating_sub(frames as u32), blend));
            }
            _ => {}
        }
        chain.run(buffer, keys);
    }

    /// Silences the tail of its effects over `blend` frames: now, or `after` as many frames if no voice is heard here
    /// by then. `voices`: some may still be heard, also one that begins only now.
    fn silence(&mut self, after: Option<u32>, blend: u32, voices: bool) {
        self.silence_in = after.map(|after| (after, blend));
        if let Some(chain) = &mut self.chain
            && after.is_none()
        {
            if self.fed || voices {
                chain.silence(blend);
            } else {
                chain.clear();
            }
        }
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
            strip.fader.freeze();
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
        strips.filter_map(|(slot, strip)| strip.peak.report().map(|peak| (slot, peak)))
    }

    /// Gives the bus in `slot` another chain, which takes over from the one before over `frames`; at once if it was
    /// silent. Gives back what is to be freed.
    pub(crate) fn set_effects(
        &mut self,
        slot: usize,
        mut chain: Box<Chain>,
        frames: u32,
    ) -> Option<Box<Chain>> {
        let Some(strip) = self.strips.get_mut(slot) else { return Some(chain) };
        chain.take_over(strip.chain.as_deref_mut(), if strip.fed { frames } else { 0 });
        strip.chain.replace(chain)
    }

    /// Lets an effect of the bus in `slot` be looked at (see [`Chain::set_tap`]); gives back what is to be freed.
    pub(crate) fn set_tap(
        &mut self,
        slot: usize,
        effect: EffectId,
        tap: Option<Box<Tap>>,
    ) -> Option<Box<Tap>> {
        match self.strips.get_mut(slot).and_then(|strip| strip.chain.as_mut()) {
            Some(chain) => chain.set_tap(effect, tap),
            None => tap,
        }
    }

    pub(crate) fn change_effect(&mut self, slot: usize, effect: EffectId, mut change: EffectChange) {
        if let Some(strip) = self.strips.get_mut(slot)
            && let Some(chain) = &mut strip.chain
        {
            if let EffectChange::Set { frames, fade: false, .. } = &mut change
                && !strip.fed
            {
                *frames = 0;
            }
            chain.change(effect, change);
        }
    }

    /// Slot and what was ended there (see [`crate::Event::EffectFrozen`]). Each counts as told once the iterator gives
    /// it.
    pub(crate) fn take_frozen_effects(
        &mut self,
    ) -> impl Iterator<Item = (usize, (EffectId, EffectPart, f32))> {
        let chains = self.strips.iter_mut().enumerate();
        chains
            .filter_map(|(slot, strip)| strip.chain.as_mut().map(|chain| (slot, chain)))
            .flat_map(|(slot, chain)| chain.take_frozen().map(move |frozen| (slot, frozen)))
    }

    /// Silences the tails of all effects (see [`Strip::silence`]).
    pub(crate) fn silence_effects(&mut self, after: Option<u32>, blend: u32, voices: bool) {
        self.strips.iter_mut().for_each(|strip| strip.silence(after, blend, voices));
    }

    /// Silences the tails of all effects after a fade of all voices, in `last` frames. A silence to come sooner, of a fade
    /// before, stays, but not sooner than in `least`, when the last of the voices ends.
    pub(crate) fn fade_effects_out(&mut self, last: u32, least: u32, blend: u32) {
        for strip in &mut self.strips {
            let after = strip.silence_in.map_or(last, |(left, _)| left.max(least).min(last));
            strip.silence(Some(after), blend, true);
        }
    }

    /// Slot, effect and dB (see [`crate::Event::Reduction`]). Each counts as reported once the iterator gives it.
    pub(crate) fn take_reductions(&mut self) -> impl Iterator<Item = (usize, EffectId, f32)> {
        let chains = self.strips.iter_mut().enumerate();
        chains
            .filter_map(|(slot, strip)| strip.chain.as_mut().map(|chain| (slot, chain)))
            .flat_map(|(slot, chain)| chain.take_reductions().map(move |(effect, db)| (slot, effect, db)))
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

    /// The busses the effects of any of them listen to, a bit for each.
    pub(crate) fn keys(&self) -> u64 {
        self.strips.iter().filter_map(|strip| strip.chain.as_ref()).fold(0, |keys, chain| keys | chain.keys())
    }

    /// Adds the busses to `out`, a block of the device's buffer with `channels` samples per frame, and notes them in
    /// `keys`.
    pub(crate) fn finish_block(&mut self, out: &mut [f32], channels: usize, keys: &mut Keys) {
        let frames = out.len() / channels.max(1);
        self.strips.iter_mut().for_each(|strip| strip.finish(frames, keys.now()));
        let strips = &self.strips;
        keys.finish_block(frames, |slot| strips.get(slot).filter(|strip| strip.fed)?.buffer.get(..frames));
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
