//! What lies over the saved effects of a running voice or a bus: values that effect cues have moved or are moving, and
//! effects switched on or off live. Each [`LiveValue`] knows its way by the clock ([`Glide`]), so it can be reckoned
//! without the engine (in a fast-forward) and handed to one part-way; [`LiveEffects::tell`] is the one place that
//! brings an engine in line with it.

use std::time::{Duration, Instant};

use jq_engine::{
    Controller, Curve, EffectMove, EffectParams, EffectPart, EffectParts, EffectTarget, EngineError,
    PARAM_SMOOTHING, Ramp, plain_curve,
};
use jq_show::{Effect, EffectId, EffectValue};

use super::id_of;

/// What of an effect can lie over what is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// Whether it is on: 0 or 1.
    On,
    Value(EffectValue),
}

impl Part {
    /// What `effect` has it set to; `None` if it has none such.
    fn of(self, effect: &Effect) -> Option<f64> {
        match self {
            Self::On => Some(f64::from(u8::from(!effect.off))),
            Self::Value(value) => effect.kind.value(value),
        }
    }

    fn engine(self) -> EffectPart {
        use {EffectPart as P, EffectValue as V};
        let band = |band: usize| band.wrapping_sub(1);
        match self {
            Self::On => P::On,
            Self::Value(value) => match value {
                V::BandFreq { band: of } => P::BandFreq(band(of)),
                V::BandGain { band: of } => P::BandGain(band(of)),
                V::BandQ { band: of } => P::BandQ(band(of)),
                V::Time => P::Time,
                V::Feedback => P::Feedback,
                V::Decay => P::Decay,
                V::PreDelay => P::PreDelay,
                V::Size => P::Size,
                V::Damping => P::Damping,
                V::LowCut => P::LowCut,
                V::HighCut => P::HighCut,
                V::Tone => P::Tone,
                V::Threshold => P::Threshold,
                V::Ratio => P::Ratio,
                V::Knee => P::Knee,
                V::Attack => P::Attack,
                V::Release => P::Release,
                V::Gain => P::Gain,
                V::Ceiling => P::Ceiling,
                V::Dry => P::Dry,
                V::Wet => P::Wet,
            },
        }
    }

    /// `value` as it moves: in even steps of what is heard.
    fn scaled(self, value: f64) -> f32 {
        self.engine().scaled(value as f32)
    }
}

/// The way of a value, scaled as it moves.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Glide {
    from: f32,
    to: f32,
    curve: Curve,
    time: Duration,
    /// How much of the time was over at `since`, or is while it stands (`None`).
    done: Duration,
    since: Option<Instant>,
}

impl Glide {
    fn resting(at: f32) -> Self {
        Self {
            from: at,
            to: at,
            curve: Curve::LINEAR,
            time: Duration::ZERO,
            done: Duration::ZERO,
            since: None,
        }
    }

    fn passed(&self, now: Instant) -> Duration {
        let since = self.since.map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
        (self.done + since).min(self.time)
    }

    fn left(&self, now: Instant) -> Duration {
        self.time - self.passed(now)
    }

    /// The way in `total` steps, as far as it has come.
    fn way(&self, total: u32, now: Instant) -> Ramp {
        let mut ramp = Ramp::constant(self.from);
        ramp.start(self.to, total, self.curve);
        let share = self.passed(now).as_secs_f64() / self.time.as_secs_f64().max(f64::MIN_POSITIVE);
        ramp.skip(if self.left(now).is_zero() { total.into() } else { (share * f64::from(total)) as u64 });
        ramp
    }

    fn value(&self, now: Instant) -> f32 {
        self.way(1 << 20, now).value()
    }

    fn hold(&mut self, held: bool, now: Instant) {
        if held != self.since.is_none() {
            (self.done, self.since) = (self.passed(now), (!held).then_some(now));
        }
    }
}

/// What the engine has still to be told of a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Due {
    /// To move it from where it has it, in the time left.
    Move,
    /// To put it where the glide is.
    Put,
    /// To end the move where it is, which it answers.
    Freeze,
}

/// One value in place of the saved one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LiveValue {
    effect: EffectId,
    part: Part,
    /// The saved value it lies over; it goes once that is edited.
    own: f64,
    /// Where it is, or goes.
    to: f64,
    /// The number of the move that a cue made; 0: of none, or that is ended.
    id: u64,
    glide: Glide,
    /// The cue that moves it is paused.
    held: bool,
    /// Its move was ended where it was; the engine tells where.
    ended: bool,
    due: Option<Due>,
    /// The engine was told to hold it.
    told_held: bool,
}

impl LiveValue {
    /// Only part of the effect is heard, and nothing moves that.
    fn rests_between(&self, now: Instant) -> bool {
        self.part == Part::On && self.glide.left(now).is_zero() && !matches!(self.glide.to, 0.0 | 1.0)
    }

    fn now(&self, now: Instant) -> f64 {
        if self.part != Part::On && !self.ended && self.glide.left(now).is_zero() {
            return self.to;
        }
        f64::from(self.part.engine().unscaled(self.glide.value(now)))
    }

    /// Stands at `value` (scaled) from now on.
    fn rest(&mut self, value: f32) {
        self.glide = Glide::resting(value);
        // An effect heard in part is still one that is on, or off.
        if self.part != Part::On || matches!(value, 0.0 | 1.0) {
            self.to = f64::from(self.part.engine().unscaled(value));
        }
    }

    /// Not what is saved, or on its way.
    fn differs(&self, now: Instant) -> bool {
        !self.glide.left(now).is_zero() || (self.glide.value(now) - self.part.scaled(self.own)).abs() > 1e-4
    }
}

/// See the module's documentation.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LiveEffects {
    values: Vec<LiveValue>,
    /// What no longer lies over the saved values, for the engine to go back to them even if it is on its way there.
    dropped: Vec<(EffectId, Part)>,
}

/// How an effect cue moves something.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fade {
    /// The number of the move; 0: of no cue.
    pub(crate) id: u64,
    pub(crate) time: Duration,
    pub(crate) curve: Curve,
}

impl Fade {
    /// At once, but smoothly.
    pub(crate) const SMOOTH: Self = Self { id: 0, time: PARAM_SMOOTHING, curve: Curve::LINEAR };
}

/// An effect as it is heard now, where that is not as saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Heard {
    /// How much of it is heard, 0 … 1.
    pub(crate) share: Option<f64>,
    pub(crate) values: Vec<(EffectValue, f64)>,
}

impl LiveEffects {
    /// Moves `part` of an effect saved as `saved` to `to`, from where it is; whether it has such a part.
    pub(crate) fn start(&mut self, saved: &Effect, part: Part, to: f64, fade: Fade, now: Instant) -> bool {
        let Some(own) = part.of(saved) else { return false };
        let is = |effect: EffectId, of: Part| effect == saved.id && of == part;
        let before = self.values.iter().position(|value| is(value.effect, value.part));
        let before = before.map(|i| self.values.remove(i));
        self.dropped.retain(|(effect, of)| !is(*effect, *of));
        let glide = Glide {
            from: before.map_or_else(|| part.scaled(own), |before| before.glide.value(now)),
            to: part.scaled(to),
            curve: plain_curve(fade.curve),
            time: fade.time,
            done: Duration::ZERO,
            since: Some(now),
        };
        self.values.push(LiveValue {
            effect: saved.id,
            part,
            own,
            to,
            id: fade.id,
            glide,
            held: false,
            ended: false,
            due: Some(Due::Move),
            told_held: before.is_some_and(|before| before.told_held),
        });
        true
    }

    /// Moves all back to what is saved; whether there was anything.
    pub(crate) fn back(&mut self, saved: &[Effect], fade: Fade, now: Instant) -> bool {
        let parts: Vec<_> = self.values.iter().map(|value| (value.effect, value.part, value.own)).collect();
        for &(id, part, own) in &parts {
            if let Some(effect) = saved.iter().find(|effect| effect.id == id) {
                self.start(effect, part, own, fade, now);
            }
        }
        !parts.is_empty()
    }

    /// Lets go of these values, so that the saved ones are heard again.
    fn drop_where(&mut self, which: impl Fn(&LiveValue) -> bool) {
        let gone = self.values.iter().filter(|value| which(value)).map(|value| (value.effect, value.part));
        self.dropped.extend(gone);
        self.values.retain(|value| !which(value));
    }

    pub(crate) fn clear(&mut self) {
        self.drop_where(|_| true);
    }

    pub(crate) fn drop_part(&mut self, effect: EffectId, part: Part) {
        self.drop_where(|value| (value.effect, value.part) == (effect, part));
    }

    /// Lets go of what lies over a value that was edited since, or is gone.
    pub(crate) fn drop_edited(&mut self, saved: &[Effect]) {
        self.drop_where(|value| {
            let effect = saved.iter().find(|effect| effect.id == value.effect);
            effect.and_then(|effect| value.part.of(effect)) != Some(value.own)
        });
    }

    /// The same before the engine has any of it.
    pub(crate) fn keep_unedited(&mut self, saved: &[Effect]) {
        self.drop_edited(saved);
        self.dropped.clear();
    }

    /// The chain `saved` with these in place of its own values, where they are or go.
    pub(crate) fn over(&self, saved: &[Effect]) -> Vec<Effect> {
        let mut effects = saved.to_vec();
        for value in &self.values {
            let Some(effect) = effects.iter_mut().find(|effect| effect.id == value.effect) else { continue };
            match value.part {
                Part::On => effect.off = value.to < 0.5,
                Part::Value(of) => drop(effect.kind.set_value(of, value.to)),
            }
        }
        effects
    }

    /// Whether the effect is off, where it was switched.
    pub(crate) fn is_off(&self, effect: EffectId) -> Option<bool> {
        let of = |value: &&LiveValue| value.effect == effect && value.part == Part::On;
        self.values.iter().find(of).map(|value| value.to < 0.5)
    }

    /// The move `id` still has something here: nothing newer moves all of it.
    pub(crate) fn has(&self, id: u64) -> bool {
        self.values.iter().any(|value| value.id == id)
    }

    /// Lets what the move `id` moves stand, or go on; whether that is new to any of it.
    pub(crate) fn hold(&mut self, id: u64, held: bool, now: Instant) -> bool {
        let mut changed = false;
        for value in self.values.iter_mut().filter(|value| value.id == id && value.held != held) {
            (value.held, changed) = (held, true);
            value.glide.hold(held, now);
        }
        changed
    }

    /// The voice they are of stands, or plays: so do they, but for what is held.
    pub(crate) fn stand(&mut self, paused: bool, now: Instant) {
        self.values.iter_mut().for_each(|value| value.glide.hold(paused || value.held, now));
    }

    /// Ends the move `id` where it is, which the engine is asked for ([`LiveEffects::ended_at`]), if there is one
    /// (`ask`).
    pub(crate) fn freeze(&mut self, id: u64, ask: bool, now: Instant) {
        for value in self.values.iter_mut().filter(|value| value.id == id) {
            (value.id, value.held) = (0, false);
            if value.glide.left(now).is_zero() {
                continue;
            }
            let at = value.glide.value(now);
            if ask && value.due.is_none() {
                // (Its goal is what the engine was told, until it says where it is.)
                (value.glide, value.ended, value.due) = (Glide::resting(at), true, Some(Due::Freeze));
            } else {
                value.rest(at);
                value.due = Some(if value.part == Part::On { Due::Put } else { Due::Move });
            }
        }
    }

    /// The engine ended the move of a part at `to` ([`jq_engine::Event::EffectFrozen`]).
    pub(crate) fn ended_at(&mut self, effect: jq_engine::EffectId, part: EffectPart, to: f32) {
        let of = |value: &&mut LiveValue| id_of(value.effect) == effect && value.part.engine() == part;
        // Moved again meanwhile: that move counts.
        if let Some(value) = self.values.iter_mut().find(of).filter(|value| value.ended) {
            value.rest(part.scaled(to));
        }
    }

    /// For another voice of the cue: at the end of the moves, or where they were ended.
    pub(crate) fn carried(&self, now: Instant) -> Self {
        let mut carried = self.clone();
        carried.dropped.clear();
        for value in &mut carried.values {
            if value.ended || value.rests_between(now) {
                value.rest(value.glide.value(now));
            } else {
                value.glide = Glide::resting(value.part.scaled(value.to));
            }
            (value.id, value.held, value.ended, value.told_held) = (0, false, false, false);
            value.due = value.rests_between(now).then_some(Due::Put);
        }
        carried
    }

    /// For another engine, whose clock says `now` where that of this one says `before`: each goes on where it is.
    pub(crate) fn moved_over(&self, before: Instant, now: Instant) -> Self {
        let mut moved = self.clone();
        for value in &mut moved.values {
            value.glide.done = value.glide.passed(before);
            value.glide.since = value.glide.since.map(|_| now);
            if std::mem::take(&mut value.ended) {
                value.rest(value.glide.to);
            }
        }
        moved.anew(now);
        moved
    }

    /// The engine has none of their moves (yet): a voice that begins, a bus that comes into a slot.
    pub(crate) fn anew(&mut self, now: Instant) {
        self.dropped.clear();
        for value in &mut self.values {
            let rests = value.glide.left(now).is_zero() && !value.rests_between(now);
            (value.due, value.told_held) = ((!rests).then_some(Due::Put), false);
        }
    }

    /// All its times later by `by`.
    pub(crate) fn shift(&mut self, by: Duration) {
        for value in &mut self.values {
            value.glide.since = value.glide.since.map(|at| at + by);
        }
    }

    /// The engine has something to be told of them, beside the chain.
    pub(crate) fn is_due(&self) -> bool {
        !self.dropped.is_empty()
            || self.values.iter().any(|value| value.due.is_some() || value.held != value.told_held)
    }

    /// Whether something of `effect` is on its way from on to off.
    pub(crate) fn fades_off(&self, effect: jq_engine::EffectId, now: Instant) -> bool {
        self.values.iter().any(|value| {
            let fades = value.part == Part::On && value.to < 0.5 && value.glide.value(now) > 0.0;
            fades && id_of(value.effect) == effect
        })
    }

    /// An effect as it is heard; `None` if it is as saved.
    pub(crate) fn heard(&self, effect: EffectId, now: Instant) -> Option<Heard> {
        let differ = self.values.iter().filter(|value| value.effect == effect && value.differs(now));
        let mut heard = Heard::default();
        for value in differ {
            match value.part {
                Part::On => heard.share = Some(value.now(now)),
                Part::Value(of) => heard.values.push((of, value.now(now))),
            }
        }
        (heard.share.is_some() || !heard.values.is_empty()).then_some(heard)
    }

    /// Gives `target` the chain `wanted` (these over the saved one, but for what may not be on), with each move on its
    /// way. `told` is what it was given last. On an error the rest is still due.
    pub(crate) fn tell(
        &mut self,
        engine: &mut Controller,
        target: EffectTarget,
        wanted: Vec<EffectParams>,
        told: &mut Vec<EffectParams>,
        now: Instant,
    ) -> Result<(), EngineError> {
        let only = |part: Part| EffectParts::NONE.with(part.engine());
        let mut moves: Vec<EffectMove> = (self.dropped.iter())
            .map(|&(effect, part)| EffectMove {
                effect: id_of(effect),
                parts: only(part),
                time: PARAM_SMOOTHING,
                curve: Curve::LINEAR,
            })
            .collect();
        for value in self.values.iter().filter(|value| value.due == Some(Due::Move)) {
            let time = value.glide.left(now).max(PARAM_SMOOTHING);
            let (effect, curve) = (id_of(value.effect), value.glide.curve);
            match moves
                .iter_mut()
                .find(|other| (other.effect, other.time, other.curve) == (effect, time, curve))
            {
                Some(other) => other.parts = other.parts.with(value.part.engine()),
                None => moves.push(EffectMove { effect, parts: only(value.part), time, curve }),
            }
        }
        if !moves.is_empty() || wanted != *told {
            engine.fade_effects(target, &wanted, &moves)?;
            *told = wanted;
            self.dropped.clear();
            for value in self.values.iter_mut().filter(|value| value.due == Some(Due::Move)) {
                (value.due, value.told_held) = (None, false);
            }
        }
        for value in &mut self.values {
            let (effect, part) = (id_of(value.effect), value.part.engine());
            // One that is refused stays off.
            let refused = value.part == Part::On
                && told.iter().any(|told| told.id == effect && told.on != (value.to > 0.5));
            match value.due {
                Some(Due::Put) if !refused => {
                    let ramp = value.glide.way(engine.frames(value.glide.time), now);
                    engine.set_effect_ramp(target, effect, part, ramp)?;
                    value.told_held = false;
                }
                Some(Due::Freeze) => {
                    engine.freeze_effect(target, effect, only(value.part))?;
                    value.told_held = false;
                }
                _ => {}
            }
            value.due = None;
            if value.held != value.told_held {
                engine.hold_effect(target, effect, only(value.part), value.held)?;
                value.told_held = value.held;
            }
        }
        Ok(())
    }
}

/// What a fast-forward did to the effects of a bus.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Done {
    /// Moved a part of an effect.
    Moved(EffectId, Part, f64, Fade),
    /// Paused the cue that made the move with this number, or resumed it.
    Held(u64, bool),
    /// Ended that move where it was.
    Frozen(u64),
}

impl LiveEffects {
    /// Does to them what was done in a fast-forward (each with how long before its end), from where they are now.
    /// `sounds`: the engine has to get there smoothly.
    pub(crate) fn replay(
        &mut self,
        saved: &[Effect],
        steps: &[(Duration, Done)],
        sounds: bool,
        now: Instant,
    ) {
        let moved = |value: &LiveValue| {
            steps.iter().any(|(_, done)| {
                matches!(done, Done::Moved(id, part, ..) if (*id, *part) == (value.effect, value.part))
            })
        };
        let heard: Vec<_> = (self.values.iter().filter(|value| moved(value)))
            .map(|value| (value.effect, value.part, value.glide.value(now)))
            .collect();
        for value in self.values.iter_mut().filter(|value| moved(value)) {
            value.glide = Glide::resting(value.glide.value(now));
        }
        for &(ago, done) in steps {
            let at = now.checked_sub(ago).unwrap_or(now);
            match done {
                Done::Moved(id, part, to, fade) => {
                    if let Some(effect) = saved.iter().find(|effect| effect.id == id) {
                        self.start(effect, part, to, fade, at);
                    }
                }
                Done::Held(id, held) => drop(self.hold(id, held, at)),
                Done::Frozen(id) => self.freeze(id, false, at),
            }
        }
        for value in self.values.iter_mut().filter(|value| moved(value)) {
            if !sounds {
                value.due = Some(Due::Put);
                continue;
            }
            let was = heard.iter().find(|(id, part, _)| (*id, *part) == (value.effect, value.part));
            value.glide = Glide {
                from: was.map_or_else(|| value.part.scaled(value.own), |was| was.2),
                to: value.part.scaled(value.to),
                time: value.glide.left(now).max(PARAM_SMOOTHING),
                done: Duration::ZERO,
                since: (!value.held).then_some(now),
                ..value.glide
            };
            value.due = Some(Due::Move);
        }
    }
}
