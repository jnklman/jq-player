//! The two sides of a signal: which of them is heard where, their polarity and how wide they stand apart.
//!
//! In that order: the source, swapped sides, the polarity, the width. 100 % of it change nothing, to the bit. The middle
//! (L + R) / 2 stays as loud at each width, only the difference of the sides changes: at 0 both sides have the
//! middle, so what is the same on both keeps its level; at 200 % the difference is twice as large.
//!
//! Blended in or out over a time, it is the width that goes there from 100 % or back. The choices cannot go halfway, as a
//! signal and its inverse add up to silence there: they change at the start of the way, within a short blend.

use crate::bus::Frame;

use super::line::Glides;
use super::settings::{StereoChoices, Values, WIDTH};

/// How much of the left and right that come in there is in the left and right.
type Sides = [f32; 4];

const UNCHANGED: Sides = [1.0, 0.0, 0.0, 1.0];

pub(super) struct Stereo {
    width: Glides<1>,
    sides: Glides<4>,
}

fn sides_of(StereoChoices { source, swap, invert }: StereoChoices) -> Sides {
    use super::settings::StereoSource as S;
    let (left, right) = match source {
        S::Both => ([1.0, 0.0], [0.0, 1.0]),
        S::Left => ([1.0, 0.0], [1.0, 0.0]),
        S::Right => ([0.0, 1.0], [0.0, 1.0]),
    };
    let (left, right) = if swap { (right, left) } else { (left, right) };
    let signs = invert.map(|inverted| if inverted { -1.0 } else { 1.0 });
    [left[0] * signs[0], left[1] * signs[0], right[0] * signs[1], right[1] * signs[1]]
}

impl Stereo {
    pub(super) fn new() -> Self {
        let mut stereo = Self { width: Glides::default(), sides: Glides::default() };
        stereo.width.aim([1.0], 0);
        stereo.sides.aim(UNCHANGED, 0);
        stereo
    }

    pub(super) fn aim(&mut self, values: &Values, frames: u32) {
        self.width.aim([values[WIDTH]], frames);
    }

    /// Goes over to `choices`; `None` for those that change nothing. On its way there already, it goes on as it does.
    pub(super) fn choose(&mut self, choices: Option<StereoChoices>, frames: u32) {
        let to = choices.map_or(UNCHANGED, sides_of);
        if frames == 0 || self.sides.target() != to {
            self.sides.aim(to, frames);
        }
    }

    /// Is there within `frames`, however long it was to take.
    pub(super) fn hurry(&mut self, frames: u32) {
        if self.sides.left() > frames as usize {
            self.sides.aim(self.sides.target(), frames);
        }
    }

    /// Lets time pass in which it hears nothing.
    pub(super) fn skip(&mut self, frames: usize) {
        self.sides.pass(frames);
    }

    /// `share` is how much of it is heard in each frame, 0 … 1; `whole` that this is all of it all along.
    pub(super) fn run(&mut self, frames: &mut [Frame], whole: bool, mut share: impl FnMut() -> f32) {
        let mut from = 0;
        while from < frames.len() {
            let left = [self.width.left(), self.sides.left()].into_iter().filter(|&left| left > 0);
            let rest = &mut frames[from..];
            let length = left.min().unwrap_or(rest.len()).min(rest.len());
            let stands = self.width.left() == 0 && self.sides.left() == 0;
            let ([mut width], [wider]) = self.width.pass(length);
            let (mut sides, more) = self.sides.pass(length);
            from += length;
            if stands && whole {
                if width != 1.0 || sides != UNCHANGED {
                    rest[..length].iter_mut().for_each(|frame| *frame = placed(*frame, width, &sides));
                }
                continue;
            }
            for frame in &mut rest[..length] {
                let heard = if whole { width } else { 1.0 + (width - 1.0) * share() };
                *frame = placed(*frame, heard, &sides);
                width += wider;
                sides.iter_mut().zip(more).for_each(|(side, more)| *side += more);
            }
        }
    }
}

#[inline]
fn placed([l, r]: Frame, width: f32, sides: &Sides) -> Frame {
    let (left, right) = (l * sides[0] + r * sides[1], l * sides[2] + r * sides[3]);
    let (near, far) = ((1.0 + width) * 0.5, (1.0 - width) * 0.5);
    [left * near + right * far, right * near + left * far]
}
