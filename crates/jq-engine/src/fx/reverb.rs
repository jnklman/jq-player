//! The reverb: eight delay lines feeding each other (a feedback delay network), behind a few all-passes that blur what
//! goes in. Only the room comes out of it.

use crate::bus::Frame;

use super::fill::Onset;
use super::line::{Glide, Line, Tap, flushed, one_pole};
use super::settings::{MAX_PRE_DELAY, Values};

const LINES: usize = 8;

/// Lengths of the lines at 48 kHz: 30 to 58 ms, without a common divisor.
const LENGTHS: [usize; LINES] = [1433, 1601, 1867, 2053, 2251, 2399, 2617, 2797];

/// Lengths of the all-passes at 48 kHz, four for each side.
const BLURS: [[usize; 4]; 2] = [[142, 107, 379, 277], [151, 113, 397, 293]];

/// How much an all-pass lets through at once.
const BLUR: f32 = 0.6;

/// Blend over to a new pre-delay, in seconds.
const BLEND: f32 = 0.05;

/// Two lines are read at a place that sways by so many frames (at 48 kHz) so often per second, against a metallic ring.
const SWAY: f32 = 8.0;
const SWAYS_PER_SECOND: [(usize, f32); 2] = [(1, 0.43), (6, 0.61)];

struct AllPass(Line<f32>);

impl AllPass {
    #[inline]
    fn next(&mut self, x: f32) -> f32 {
        let held = self.0.read(self.0.len());
        let into = x - BLUR * held;
        self.0.write(into);
        held + BLUR * into
    }
}

struct Echo {
    line: Line<f32>,
    length: usize,
    dull: f32,
    gain: Glide,
}

pub(super) struct Reverb {
    before: Line<Frame>,
    tap: Tap,
    blurs: [[AllPass; 4]; 2],
    echoes: [Echo; LINES],
    /// Where each sway is, 0 … 1.
    sway: [f32; 2],
    depth: f32,
    tone: Glide,
    /// Level of what goes into it.
    intake: Glide,
    /// Level of what comes out of it.
    level: Glide,
    rate: f32,
}

impl Reverb {
    pub(super) fn new(rate: f32) -> Self {
        let scaled = |frames: usize| ((frames as f32 * rate / 48_000.0).round() as usize).max(1);
        let depth = SWAY * rate / 48_000.0;
        Self {
            before: Line::new((MAX_PRE_DELAY * rate) as usize + 2),
            tap: Tap::new((BLEND * rate) as u32),
            blurs: BLURS.map(|side| side.map(|length| AllPass(Line::new(scaled(length))))),
            echoes: LENGTHS.map(|length| Echo {
                line: Line::new(scaled(length) + depth as usize + 2),
                length: scaled(length),
                dull: 0.0,
                gain: Glide::default(),
            }),
            sway: [0.0; 2],
            depth,
            tone: Glide::default(),
            intake: Glide::at(1.0),
            level: Glide::default(),
            rate,
        }
    }

    pub(super) fn aim(&mut self, values: &Values, frames: u32) {
        let [decay, pre_delay, tone, ..] = *values;
        let decay = decay.exp2() * self.rate;
        // −60 dB after the decay, however often a line has gone round by then.
        let gain = |length: usize| 10f32.powf(-3.0 * length as f32 / decay);
        let mut kept = 0.0;
        for echo in &mut self.echoes {
            let gain = gain(echo.length);
            kept += gain * gain / LINES as f32;
            echo.gain.aim(gain, frames);
        }
        self.tone.aim(one_pole(tone.exp2(), self.rate), frames);
        // (One frame is added, as a line gives nothing back at once.)
        self.tap.aim((pre_delay * self.rate).round() as usize + 1, frames > 0);
        // A long decay gathers more sound, and a side hears four lines, each after its first loss: this way the whole is
        // about as loud as what goes in.
        self.level.aim(((1.0 - kept).max(0.0) / (4.0 * kept)).sqrt(), frames);
    }

    pub(super) fn run(&mut self, frames: &mut [Frame]) {
        for frame in frames {
            let intake = self.intake.next();
            self.before.write(frame.map(|sample| sample * intake));
            let mut into = self.tap.read(|back| self.before.read(back));
            for (sample, side) in into.iter_mut().zip(&mut self.blurs) {
                *sample = side.iter_mut().fold(*sample, |sample, blur| blur.next(sample));
            }
            let mut back: [f32; LINES] =
                std::array::from_fn(|i| self.echoes[i].line.read(self.echoes[i].length));
            for (sway, (line, speed)) in self.sway.iter_mut().zip(SWAYS_PER_SECOND) {
                *sway += speed / self.rate;
                if *sway >= 1.0 {
                    *sway -= 1.0;
                }
                let further = (1.0 - (2.0 * *sway - 1.0).abs()) * self.depth;
                let (whole, part) = (further as usize, further.fract());
                let echo = &self.echoes[line];
                let (a, b) = (echo.line.read(echo.length + whole), echo.line.read(echo.length + whole + 1));
                back[line] = a + (b - a) * part;
            }
            let tone = self.tone.next();
            for (back, echo) in back.iter_mut().zip(&mut self.echoes) {
                echo.dull = flushed(echo.dull + tone * (*back - echo.dull));
                *back = echo.dull * echo.gain.next();
            }
            // Every line goes into all others, which keeps the energy as it is (a Householder matrix).
            let shared = back.iter().sum::<f32>() * (2.0 / LINES as f32);
            for (i, (echo, back)) in self.echoes.iter_mut().zip(back).enumerate() {
                echo.line.write(into[i % 2] + back - shared);
            }
            let level = self.level.next();
            let side = |i: usize| back[i] - back[i + 2] + back[i + 4] - back[i + 6];
            *frame = [side(0) * level, side(1) * level];
        }
    }

    /// How its echoes set in, if it begins with up to this decay and pre-delay (in seconds).
    pub(super) fn onset(&self, decay: f32, pre_delay: f32) -> Onset {
        let pre_delay = self.tap.furthest().max((pre_delay * self.rate) as usize);
        Onset {
            first: (pre_delay + self.echoes[0].length) as u32,
            keep: 10f32.powf(-6.0 / (decay * self.rate)),
        }
    }

    /// Takes in what it hears from now on from silence up, over `frames`: what begins in the middle of a sound would
    /// otherwise click each time it comes back.
    pub(super) fn begin(&mut self, frames: u32) {
        self.intake = Glide::at(0.0);
        self.intake.aim(1.0, frames);
    }

    pub(super) fn clear(&mut self) {
        self.before.clear();
        self.blurs.as_flattened_mut().iter_mut().for_each(|blur| blur.0.clear());
        for echo in &mut self.echoes {
            echo.line.clear();
            echo.dull = 0.0;
        }
    }

    /// The pre-delay and the way through the longest line and the all-passes.
    pub(super) fn memory(&self) -> u32 {
        let blurs = self.blurs[1].iter().map(|blur| blur.0.len()).sum::<usize>();
        (self.tap.furthest() + self.echoes[LINES - 1].line.len() + blurs) as u32
    }
}
