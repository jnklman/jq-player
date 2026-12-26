//! The gate: a level followed on both sides together opens it, and what is quieter is lowered.
//!
//! It opens at its threshold and stays open down to [`GATE_HYSTERESIS_DB`] below, then for its hold, so that a level about the
//! threshold does not make it chatter. Nothing is looked at ahead: it opens over its attack from the very frame that
//! reaches the threshold. Another way is taken from where its gain is. A closed one begins closed; one that is blended in
//! while something sounds begins open ([`Gate::open`]), so the sound goes on until the gate itself closes. One that is to go
//! by a bus there is none of stays open.
//!
//! As an expander ([`GateMode::Expander`]) it lowers what is below its threshold the more the further below it is, down to its
//! range. What it goes by is then the loudest of the last while, as long as its hold; the gain follows that over attack
//! and release. There is no step in that, so it needs no distance between opening and closing.

use crate::bus::Frame;
use crate::ramp::{db_to_gain, gain_to_db};

use super::detector::Detector;
use super::keys::KeyAt;
use super::line::Glide;
use super::settings::{GATE_HYSTERESIS_DB, GATE_SILENCE_DB, GateMode, HOLD, Key, Values};

/// What is left of the way to silence where the release ends (−60 dB).
const REST: f32 = 1e-3;

/// Parts of the hold of an expander, of each of which the loudest is kept: it holds a level by at most one of them
/// longer than it is set to.
const PARTS: usize = 8;

pub(super) struct Gate {
    detector: Detector,
    course: Course,
    rate: f32,
}

/// What an expander remembers, and its gain.
struct Expander {
    /// One less than its ratio: so many times what a level lies below the threshold is it lowered.
    power: i32,
    /// The loudest of each part of the hold, the one at `part` being that of now, and of all.
    peaks: [f32; PARTS],
    part: usize,
    loudest: f32,
    /// Frames of a part, and those left of the one of now.
    span: u32,
    left: u32,
    gain: f32,
}

impl Expander {
    fn new(power: i32, gain: f32) -> Self {
        Self { power, peaks: [0.0; PARTS], part: 0, loudest: 0.0, span: 1, left: 0, gain }
    }

    /// Has it stay as open as it is for its hold, whatever comes.
    fn stay(&mut self) {
        (self.peaks[self.part], self.loudest, self.left) = (f32::INFINITY, f32::INFINITY, self.span);
    }

    #[inline]
    fn hear(&mut self, level: f32) {
        if self.left == 0 {
            self.part = (self.part + 1) % PARTS;
            self.peaks[self.part] = 0.0;
            self.loudest = self.peaks.iter().copied().fold(0.0, f32::max);
            self.left = self.span;
        }
        self.left -= 1;
        self.peaks[self.part] = self.peaks[self.part].max(level);
        self.loudest = self.loudest.max(level);
    }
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
    /// What there is to it as an expander, which has nothing of `open`, `way` and `held`.
    expander: Option<Expander>,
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
        if let Some(own) = &mut self.expander {
            own.hear(level);
            let floor = self.floor.next();
            let to = if self.deaf || own.loudest >= threshold {
                1.0
            } else {
                (own.loudest / threshold).powi(own.power).max(floor)
            };
            let now = own.gain.max(floor);
            own.gain = if to > now {
                (now + self.attack).min(to)
            } else {
                ((now + REST) * self.release - REST).max(to)
            };
            self.least = self.least.min(own.gain);
            return own.gain;
        }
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

    /// Goes on as what `mode` says, with the gain it has.
    fn become_mode(&mut self, mode: GateMode) {
        let (floor, threshold) = (self.floor.now(), self.threshold.now());
        match (mode.power(), &mut self.expander) {
            (Some(power), Some(own)) => own.power = power,
            (Some(power), None) => {
                let mut own = Expander::new(power, floor + (1.0 - floor) * self.open);
                if self.held > 0 {
                    own.stay();
                }
                self.expander = Some(own);
            }
            (None, Some(own)) => {
                let open = (own.gain - floor) / (1.0 - floor).max(1e-6);
                let stays = own.loudest >= threshold * self.stays;
                (self.open, self.way) = (open.clamp(0.0, 1.0), None);
                self.held = if stays { self.hold } else { 0 };
                self.expander = None;
            }
            (None, None) => {}
        }
    }

    /// Fully open, or closed.
    fn put(&mut self, open: bool) {
        (self.open, self.way) = (f32::from(open), None);
        if let Some(own) = &mut self.expander {
            *own = Expander { span: own.span, ..Expander::new(own.power, f32::from(open)) };
        }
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
                expander: None,
            },
            rate,
        }
    }

    /// Over 0 `frames` it is there at once: also open, if it hears nothing.
    pub(super) fn aim(&mut self, values: &Values, mode: GateMode, key: Key, frames: u32) {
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
        course.become_mode(mode);
        if let Some(own) = &mut course.expander {
            // (The part of now is not a whole one.)
            own.span = course.hold.div_ceil(PARTS as u32 - 1);
            own.left = own.left.min(own.span);
        }
        course.deaf = self.detector.is_deaf();
        if course.deaf && frames == 0 {
            course.put(true);
        }
    }

    pub(super) fn run(&mut self, frames: &mut [Frame], keys: KeyAt) {
        self.course.least = 1.0;
        // Of a key that is only taking over nothing can be said yet: it stays open meanwhile if it is.
        let unsettled = self.detector.unsettled();
        let levels = self.detector.levels(frames, keys);
        for (i, (frame, level)) in frames.iter_mut().zip(levels).enumerate() {
            if i < unsettled {
                if self.course.held > 0 {
                    self.course.held = self.course.hold;
                }
                if let Some(own) = &mut self.course.expander {
                    own.left = own.span;
                }
            }
            let gain = self.course.tick(*level);
            *frame = frame.map(|sample| sample * gain);
        }
    }

    /// Opens at once, to close by itself where there is nothing to stay open for.
    pub(super) fn open(&mut self) {
        self.course.put(true);
        self.course.held = self.course.hold;
        if let Some(own) = &mut self.course.expander {
            own.stay();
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

    /// As at the start.
    pub(super) fn rest(&mut self) {
        self.course.put(self.course.deaf);
        self.course.held = 0;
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
