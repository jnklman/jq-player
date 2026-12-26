//! How long a tail may last: some would go on for minutes, or for ever.

use std::time::Duration;

use crate::frames_of;
use crate::ramp::{Curve, Ramp};

/// After so long without anything to hear, what still comes out of a chain of effects is over, the last
/// [`FADE`] of it faded out.
pub const LONGEST_TAIL: Duration = Duration::from_secs(30);

/// The fade at its end.
const FADE: Duration = Duration::from_secs(5);

/// The time since a chain was last given something to hear, and the level that follows from it. It counts only frames
/// that are played: a paused tail stands still.
#[derive(Clone, Copy)]
pub(super) struct Longest {
    /// Frames since then.
    unfed: u32,
    /// Frames of that before the fade, and of the fade.
    full: u32,
    fade: u32,
    level: Ramp,
}

impl Longest {
    pub(super) fn new(sample_rate: u32) -> Self {
        Self {
            unfed: 0,
            full: frames_of(LONGEST_TAIL - FADE, sample_rate),
            fade: frames_of(FADE, sample_rate).max(1),
            level: Ramp::constant(1.0),
        }
    }

    pub(super) fn is_fading(&self) -> bool {
        self.unfed >= self.full
    }

    pub(super) fn is_over(&self) -> bool {
        self.unfed >= self.full + self.fade
    }

    /// Frames to the beginning of the fade, or to its end.
    pub(super) fn left(&self) -> usize {
        let to = if self.is_fading() { self.full + self.fade } else { self.full };
        (to - self.unfed) as usize
    }

    /// The level of the next frame, in the fade.
    #[inline]
    pub(super) fn tick(&mut self) -> f32 {
        self.level.tick()
    }

    pub(super) fn level(&self) -> f32 {
        self.level.value()
    }

    /// Something was heard, but for the last `silent` frames.
    pub(super) fn restart(&mut self, silent: usize) {
        if self.is_fading() {
            self.level = Ramp::constant(1.0);
        }
        self.unfed = silent as u32;
    }

    /// Another `frames` without anything, at most those [`Longest::left`].
    pub(super) fn pass(&mut self, frames: usize) {
        let before = self.is_fading();
        self.unfed += frames as u32;
        if self.is_fading() && !before {
            self.level.start(0.0, self.fade, Curve::S);
        }
    }
}
