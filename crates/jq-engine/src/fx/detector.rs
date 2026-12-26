//! What an effect that acts by level goes by ([`Detector`]): what it hears, its own signal or a bus ([`Key`]), cut at both
//! ends, and how loud that is in each frame. Nothing of it reaches the signal.

use crate::bus::{BLOCK_FRAMES, Frame, MAX_BUSSES};
use crate::filter::Cuts;
use crate::memory::filled;
use crate::meter::peak_of;
use crate::ramp::{Curve, Ramp};

use super::keys::KeyAt;
use super::settings::{Key, Values, detector_cuts};

/// The louder side, so that both are lowered together and the image stays where it is.
#[inline]
pub(super) fn loudest([l, r]: Frame) -> f32 {
    l.abs().max(r.abs())
}

/// Seconds in which a cut comes in or goes.
const BLEND: f32 = 0.02;

pub(super) struct Detector {
    key: Key,
    cuts: Cuts,
    /// What it hears of a run, once that is not the signal itself.
    heard: Box<[Frame]>,
    levels: Box<[f32]>,
    /// The level given last, and how far that of another key has taken over from `before`.
    level: f32,
    before: f32,
    share: Ramp,
    /// Frames before that begins: a bus nobody has listened to is heard only after them.
    wait: usize,
    /// The loudest of that on each side since it was last taken; only while it is not the signal itself.
    peak: Option<Frame>,
}

impl Detector {
    pub(super) fn new(rate: f32) -> Self {
        Self {
            key: Key::Own,
            cuts: Cuts::new(rate, (BLEND * rate) as u32),
            heard: filled([0.0; 2], BLOCK_FRAMES).into(),
            levels: filled(0.0, BLOCK_FRAMES).into(),
            level: 0.0,
            before: 0.0,
            share: Ramp::constant(1.0),
            wait: 0,
            peak: None,
        }
    }

    /// The level of another `key` takes over from the one before over `frames`, as the values go to theirs.
    pub(super) fn aim(&mut self, values: &Values, key: Key, frames: u32) {
        let [low, high] = detector_cuts(values);
        self.cuts.aim(low, high, frames);
        if key != self.key {
            (self.key, self.before, self.share) = (key, self.level, Ramp::constant(0.0));
            self.share.start(1.0, frames, Curve::LINEAR);
            self.wait = if frames > 0 && matches!(key, Key::Bus(_)) { BLOCK_FRAMES } else { 0 };
        }
    }

    /// There is nothing it could ever hear. (A bus that is only silent is something.)
    pub(super) fn is_deaf(&self) -> bool {
        match self.key {
            Key::Own => false,
            Key::Bus(slot) => slot >= MAX_BUSSES,
            Key::Nothing => true,
        }
    }

    /// Frames until the level is that of its key alone.
    pub(super) fn unsettled(&self) -> usize {
        self.wait + self.share.left() as usize
    }

    /// It does not hear the signal it works on.
    pub(super) fn is_keyed(&self) -> bool {
        self.key != Key::Own
    }

    /// The level in each of `frames` (at most [`BLOCK_FRAMES`]), of which it changes nothing; `keys` is what can be
    /// heard of the busses from the first of them on.
    pub(super) fn levels(&mut self, frames: &[Frame], keys: KeyAt) -> &[f32] {
        let levels = &mut self.levels[..frames.len()];
        let heard = if self.key == Key::Own && self.cuts.are_flat() {
            frames
        } else {
            let heard = &mut self.heard[..frames.len()];
            match self.key {
                Key::Own => heard.copy_from_slice(frames),
                Key::Bus(slot) => keys.read(slot, heard),
                Key::Nothing => heard.fill([0.0; 2]),
            }
            if !self.cuts.are_flat() {
                self.cuts.run(heard);
            }
            let [left, right] = self.peak.unwrap_or_default();
            let own = peak_of(heard);
            self.peak = Some([left.max(own[0]), right.max(own[1])]);
            heard
        };
        levels.iter_mut().zip(heard).for_each(|(level, frame)| *level = loudest(*frame));
        if !self.share.is_done() {
            let waited = self.wait.min(levels.len());
            self.wait -= waited;
            levels[..waited].fill(self.before);
            for level in &mut levels[waited..] {
                *level = self.before + (*level - self.before) * self.share.tick();
            }
        }
        self.level = levels.last().copied().unwrap_or(self.level);
        levels
    }

    /// The loudest it has heard on each side since the last call; `None` if that was the signal itself.
    pub(super) fn take_peak(&mut self) -> Option<Frame> {
        self.peak.take()
    }

    /// Forgets what it has heard.
    pub(super) fn clear(&mut self) {
        self.cuts.clear();
        (self.level, self.share) = (0.0, Ramp::constant(1.0));
    }
}
