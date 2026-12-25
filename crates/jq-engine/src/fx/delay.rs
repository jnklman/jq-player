//! The delay: echoes that come back at the same distance, each a little quieter and duller.

use crate::bus::Frame;

use super::line::{Glide, Line, Tap, dry_wet, flushed, one_pole};
use super::settings::Values;

/// Blend over to a new time, in seconds.
const BLEND: f32 = 0.05;

pub(super) struct Delay {
    line: Line<Frame>,
    tap: Tap,
    dull: Frame,
    feedback: Glide,
    tone: Glide,
    /// 0: each side by itself; 1: the echoes go from side to side.
    cross: Glide,
    /// Level of what goes into the line.
    intake: Glide,
    dry: Glide,
    wet: Glide,
    rate: f32,
}

impl Delay {
    /// With `memory` seconds.
    pub(super) fn new(rate: f32, memory: f32) -> Self {
        Self {
            line: Line::new((memory * rate).ceil() as usize + 1),
            tap: Tap::new((BLEND * rate) as u32),
            dull: [0.0; 2],
            feedback: Glide::default(),
            tone: Glide::default(),
            cross: Glide::default(),
            intake: Glide::at(1.0),
            dry: Glide::default(),
            wet: Glide::default(),
            rate,
        }
    }

    pub(super) fn aim(&mut self, values: &Values, frames: u32) {
        let [time, feedback, tone, cross, mix, ..] = *values;
        let back = ((time * self.rate).round() as usize).min(self.line.len());
        self.tap.aim(back, frames > 0);
        let (dry, wet) = dry_wet(mix);
        self.feedback.aim(feedback, frames);
        self.tone.aim(one_pole(tone.exp2(), self.rate), frames);
        self.cross.aim(cross, frames);
        self.dry.aim(dry, frames);
        self.wet.aim(wet, frames);
    }

    pub(super) fn run(&mut self, frames: &mut [Frame]) {
        for frame in frames {
            let echo = self.tap.read(&self.line);
            let (feedback, tone, cross) = (self.feedback.next(), self.tone.next(), self.cross.next());
            for (dull, echo) in self.dull.iter_mut().zip(echo) {
                *dull = flushed(*dull + tone * (echo - *dull));
            }
            let intake = self.intake.next();
            let ([l, r], [dl, dr]) = (frame.map(|sample| sample * intake), self.dull);
            // From side to side both begin on the left.
            let (into_left, into_right) = (l + ((l + r) * 0.5 - l) * cross, r * (1.0 - cross));
            self.line.write([
                into_left + feedback * (dl + (dr - dl) * cross),
                into_right + feedback * (dr + (dl - dr) * cross),
            ]);
            let (dry, wet) = (self.dry.next(), self.wet.next());
            *frame = [frame[0] * dry + echo[0] * wet, frame[1] * dry + echo[1] * wet];
        }
    }

    /// Takes in what it hears from now on from silence up, over `frames`: what begins in the middle of a sound would
    /// otherwise click each time it comes back.
    pub(super) fn begin(&mut self, frames: u32) {
        self.intake = Glide::at(0.0);
        self.intake.aim(1.0, frames);
    }

    /// Goes on with the memory of `other`, which is larger, and what it holds itself.
    pub(super) fn grow(&mut self, other: &mut Self) {
        self.line.grow(&mut other.line);
    }

    pub(super) fn clear(&mut self) {
        self.line.clear();
        self.dull = [0.0; 2];
    }

    pub(super) fn memory(&self) -> u32 {
        self.tap.furthest() as u32 + 1
    }
}
