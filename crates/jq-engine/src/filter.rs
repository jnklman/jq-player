//! The filters of the engine, for all that needs one: the bands of the equalizer, the cuts of the reverb and of what
//! a compressor goes by, and the low cut of ducking by level.
//!
//! Each is a state variable filter in Simper's (trapezoidal) form, a steep cut up to four of them ([`Coefs::band`]). It
//! keeps its state whatever its values do, and all shapes share it: they differ only in how its parts are summed. So
//! frequency, gain, Q and even the shape can glide while it sounds ([`Filter`]). [`Cuts`] are two of them.

use std::f64::consts::{FRAC_1_SQRT_2, PI};

use crate::bus::Frame;
use crate::fx::{BandShape, HIGHEST_HZ, LOWEST_HZ, MAX_ORDER};

/// Filters of one band.
pub(crate) const STAGES: usize = MAX_ORDER as usize / 2;

/// The Q of the flattest cut (Butterworth), however steep.
pub(crate) const FLATTEST: f64 = FRAC_1_SQRT_2;

/// The filter's frequency and damping, and how much of the input, band and low part make its output.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Coefs([f64; 5]);

impl Coefs {
    /// Passes everything unchanged.
    pub(crate) const FLAT: Self = Self([0.1, 1.0, 1.0, 0.0, 0.0]);

    /// Whether it passes everything unchanged, whatever its frequency: a band without a gain.
    fn is_flat(&self) -> bool {
        self.0[2..] == Self::FLAT.0[2..]
    }

    /// Those of all filters of a band.
    pub(crate) fn band(shape: BandShape, freq: f64, gain_db: f64, q: f64, rate: f64) -> [Self; STAGES] {
        let g = (PI * freq.min(rate * 0.49) / rate).tan();
        let a = 10f64.powf(gain_db / 40.0);
        let k = 1.0 / q;
        // What is left of an odd order falls by 6 dB per octave: half of a filter that has its corner twice.
        let single = |low: f64| [g, 2.0, f64::from(low < 0.0), low, low];
        let one = match shape {
            BandShape::LowCut(order) => {
                return Self::cut(order, q, |k| [g, k, 1.0, -k, -1.0], single(-1.0));
            }
            BandShape::HighCut(order) => {
                return Self::cut(order, q, |k| [g, k, 0.0, 0.0, 1.0], single(1.0));
            }
            BandShape::Bell => {
                let k = k / a;
                [g, k, 1.0, k * (a * a - 1.0), 0.0]
            }
            BandShape::Notch => [g, k, 1.0, -k, 0.0],
            BandShape::LowShelf => [g / a.sqrt(), k, 1.0, k * (a - 1.0), a * a - 1.0],
            BandShape::HighShelf => [g * a.sqrt(), k, a * a, k * (1.0 - a) * a, 1.0 - a * a],
        };
        let mut stages = [Self::FLAT; STAGES];
        stages[0] = Self(one);
        stages
    }

    /// The filters of a cut of `order`, of which `pair` makes those that fall by 12 dB per octave from their damping:
    /// together as flat as can be (Butterworth) at a `q` of 0.71. That changes only the one that rises most, so all
    /// orders pass their corner at the same level.
    fn cut(order: u32, q: f64, pair: impl Fn(f64) -> [f64; 5], single: [f64; 5]) -> [Self; STAGES] {
        std::array::from_fn(|i| match (order as usize).saturating_sub(2 * i) {
            0 => Self::FLAT,
            1 => Self(single),
            _ => {
                let lean = (PI * (2 * i + 1) as f64 / f64::from(2 * order)).sin();
                let own = if i == 0 { q * ((PI / 4.0).sin() / lean) } else { 0.5 / lean };
                Self(pair(1.0 / own))
            }
        })
    }

    /// Runs `frames` through the filter that holds `state`, which [`settle`] is to follow now and then.
    #[inline]
    pub(crate) fn run(&self, state: &mut State, frames: &mut [Frame]) {
        let [g, k, input, band, low] = self.0;
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        for frame in frames {
            for (sample, [s1, s2]) in frame.iter_mut().zip(&mut *state) {
                let x = f64::from(*sample);
                let v3 = x - *s2;
                let v1 = a1 * *s1 + a2 * v3;
                let v2 = *s2 + a2 * *s1 + a3 * v3;
                *s1 = 2.0 * v1 - *s1;
                *s2 = 2.0 * v2 - *s2;
                *sample = (input * x + band * v1 + low * v2) as f32;
            }
        }
    }
}

/// What a filter holds of each side.
pub(crate) type State = [[f64; 2]; 2];

/// Of a filter that has heard nothing.
pub(crate) const SILENT: State = [[0.0; 2]; 2];

/// What fades away in a filter would end in numbers so small that they are slow to work with.
pub(crate) fn settle(state: &mut State) {
    for held in state.as_flattened_mut() {
        if held.abs() < 1e-15 {
            *held = 0.0;
        }
    }
}

/// One filter on both sides, whose values can glide.
#[derive(Clone, Copy)]
pub(crate) struct Filter {
    shape: Option<BandShape>,
    now: Coefs,
    to: Coefs,
    step: [f64; 5],
    left: u32,
    /// Frames for which a new shape still takes its time, whatever the values do.
    reshaping: u32,
    state: State,
}

impl Filter {
    pub(crate) const OFF: Self = Self {
        shape: None,
        now: Coefs::FLAT,
        to: Coefs::FLAT,
        step: [0.0; 5],
        left: 0,
        reshaping: 0,
        state: SILENT,
    };

    /// Goes to the values `to` of a `shape` (`None`: none, then to [`Coefs::FLAT`]) over `frames`.
    pub(crate) fn aim(&mut self, shape: Option<BandShape>, to: Coefs, frames: u32) {
        if shape != self.shape {
            (self.shape, self.reshaping) = (shape, frames);
        }
        // (At once is at once, whatever was on its way.)
        self.reshaping = if frames == 0 { 0 } else { self.reshaping };
        let frames = frames.max(self.reshaping);
        self.to = to;
        self.left = if to == self.now { 0 } else { frames };
        if self.left == 0 {
            self.now = to;
        } else {
            self.step = std::array::from_fn(|i| (to.0[i] - self.now.0[i]) / f64::from(frames));
        }
    }

    /// Nothing changes on the way through it, now and until it is aimed anew.
    pub(crate) fn is_flat(&self) -> bool {
        self.left == 0 && self.now.is_flat()
    }

    pub(crate) fn run(&mut self, frames: &mut [Frame]) {
        if self.is_flat() {
            self.state = SILENT;
            return;
        }
        self.reshaping = self.reshaping.saturating_sub(frames.len() as u32);
        let gliding = (self.left as usize).min(frames.len());
        let (moving, still) = frames.split_at_mut(gliding);
        for frame in moving {
            self.left -= 1;
            if self.left == 0 {
                self.now = self.to;
            } else {
                self.now.0.iter_mut().zip(self.step).for_each(|(now, step)| *now += step);
            }
            self.now.run(&mut self.state, std::slice::from_mut(frame));
        }
        self.now.run(&mut self.state, still);
        settle(&mut self.state);
    }

    /// Forgets what it has heard.
    pub(crate) fn clear(&mut self) {
        self.state = SILENT;
    }

    /// Lowers what it still holds of what it has heard to `level` of that.
    pub(crate) fn lower(&mut self, level: f32) {
        self.state.as_flattened_mut().iter_mut().for_each(|held| *held *= f64::from(level));
    }
}

/// A low and a high cut of 12 dB per octave, each of which passes everything unchanged at the end of its range.
pub(crate) struct Cuts {
    filters: [Filter; 2],
    /// Frames in which one comes in or goes.
    blend: u32,
    rate: f64,
}

impl Cuts {
    pub(crate) fn new(rate: f32, blend: u32) -> Self {
        Self { filters: [Filter::OFF; 2], blend, rate: f64::from(rate) }
    }

    /// To frequencies given as the logarithm to base 2.
    pub(crate) fn aim(&mut self, low: f32, high: f32, frames: u32) {
        let (low_off, high_off) = (low <= LOWEST_HZ.log2(), high >= HIGHEST_HZ.log2());
        let cuts = [(BandShape::LowCut(2), low, low_off), (BandShape::HighCut(2), high, high_off)];
        for (filter, (shape, freq, off)) in self.filters.iter_mut().zip(cuts) {
            let mut to = Coefs::band(shape, f64::from(freq).exp2(), 0.0, FLATTEST, self.rate)[0];
            // The same filter, of which nothing is heard: only how its parts are summed changes on the way there.
            let flat = Coefs([to.0[0], to.0[1], 1.0, 0.0, 0.0]);
            if off {
                to = flat;
            } else if filter.is_flat() {
                filter.now = flat;
            }
            let shape = (!off).then_some(shape);
            let turns = frames > 0 && shape != filter.shape;
            filter.aim(shape, to, if turns { self.blend } else { frames });
        }
    }

    pub(crate) fn run(&mut self, frames: &mut [Frame]) {
        self.filters.iter_mut().for_each(|filter| filter.run(frames));
    }

    /// Nothing changes on the way through them, until they are aimed anew.
    pub(crate) fn are_flat(&self) -> bool {
        self.filters.iter().all(Filter::is_flat)
    }

    pub(crate) fn clear(&mut self) {
        self.filters.iter_mut().for_each(Filter::clear);
    }

    pub(crate) fn lower(&mut self, level: f32) {
        self.filters.iter_mut().for_each(|filter| filter.lower(level));
    }
}
