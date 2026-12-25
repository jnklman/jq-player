//! One effect of a chain: its values, on their way from one setting to the next, and what it does to the signal.

use crate::bus::Frame;
use crate::meter::ChannelPeak;
use crate::ramp::{Curve, Ramp};

use super::delay::Delay;
use super::dynamics::{Compressor, Limiter};
use super::eq::Eq;
use super::reverb::Reverb;
use super::settings::{EffectId, EffectParams, EffectSettings, VALUES, Values};

/// Frames for which the values of an effect are worked out at a time while they move; in between they go straight. They
/// count from the start of a move, so the length of a block is never heard.
const STEP: usize = 32;

// It lies in the box of its `Unit`.
#[allow(clippy::large_enum_variant)]
enum Kind {
    Eq(Eq),
    Delay(Delay),
    Reverb(Reverb),
    Compressor(Compressor),
    Limiter(Limiter),
}

impl Kind {
    fn new(settings: &EffectSettings, rate: f32) -> Self {
        match settings {
            EffectSettings::Eq(_) => Self::Eq(Eq::new(rate)),
            EffectSettings::Delay { .. } => Self::Delay(Delay::new(rate, settings.memory())),
            EffectSettings::Reverb { .. } => Self::Reverb(Reverb::new(rate)),
            EffectSettings::Compressor { .. } => Self::Compressor(Compressor::new(rate)),
            EffectSettings::Limiter { .. } => Self::Limiter(Limiter::new(rate)),
        }
    }

    fn run(&mut self, frames: &mut [Frame]) {
        match self {
            Self::Eq(eq) => eq.run(frames),
            Self::Delay(delay) => delay.run(frames),
            Self::Reverb(reverb) => reverb.run(frames),
            Self::Compressor(compressor) => compressor.run(frames),
            Self::Limiter(limiter) => limiter.run(frames),
        }
    }

    fn clear(&mut self) {
        match self {
            Self::Eq(eq) => eq.clear(),
            Self::Delay(delay) => delay.clear(),
            Self::Reverb(reverb) => reverb.clear(),
            Self::Compressor(compressor) => compressor.clear(),
            Self::Limiter(limiter) => limiter.clear(),
        }
    }

    /// Those with a memory take in what they hear from silence up, over `frames`.
    fn begin(&mut self, frames: u32) {
        match self {
            Self::Delay(delay) => delay.begin(frames),
            Self::Reverb(reverb) => reverb.begin(frames),
            Self::Eq(_) | Self::Compressor(_) | Self::Limiter(_) => {}
        }
    }

    /// The most the last run took away, in dB.
    fn reduction(&self) -> f32 {
        match self {
            Self::Compressor(compressor) => compressor.reduction(),
            Self::Limiter(limiter) => limiter.reduction(),
            Self::Eq(_) | Self::Delay(_) | Self::Reverb(_) => 0.0,
        }
    }
}

/// An effect as it runs.
pub(super) struct Unit {
    pub(super) params: EffectParams,
    /// Seconds of memory it was made with.
    memory: f32,
    values: [Ramp; VALUES],
    moving: bool,
    /// Frames left of the step begun last, to whose end the values are ahead.
    step_left: usize,
    /// How much of it is heard in place of the signal without it.
    share: Ramp,
    /// Frames before `share` begins to move and it hears anything.
    wait: u32,
    /// Taken out of the chain; it stays until it is blended out.
    leaving: bool,
    /// It holds nothing of what it has heard.
    clean: bool,
    /// What it takes away, in dB.
    reduction: ChannelPeak,
    kind: Kind,
}

impl Unit {
    pub(super) fn new(params: EffectParams, rate: f32) -> Self {
        let mut unit = Self {
            params,
            memory: params.settings.memory(),
            values: params.settings.values().map(Ramp::constant),
            moving: false,
            step_left: 0,
            share: Ramp::constant(f32::from(params.on)),
            wait: 0,
            leaving: false,
            clean: true,
            reduction: ChannelPeak::default(),
            kind: Kind::new(&params.settings, rate),
        };
        unit.aim(0);
        unit
    }

    fn aim(&mut self, frames: u32) {
        let values: Values = std::array::from_fn(|i| self.values[i].value());
        match &mut self.kind {
            Kind::Eq(eq) => eq.aim(&values, &self.params.settings.shapes(), frames),
            Kind::Delay(delay) => delay.aim(&values, frames),
            Kind::Reverb(reverb) => reverb.aim(&values, frames),
            Kind::Compressor(compressor) => compressor.aim(&values, frames),
            Kind::Limiter(limiter) => limiter.aim(&values, frames),
        }
    }

    /// It is heard, or still on its way out.
    pub(super) fn is_heard(&self) -> bool {
        !self.share.is_done() || self.share.value() > 0.0
    }

    pub(super) fn is(&self, id: EffectId) -> bool {
        !self.leaving && self.params.id == id
    }

    /// Whether it can go on in the place of `other`, with the settings of that.
    pub(super) fn can_become(&self, other: &Self) -> bool {
        self.is(other.params.id)
            && self.params.settings.same_kind(&other.params.settings)
            && self.memory >= other.memory
    }

    /// Moves to `params` over `frames`; at once what is not heard.
    pub(super) fn set(&mut self, params: EffectParams, frames: u32) {
        if !self.params.settings.same_kind(&params.settings) {
            return;
        }
        let was = self.params.settings.shapes();
        self.params = params;
        let glide = if self.is_heard() { frames } else { 0 };
        for (i, (value, to)) in self.values.iter_mut().zip(params.settings.values()).enumerate() {
            if value.target() != to {
                // A band that was off has nothing to come from.
                let new = matches!(params.settings, EffectSettings::Eq(_)) && was[i / 3].is_none();
                let at_once = new || params.settings.blends_itself(i);
                value.start(to, if at_once { 0 } else { glide }, Curve::LINEAR);
            }
        }
        self.moving = self.values.iter().any(|value| !value.is_done());
        self.step_left = 0;
        self.aim(glide);
        let share = f32::from(params.on);
        if self.share.target() != share {
            if !self.is_heard() {
                self.kind.begin(frames);
            }
            self.share.start(share, frames, Curve::LINEAR);
            self.rest_if_silent();
        }
    }

    /// Blends in a new effect of a chain that sounds, after `wait` frames.
    pub(super) fn enter(&mut self, frames: u32, wait: u32) {
        self.wait = wait;
        self.kind.begin(frames);
        self.share = Ramp::constant(0.0);
        self.share.start(f32::from(self.params.on), frames, Curve::LINEAR);
    }

    pub(super) fn leave(&mut self, frames: u32) {
        if !self.leaving {
            (self.leaving, self.wait) = (true, 0);
            self.share.start(0.0, frames, Curve::LINEAR);
        }
    }

    /// Off, it keeps nothing of what it heard.
    fn rest_if_silent(&mut self) {
        if !self.is_heard() {
            self.clear();
        }
    }

    pub(super) fn clear(&mut self) {
        if !std::mem::replace(&mut self.clean, true) {
            self.kind.clear();
        }
    }

    /// If it holds nothing yet, it takes in what it hears from silence up, over `frames`.
    pub(super) fn begin(&mut self, frames: u32) {
        if self.clean {
            self.kind.begin(frames);
        }
    }

    /// Lets time pass in which nothing sounds.
    pub(super) fn skip(&mut self, frames: usize) {
        let waited = self.wait.min(frames as u32);
        self.wait -= waited;
        self.share.skip((frames as u32 - waited).into());
        self.rest_if_silent();
        if self.moving {
            self.step(frames, 0);
        }
    }

    fn step(&mut self, frames: usize, glide: u32) {
        self.values.iter_mut().for_each(|value| value.skip(frames as u64));
        self.step_left = 0;
        self.moving = self.values.iter().any(|value| !value.is_done());
        self.aim(glide);
    }

    /// `dry` is room for a copy of `frames`.
    pub(super) fn run(&mut self, frames: &mut [Frame], dry: &mut [Frame]) {
        let waited = (self.wait as usize).min(frames.len());
        self.wait -= waited as u32;
        let frames = &mut frames[waited..];
        if !self.is_heard() {
            if self.moving {
                self.step(frames.len(), 0);
            }
            return;
        }
        self.clean = false;
        let blending = !self.share.is_done();
        let dry = &mut dry[..frames.len()];
        if blending {
            dry.copy_from_slice(frames);
        }
        let mut from = 0;
        while from < frames.len() {
            if self.moving && self.step_left == 0 {
                self.step(STEP, STEP as u32);
                self.step_left = STEP;
            }
            let rest = &mut frames[from..];
            let length = if self.step_left > 0 { self.step_left.min(rest.len()) } else { rest.len() };
            self.kind.run(&mut rest[..length]);
            self.reduction.take([self.kind.reduction()].iter());
            self.step_left = self.step_left.saturating_sub(length);
            from += length;
        }
        // Not to happen, but it would stay in the memory of the effect for ever.
        if !frames.as_flattened().iter().sum::<f32>().is_finite() {
            self.clear();
            frames.fill([0.0; 2]);
        }
        if blending {
            for (frame, dry) in frames.iter_mut().zip(dry) {
                let share = self.share.tick();
                *frame = [dry[0] + (frame[0] - dry[0]) * share, dry[1] + (frame[1] - dry[1]) * share];
            }
            self.rest_if_silent();
        }
    }

    /// What it has taken away since the last report, in dB (see [`ChannelPeak::report`]); nothing once it is on its way
    /// out.
    pub(super) fn take_reduction(&mut self) -> Option<(EffectId, f32)> {
        if self.leaving { None } else { self.reduction.report().map(|db| (self.params.id, db)) }
    }

    /// Frames for which silence may come out of it before what it still holds does.
    pub(super) fn memory(&self) -> u32 {
        match &self.kind {
            _ if !self.is_heard() => 0,
            Kind::Eq(eq) => eq.memory(),
            Kind::Delay(delay) => delay.memory(),
            Kind::Reverb(reverb) => reverb.memory(),
            Kind::Compressor(_) | Kind::Limiter(_) => 0,
        }
    }
}
