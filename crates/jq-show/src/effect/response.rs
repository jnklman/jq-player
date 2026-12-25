//! How an equalizer changes the level of each frequency: that of the engine's filters, to draw its curve from.

use std::f64::consts::PI;

use super::{BandShape, EqBand, Equalizer};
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
