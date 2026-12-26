//! What effects make of a signal, reckoned from their settings alone, to draw it from: how an equalizer changes the
//! level of each frequency, how loud a level comes out of a compressor or limiter, how an overdriven device bends a
//! signal, when echoes come and how loud, and how a room fades. All of it is what the engine does (tested against it in `jq-core`).
//!
//! The formulas are written a second time on purpose, beside those of the engine (`filter.rs`, `fx/`): neither crate knows
//! the other, and as `jq-core` holds the two against each other, a mistake in either is found.

use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

use super::{BandShape, Compressor, Delay, EffectValue, EqBand, Equalizer, Gate, Limiter, Lofi, Reverb};
use crate::model::SILENCE_DB;

/// What becomes of a frequency: how loud it is and how it is shifted, as a complex number.
type Through = [f64; 2];

fn after([re, im]: Through, [by_re, by_im]: Through) -> Through {
    [re * by_re - im * by_im, re * by_im + im * by_re]
}

fn to_db([re, im]: Through) -> f64 {
    (20.0 * re.hypot(im).log10()).max(SILENCE_DB)
}

impl EqBand {
    /// Gain in dB at `freq` (Hz) at a sample rate of `rate`; 0 for a band that is off. Never below [`SILENCE_DB`].
    pub fn response_db(&self, freq: f64, rate: f64) -> f64 {
        to_db(self.through(freq, rate))
    }

    fn through(&self, freq: f64, rate: f64) -> Through {
        if self.off {
            return [1.0, 0.0];
        }
        // Where a frequency lies for a filter that works in samples.
        let warped = |freq: f64| (PI * freq.min(rate * 0.49) / rate).tan();
        let x = warped(freq) / warped(self.freq);
        // The output of a filter is that much of the input, of the filter's band and of its low part.
        let filter = |at: f64, damping: f64, [input, band, low]: [f64; 3]| {
            let x = x / at;
            let (rest, turned) = (1.0 - x * x, x * damping);
            let whole = rest * rest + turned * turned;
            after([input * rest + low, x * (input * damping + band)], [rest / whole, -turned / whole])
        };
        let root = 10f64.powf(self.gain_db / 40.0);
        let (gain, sqrt) = (root * root, root.sqrt());
        match self.shape {
            BandShape::LowCut => self.cut(
                |damping| filter(1.0, damping, [1.0, -damping, -1.0]),
                filter(1.0, 2.0, [1.0, -1.0, -1.0]),
            ),
            BandShape::HighCut => {
                self.cut(|damping| filter(1.0, damping, [0.0, 0.0, 1.0]), filter(1.0, 2.0, [0.0, 1.0, 1.0]))
            }
            BandShape::Bell => {
                let damping = 1.0 / (self.q * root);
                filter(1.0, damping, [1.0, damping * (gain - 1.0), 0.0])
            }
            BandShape::Notch => filter(1.0, 1.0 / self.q, [1.0, -1.0 / self.q, 0.0]),
            BandShape::LowShelf => filter(1.0 / sqrt, 1.0 / self.q, [1.0, (root - 1.0) / self.q, gain - 1.0]),
            BandShape::HighShelf => {
                filter(sqrt, 1.0 / self.q, [gain, (1.0 - root) * root / self.q, 1.0 - gain])
            }
        }
    }

    /// The filters of a cut one after the other: `pair` is one of 12 dB per octave with that damping, `single` the one
    /// of 6 dB in an odd order. At a Q of 0.71 they are as flat as can be together (Butterworth); it changes only the
    /// one that rises most.
    fn cut(&self, pair: impl Fn(f64) -> Through, single: Through) -> Through {
        let order = self.slope.order();
        let pairs = (0..order / 2).map(|i| {
            let lean = (PI * f64::from(2 * i + 1) / f64::from(2 * order)).sin();
            pair(if i == 0 { lean / (self.q * FRAC_1_SQRT_2) } else { 2.0 * lean })
        });
        let odd = (order % 2 == 1).then_some(single);
        pairs.chain(odd).fold([1.0, 0.0], after)
    }
}

impl Equalizer {
    /// Gain in dB at `freq` (Hz) at a sample rate of `rate`, of all its bands and the signal itself beside them, which
    /// are shifted against each other. Never below [`SILENCE_DB`].
    pub fn response_db(&self, freq: f64, rate: f64) -> f64 {
        let [re, im] = self.bands.iter().map(|band| band.through(freq, rate)).fold([1.0, 0.0], after);
        to_db([self.dry + self.wet * re, self.wet * im])
    }
}

/// How loud the signal itself at `input_db` and what an effect that only changes its level makes of it are together, in
/// dB.
fn together(input_db: f64, dry: f64, effect_db: f64, wet: f64) -> f64 {
    let level = |db: f64| 10f64.powf(db / 20.0);
    to_db([dry * level(input_db) + wet * level(effect_db), 0.0])
}

impl Compressor {
    /// What is taken away of a level that stays at `input_db` (dBFS), in dB; without the make-up gain.
    pub fn reduction_db(&self, input_db: f64) -> f64 {
        let (over, half) = (input_db - self.threshold_db, self.knee_db / 2.0);
        let above = if over > half {
            over
        } else if over > -half {
            (over + half).powi(2) / (2.0 * self.knee_db)
        } else {
            0.0
        };
        above * (1.0 - 1.0 / self.ratio.max(1.0))
    }

    /// How loud a level that stays at `input_db` comes out (dBFS), with the signal itself beside it.
    pub fn output_db(&self, input_db: f64) -> f64 {
        let evened = input_db - self.reduction_db(input_db) + self.gain_db;
        together(input_db, self.dry, evened, self.wet)
    }
}

impl Gate {
    /// How far it lowers a level that stays at `input_db` (dBFS), in dB; between its two thresholds that depends on
    /// whether it is `open`.
    pub fn reduction_db(&self, input_db: f64, open: bool) -> f64 {
        let from = if open { self.closing_db() } else { self.threshold_db };
        let most =
            if EffectValue::Range.is_silent_at(self.range_db) { f64::INFINITY } else { -self.range_db };
        match self.mode.ratio() {
            _ if input_db >= from => 0.0,
            Some(ratio) => ((from - input_db) * f64::from(ratio - 1)).min(most),
            None => most,
        }
    }

    /// How loud a level that stays at `input_db` comes out (dBFS), with the signal itself beside it; never
    /// below [`SILENCE_DB`].
    pub fn output_db(&self, input_db: f64, open: bool) -> f64 {
        self.lowered_db(input_db, self.reduction_db(input_db, open))
    }

    /// How loud `input_db` comes out while `reduction_db` is taken away, as on the way from open to closed.
    pub fn lowered_db(&self, input_db: f64, reduction_db: f64) -> f64 {
        together(input_db, self.dry, input_db - reduction_db, self.wet)
    }
}

impl Limiter {
    /// How loud a level of `input_db` comes out (dBFS).
    pub fn output_db(&self, input_db: f64) -> f64 {
        input_db.min(self.ceiling_db)
    }
}

impl Lofi {
    /// This level comes out as loud as it goes in, whatever the drive.
    const PIVOT: f64 = 0.2;
    /// How far the curve leans to one side.
    const LEAN: f64 = 0.4;

    /// The bits reach up to this level; what is louder goes on in steps that grow alike.
    const REACH: f64 = 0.5;
    /// How much finer their steps are in the quiet (mu law).
    const MU: f64 = 255.0;

    /// What becomes of a sample (1 = full scale), with the signal itself beside it but without noise and crackle. (What
    /// the curve shifts the middle of a signal by is taken away again.) That it is held for a while has no place in it.
    pub fn output(&self, input: f64) -> f64 {
        let steep = (self.drive * 5.0).exp2() - 1.0;
        let bent = if steep > 0.0 {
            let soft = |x: f64| x / x.hypot(1.0);
            let along = |x: f64| soft(x * steep + Self::LEAN);
            let way = along(Self::PIVOT) - along(-Self::PIVOT);
            2.0 * Self::PIVOT * (along(input) - along(0.0)) / way
        } else {
            input
        };
        self.dry * input + self.wet * self.stepped(bent)
    }

    /// On the nearest step of the bits; below the first one as it is.
    fn stepped(&self, sample: f64) -> f64 {
        let (count, whole) = ((self.bit_depth - 1.0).exp2(), Self::MU.ln_1p());
        let at = (sample.abs() * Self::MU / Self::REACH).ln_1p() / whole * count;
        if at < 1.0 || EffectValue::BitDepth.is_off_at(self.bit_depth) {
            return sample;
        }
        let step = (at.floor() + 0.5) / count;
        ((step * whole).exp_m1() / Self::MU * Self::REACH).copysign(sample)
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

/// What the high cut that each round goes through leaves of `freq`, 0 … 1; as at 48 kHz.
fn round_at(high_cut: f64, freq: f64) -> f64 {
    if EffectValue::HighCut.is_off_at(high_cut) {
        return 1.0;
    }
    let turn = TAU / 48_000.0;
    let kept = (-turn * high_cut).exp();
    (1.0 - kept) / (1.0 - 2.0 * kept * (turn * freq).cos() + kept * kept).sqrt()
}

impl Delay {
    /// Its echoes, the first one first; without end where there is feedback.
    pub fn echoes(&self) -> impl Iterator<Item = Echo> + use<> {
        let Self { time, feedback, high_cut, ping_pong, wet, .. } = *self;
        let dulls = round_at(high_cut, TREBLE);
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
    /// Seconds from one round through the largest room to the next, on average, and how much of that it is in the
    /// smallest.
    const ROUND: f64 = 0.0916;
    const SMALLEST: f64 = 0.2;
    /// Below about this (Hz) it fades in that share of its time.
    const BASS: f64 = 150.0;
    const BASS_TIME: f64 = 0.8;

    /// What its cuts leave of `freq` (Hz), 0 … 1; as at 48 kHz.
    pub fn cut_at(&self, freq: f64) -> f64 {
        let cut = |value: EffectValue, shape: BandShape, at: f64| {
            let band =
                EqBand { shape, freq: at, q: FRAC_1_SQRT_2, off: value.is_off_at(at), ..EqBand::default() };
            10f64.powf(band.response_db(freq, 48_000.0) / 20.0)
        };
        cut(EffectValue::LowCut, BandShape::LowCut, self.low_cut)
            * cut(EffectValue::HighCut, BandShape::HighCut, self.high_cut)
    }

    /// Seconds until `freq` (Hz) is 60 dB quieter: sooner than [`Reverb::decay`] in the treble by the damping, and
    /// always a little in the bass.
    pub fn decay_at(&self, freq: f64) -> f64 {
        let round = Self::ROUND * (Self::SMALLEST + (1.0 - Self::SMALLEST) * self.size);
        // What is left after one round of what falls by 60 dB in that time.
        let left = |decay: f64| 10f64.powf(-3.0 * round / decay);
        let turn = TAU / 48_000.0;
        let through = |kept: f64| -> Through {
            // A low-pass that keeps so much of what it holds.
            let (sin, cos) = (turn * freq).sin_cos();
            let (re, im) = (1.0 - kept * cos, kept * sin);
            let whole = re * re + im * im;
            [(1.0 - kept) * re / whole, -(1.0 - kept) * im / whole]
        };

        // As dull as it takes to have the treble fall in its time.
        let power = (left(self.decay * (1.0 - self.damping)) / left(self.decay)).powi(2);
        let (a, b) = (1.0 - power, 1.0 - power * (turn * TREBLE).cos());
        let treble = through(a / (b + (b * b - a * a).max(0.0).sqrt()));
        let [re, im] = through((-turn * Self::BASS).exp());
        let lean = 1.0 - left(self.decay * Self::BASS_TIME) / left(self.decay);
        let [re, im] = after(treble, [1.0 - lean * re, -lean * im]);
        60.0 / (60.0 / self.decay - 20.0 * re.hypot(im).log10() / round)
    }
}
