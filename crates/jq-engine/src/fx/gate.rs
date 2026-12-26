//! The gate: a level followed on both sides together opens it, and what is quieter is lowered.
//!
//! It opens at its threshold and stays open down to [`GATE_HYSTERESIS_DB`] below, then for its hold, so that a level about the
//! threshold does not make it chatter. Nothing is looked at ahead: it opens over its attack from the very frame that
//! reaches the threshold. Another way is taken from where its gain is. A closed one begins closed; one that is blended in
//! while something sounds begins open ([`Gate::open`]), so the sound goes on until the gate itself closes. One that is to go
//! by a bus there is none of stays open.

use crate::bus::Frame;
use crate::ramp::{db_to_gain, gain_to_db};

use super::detector::Detector;
use super::keys::KeyAt;
use super::line::Glide;
use super::settings::{GATE_HYSTERESIS_DB, GATE_SILENCE_DB, HOLD, Key, Values};

/// What is left of the way to silence where the release ends (−60 dB).
const REST: f32 = 1e-3;

pub(super) struct Gate {
    detector: Detector,
    course: Course,
    rate: f32,
}

/// From the level to the gain.
struct Course {
    /// Levels from which on it opens, and from which on it stays open, linear.
    threshold: Glide,
    stays: f32,
    /// The gain while it is closed.
    floor: Glide,
    /// Of the whole way up, how much each frame; and what of the way down is left after each.
    attack: f32,
    release: f32,
    /// Frames of the hold, with that in which it begins.
    hold: u32,
    /// Frames for which it stays open whatever comes; 0: it closes or is closed.
    held: u32,
    /// How far open it is, 0 … 1.
    open: f32,
    /// The place on the way up that belongs to `open`, while it is on it.
    way: Option<f32>,
    /// It hears nothing at all, so it is not to close.
    deaf: bool,
    /// The lowest gain of the last run.
    least: f32,
}

/// How far open it is at `way` (0 … 1): without a corner at either end.
fn risen(way: f32) -> f32 {
    way * way * (3.0 - 2.0 * way)
}

/// The inverse of [`risen`].
fn way_at(open: f32) -> f32 {
    0.5 - ((1.0 - 2.0 * open).clamp(-1.0, 1.0).asin() / 3.0).sin()
}

impl Course {
    #[inline]
    fn tick(&mut self, level: f32) -> f32 {
        let threshold = self.threshold.next();
        if self.deaf || level >= threshold || (self.held > 0 && level >= threshold * self.stays) {
            self.held = self.hold;
        } else {
            self.held = self.held.saturating_sub(1);
        }
        if self.held > 0 {
            if self.open < 1.0 {
                let way = self.way.unwrap_or_else(|| way_at(self.open)) + self.attack;
                (self.way, self.open) = if way < 1.0 { (Some(way), risen(way)) } else { (None, 1.0) };
            }
        } else if self.open > 0.0 {
            self.way = None;
            self.open = ((self.open + REST) * self.release - REST).max(0.0);
        }
        let floor = self.floor.next();
        let gain = floor + (1.0 - floor) * self.open;
        self.least = self.least.min(gain);
        gain
    }
}

impl Gate {
    pub(super) fn new(rate: f32) -> Self {
        Self {
            detector: Detector::new(rate),
            course: Course {
                threshold: Glide::default(),
                stays: db_to_gain(-GATE_HYSTERESIS_DB),
                floor: Glide::default(),
                attack: 1.0,
                release: 0.0,
                hold: 1,
                held: 0,
                open: 0.0,
                way: None,
                deaf: false,
                least: 1.0,
            },
            rate,
        }
    }

    /// Over 0 `frames` it is there at once: also open, if it hears nothing.
    pub(super) fn aim(&mut self, values: &Values, key: Key, frames: u32) {
        let [threshold_db, range_db, attack, release, ..] = *values;
        self.detector.aim(values, key, frames);
        let course = &mut self.course;
        course.threshold.aim(db_to_gain(threshold_db), frames);
        let floor = if range_db <= -GATE_SILENCE_DB { 0.0 } else { db_to_gain(range_db) };
        course.floor.aim(floor, frames);
        let steps = |secs: f32| (secs * self.rate).round().max(1.0);
        course.attack = 1.0 / steps(attack);
        course.release = (REST / (1.0 + REST)).powf(1.0 / steps(release));
        course.hold = steps(values[HOLD]) as u32 + 1;
        course.held = course.held.min(course.hold);
        course.deaf = self.detector.is_deaf();
        if course.deaf && frames == 0 {
            course.open = 1.0;
        }
    }

    pub(super) fn run(&mut self, frames: &mut [Frame], keys: KeyAt) {
        self.course.least = 1.0;
        // Of a key that is only taking over nothing can be said yet: it stays open meanwhile if it is.
        let unsettled = self.detector.unsettled();
        let levels = self.detector.levels(frames, keys);
        for (i, (frame, level)) in frames.iter_mut().zip(levels).enumerate() {
            if i < unsettled && self.course.held > 0 {
                self.course.held = self.course.hold;
            }
            let gain = self.course.tick(*level);
            *frame = frame.map(|sample| sample * gain);
        }
    }

    /// Opens at once, to close by itself where there is nothing to stay open for.
    pub(super) fn open(&mut self) {
        (self.course.open, self.course.way, self.course.held) = (1.0, None, self.course.hold);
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

    /// As at the start.
    pub(super) fn rest(&mut self) {
        let open = if self.course.deaf { 1.0 } else { 0.0 };
        (self.course.open, self.course.way, self.course.held) = (open, None, 0);
        self.detector.clear();
    }

    /// The most the last run took away, in dB; [`GATE_SILENCE_DB`] for silence.
    pub(super) fn reduction(&self) -> f32 {
        if self.course.least < 1.0 {
            (-gain_to_db(self.course.least.max(1e-6))).clamp(0.0, GATE_SILENCE_DB)
        } else {
            0.0
        }
    }

    /// See [`Detector::take_peak`].
    pub(super) fn take_heard(&mut self) -> Option<Frame> {
        self.detector.take_peak()
    }
}
