//! The spectrum before and after an equalizer: how loud each frequency is, in bands a sixth of an octave wide, twelve to
//! the octave.
//!
//! Two lengths of the same signal are looked at, each through a Hann window: a long one, which tells low frequencies
//! apart, and a quarter of it, in which the high ones move as fast as they are heard; from [`CROSSING`] on the short one
//! takes over. Left and right count as the mean of their power. A band rises quickly and falls slowly. Both sides of
//! the equalizer go the same way at the same frames, so what lies between them is its curve.
//!
//! The levels lean upwards by [`TILT_DB`], so that music looks about level. A band a sixth of an octave wide takes in
//! more the higher it is, which is 3 dB per octave already: with these it is the 4.5 dB usual for analysers that show
//! the density.

use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::Duration;

use jq_engine::TapFrame;
use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex32};

use super::SILENT_DB;

/// The bands: from 20 Hz to about 20 kHz.
pub const POINTS: usize = 121;
const PER_OCTAVE: f64 = 12.0;
/// Half the width of a band, in octaves.
const HALF_WIDTH: f64 = 1.0 / 12.0;
const LOWEST: f64 = 20.0;
/// Where the short length takes over from the long one, Hz.
const CROSSING: (f64, f64) = (300.0, 600.0);
/// Per octave, about 1 kHz.
const TILT_DB: f64 = 1.5;
/// The least time the long length has, in seconds; it is the next power of two in frames.
const LONG: f32 = 0.15;
/// Where a rising band is but for 1/e, and a falling one, in seconds.
const RISES: f32 = 0.04;
const FALLS: f32 = 0.35;
/// A band falls no faster than so many dB per second.
const FALL_DB: f32 = 60.0;
/// Below this nothing is shown any more.
const REST_DB: f32 = -100.0;

/// The middle of band `i` in Hz.
pub fn freq_of(i: usize) -> f64 {
    LOWEST * (i as f64 / PER_OCTAVE).exp2()
}

/// The level of each band ([`freq_of`]) in dB, leaning by `TILT_DB`: 0 is a sine of 1 kHz at full scale on both sides.
pub type Levels = [f32; POINTS];

#[derive(Clone, Debug, PartialEq)]
pub struct Spectrum {
    pub before: Levels,
    pub after: Levels,
}

/// What a band takes of the bins of a transform.
struct Share {
    first: usize,
    weights: Vec<f32>,
}

/// One length of the signal.
struct Length {
    transform: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// By band; empty where it is not this length's.
    shares: Vec<Share>,
    input: Vec<f32>,
    output: Vec<Complex32>,
    scratch: Vec<Complex32>,
    power: Vec<f32>,
}

/// How much of what lies about bin 0 up to `to` bins from it belongs to it. The levels between the bins follow a smooth
/// curve (a cubic B-spline): at the low end several bands share a bin, and with straight lines from bin to bin each bin
/// would be an edge in the picture.
fn share_until(to: f64) -> f64 {
    let far = to.abs().min(2.0);
    let half = if far < 1.0 {
        far * (2.0 / 3.0 - far.powi(2) / 3.0 + far.powi(3) / 8.0)
    } else {
        0.5 - (2.0 - far).powi(4) / 24.0
    };
    0.5 + half.copysign(to)
}

impl Length {
    /// `share` tells how much of a band at a frequency is this length's.
    fn new(frames: usize, rate: u32, share: impl Fn(f64) -> f64) -> Self {
        let transform = RealFftPlanner::<f32>::new().plan_fft_forward(frames);
        let window: Vec<f32> =
            (0..frames).map(|i| 0.5 - 0.5 * (TAU * i as f32 / frames as f32).cos()).collect();
        // So that all bins of a sine of full scale add up to 1.
        let scale = 4.0 / (frames as f64 * window.iter().map(|part| f64::from(part * part)).sum::<f64>());
        let (bins, width) = (frames / 2 + 1, f64::from(rate) / frames as f64);
        let share_of = |i: usize| {
            let (freq, share) = (freq_of(i), share(freq_of(i)));
            let [low, high] = [-HALF_WIDTH, HALF_WIDTH].map(|by| freq * by.exp2() / width);
            if share <= 0.0 || high > (bins - 1) as f64 {
                return Share { first: 0, weights: Vec::new() };
            }
            let first = (low.floor() as usize).saturating_sub(1);
            let bins = first..=high.ceil() as usize + 1;
            let weight = |bin: usize| share_until(high - bin as f64) - share_until(low - bin as f64);
            Share { first, weights: bins.map(|bin| (weight(bin) * share * scale) as f32).collect() }
        };
        Self {
            shares: (0..POINTS).map(share_of).collect(),
            input: transform.make_input_vec(),
            output: transform.make_output_vec(),
            scratch: transform.make_scratch_vec(),
            power: vec![0.0; bins],
            transform,
            window,
        }
    }

    /// Adds the power of the last frames of `signal`, the newest at its end, to the bands.
    fn add(&mut self, signal: [&[f32]; 2], bands: &mut Levels) {
        self.power.fill(0.0);
        for side in signal {
            let last = &side[side.len() - self.window.len()..];
            for ((input, sample), window) in self.input.iter_mut().zip(last).zip(&self.window) {
                *input = sample * window;
            }
            // (Only a wrong length can fail.)
            let done =
                self.transform.process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch);
            debug_assert!(done.is_ok());
            for (power, bin) in self.power.iter_mut().zip(&self.output) {
                *power += 0.5 * bin.norm_sqr();
            }
        }
        for (band, share) in bands.iter_mut().zip(&self.shares) {
            let bins = self.power.iter().skip(share.first);
            *band += share.weights.iter().zip(bins).map(|(weight, power)| weight * power).sum::<f32>();
        }
    }
}

pub(super) struct Analyser {
    rate: u32,
    lengths: [Length; 2],
    /// The last frames before (left, right) and after the effect, the newest at the end.
    signals: [Vec<f32>; 4],
    /// Before and after, as shown.
    levels: [Levels; 2],
    /// Nothing but silence has come since all bands were at rest.
    rests: bool,
}

impl Analyser {
    pub(super) fn new(rate: u32) -> Self {
        let long = ((LONG * rate as f32) as usize).next_power_of_two().max(1024);
        let (from, to) = CROSSING;
        let of_short = move |freq: f64| ((freq / from).ln() / (to / from).ln()).clamp(0.0, 1.0);
        Self {
            rate,
            lengths: [
                Length::new(long, rate, move |freq| 1.0 - of_short(freq)),
                Length::new(long / 4, rate, of_short),
            ],
            signals: std::array::from_fn(|_| vec![0.0; long]),
            levels: [[SILENT_DB; POINTS]; 2],
            rests: true,
        }
    }

    pub(super) fn rate(&self) -> u32 {
        self.rate
    }

    pub(super) fn take(&mut self, frames: &[TapFrame]) {
        let frames = &frames[frames.len().saturating_sub(self.signals[0].len())..];
        for signal in &mut self.signals {
            signal.copy_within(frames.len().., 0);
        }
        let kept = self.signals[0].len() - frames.len();
        let [before_left, before_right, after_left, after_right] = &mut self.signals;
        let mut any = 0.0;
        for (i, TapFrame { before, after, .. }) in frames.iter().enumerate() {
            let at = kept + i;
            (before_left[at], before_right[at]) = (before[0], before[1]);
            (after_left[at], after_right[at]) = (after[0], after[1]);
            any += before[0].abs() + before[1].abs() + after[0].abs() + after[1].abs();
        }
        self.rests &= any == 0.0;
    }

    /// The spectrum after `passed`: a `new` one if frames have come; `stalled`: nothing plays any more, and it falls.
    /// `None` once it has.
    pub(super) fn look(&mut self, passed: Duration, new: bool, stalled: bool) -> Option<Arc<Spectrum>> {
        if self.rests {
            return None;
        }
        let wanted = if new {
            self.analyse()
        } else if stalled {
            self.signals.iter_mut().for_each(|signal| signal.fill(0.0));
            [[SILENT_DB; POINTS]; 2]
        } else {
            self.levels
        };
        let passed = passed.as_secs_f32();
        let share = |time: f32| 1.0 - (-passed / time).exp();
        let (rises, falls) = (share(RISES), share(FALLS));
        for (level, wanted) in self.levels.as_flattened_mut().iter_mut().zip(wanted.as_flattened()) {
            let way = wanted - *level;
            *level += if way > 0.0 { way * rises } else { (way * falls).max(-FALL_DB * passed) };
        }
        let [before, after] = self.levels;
        if self.levels.as_flattened().iter().all(|level| *level < REST_DB)
            && wanted.as_flattened().iter().all(|level| *level < REST_DB)
        {
            (self.rests, self.levels) = (true, [[SILENT_DB; POINTS]; 2]);
            return None;
        }
        Some(Arc::new(Spectrum { before, after }))
    }

    /// The levels of the last frames before and after.
    fn analyse(&mut self) -> [Levels; 2] {
        let [before_left, before_right, after_left, after_right] = &self.signals;
        [[before_left, before_right], [after_left, after_right]].map(|sides| {
            let mut bands = [0.0; POINTS];
            for length in &mut self.lengths {
                length.add(sides.map(Vec::as_slice), &mut bands);
            }
            std::array::from_fn(|i| {
                let tilt = TILT_DB * (freq_of(i) / 1000.0).log2();
                // (What the engine never sends, a number that is none, would stay in the display.)
                let level = 10.0 * bands[i].max(1e-13).log10() + tilt as f32;
                if level.is_finite() { level.max(SILENT_DB) } else { SILENT_DB }
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wherever a band lies between the bins, it gets as much of even noise as it is wide.
    #[test]
    fn the_bins_share_everything() {
        assert_eq!((share_until(-2.0), share_until(0.0), share_until(5.0)), (0.0, 0.5, 1.0));
        for step in 0..40 {
            let (low, high) = (f64::from(step) / 40.0, f64::from(step) / 13.0 + 0.3);
            let sum: f64 = (-3..8)
                .map(|bin| share_until(high - f64::from(bin)) - share_until(low - f64::from(bin)))
                .sum();
            assert!((sum - (high - low)).abs() < 1e-12, "{low} to {high}: {sum}");
        }
    }
}
