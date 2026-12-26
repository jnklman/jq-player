//! Compressor and limiter: a level followed on both sides together ([`loudest`]). A compressor may go by a bus; it then
//! follows that also while nothing plays through it.

use crate::bus::Frame;
use crate::ramp::{db_to_gain, gain_to_db};

use super::detector::{Detector, loudest};
use super::keys::KeyAt;
use super::line::{Glide, flushed, per_frame};
use super::settings::{Key, Values};

pub(super) struct Compressor {
    detector: Detector,
    lowering: Lowering,
    rate: f32,
}

/// From the level to the gain.
struct Lowering {
    threshold: Glide,
    /// How much of what is above the threshold is taken away.
    slope: Glide,
    /// Width of the bend at the threshold, in dB.
    knee: Glide,
    gain: Glide,
    attack: f32,
    release: f32,
    /// What is taken away now, in dB, and the most of it in the last run.
    down: f32,
    most: f32,
}

impl Lowering {
    #[inline]
    fn tick(&mut self, level: f32) -> f32 {
        let over = 20.0 * level.max(1e-6).log10() - self.threshold.next();
        let knee = self.knee.next();
        let above = if over > knee / 2.0 {
            over
        } else if over > knee / -2.0 {
            let bent = over + knee / 2.0;
            bent * bent / (2.0 * knee)
        } else {
            0.0
        };
        let wanted = above * self.slope.next();
        let share = if wanted > self.down { self.attack } else { self.release };
        self.down = flushed(self.down + share * (wanted - self.down));
        self.most = self.most.max(self.down);
        10f32.powf(self.down / -20.0) * self.gain.next()
    }
}

impl Compressor {
    pub(super) fn new(rate: f32) -> Self {
        Self {
            detector: Detector::new(rate),
            lowering: Lowering {
                threshold: Glide::default(),
                slope: Glide::default(),
                knee: Glide::default(),
                gain: Glide::default(),
                attack: 1.0,
                release: 1.0,
                down: 0.0,
                most: 0.0,
            },
            rate,
        }
    }

    pub(super) fn aim(&mut self, values: &Values, key: Key, frames: u32) {
        let [threshold, ratio, attack, release, _, _, gain_db, knee, ..] = *values;
        self.detector.aim(values, key, frames);
        let lowering = &mut self.lowering;
        lowering.threshold.aim(threshold, frames);
        lowering.slope.aim(1.0 - 1.0 / ratio, frames);
        lowering.knee.aim(knee, frames);
        lowering.gain.aim(db_to_gain(gain_db), frames);
        (lowering.attack, lowering.release) = (per_frame(attack, self.rate), per_frame(release, self.rate));
    }

    pub(super) fn run(&mut self, frames: &mut [Frame], keys: KeyAt) {
        self.lowering.most = 0.0;
        let levels = self.detector.levels(frames, keys);
        for (frame, level) in frames.iter_mut().zip(levels) {
            let gain = self.lowering.tick(*level);
            *frame = frame.map(|sample| sample * gain);
        }
    }

    /// It goes by something else than the signal it works on.
    pub(super) fn is_keyed(&self) -> bool {
        self.detector.is_keyed()
    }

    /// Forgets what it has heard of the signal, which is nothing if it is keyed.
    pub(super) fn clear(&mut self) {
        if !self.is_keyed() {
            self.rest();
        }
    }

    /// It still takes something away.
    pub(super) fn is_down(&self) -> bool {
        self.lowering.down > 0.0
    }

    /// Takes nothing away any more.
    pub(super) fn rest(&mut self) {
        self.lowering.down = 0.0;
        self.detector.clear();
    }

    /// The most the last run took away, in dB.
    pub(super) fn reduction(&self) -> f32 {
        self.lowering.most
    }

    /// See [`Detector::take_peak`].
    pub(super) fn take_heard(&mut self) -> Option<Frame> {
        self.detector.take_peak()
    }
}

pub(super) struct Limiter {
    ceiling: Glide,
    release: f32,
    /// The share taken away now, and the most of it in the last run. (Not the gain: close to 1 that would stop short, as
    /// the steps of its way back get too small for a float.)
    down: f32,
    most: f32,
    rate: f32,
}

impl Limiter {
    pub(super) fn new(rate: f32) -> Self {
        Self { ceiling: Glide::default(), release: 1.0, down: 0.0, most: 0.0, rate }
    }

    pub(super) fn aim(&mut self, values: &Values, frames: u32) {
        let [ceiling_db, _, _, release, ..] = *values;
        self.ceiling.aim(db_to_gain(ceiling_db), frames);
        self.release = per_frame(release, self.rate);
    }

    pub(super) fn run(&mut self, frames: &mut [Frame]) {
        self.most = 0.0;
        for frame in frames {
            let (ceiling, peak) = (self.ceiling.next(), loudest(*frame));
            let back = self.down * (1.0 - self.release);
            let back = if back < 1e-6 { 0.0 } else { back };
            self.down = if peak * (1.0 - back) > ceiling { 1.0 - ceiling / peak } else { back };
            self.most = self.most.max(self.down);
            if self.down > 0.0 {
                let gain = 1.0 - self.down;
                *frame = frame.map(|sample| (sample * gain).clamp(-ceiling, ceiling));
            }
        }
    }

    pub(super) fn clear(&mut self) {
        self.down = 0.0;
    }

    /// It still takes something away.
    pub(super) fn is_down(&self) -> bool {
        self.down > 0.0
    }

    /// The most the last run took away, in dB.
    pub(super) fn reduction(&self) -> f32 {
        // (Of an absurd level nothing is left within a float's precision: at most 120 dB, never infinite.)
        if self.most > 0.0 { -gain_to_db((1.0 - self.most).max(1e-6)) } else { 0.0 }
    }
}
