//! Ducking by level: slots that listen to some voices and lower others only while those sound.
//!
//! A slot sums the voices that feed it, compares the peak of that with its threshold and moves one gain down and back
//! up. Voices carry the slots they feed and those they obey as bits; one that obeys several is lowered by the
//! strongest, its own duck ([`crate::Controller::set_duck`]) being one of them.
//!
//! What a slot hears at one frame moves its gain [`BLOCK_FRAMES`] later (5 ms at 48 kHz), always exactly as many. So
//! everything a block of voices needs is known before the first of them is rendered: neither their order nor the length
//! of the device's buffer is ever heard. A voice is listened to before it is ducked itself, so two that duck each other
//! do not pump.
//!
//! The slots and their buffers are made with the engine; nothing here allocates or frees on the audio thread.

use std::f64::consts::TAU;
use std::time::Duration;

use crate::bus::{BLOCK_FRAMES, Frame, between, progress};
use crate::ramp::{Curve, Ramp};
use crate::voice::{MAX_GAIN, sane_sample};

/// Duck slots the engine has, from 0 on: one for each bit of the masks a voice carries.
pub const MAX_DUCKS: usize = 64;

/// The shortest hold: half a wave of 20 Hz. A slot follows the samples themselves, so with less it would let go
/// between any two peaks of a low tone.
pub(crate) const MIN_DUCK_HOLD: Duration = Duration::from_millis(25);

/// The lowest threshold (−120 dB), so that silence never opens a slot and always lets go of it.
const MIN_THRESHOLD: f32 = 1e-6;

/// Where the low cut begins, in Hz.
const LOW_CUT: f64 = 100.0;

/// How a duck slot listens and what it does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DuckSettings {
    /// What the voices that obey it are lowered to (linear, 0…1; NaN lowers nothing).
    pub gain: f32,
    /// It goes down once the peak of what feeds it reaches this (linear, 1 = full scale, at least −120 dB; NaN: never).
    pub threshold: f32,
    /// It stays down while the peak comes back to this (linear; at most the threshold, which NaN stands for).
    pub release_threshold: f32,
    /// How long it stays down after the last sample that reached the release threshold, at least [`MIN_DUCK_HOLD`].
    pub hold_frames: u32,
    /// The way down, from wherever the gain is. Zero jumps, which clicks on voices that sound.
    pub attack_frames: u32,
    pub attack_curve: Curve,
    /// The way back up, likewise.
    pub release_frames: u32,
    pub release_curve: Curve,
    /// What lies below about 100 Hz (rumble, handling noise) does not count.
    pub low_cut: bool,
}

impl DuckSettings {
    /// With values the slot can use; `min_hold` is [`MIN_DUCK_HOLD`] in frames.
    pub(crate) fn sane(self, min_hold: u32) -> Self {
        let or = |value: f32, instead: f32| if value.is_nan() { instead } else { value };
        let threshold = or(self.threshold, f32::INFINITY).max(MIN_THRESHOLD);
        Self {
            gain: or(self.gain, 1.0).clamp(0.0, 1.0),
            threshold,
            release_threshold: or(self.release_threshold, threshold).clamp(MIN_THRESHOLD, threshold),
            hold_frames: self.hold_frames.max(min_hold),
            ..self
        }
    }

    /// Of a slot not in use.
    const NONE: Self = Self {
        gain: 1.0,
        threshold: MAX_GAIN,
        release_threshold: MAX_GAIN,
        hold_frames: 0,
        attack_frames: 0,
        attack_curve: Curve::LINEAR,
        release_frames: 0,
        release_curve: Curve::LINEAR,
        low_cut: false,
    };
}

/// One stage (12 dB per octave) of the low cut.
#[derive(Clone, Copy)]
struct Stage {
    b0: f64,
    a1: f64,
    a2: f64,
}

/// The low cut: two stages that make a Butterworth filter of 24 dB per octave, so a rumble of 30 Hz at full scale stays
/// under a threshold of −40 dB.
#[derive(Clone, Copy)]
struct LowCut([Stage; 2]);

/// What the low cut remembers of a stereo signal, by stage and side.
type CutMemory = [[[f64; 2]; 2]; 2];

impl LowCut {
    fn new(sample_rate: u32) -> Self {
        let rate = f64::from(sample_rate.max(1));
        let (sin, cos) = (TAU * LOW_CUT.min(rate * 0.45) / rate).sin_cos();
        Self([0.541_196_1, 1.306_563].map(|q| {
            let alpha = sin / (2.0 * q);
            let a0 = 1.0 + alpha;
            Stage { b0: (1.0 + cos) / 2.0 / a0, a1: -2.0 * cos / a0, a2: (1.0 - alpha) / a0 }
        }))
    }

    #[inline]
    fn next(&self, memory: &mut CutMemory, frame: Frame) -> Frame {
        let mut signal = frame.map(f64::from);
        for (stage, memory) in self.0.iter().zip(memory) {
            for (x, z) in signal.iter_mut().zip(memory) {
                let y = stage.b0 * *x + z[0];
                z[0] = -2.0 * stage.b0 * *x - stage.a1 * y + z[1];
                z[1] = stage.b0 * *x - stage.a2 * y;
                *x = y;
            }
        }
        signal.map(|s| s as f32)
    }
}

struct Slot {
    settings: DuckSettings,
    /// It returns to 0 dB and is free then; it listens no more.
    letting_go: bool,
    /// The sum of what feeds it in this block.
    key: [Frame; BLOCK_FRAMES],
    cut: CutMemory,
    /// What it hears is loud enough, or was so within the hold.
    open: bool,
    /// Frames since the last one that was loud enough.
    quiet: u32,
    /// `open` at each of the last [`BLOCK_FRAMES`] frames, in a ring.
    opened: [bool; BLOCK_FRAMES],
    /// The gain is lowered or on its way down.
    down: bool,
    gain: Ramp,
    /// The gain at each frame of this block.
    gains: [f32; BLOCK_FRAMES],
    /// The loudest it heard since the last report.
    peak: f32,
    /// The last report was not of silence at rest, so one of that has to follow it.
    reported: bool,
}

impl Slot {
    const NEW: Self = Self {
        settings: DuckSettings::NONE,
        letting_go: false,
        key: [[0.0; 2]; BLOCK_FRAMES],
        cut: [[[0.0; 2]; 2]; 2],
        open: false,
        quiet: 0,
        opened: [false; BLOCK_FRAMES],
        down: false,
        gain: Ramp::UNITY,
        gains: [1.0; BLOCK_FRAMES],
        peak: 0.0,
        reported: false,
    };

    /// Other settings while it is in use. A changed gain is gone to over `frames`, or within what is left of the attack.
    fn change(&mut self, settings: DuckSettings, frames: u32) {
        if self.down && settings.gain != self.gain.target() {
            self.gain.start(settings.gain, self.gain.left().max(frames), settings.attack_curve);
        }
        self.settings = settings;
        self.letting_go = false;
    }

    fn turn(&mut self, down: bool) {
        self.down = down;
        let s = &self.settings;
        if down {
            self.gain.start(s.gain, s.attack_frames, s.attack_curve);
        } else {
            self.gain.start(1.0, s.release_frames, s.release_curve);
        }
    }

    fn let_go(&mut self) {
        self.letting_go = true;
        self.open = false;
        self.opened.fill(false);
        self.cut = CutMemory::default();
        self.key.fill([0.0; 2]);
        if self.down {
            self.turn(false);
        }
    }

    /// The gains of the next block, from what was heard [`BLOCK_FRAMES`] before; `at` is the block's place in the ring.
    fn begin_block(&mut self, frames: usize, at: usize) {
        self.key.fill([0.0; 2]);
        for i in 0..frames.min(BLOCK_FRAMES) {
            let down = self.opened[(at + i) % BLOCK_FRAMES];
            if down != self.down {
                self.turn(down);
            }
            self.gains[i] = self.gain.tick();
        }
    }

    /// Listens to the block that feeds it now.
    fn finish_block(&mut self, frames: usize, at: usize, low_cut: &LowCut) {
        if self.letting_go {
            return;
        }
        for (i, &frame) in self.key.iter().take(frames).enumerate() {
            // The filter always runs, so switching it on is not heard as a jump.
            let cut = low_cut.next(&mut self.cut, frame);
            let [l, r] = if self.settings.low_cut { cut } else { frame };
            let level = l.abs().max(r.abs());
            self.peak = self.peak.max(level);
            if level >= if self.open { self.settings.release_threshold } else { self.settings.threshold } {
                (self.open, self.quiet) = (true, 0);
            } else if self.open {
                self.quiet += 1;
                self.open = self.quiet < self.settings.hold_frames;
            }
            self.opened[(at + i) % BLOCK_FRAMES] = self.open;
        }
        // What fades away in the filter would end in numbers so small that they are slow to work with.
        for z in self.cut.as_flattened_mut().as_flattened_mut() {
            if z.abs() < 1e-15 {
                *z = 0.0;
            }
        }
    }

    /// Level and whether it is down, if there is something to report.
    fn report(&mut self) -> Option<(f32, bool)> {
        let peak = std::mem::take(&mut self.peak);
        let active = peak > 0.0 || self.down;
        let due = active || self.reported;
        self.reported = active;
        due.then_some((peak, self.down))
    }
}

/// The slots whose bits are set in `mask`.
fn bits(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let slot = (mask != 0).then(|| mask.trailing_zeros() as usize)?;
        mask &= mask - 1;
        Some(slot)
    })
}

/// All duck slots.
pub(crate) struct Ducks {
    slots: Box<[Slot]>,
    /// A bit for each slot in use, also while it is let go; only those are looked at.
    used: u64,
    /// Place of the next frame in the slots' rings.
    at: usize,
    low_cut: LowCut,
}

impl Ducks {
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            slots: (0..MAX_DUCKS).map(|_| Slot::NEW).collect(),
            used: 0,
            at: 0,
            low_cut: LowCut::new(sample_rate),
        }
    }

    /// A bit for each slot in use.
    pub(crate) fn used(&self) -> u64 {
        self.used
    }

    /// Takes `slot` into use, or changes it (see [`crate::Controller::set_duck_slot`]).
    pub(crate) fn set(&mut self, slot: usize, settings: DuckSettings, frames: u32) {
        let Some(s) = self.slots.get_mut(slot) else { return };
        if self.used & 1 << slot == 0 {
            *s = Slot { settings, ..Slot::NEW };
            self.used |= 1 << slot;
        } else {
            s.change(settings, frames);
        }
    }

    /// Lets `slot` return to 0 dB, to be free then.
    pub(crate) fn let_go(&mut self, slot: usize) {
        if let Some(s) = self.slots.get_mut(slot)
            && self.used & 1 << slot != 0
        {
            s.let_go();
        }
    }

    /// The slots let go that are back at 0 dB. Each is free once the iterator gives it.
    pub(crate) fn take_free(&mut self) -> impl Iterator<Item = usize> {
        let (slots, used) = (&self.slots, &mut self.used);
        bits(*used).filter(move |&slot| {
            let free = slots.get(slot).is_some_and(|s| s.letting_go && s.gain.is_done());
            if free {
                *used &= !(1 << slot);
            }
            free
        })
    }

    /// Slot, level and whether it is down, of those with something to report (see [`crate::Event::DuckLevel`]). Each
    /// counts as reported once the iterator gives it.
    pub(crate) fn take_levels(&mut self) -> impl Iterator<Item = (usize, f32, bool)> {
        let used = self.used;
        let slots = self.slots.iter_mut().enumerate().filter(move |(slot, _)| used & 1 << slot != 0);
        slots.filter_map(|(slot, s)| s.report().map(|(level, down)| (slot, level, down)))
    }

    /// Before the voices of a block of `frames` (at most [`BLOCK_FRAMES`]) are rendered.
    pub(crate) fn begin_block(&mut self, frames: usize) {
        for slot in bits(self.used) {
            if let Some(s) = self.slots.get_mut(slot) {
                s.begin_block(frames, self.at);
            }
        }
    }

    /// After them.
    pub(crate) fn finish_block(&mut self, frames: usize) {
        for slot in bits(self.used) {
            if let Some(s) = self.slots.get_mut(slot) {
                s.finish_block(frames, self.at, &self.low_cut);
            }
        }
        self.at = (self.at + frames) % BLOCK_FRAMES;
    }

    /// The gain at each frame of this block for a voice that obeys these slots: of the strongest.
    pub(crate) fn read(&self, obeys: u64, links: &mut [Link]) {
        links.iter_mut().for_each(|link| link.gain = 1.0);
        for s in bits(obeys & self.used).filter_map(|slot| self.slots.get(slot)) {
            for (link, &gain) in links.iter_mut().zip(&s.gains) {
                link.gain = link.gain.min(gain);
            }
        }
    }

    /// Lets these slots hear what a voice played in this block, from its first frame on.
    pub(crate) fn feed(&mut self, feeds: u64, links: &[Link]) {
        for slot in bits(feeds & self.used) {
            let Some(s) = self.slots.get_mut(slot).filter(|s| !s.letting_go) else { continue };
            for (sum, link) in s.key.iter_mut().zip(links) {
                sum[0] += sane_sample(link.key[0]);
                sum[1] += sane_sample(link.key[1]);
            }
        }
    }

    /// The gain for a voice that obeys these slots at the next frame.
    fn gain(&self, obeys: u64) -> f32 {
        let slots = bits(obeys & self.used).filter_map(|slot| self.slots.get(slot));
        slots.fold(1.0, |gain, s| gain.min(s.gain.value()))
    }
}

/// What passes between a voice and the slots at one frame.
#[derive(Clone, Copy, Default)]
pub(crate) struct Link {
    /// To the voice: the gain of the slots it obeys.
    pub(crate) gain: f32,
    /// From the voice: what the slots it feeds hear.
    pub(crate) key: Frame,
}

/// The slots of a voice.
pub(crate) struct DuckLinks {
    feeds: u64,
    obeys: u64,
    /// The gain it had when the slots it obeys were changed, and how much of the way from there is done.
    from: f32,
    share: Ramp,
    /// Whether any of this matters in the block being rendered.
    active: bool,
}

impl DuckLinks {
    /// A voice at the level of its slots from its first frame.
    pub(crate) fn new(feeds: u64, obeys: u64) -> Self {
        Self { feeds, obeys, from: 1.0, share: Ramp::UNITY, active: false }
    }

    /// Other slots; the level blends over `frames`.
    pub(crate) fn set(&mut self, feeds: u64, obeys: u64, frames: u32, ducks: &Ducks) {
        self.feeds = feeds;
        if obeys != self.obeys {
            self.from = self.gain(ducks);
            self.obeys = obeys;
            self.share = progress(frames);
        }
    }

    /// Forgets the slots without a bit in `used`, which are back at 0 dB.
    pub(crate) fn keep(&mut self, used: u64) {
        self.feeds &= used;
        self.obeys &= used;
    }

    pub(crate) fn feeds(&self) -> u64 {
        self.feeds
    }

    pub(crate) fn obeys(&self) -> u64 {
        self.obeys
    }

    /// The gain at the next frame.
    pub(crate) fn gain(&self, ducks: &Ducks) -> f32 {
        between(self.from, ducks.gain(self.obeys), self.share.value())
    }

    /// Before a block of the voice; false if it has nothing to do with any slot.
    pub(crate) fn begin_block(&mut self) -> bool {
        self.active = self.feeds | self.obeys != 0 || !self.share.is_done();
        self.active
    }

    /// Whether the block being rendered needs [`DuckLinks::next`].
    #[inline]
    pub(crate) fn is_active(&self) -> bool {
        self.active
    }

    /// The voice's gain where that of its slots is `gain`, then one frame ahead.
    #[inline]
    pub(crate) fn next(&mut self, gain: f32) -> f32 {
        between(self.from, gain, self.share.tick())
    }
}
