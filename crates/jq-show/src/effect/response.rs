//! What effects make of a signal, reckoned from their settings alone, to draw it from: how an equalizer changes the
//! level of each frequency, how loud a level comes out of a compressor or limiter, when echoes come and how loud, and
//! how a room fades. All of it is what the engine does (tested against it in `jq-core`).

use std::f64::consts::{PI, TAU};

use super::{BandShape, Compressor, Delay, EqBand, Equalizer, Limiter, Reverb};
use crate::model::SILENCE_DB;

impl EqBand {
    /// Gain in dB at `freq` (Hz) at a sample rate of `rate`; 0 for a band that is off. Never below [`SILENCE_DB`].
    pub fn response_db(&self, freq: f64, rate: f64) -> f64 {
        if self.off {
            return 0.0;
        }
        // Where a frequency lies for a filter that works in samples.
        let warped = |freq: f64| (PI * freq.min(rate * 0.49) / rate).tan();
        let root = 10f64.powf(self.gain_db / 40.0);
        let (gain, sqrt) = (root * root, root.sqrt());
        // The output is that much of the input, of the filter's band and of its low part.
        let (at, damping, [input, band, low]) = match self.shape {
            BandShape::LowCut => (1.0, 1.0 / self.q, [1.0, -1.0 / self.q, -1.0]),
            BandShape::HighCut => (1.0, 1.0 / self.q, [0.0, 0.0, 1.0]),
            BandShape::Bell => {
                let damping = 1.0 / (self.q * root);
                (1.0, damping, [1.0, damping * (gain - 1.0), 0.0])
            }
            BandShape::LowShelf => (1.0 / sqrt, 1.0 / self.q, [1.0, (root - 1.0) / self.q, gain - 1.0]),
            BandShape::HighShelf => (sqrt, 1.0 / self.q, [gain, (1.0 - root) * root / self.q, 1.0 - gain]),
        };
        let x = warped(freq) / (warped(self.freq) * at);
        let rest = 1.0 - x * x;
        let through = (input * rest + low).hypot(x * (input * damping + band));
        (20.0 * (through / rest.hypot(x * damping)).log10()).max(SILENCE_DB)
    }
}

impl Equalizer {
    /// Gain in dB of all its bands at `freq` (Hz) at a sample rate of `rate`.
    pub fn response_db(&self, freq: f64, rate: f64) -> f64 {
        self.bands.iter().map(|band| band.response_db(freq, rate)).sum()
    }
}

/// How loud the signal without and with an effect are at a [`Delay::mix`], 0 … 1 each.
pub fn dry_wet(mix: f64) -> (f64, f64) {
    ((2.0 - 2.0 * mix).clamp(0.0, 1.0), (2.0 * mix).clamp(0.0, 1.0))
}

impl Compressor {
    /// Width of the bend at the threshold, in dB.
    pub const KNEE_DB: f64 = 6.0;

    /// What is taken away of a level that stays at `input_db` (dBFS), in dB; without the make-up gain.
    pub fn reduction_db(&self, input_db: f64) -> f64 {
        let over = input_db - self.threshold_db;
        let bent = (over + Self::KNEE_DB / 2.0).clamp(0.0, Self::KNEE_DB);
        let above = if over > Self::KNEE_DB / 2.0 { over } else { bent * bent / (2.0 * Self::KNEE_DB) };
        above * (1.0 - 1.0 / self.ratio.max(1.0))
    }

    /// How loud a level that stays at `input_db` comes out (dBFS).
    pub fn output_db(&self, input_db: f64) -> f64 {
        input_db - self.reduction_db(input_db) + self.gain_db
    }
}

impl Limiter {
    /// How loud a level of `input_db` comes out (dBFS).
    pub fn output_db(&self, input_db: f64) -> f64 {
        input_db.min(self.ceiling_db)
    }
}

/// One echo of a [`Delay`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Echo {
    /// Seconds after the sound.
    pub at: f64,
    /// How loud it is on the left and right, 1 being the sound itself, if that is the same on both sides.
    pub sides: [f64; 2],
    /// How much of its treble ([`TREBLE`]) it has kept, 0 … 1.
    pub treble: f64,
}

/// What counts as treble for the drawing of echoes and rooms, in Hz.
pub const TREBLE: f64 = 8000.0;

/// What the low-pass at `tone` that each round goes through leaves of `freq`, 0 … 1; as at 48 kHz.
fn round_at(tone: f64, freq: f64) -> f64 {
    let turn = TAU / 48_000.0;
    let kept = (-turn * tone).exp();
    (1.0 - kept) / (1.0 - 2.0 * kept * (turn * freq).cos() + kept * kept).sqrt()
}

impl Delay {
    /// Its echoes, the first one first; without end where there is feedback.
    pub fn echoes(&self) -> impl Iterator<Item = Echo> + use<> {
        let Self { time, feedback, tone, ping_pong, mix } = *self;
        let (wet, dulls) = (dry_wet(mix).1, round_at(tone, TREBLE));
        (0i32..).take_while(move |&before| before == 0 || feedback > 0.0).map(move |before| {
            let level = wet * feedback.powi(before);
            let sides = match (ping_pong, before % 2) {
                (false, _) => [level; 2],
                (true, 0) => [level, 0.0],
                (true, _) => [0.0, level],
            };
            Echo { at: time * f64::from(before + 1), sides, treble: dulls.powi(before) }
        })
    }
}

impl Reverb {
    /// Seconds from one round through the room to the next, on average.
    const ROUND: f64 = 0.0443;

    /// Seconds until `freq` (Hz) is 60 dB quieter: sooner than [`Reverb::decay`] above the tone.
    pub fn decay_at(&self, freq: f64) -> f64 {
        let lost = -20.0 * round_at(self.tone, freq).log10() / Self::ROUND;
        60.0 / (60.0 / self.decay + lost)
    }
}
