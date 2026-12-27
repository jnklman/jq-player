//! Whether a tone of a known frequency is in a signal: by its share of all that sounds around it, never by its level alone,
//! so that music and noise do not count.
//!
//! The signal is looked at in pieces of a tenth of a second, every half of one. Of each the strength at the tone's place and
//! at places around it are worked out (Goertzel's method, with a window that keeps what is far away out). A tone is there
//! if it is stronger than all around it together, and if it goes on from piece to piece at its frequency, which clocks move
//! by some hundred millionths at most.

use std::f64::consts::TAU;

use super::{Heard, Sense};

/// Length of a piece; the next begins half of it later.
const PIECE: f64 = 0.1;
/// How far to each side what sounds around a tone is taken in, in Hz.
const AROUND: usize = 200;
/// From one place to the next there. As wide as each hears, so that nothing is left out between them.
const SPACING: usize = 20;
/// The places of one tone: its own first.
const PLACES: usize = 1 + 2 * AROUND / SPACING;
/// Those of both.
const ALL: usize = 2 * PLACES;
/// What a place takes in of noise is as wide as this, in Hz (the window's).
const WIDTH: f64 = 1.5 / PIECE;

/// To be taken for the tone, a sound has to be there for so many pieces in a row (1 s), ...
const STEADY: u32 = 20;
/// ... stronger than all around it by this (as powers), ...
const BEGINS: f64 = 2.0;
/// ... as far from its frequency at most, as a share of that, ...
const OFF: f64 = 1_000e-6;
/// ... at a level that changes by no more than this (3 dB, as powers), ...
const EVEN: f64 = 2.0;
/// ... which is at least this (−66 dBFS, as a power).
const LEAST: f64 = 2.5e-7;
/// Once heard, it goes on being so down to less: against what is around it, ...
const GOES_ON: f64 = 0.5;
const GOES_ON_OFF: f64 = 1_500e-6;
/// ... and in level (−70 dBFS).
const GOES_ON_LEAST: f64 = 1e-7;
/// It has to be missing in so many pieces in a row to be gone (half a second).
const MISSING: u32 = 10;

/// What became of one tone.
#[derive(Clone, Copy, Debug, Default)]
struct Track {
    sense: Sense,
    /// Pieces in a row in which it sounded like the tone, and the lowest and highest power in them.
    run: u32,
    low: f64,
    high: f64,
    /// The power it is heard with.
    power: f64,
    /// Pieces in a row without it, and in how many of them something else was loud enough to cover it.
    missing: u32,
    covered: u32,
    /// The angle in the last piece, in turns.
    angle: Option<f64>,
}

impl Track {
    /// A piece in which the tone's place had `power` at `angle` and all around it `rest`. `expected`: by how many turns the
    /// angle goes on from piece to piece, `length`: how many turns of the tone that is.
    fn take(&mut self, power: f64, angle: f64, rest: f64, expected: f64, length: f64) {
        let off = self.angle.map(|before| {
            let turned = angle - before - expected;
            (turned - turned.round()).abs() / length
        });
        self.angle = Some(angle);
        let within = |least: f64, share: f64, most: f64| {
            power >= least && power >= share * rest && off.is_some_and(|off| off <= most)
        };
        if self.sense == Sense::Heard {
            if within(GOES_ON_LEAST, GOES_ON, GOES_ON_OFF) {
                (self.missing, self.covered) = (0, 0);
                self.power += (power - self.power) * 0.2;
                return;
            }
            self.missing += 1;
            self.covered += u32::from(GOES_ON * rest > self.power);
            if self.missing >= MISSING {
                // Under something louder it may well be there still.
                let sense = if 2 * self.covered >= self.missing { Sense::Never } else { Sense::Gone };
                *self = Self { sense, angle: self.angle, ..Self::default() };
            }
            return;
        }
        if !within(LEAST, BEGINS, OFF) {
            self.run = 0;
            return;
        }
        let (low, high) = (self.low.min(power), self.high.max(power));
        if self.run == 0 || high > EVEN * low {
            (self.run, self.low, self.high) = (1, power, power);
            return;
        }
        (self.run, self.low, self.high) = (self.run + 1, low, high);
        if self.run >= STEADY {
            *self = Self { sense: Sense::Heard, power, angle: self.angle, ..Self::default() };
        }
    }
}

/// Listens for the tone of the other computer, and for this one's own.
pub struct Detector {
    window: Vec<f64>,
    /// What came in and is still to be looked at.
    samples: Vec<f32>,
    step: usize,
    /// Of each place, for the recursion.
    factors: [f64; ALL],
    /// Of the tones' own places: sine and cosine for the angle, how far that goes on in a step and how long that is, in
    /// turns.
    turns: [Turn; 2],
    tracks: [Track; 2],
    /// Pieces in a row with nothing but zeros.
    blank: u32,
}

#[derive(Clone, Copy, Debug)]
struct Turn {
    sin: f64,
    cos: f64,
    expected: f64,
    length: f64,
}

impl Detector {
    /// For a signal at `rate`; the frequencies are in Hz.
    pub fn new(rate: u32, other: f64, own: f64) -> Self {
        let rate = f64::from(rate.max(8_000));
        let step = (rate * PIECE / 2.0).round() as usize;
        let length = 2 * step;
        let window = (0..length).map(|i| 0.5 - 0.5 * (TAU * i as f64 / length as f64).cos()).collect();
        let place = |of: f64, i: usize| match i {
            0 => of,
            i if i <= PLACES / 2 => of - (i * SPACING) as f64,
            i => of + ((i - PLACES / 2) * SPACING) as f64,
        };
        let factors = std::array::from_fn(|i| {
            let tone = if i < PLACES { other } else { own };
            2.0 * (TAU * place(tone, i % PLACES) / rate).cos()
        });
        let turns = [other, own].map(|tone| {
            let (sin, cos) = (TAU * tone / rate).sin_cos();
            let length = tone * step as f64 / rate;
            Turn { sin, cos, expected: length.fract(), length }
        });
        Self {
            window,
            samples: Vec::with_capacity(2 * length),
            step,
            factors,
            turns,
            tracks: [Track::default(); 2],
            blank: 0,
        }
    }

    pub fn push(&mut self, samples: impl IntoIterator<Item = f32>) {
        let sane = |sample: f32| if sample.is_finite() { sample.clamp(-16.0, 16.0) } else { 0.0 };
        self.samples.extend(samples.into_iter().map(sane));
        let mut from = 0;
        while self.samples.len() - from >= self.window.len() {
            self.look(from);
            from += self.step;
        }
        self.samples.drain(..from);
    }

    /// Something is missing before what comes next.
    pub fn interrupt(&mut self) {
        self.samples.clear();
        self.tracks.iter_mut().for_each(|track| track.angle = None);
    }

    /// Looks at the piece from `from` on.
    fn look(&mut self, from: usize) {
        let piece = &self.samples[from..from + self.window.len()];
        self.blank = if piece.iter().all(|sample| *sample == 0.0) { self.blank + 1 } else { 0 };
        let (mut last, mut before) = ([0.0f64; ALL], [0.0f64; ALL]);
        for (sample, weight) in piece.iter().zip(&self.window) {
            let sample = f64::from(*sample) * weight;
            for i in 0..ALL {
                let next = sample + self.factors[i] * last[i] - before[i];
                (before[i], last[i]) = (last[i], next);
            }
        }
        // (A sine of full scale has the power 1.)
        let scale = (4.0 / self.window.len() as f64).powi(2);
        let powers: [f64; ALL] = std::array::from_fn(|i| {
            let power = last[i] * last[i] + before[i] * before[i] - self.factors[i] * last[i] * before[i];
            power.max(0.0) * scale
        });
        for (i, track) in self.tracks.iter_mut().enumerate() {
            let first = i * PLACES;
            let around: f64 = powers[first + 1..first + PLACES].iter().sum();
            let turn = self.turns[i];
            let (real, imaginary) = (last[first] - before[first] * turn.cos, before[first] * turn.sin);
            let angle = imaginary.atan2(real) / TAU;
            track.take(powers[first], angle, around * SPACING as f64 / WIDTH, turn.expected, turn.length);
        }
    }

    pub fn heard(&self) -> Heard {
        let [other, own] = self.tracks;
        let of = |track: Track| (track.sense == Sense::Heard).then(|| 10.0 * track.power.log10());
        Heard {
            other: other.sense,
            own: own.sense,
            level_db: of(other).or_else(|| of(own)),
            blank: self.blank >= MISSING,
        }
    }
}

#[cfg(test)]
mod tests;
