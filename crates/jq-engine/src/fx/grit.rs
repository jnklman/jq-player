//! What a cheap digital device does to a sound: few samples a second, each in few bits. The part of a Lo-Fi behind its
//! drive.
//!
//! **Samples.** All that the lower rate cannot carry is cut first, so hardly anything is folded back; then each sample is
//! held until the next, which leaves the images above half that rate that make the sound of it. The cut has the
//! steepness of a telephone's and no look-ahead. A sample falls between two frames wherever the rate does not divide that
//! of the device: it is taken there, and its step is laid between them by how much of the frame it fills, or the steps
//! would tremble and beat. This makes the steps come one frame after the filter.
//!
//! **Bits.** The steps are those of a telephone line (mu law): fine where the sound is quiet and coarse where it is loud,
//! so that what they add goes with the sound. What is quieter than the first step stays as it is: a fading tail goes to
//! silence without a rattle.

use crate::bus::Frame;
use crate::filter::{Coefs, FLATTEST, Filter, STAGES};

use super::line::Glide;
use super::settings::{BandShape, FULL_BIT_DEPTH, FULL_SAMPLE_RATE, MAX_ORDER};

/// How much finer the steps are in the quiet, as on telephone lines.
const MU: f32 = 255.0;

/// The level (−6 dBFS) up to which the bits reach. What is louder is not clipped, but goes on in steps that grow alike.
const REACH: f32 = 0.5;

/// What is cut before a sample is taken, by the sample rate: at 8 kHz all above 3.7 kHz.
const CARRIED: f32 = 0.4625;

/// Frames worked on at a time.
const PART: usize = 32;

/// `sample` on the nearest of the steps, of which there are `count` up to [`REACH`].
#[inline]
fn stepped(sample: f32, count: f32) -> f32 {
    let whole = MU.ln_1p();
    let at = (sample.abs() * (MU / REACH)).ln_1p() / whole * count;
    if at < 1.0 {
        return sample;
    }
    let step = (at.floor() + 0.5) / count;
    ((step * whole).exp_m1() * (REACH / MU)).copysign(sample)
}

/// How many steps that many bits have, one of which is the sign.
fn steps_of(bit_depth: f32) -> f32 {
    (bit_depth - 1.0).exp2()
}

/// What the last frames (the newest first) have `late` frames (0 … 1) before the newest.
#[inline]
fn between(past: &[Frame; 4], late: f32) -> Frame {
    let [one, two, three] = [1.0, 2.0, 3.0].map(|frames| frames - late);
    let shares = [
        one * two * three / 6.0,
        late * two * three / 2.0,
        -late * one * three / 2.0,
        late * one * two / 6.0,
    ];
    std::array::from_fn(|side| past.iter().zip(shares).map(|(frame, share)| frame[side] * share).sum())
}

pub(super) struct Grit {
    /// [`steps_of`] the bits; at the most there are none.
    steps: Glide,
    /// Whether samples are held, and how much of that is heard.
    holds: bool,
    share: Glide,
    /// Samples per frame: on the way, and where that goes.
    pace: Glide,
    paced: f64,
    /// How much of the time until the next sample is over, 0 … 1.
    phase: f64,
    cut: [Filter; STAGES],
    /// What came out of the cut last, the newest first.
    past: [Frame; 4],
    held: Frame,
    /// Frames in which the holding comes in or goes.
    blend: u32,
    rate: f32,
}

impl Grit {
    pub(super) fn new(rate: f32, blend: u32) -> Self {
        Self {
            steps: Glide::at(steps_of(FULL_BIT_DEPTH)),
            holds: false,
            share: Glide::default(),
            pace: Glide::at(1.0),
            paced: 1.0,
            phase: 0.0,
            cut: [Filter::OFF; STAGES],
            past: [[0.0; 2]; 4],
            held: [0.0; 2],
            blend,
            rate,
        }
    }

    /// `sample_rate`: as the logarithm to base 2 of Hz.
    pub(super) fn aim(&mut self, bit_depth: f32, sample_rate: f32, frames: u32) {
        self.steps.aim(steps_of(bit_depth), frames);
        let hz = sample_rate.exp2();
        // (More samples than there are cannot be held.)
        let holds = sample_rate < FULL_SAMPLE_RATE.log2() && hz < self.rate;
        if holds || self.is_holding() {
            // One that begins has nothing to come from.
            let glide = if self.is_holding() { frames } else { 0 };
            // (Without the last digits, which the logarithm has blurred: the places of the steps would wander off.)
            self.paced = ((f64::from(hz) * 10.0).round() / 10.0 / f64::from(self.rate)).min(1.0);
            self.pace.aim(self.paced as f32, glide);
            let shape = BandShape::HighCut(MAX_ORDER);
            let coefs = Coefs::band(shape, f64::from(hz * CARRIED), 0.0, FLATTEST, f64::from(self.rate));
            for (filter, coefs) in self.cut.iter_mut().zip(coefs) {
                filter.aim(Some(shape), coefs, glide);
            }
        }
        if holds != self.holds || frames == 0 {
            self.holds = holds;
            self.share.aim(f32::from(holds), if frames > 0 { self.blend } else { 0 });
        }
    }

    fn is_holding(&self) -> bool {
        !self.share.rests_at(0.0)
    }

    fn is_stepping(&self) -> bool {
        !self.steps.rests_at(steps_of(FULL_BIT_DEPTH))
    }

    pub(super) fn run(&mut self, frames: &mut [Frame]) {
        if self.is_holding() {
            frames.chunks_mut(PART).for_each(|part| self.hold(part));
            if !self.is_holding() {
                self.clear();
            }
        } else if self.is_stepping() {
            for frame in frames {
                let count = self.steps.next();
                *frame = frame.map(|sample| stepped(sample, count));
            }
        }
    }

    /// Of at most [`PART`] frames.
    fn hold(&mut self, frames: &mut [Frame]) {
        let stepping = self.is_stepping();
        let mut room = [[0.0; 2]; PART];
        let narrow = &mut room[..frames.len()];
        narrow.copy_from_slice(frames);
        self.cut.iter_mut().for_each(|filter| filter.run(narrow));
        for (frame, narrow) in frames.iter_mut().zip(narrow) {
            let (count, share, pace) = (self.steps.next(), self.share.next(), f64::from(self.pace.next()));
            let pace = if self.pace.is_done() { self.paced } else { pace };
            let step =
                |frame: Frame| if stepping { frame.map(|sample| stepped(sample, count)) } else { frame };
            self.past = [*narrow, self.past[0], self.past[1], self.past[2]];
            self.phase += pace;
            let mut heard = self.held;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
                let late = (self.phase / pace).min(1.0) as f32;
                let next = step(between(&self.past, late));
                heard = [0, 1].map(|side| heard[side] + (next[side] - heard[side]) * late);
                self.held = next;
            }
            *frame = if share == 1.0 {
                heard
            } else {
                let own = step(*frame);
                [0, 1].map(|side| own[side] + (heard[side] - own[side]) * share)
            };
        }
    }

    /// Frames for which silence may come out of it before what it still holds does: until the cut has let it through and
    /// a sample is taken of it.
    pub(super) fn memory(&self) -> u32 {
        if self.is_holding() { (4.0 / self.pace.now()).ceil() as u32 } else { 0 }
    }

    pub(super) fn clear(&mut self) {
        self.cut.iter_mut().for_each(Filter::clear);
        (self.phase, self.past, self.held) = (0.0, [[0.0; 2]; 4], [0.0; 2]);
    }

    /// Lowers what it still holds of what it has heard to `level` of that.
    pub(super) fn lower(&mut self, level: f32) {
        self.cut.iter_mut().for_each(|filter| filter.lower(level));
        for held in self.past.iter_mut().chain([&mut self.held]) {
            *held = held.map(|held| held * level);
        }
    }
}
