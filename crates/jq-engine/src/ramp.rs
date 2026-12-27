use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// How a gain (or another value) moves from one level to another: along `shape` over time, in even steps of `domain`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Curve {
    pub domain: Domain,
    pub shape: Shape,
}

/// What a ramp moves evenly in where its shape is [`Shape::Linear`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Domain {
    /// The gain itself.
    #[default]
    Amplitude,
    /// Decibels, as the ear hears a fade. A ramp to silence ends at the gain `floor` (e.g. the show's minimum level)
    /// and steps to silence from there; one from silence starts there.
    Decibel { floor: f32 },
    /// The travel of a mixing desk's fader ([`fader_position`]), its bottom at the gain `floor`, as with decibels.
    Fader { floor: f32 },
}

/// The way of a ramp over time: how much of it is done (0…1) at each moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Shape {
    /// Even steps.
    #[default]
    Linear,
    /// Smoothstep: gentle start and end, steeper in the middle.
    S,
    /// Leaves slowly and arrives fast (t²).
    EaseIn,
    /// Leaves fast and arrives slowly (t·(2 − t)).
    EaseOut,
    /// Slow near the louder level, whichever way the ramp goes: a fade-out
    /// stays up long and then falls (t²), a fade-in comes up quickly and
    /// settles gently (t·(2 − t)).
    SlowTop,
    /// One drawn by hand ([`Shape::custom`]).
    Custom(&'static Table),
}

/// Steps of a [`Table`]: 20 ms each in a fade of 10 s, straight lines between them.
const STEPS: usize = 512;

/// A drawn shape as the audio thread reads it: the share of the way at even steps of the time.
#[derive(Debug, PartialEq)]
pub struct Table([f32; STEPS + 1]);

impl Table {
    #[inline]
    fn at(&self, t: f32) -> f32 {
        let at = t.clamp(0.0, 1.0) * STEPS as f32;
        let step = (at as usize).min(STEPS - 1);
        let (a, b) = (self.0[step], self.0[step + 1]);
        a + (b - a) * (at - step as f32)
    }
}

/// Every table made so far, by its values' bits.
static TABLES: Mutex<Option<HashMap<Vec<u32>, &'static Table>>> = Mutex::new(None);

impl Shape {
    /// The shape `way` draws (the share of the way at a time, both 0…1; taken as 0 at the start and 1 at the end).
    ///
    /// Tables live as long as the program, one for each distinct shape that is played: a curve is then a plain copy
    /// that any thread can hold and the audio thread never frees. It allocates and locks: never on the audio thread.
    pub fn custom(way: impl Fn(f64) -> f64) -> Self {
        let mut table = [0.0; STEPS + 1];
        for (step, value) in table.iter_mut().enumerate() {
            let share = way(step as f64 / STEPS as f64) as f32;
            *value = if share.is_nan() { 0.0 } else { share.clamp(0.0, 1.0) };
        }
        (table[0], table[STEPS]) = (0.0, 1.0);
        let key = table.iter().map(|value| value.to_bits()).collect();
        let mut tables = TABLES.lock().unwrap_or_else(PoisonError::into_inner);
        let known = tables.get_or_insert_default().entry(key);
        Self::Custom(known.or_insert_with(|| Box::leak(Box::new(Table(table)))))
    }

    /// Share of the way at `t` (0…1); `rising`: the ramp goes up.
    #[inline]
    pub fn at(self, t: f32, rising: bool) -> f32 {
        let ease_in = || t * t;
        let ease_out = || t * (2.0 - t);
        match self {
            Shape::Linear => t,
            Shape::S => t * t * (3.0 - 2.0 * t),
            Shape::EaseIn => ease_in(),
            Shape::EaseOut => ease_out(),
            Shape::SlowTop if rising => ease_out(),
            Shape::SlowTop => ease_in(),
            Shape::Custom(table) => table.at(t),
        }
    }
}

impl Curve {
    /// Even steps in amplitude.
    pub const LINEAR: Self = Self::amplitude(Shape::Linear);
    /// Smoothstep in amplitude.
    pub const S: Self = Self::amplitude(Shape::S);

    /// Along `shape` in amplitude: also for what is no level (pan, rate).
    pub const fn amplitude(shape: Shape) -> Self {
        Self { domain: Domain::Amplitude, shape }
    }

    /// Along `shape` in dB, its floor at `db` (e.g. −60).
    pub fn decibel(db: f32, shape: Shape) -> Self {
        Self { domain: Domain::Decibel { floor: db_to_gain(db) }, shape }
    }

    /// Along `shape` on a fader whose bottom is at `db` (e.g. −60).
    pub fn fader(db: f32, shape: Shape) -> Self {
        Self { domain: Domain::Fader { floor: db_to_gain(db) }, shape }
    }
}

/// The fader taper, like a mixing desk: position (0…1) → dB at the limits +6 / −60; linear in between. Unity is at
/// three quarters of the travel, with fine steps around it and the lower range compressed towards silence.
pub const TAPER: [(f64, f64); 7] =
    [(0.0, -60.0), (0.15, -40.0), (0.25, -30.0), (0.375, -20.0), (0.5, -10.0), (0.75, 0.0), (1.0, 6.0)];

/// Where `db` sits on the fader taper; beyond its ends (0 at −60 dB, 1 at +6 dB) the end segments go on in a straight
/// line.
#[inline]
pub fn fader_position(db: f64) -> f64 {
    let mut i = 1;
    while i < TAPER.len() - 1 && db > TAPER[i].1 {
        i += 1;
    }
    let ((p0, db0), (p1, db1)) = (TAPER[i - 1], TAPER[i]);
    p0 + (db - db0) / (db1 - db0) * (p1 - p0)
}

/// The dB at `position` on the fader taper; the inverse of [`fader_position`].
#[inline]
pub fn fader_db(position: f64) -> f64 {
    let mut i = 1;
    while i < TAPER.len() - 1 && position > TAPER[i].0 {
        i += 1;
    }
    let ((p0, db0), (p1, db1)) = (TAPER[i - 1], TAPER[i]);
    db0 + (position - p0) / (p1 - p0) * (db1 - db0)
}

/// Floors outside this range are taken as its nearest end (−120 dB … −6 dB);
/// NaN as the default −60 dB.
pub(crate) fn sane_floor(floor: f32) -> f32 {
    if floor.is_nan() { 0.001 } else { floor.clamp(1e-6, 0.5) }
}

/// The way from one gain to another along a curve, without its time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Way {
    from: f32,
    to: f32,
    curve: Curve,
    /// In dB: `ln(to / from)`, both at least the floor. On the fader: the positions of both.
    log_ratio: f32,
    travel: (f64, f64),
}

impl Way {
    pub(crate) fn new(from: f32, to: f32, curve: Curve) -> Self {
        let plain = Self { from, to, curve, log_ratio: 0.0, travel: (0.0, 0.0) };
        let floor = match curve.domain {
            Domain::Amplitude => return plain,
            Domain::Decibel { floor } | Domain::Fader { floor } => sane_floor(floor),
        };
        if from < floor && to <= floor {
            // Below the floor all the way, inaudible: never up to the
            // floor (a silent cue would sound for the whole fade).
            return Self { curve: Curve::LINEAR, ..plain };
        }
        let from = from.max(floor);
        let end = to.max(floor);
        let position = |gain: f32| fader_position(20.0 * f64::from(gain).log10());
        match curve.domain {
            Domain::Fader { .. } => Self { from, travel: (position(from), position(end)), ..plain },
            _ => Self { from, log_ratio: (end / from).ln(), ..plain },
        }
    }

    /// The gain at `t` (0…1) of the time; at 1 the target itself.
    #[inline]
    pub(crate) fn at(&self, t: f32) -> f32 {
        if t >= 1.0 {
            return self.to;
        }
        let share = |rising: bool| self.curve.shape.at(t, rising);
        match self.curve.domain {
            Domain::Amplitude => self.from + (self.to - self.from) * share(self.to > self.from),
            Domain::Decibel { .. } => self.from * (self.log_ratio * share(self.log_ratio > 0.0)).exp(),
            Domain::Fader { .. } => {
                let (from, to) = self.travel;
                let db = fader_db(from + (to - from) * f64::from(share(to > from)));
                10f32.powf(db as f32 / 20.0)
            }
        }
    }
}

/// Gain that moves towards a target over a fixed number of frames.
/// Interpolated per sample, never per GUI frame.
#[derive(Clone, Copy, Debug)]
pub struct Ramp {
    way: Way,
    total: u32,
    elapsed: u32,
}

/// What a [`Ramp`] is made of, to be handed to another program.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RampParts {
    pub from: f32,
    pub to: f32,
    pub curve: Curve,
    pub frames: u32,
    /// Frames of them already gone.
    pub done: u32,
}

impl From<Ramp> for RampParts {
    fn from(ramp: Ramp) -> Self {
        let Ramp { way: Way { from, to, curve, .. }, total, elapsed } = ramp;
        Self { from, to, curve, frames: total, done: elapsed }
    }
}

impl From<RampParts> for Ramp {
    fn from(RampParts { from, to, curve, frames, done }: RampParts) -> Self {
        Self { way: Way::new(from, to, curve), total: frames, elapsed: done.min(frames) }
    }
}

impl Ramp {
    /// At rest at 1.
    pub(crate) const UNITY: Self = Self {
        way: Way { from: 1.0, to: 1.0, curve: Curve::LINEAR, log_ratio: 0.0, travel: (0.0, 0.0) },
        total: 0,
        elapsed: 0,
    };

    pub fn constant(gain: f32) -> Self {
        Self { way: Way::new(gain, gain, Curve::LINEAR), total: 0, elapsed: 0 }
    }

    /// Starts a new ramp from the current value. `frames == 0` jumps immediately.
    pub fn start(&mut self, to: f32, frames: u32, curve: Curve) {
        *self = Self { way: Way::new(self.value(), to, curve), total: frames, elapsed: 0 };
    }

    #[inline]
    pub fn value(&self) -> f32 {
        if self.elapsed >= self.total {
            return self.way.to;
        }
        self.way.at(self.elapsed as f32 / self.total as f32)
    }

    /// Returns the gain for the current frame and steps one frame ahead.
    #[inline]
    pub fn tick(&mut self) -> f32 {
        let v = self.value();
        if self.elapsed < self.total {
            self.elapsed += 1;
        }
        v
    }

    pub fn is_done(&self) -> bool {
        self.elapsed >= self.total
    }

    /// Steps `frames` ahead at once, as that many [`Ramp::tick`]s would.
    pub fn skip(&mut self, frames: u64) {
        self.elapsed = (u64::from(self.elapsed) + frames).min(u64::from(self.total)) as u32;
    }

    /// Ends the move where it is.
    pub(crate) fn freeze(&mut self) {
        *self = Self::constant(self.value());
    }

    /// Frames until the target is reached.
    pub fn left(&self) -> u32 {
        self.total.saturating_sub(self.elapsed)
    }

    pub fn target(&self) -> f32 {
        self.way.to
    }
}

/// Converts decibels to linear gain; anything at or below -120 dB is silence.
pub fn db_to_gain(db: f32) -> f32 {
    if db <= -120.0 { 0.0 } else { 10f32.powf(db / 20.0) }
}

/// Converts linear gain to decibels; silence is `-inf`.
pub fn gain_to_db(gain: f32) -> f32 {
    if gain <= 0.0 { f32::NEG_INFINITY } else { 20.0 * gain.log10() }
}

/// `share` (0…1) of the way between two gains, at its end exactly the second.
#[inline]
pub(crate) fn between(from: f32, to: f32, share: f32) -> f32 {
    if share >= 1.0 { to } else { from + (to - from) * share }
}

/// A ramp from 0 to 1: how much of a change is done.
pub(crate) fn progress(frames: u32) -> Ramp {
    let mut share = Ramp::constant(0.0);
    share.start(1.0, frames, Curve::LINEAR);
    share
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_ramp_hits_target_exactly() {
        let mut r = Ramp::constant(0.0);
        r.start(1.0, 4, Curve::LINEAR);
        let vals: Vec<f32> = (0..6).map(|_| r.tick()).collect();
        assert_eq!(vals, [0.0, 0.25, 0.5, 0.75, 1.0, 1.0]);
        assert!(r.is_done());
    }

    #[test]
    fn restart_continues_from_current_value() {
        let mut r = Ramp::constant(1.0);
        r.start(0.0, 4, Curve::LINEAR);
        r.tick();
        r.tick();
        r.start(1.0, 2, Curve::S);
        assert_eq!(r.tick(), 0.5);
    }

    #[test]
    fn a_ramp_made_of_its_parts_goes_the_same_way() {
        for curve in [Curve::S, Curve::decibel(-60.0, Shape::SlowTop), Curve::fader(-60.0, Shape::Linear)] {
            for (from, to) in [(0.0, 1.0), (1.0, 0.0), (0.3, 0.7), (0.0, 0.0), (0.0001, 0.0005)] {
                let mut ramp = Ramp::constant(from);
                ramp.start(to, 100, curve);
                ramp.skip(30);
                let mut again = Ramp::from(RampParts::from(ramp));
                assert!((0..80).all(|_| ramp.tick() == again.tick()), "{curve:?} {from} {to}");
            }
        }
    }

    #[test]
    fn s_curve_is_symmetric() {
        let mut r = Ramp::constant(0.0);
        r.start(1.0, 2, Curve::S);
        r.tick();
        assert!((r.value() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn decibel_ramp_moves_evenly_in_db() {
        let mut r = Ramp::constant(1.0);
        r.start(0.01, 4, Curve::decibel(-60.0, Shape::Linear));
        let db: Vec<f32> = (0..5).map(|_| gain_to_db(r.tick())).collect();
        for (got, want) in db.iter().zip([0.0, -10.0, -20.0, -30.0, -40.0]) {
            assert!((got - want).abs() < 1e-3, "{db:?}");
        }
    }

    #[test]
    fn decibel_ramp_reaches_and_leaves_silence_via_the_floor() {
        let mut r = Ramp::constant(1.0);
        r.start(0.0, 4, Curve::decibel(-60.0, Shape::Linear));
        let out: Vec<f32> = (0..5).map(|_| r.tick()).collect();
        assert!((gain_to_db(out[2]) + 30.0).abs() < 1e-3, "halfway to −60 dB: {out:?}");
        assert!((gain_to_db(out[3]) + 45.0).abs() < 1e-3, "{out:?}");
        assert_eq!(out[4], 0.0, "silence exactly at the end");

        let mut r = Ramp::constant(0.0);
        r.start(0.5, 2, Curve::decibel(-40.0, Shape::Linear));
        assert!((gain_to_db(r.tick()) + 40.0).abs() < 1e-3, "fade-in starts at the floor");
        r.tick();
        assert_eq!(r.tick(), 0.5);
    }

    #[test]
    fn decibel_s_curve_is_smoothstep_in_db() {
        let mut r = Ramp::constant(1.0);
        r.start(0.01, 4, Curve::decibel(-60.0, Shape::S));
        let db: Vec<f32> = (0..5).map(|_| gain_to_db(r.tick())).collect();
        // Smoothstep at 1/4, 1/2, 3/4: 0.15625, 0.5, 0.84375 of −40 dB.
        for (got, want) in db.iter().zip([0.0, -6.25, -20.0, -33.75, -40.0]) {
            assert!((got - want).abs() < 1e-3, "{db:?}");
        }
        let mut r = Ramp::constant(1.0);
        r.start(0.0, 2, Curve::decibel(-60.0, Shape::S));
        r.tick();
        assert!((gain_to_db(r.tick()) + 30.0).abs() < 1e-3, "halfway to the floor");
        assert_eq!(r.tick(), 0.0);
    }

    #[test]
    fn decibel_slow_top_follows_the_level_both_ways() {
        let db = |shape, from, to| {
            let mut r = Ramp::constant(from);
            r.start(to, 4, Curve::decibel(-60.0, shape));
            (0..5).map(|_| gain_to_db(r.tick())).collect::<Vec<f32>>()
        };
        // Between 0 and −40 dB: t² and t·(2 − t) at 1/4, 1/2, 3/4.
        let top_down = [0.0, -2.5, -10.0, -22.5, -40.0];
        let top_up = [-40.0, -22.5, -10.0, -2.5, 0.0];
        for (shape, from, to, want) in
            [(Shape::SlowTop, 1.0, 0.01, top_down), (Shape::SlowTop, 0.01, 1.0, top_up)]
        {
            let got = db(shape, from, to);
            assert!(
                got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-3),
                "{shape:?} {from}→{to}: {got:?}"
            );
        }
    }

    #[test]
    fn decibel_floor_is_kept_sane() {
        for (floor, curve) in [f32::NAN, 0.0, -1.0, f32::INFINITY].into_iter().flat_map(|f| {
            [Shape::Linear, Shape::S, Shape::SlowTop]
                .map(|shape| (f, Curve { domain: Domain::Decibel { floor: f }, shape }))
        }) {
            let mut r = Ramp::constant(1.0);
            r.start(0.0, 4, curve);
            let out: Vec<f32> = (0..5).map(|_| r.tick()).collect();
            assert!(out.iter().all(|g| g.is_finite() && (0.0..=1.0).contains(g)), "{floor}: {out:?}");
            assert_eq!(out[4], 0.0);
        }
    }

    #[test]
    fn db_round_trip() {
        assert_eq!(db_to_gain(0.0), 1.0);
        assert!((db_to_gain(-6.0) - 0.501).abs() < 1e-3);
        assert_eq!(db_to_gain(f32::NEG_INFINITY), 0.0);
        assert!((gain_to_db(db_to_gain(-14.0)) + 14.0).abs() < 1e-4);
    }

    #[test]
    fn decibel_ramp_below_the_floor_stays_below() {
        let floor = 0.01;
        let mut r = Ramp::constant(0.0);
        r.start(0.0, 4, Curve::decibel(-40.0, Shape::SlowTop));
        assert!((0..6).all(|_| r.tick() == 0.0), "silence stays silent");
        let mut r = Ramp::constant(0.001);
        r.start(0.0, 4, Curve::decibel(-40.0, Shape::Linear));
        assert!((0..6).all(|_| r.tick() <= 0.001));
        // From silence upwards it still starts at the floor.
        let mut r = Ramp::constant(0.0);
        r.start(1.0, 4, Curve::decibel(-40.0, Shape::Linear));
        r.tick();
        assert!(r.tick() > floor);
    }

    #[test]
    fn ease_in_and_out_follow_the_time_both_ways() {
        let at = |shape, from, to| {
            let mut r = Ramp::constant(from);
            r.start(to, 4, Curve::amplitude(shape));
            (0..5).map(|_| r.tick()).collect::<Vec<f32>>()
        };
        assert_eq!(at(Shape::EaseIn, 0.0, 1.0), [0.0, 0.0625, 0.25, 0.5625, 1.0]);
        assert_eq!(at(Shape::EaseIn, 1.0, 0.0), [1.0, 0.9375, 0.75, 0.4375, 0.0]);
        assert_eq!(at(Shape::EaseOut, 0.0, 1.0), [0.0, 0.4375, 0.75, 0.9375, 1.0]);
        assert_eq!(at(Shape::EaseOut, 1.0, 0.0), [1.0, 0.5625, 0.25, 0.0625, 0.0]);
    }

    #[test]
    fn a_fader_ramp_moves_evenly_over_the_faders_travel() {
        // From 0 dB (three quarters up) to silence: a quarter of the travel at each step.
        let mut r = Ramp::constant(1.0);
        r.start(0.0, 3, Curve::fader(-60.0, Shape::Linear));
        let out: Vec<f32> = (0..4).map(|_| r.tick()).collect();
        for (got, want) in out.iter().zip([0.0, -10.0, -30.0]) {
            assert!((gain_to_db(*got) - want).abs() < 1e-3, "{out:?}");
        }
        assert_eq!(out[3], 0.0, "silence exactly at the end");
        let mut r = Ramp::constant(0.0);
        r.start(1.0, 3, Curve::fader(-60.0, Shape::Linear));
        let out: Vec<f32> = (0..4).map(|_| r.tick()).collect();
        for (got, want) in out.iter().zip([-60.0, -30.0, -10.0, 0.0]) {
            assert!((gain_to_db(*got) - want).abs() < 1e-3, "{out:?}");
        }
        for db in [-90.0, -60.0, -35.0, -3.3, 0.0, 6.0, 20.0] {
            assert!((fader_db(fader_position(db)) - db).abs() < 1e-9, "{db}");
        }
    }

    #[test]
    fn a_drawn_shape_is_followed_and_made_once() {
        let steps = |t: f64| if t < 0.5 { t } else { 1.0 - (1.0 - t) * (1.0 - t) * 2.0 };
        let shape = Shape::custom(steps);
        for i in 0..=1000 {
            let t = i as f32 / 1000.0;
            assert!((shape.at(t, true) - steps(f64::from(t)) as f32).abs() < 1e-3, "{t}");
        }
        let (Shape::Custom(a), Shape::Custom(b)) = (shape, Shape::custom(steps)) else { panic!() };
        assert!(std::ptr::eq(a, b), "the same shape shares its table");
        let broken = Shape::custom(|t| if t < 0.5 { f64::NAN } else { 7.0 });
        assert_eq!((broken.at(0.0, true), broken.at(0.2, true), broken.at(0.8, true)), (0.0, 0.0, 1.0));
        let mut r = Ramp::constant(1.0);
        r.start(0.0, 4, Curve::decibel(-40.0, shape));
        let db: Vec<f32> = (0..4).map(|_| gain_to_db(r.tick())).collect();
        for (got, want) in db.iter().zip([0.0, -10.0, -20.0, -35.0]) {
            assert!((got - want).abs() < 0.1, "{db:?}");
        }
        assert_eq!(r.tick(), 0.0);
    }
}
