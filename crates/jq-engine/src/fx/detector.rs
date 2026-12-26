//! What an effect that acts by level goes by ([`Detector`]): what it hears, cut at both ends, and how loud that is in
//! each frame. Nothing of it reaches the signal.

use crate::bus::{BLOCK_FRAMES, Frame};
use crate::filter::Cuts;
use crate::meter::peak_of;

use super::settings::{Values, detector_cuts};

/// The louder side, so that both are lowered together and the image stays where it is.
#[inline]
pub(super) fn loudest([l, r]: Frame) -> f32 {
    l.abs().max(r.abs())
}

/// Seconds in which a cut comes in or goes.
const BLEND: f32 = 0.02;

pub(super) struct Detector {
    cuts: Cuts,
    /// What it hears of a run, once that is not the signal itself.
    heard: Box<[Frame]>,
    levels: Box<[f32]>,
    /// The loudest of that on each side since it was last taken; only while it is not the signal itself.
    peak: Option<Frame>,
}

impl Detector {
    pub(super) fn new(rate: f32) -> Self {
        Self {
            cuts: Cuts::new(rate, (BLEND * rate) as u32),
            heard: vec![[0.0; 2]; BLOCK_FRAMES].into(),
            levels: vec![0.0; BLOCK_FRAMES].into(),
            peak: None,
        }
    }

    pub(super) fn aim(&mut self, values: &Values, frames: u32) {
        let [low, high] = detector_cuts(values);
        self.cuts.aim(low, high, frames);
    }

    /// The level in each of `frames` (at most [`BLOCK_FRAMES`]), of which it changes nothing.
    pub(super) fn levels(&mut self, frames: &[Frame]) -> &[f32] {
        let levels = &mut self.levels[..frames.len()];
        let heard = if self.cuts.are_flat() {
            frames
        } else {
            let heard = &mut self.heard[..frames.len()];
            heard.copy_from_slice(frames);
            self.cuts.run(heard);
            let [left, right] = self.peak.unwrap_or_default();
            let own = peak_of(heard);
            self.peak = Some([left.max(own[0]), right.max(own[1])]);
            heard
        };
        levels.iter_mut().zip(heard).for_each(|(level, frame)| *level = loudest(*frame));
        levels
    }

    /// The loudest it has heard on each side since the last call; `None` if that was the signal itself.
    pub(super) fn take_peak(&mut self) -> Option<Frame> {
        self.peak.take()
    }

    /// Forgets what it has heard.
    pub(super) fn clear(&mut self) {
        self.cuts.clear();
    }
}
