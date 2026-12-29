//! What lies over the saved effects of a running voice or a bus: values that effect cues have moved or are moving,
//! effects they have added, what they have chosen otherwise in one (a band's shape), and effects switched on or off
//! live. Each [`LiveValue`] knows its way by the clock ([`Glide`]), so it can be reckoned without the engine (in a
//! fast-forward) and handed to one part-way; [`LiveEffects::tell`] is the one place that brings an engine in line with
//! it.
//!
//! What cannot glide changes at the start of a cue, with the engine's short smoothing. Only the bands of an equalizer
//! go further: one that the state has more, or of a kind that is no gain where it was one, sets in where it changes
//! nothing and moves from there; one it has no more goes to where it changes nothing, and is taken out then
//! ([`between`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{
    Controller, Curve, EffectMove, EffectParams, EffectPart, EffectParts, EffectTarget, EngineError,
    PARAM_SMOOTHING, Ramp, plain_curve,
};
use jq_show::{
    BandShape, Effect, EffectCue, EffectId, EffectKind, EffectRef, EffectValue, EqBand, Equalizer,
    MAX_EFFECTS,
};
use serde::{Deserialize, Serialize};

use super::id_of;

mod told;
pub(crate) use told::{ToldEffects, Which};

/// What of an effect can lie over what is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Part {
    /// Whether it is on: 0 or 1.
    On,
    Value(EffectValue),
}

impl Part {
    /// What `effect` has it set to; `None` if it has none such.
    fn of(self, effect: &Effect) -> Option<f64> {
        match self {
            Self::On => Some(share_of(!effect.off)),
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
                V::Threshold => P::Threshold,
                V::Ratio => P::Ratio,
                V::Knee => P::Knee,
                V::Range => P::Range,
                V::Attack => P::Attack,
                V::Hold => P::Hold,
                V::Release => P::Release,
                V::Gain => P::Gain,
                V::Ceiling => P::Ceiling,
                V::Drive => P::Drive,
                V::BitDepth => P::BitDepth,
                V::SampleRate => P::SampleRate,
                V::Noise => P::Noise,
                V::Crackle => P::Crackle,
                V::Width => P::Width,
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

fn share_of(on: bool) -> f64 {
    if on { 1.0 } else { 0.0 }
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
    /// The saved value it lies over; it goes once that is edited. `None`: of a band only [`Chosen`] has.
    own: Option<f64>,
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
        let is_own = |own: f64| (self.glide.value(now) - self.part.scaled(own)).abs() <= 1e-4;
        let moves = self.glide.from != self.glide.to && !self.glide.left(now).is_zero();
        moves || !self.own.is_some_and(is_own)
    }
}

/// An effect that a cue has added to a chain that lacks it.
#[derive(Clone, Debug, PartialEq)]
struct Added {
    /// Off by itself: that it is on lies over it, as over a saved one.
    effect: Effect,
    /// What it was in the cue's chain: by this it is found, as long as the saved chain has none of that name.
    name: EffectRef,
    /// The effects before it, the nearest first: it stands behind the first of them that there is.
    after: Vec<EffectId>,
    /// The move that takes it out, by its number.
    leaving: Option<u64>,
}

/// What is chosen in an effect in place of what is saved: bands with their shapes, slopes and switches, ping-pong, a
/// gate's mode, what is done with the sides.
#[derive(Clone, Debug, PartialEq)]
struct Chosen {
    effect: EffectId,
    /// What it lies over; it goes once that is chosen otherwise.
    own: EffectKind,
    /// Of its numbers only those of bands count that `own` does not have.
    kind: EffectKind,
    /// What takes its place at the end of the move with this number.
    then: Option<(u64, EffectKind)>,
}

/// See the module's documentation.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LiveEffects {
    values: Vec<LiveValue>,
    /// In the order they came.
    added: Vec<Added>,
    chosen: Vec<Chosen>,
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

/// What an effect cue did to a chain.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Applied {
    pub(crate) moved: bool,
    /// What there was no room for.
    pub(crate) refused: Vec<EffectRef>,
}

/// Where a value starts (`None`: where it is) and where it goes.
type Step = (EffectValue, Option<f64>, f64);

/// How an effect that is heard gets from `from` to `to`: what is chosen in it on the way, and its steps.
fn between(from: &EffectKind, to: &EffectKind) -> (EffectKind, Vec<Step>) {
    let (EffectKind::Eq(was), EffectKind::Eq(goal)) = (from, to) else {
        return (to.clone(), to.values().into_iter().map(|(value, to)| (value, None, to)).collect());
    };
    let mut steps = Vec::new();
    let count = was.bands.len().max(goal.bands.len());
    let bands = (0..count).filter_map(|i| {
        let band = i + 1;
        let (freq, gain, q) =
            (EffectValue::BandFreq { band }, EffectValue::BandGain { band }, EffectValue::BandQ { band });
        let heard = |bands: &[EqBand]| bands.get(i).copied().filter(|band| !band.off);
        let (old, new) = (heard(&was.bands), heard(&goal.bands));
        let alike = |old: EqBand, new: EqBand| {
            old.shape == new.shape || (old.shape.has_gain() && new.shape.has_gain())
        };
        match (old, new) {
            (Some(old), Some(new)) if alike(old, new) => {
                steps.extend([(freq, None, new.freq), (gain, None, new.gain_db), (q, None, new.q)]);
                Some(new)
            }
            (_, Some(new)) => {
                for (value, to) in [(freq, new.freq), (gain, new.gain_db), (q, new.q)] {
                    let from = neutral(new.shape, band).filter(|(of, _)| *of == value);
                    steps.push((value, Some(from.map_or(to, |(_, from)| from)), to));
                }
                Some(new)
            }
            (Some(old), None) if let Some((value, nothing)) = neutral(old.shape, band) => {
                steps.push((value, None, nothing));
                Some(old)
            }
            _ => {
                let own = goal.bands.get(i).or(was.bands.get(i));
                own.map(|own| EqBand { off: true, ..*own })
            }
        }
    });
    let via = Equalizer { bands: bands.collect(), dry: goal.dry, wet: goal.wet };
    steps.extend([(EffectValue::Dry, None, goal.dry), (EffectValue::Wet, None, goal.wet)]);
    (EffectKind::Eq(via), steps)
}

/// Where band `band` of this shape changes (almost) nothing; a notch always does.
fn neutral(shape: BandShape, band: usize) -> Option<(EffectValue, f64)> {
    let freq = EffectValue::BandFreq { band };
    match shape {
        BandShape::LowCut => Some((freq, *freq.range().start())),
        BandShape::HighCut => Some((freq, *freq.range().end())),
        BandShape::Notch => None,
        _ => Some((EffectValue::BandGain { band }, 0.0)),
    }
}

/// The chain itself, which cues may have added effects to and in which they may have chosen something otherwise.
impl LiveEffects {
    /// The chain `saved` with what cues have added, each effect as it is by itself: nothing lies over it.
    pub(crate) fn base(&self, saved: &[Effect]) -> Vec<Effect> {
        let mut chain = saved.to_vec();
        for added in &self.added {
            let place = |id: &EffectId| chain.iter().position(|effect| effect.id == *id);
            let at = added.after.iter().find_map(place).map_or(0, |at| at + 1);
            chain.insert(at, added.effect.clone());
        }
        chain
    }

    /// The effect that `name` means over the chain `saved`: its own, or else one that a cue added.
    pub(crate) fn find(&self, saved: &[Effect], name: EffectRef) -> Option<Effect> {
        let added = || self.added.iter().find(|added| added.name == name).map(|added| &added.effect);
        name.find(saved).or_else(added).cloned()
    }

    /// What the effect `id` is called, if a cue added it.
    pub(crate) fn added(&self, id: EffectId) -> Option<EffectRef> {
        self.added.iter().find(|added| added.effect.id == id).map(|added| added.name)
    }

    /// Those that cues added, by their own.
    pub(crate) fn all_added(&self) -> impl Iterator<Item = &Effect> {
        self.added.iter().map(|added| &added.effect)
    }

    /// What `effect` is with what is chosen in it now, if that is not as saved.
    pub(crate) fn chosen(&self, effect: &Effect) -> Option<EffectKind> {
        let chosen = self.chosen.iter().find(|chosen| chosen.effect == effect.id)?;
        Some(effect.kind.with_choices_of(&chosen.kind))
    }

    /// `effect` as it is or goes.
    pub(crate) fn applied(&self, effect: &Effect) -> Effect {
        let mut effect = effect.clone();
        if let Some(kind) = self.chosen(&effect) {
            effect.kind = kind;
        }
        for value in self.values.iter().filter(|value| value.effect == effect.id) {
            match value.part {
                Part::On => effect.off = value.to < 0.5,
                Part::Value(of) => drop(effect.kind.set_value(of, value.to)),
            }
        }
        effect
    }

    /// Brings what `cue` includes over the chain `saved` to its state.
    pub(crate) fn apply(&mut self, saved: &[Effect], cue: &EffectCue, fade: Fade, now: Instant) -> Applied {
        self.settle(now);
        let mut applied = Applied::default();
        for (name, goal) in cue.included() {
            let own = match self.find(saved, name) {
                Some(own) => own,
                None if goal.off => continue,
                None => match self.add(saved, &cue.chain, name, goal, now) {
                    Some(own) => own,
                    None => {
                        applied.refused.push(name);
                        continue;
                    }
                },
            };
            self.go(&own, goal, false, fade, now);
            applied.moved = true;
        }
        applied
    }

    /// Adds `goal`, called `name` in the chain `state`, where it stands there among those that both have. `None` if there
    /// is no room: only one that was switched off gives way.
    fn add(
        &mut self,
        saved: &[Effect],
        state: &[Effect],
        name: EffectRef,
        goal: &Effect,
        now: Instant,
    ) -> Option<Effect> {
        if saved.len() + self.added.len() >= MAX_EFFECTS {
            let idle = self.added.iter().find(|added| {
                !self.is_heard(&added.effect, now) && self.is_off(added.effect.id).unwrap_or(true)
            })?;
            self.remove(idle.effect.id);
        }
        let chain = self.base(saved);
        let place = |name: &EffectRef| {
            let own = self.find(saved, *name)?;
            chain.iter().position(|effect| effect.id == own.id)
        };
        let names = EffectRef::all(state);
        let of = names.iter().position(|own| *own == name)?;
        let before = names[..of].iter().rev().find_map(place).map(|at| at + 1);
        let at = before.or_else(|| names[of + 1..].iter().find_map(place)).unwrap_or(chain.len());
        let effect = Effect { off: true, ..goal.copy() };
        let after = chain[..at].iter().rev().map(|effect| effect.id).collect();
        self.added.push(Added { effect: effect.clone(), name, after, leaving: None });
        Some(effect)
    }

    /// Takes out an effect that was added, with all that lies over it.
    fn remove(&mut self, id: EffectId) {
        self.added.retain(|added| added.effect.id != id);
        self.chosen.retain(|chosen| chosen.effect != id);
        self.values.retain(|value| value.effect != id);
    }

    /// Something of it comes through, or is about to.
    fn is_heard(&self, effect: &Effect, now: Instant) -> bool {
        let of = |value: &&LiveValue| value.effect == effect.id && value.part == Part::On;
        self.values.iter().find(of).map_or(!effect.off, |value| value.glide.value(now) > 0.0)
    }

    /// Moves `own`, an effect of the chain or an added one, to `goal`. While it is not heard its settings are there at
    /// once; one that goes off keeps them, unless it goes `back` to what is saved.
    fn go(&mut self, own: &Effect, goal: &Effect, back: bool, fade: Fade, now: Instant) {
        if back || !goal.off {
            let heard = self.is_heard(own, now);
            let is = self.applied(own).kind;
            let (via, steps) = if heard {
                between(&is, &goal.kind)
            } else {
                let at_once = |(value, to)| (value, None, to);
                (goal.kind.clone(), goal.kind.values().into_iter().map(at_once).collect())
            };
            let time = if heard { fade.time } else { fade.time.min(PARAM_SMOOTHING) };
            let then = (!via.has_choices_of(&goal.kind)).then(|| (fade.id, goal.kind.clone()));
            self.choose(own.id, &own.kind, via, then);
            for (value, from, to) in steps {
                let part = Part::Value(value);
                let lies = self.values.iter().any(|live| (live.effect, live.part) == (own.id, part));
                // (What is as saved, and stays so.)
                if lies || own.kind.value(value) != Some(to) || from.is_some_and(|from| from != to) {
                    self.start_from(own, part, from, to, Fade { time, ..fade }, now);
                }
            }
        }
        self.start(own, Part::On, share_of(!goal.off), fade, now);
        if let Some(added) = self.added.iter_mut().find(|added| added.effect.id == own.id) {
            added.leaving = goal.off.then_some(fade.id);
        }
    }

    /// Lets `kind` be chosen in the effect `id`, which has `own` by itself, and `then` something else.
    fn choose(&mut self, id: EffectId, own: &EffectKind, kind: EffectKind, then: Option<(u64, EffectKind)>) {
        self.chosen.retain(|chosen| chosen.effect != id);
        let has = |part: Part| match part {
            Part::On => true,
            Part::Value(value) => kind.value(value).is_some(),
        };
        self.values.retain(|value| value.effect != id || has(value.part));
        if then.is_some() || !kind.has_choices_of(own) {
            self.chosen.push(Chosen { effect: id, own: own.clone(), kind, then });
        }
    }

    /// The move `id` moves nothing of `effect` any more: it is over, or was ended or taken over.
    fn is_over(&self, effect: EffectId, id: u64, now: Instant) -> bool {
        let moves =
            |value: &LiveValue| value.effect == effect && value.id == id && !value.glide.left(now).is_zero();
        !self.values.iter().any(moves)
    }

    /// [`LiveEffects::settle`] has something to do.
    pub(crate) fn settles(&self, now: Instant) -> bool {
        let chosen = self.chosen.iter().filter_map(|chosen| Some((chosen.effect, chosen.then.as_ref()?.0)));
        let added = self.added.iter().filter_map(|added| Some((added.effect.id, added.leaving?)));
        chosen.chain(added).any(|(effect, id)| self.is_over(effect, id, now))
    }

    /// Does what was to be done at the end of moves that are over: takes out the effects and bands that were moved to
    /// where they change nothing. Those of a move that did not get there stay.
    pub(crate) fn settle(&mut self, now: Instant) {
        if !self.settles(now) {
            return;
        }
        let ends = |live: &Self, effect: EffectId, id: u64, on: bool| {
            let of = |value: &LiveValue| {
                value.effect == effect && value.id == id && (!on || value.part == Part::On)
            };
            live.values.iter().any(of)
        };
        let gone: Vec<_> = (self.added.iter())
            .filter(|added| added.leaving.is_some_and(|id| self.is_over(added.effect.id, id, now)))
            .map(|added| (added.effect.id, added.leaving.unwrap_or_default()))
            .collect();
        for (effect, id) in gone {
            if ends(self, effect, id, true) {
                self.remove(effect);
            } else if let Some(added) = self.added.iter_mut().find(|added| added.effect.id == effect) {
                added.leaving = None;
            }
        }
        for i in (0..self.chosen.len()).rev() {
            let Chosen { effect, own, kind, then: Some((id, goal)) } = self.chosen[i].clone() else {
                continue;
            };
            if !self.is_over(effect, id, now) {
                continue;
            }
            if !ends(self, effect, id, false) {
                self.choose(effect, &own, kind, None);
                continue;
            }
            self.choose(effect, &own, goal.clone(), None);
            let EffectKind::Eq(eq) = &goal else { continue };
            // A band that is off has its numbers, as nothing of them is heard.
            for value in self.values.iter_mut().filter(|value| value.effect == effect) {
                let Part::Value(of) = value.part else { continue };
                let is_off = of.band().and_then(|band| eq.bands.get(band - 1)).is_some_and(|band| band.off);
                if let (true, Some(to)) = (is_off, goal.value(of)) {
                    value.rest(value.part.scaled(to));
                    (value.to, value.due) = (to, None);
                }
            }
        }
    }
}

impl LiveEffects {
    /// Moves `part` of an effect saved as `saved` to `to`, from where it is; whether it has such a part.
    pub(crate) fn start(&mut self, saved: &Effect, part: Part, to: f64, fade: Fade, now: Instant) -> bool {
        self.start_from(saved, part, None, to, fade, now)
    }

    /// The same from `from`, wherever it is.
    fn start_from(
        &mut self,
        saved: &Effect,
        part: Part,
        from: Option<f64>,
        to: f64,
        fade: Fade,
        now: Instant,
    ) -> bool {
        let own = part.of(saved);
        let Some(stands) = part.of(&self.applied(saved)) else { return false };
        let is = |effect: EffectId, of: Part| effect == saved.id && of == part;
        let before = self.values.iter().position(|value| is(value.effect, value.part));
        let before = before.map(|i| self.values.remove(i));
        self.dropped.retain(|(effect, of)| !is(*effect, *of));
        let glide = Glide {
            from: match (from, before) {
                (Some(from), _) => part.scaled(from),
                (None, Some(before)) => before.glide.value(now),
                (None, None) => part.scaled(stands),
            },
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
            due: Some(if from.is_some() { Due::Put } else { Due::Move }),
            told_held: before.is_some_and(|before| before.told_held),
        });
        true
    }

    /// Moves all back to what is saved, and what was added out; whether there was anything.
    pub(crate) fn back(&mut self, saved: &[Effect], fade: Fade, now: Instant) -> bool {
        self.settle(now);
        let lies = |id: EffectId| {
            self.values.iter().any(|value| value.effect == id)
                || self.chosen.iter().any(|chosen| chosen.effect == id)
                || self.added(id).is_some()
        };
        let moved: Vec<Effect> = self.base(saved).into_iter().filter(|effect| lies(effect.id)).collect();
        for effect in &moved {
            // (An added one keeps its settings while it goes.)
            let is_saved = self.added(effect.id).is_none();
            self.go(effect, effect, is_saved, fade, now);
        }
        !moved.is_empty()
    }

    /// The effects over the chain `saved` that are not the same in `other`, here or there.
    pub(crate) fn unlike(&self, other: &Self, saved: &[Effect]) -> Vec<EffectId> {
        let (mine, theirs) = (self.over(saved), other.over(saved));
        let mut unlike: Vec<EffectId> =
            mine.iter().filter(|effect| !theirs.contains(effect)).map(|effect| effect.id).collect();
        for effect in theirs.iter().filter(|effect| !mine.contains(effect)) {
            if !unlike.contains(&effect.id) {
                unlike.push(effect.id);
            }
        }
        unlike
    }

    /// Moves the effects `touched` back to what they were in `was`: one that has been added since goes, one that has gone
    /// since comes back. Gives those there is no room for.
    pub(crate) fn return_to(
        &mut self,
        was: &Self,
        touched: &[EffectId],
        saved: &[Effect],
        fade: Fade,
        now: Instant,
    ) -> Vec<EffectRef> {
        self.settle(now);
        // (What was edited since is as saved.)
        let mut was = was.clone();
        was.keep_unedited(saved);
        let mut refused = Vec::new();
        for added in was.added.iter().filter(|added| touched.contains(&added.effect.id)) {
            if self.find(saved, added.name).is_some() {
                continue;
            }
            if saved.len() + self.added.len() >= MAX_EFFECTS {
                refused.push(added.name);
            } else {
                self.added.push(Added { leaving: None, ..added.clone() });
            }
        }
        let before = was.base(saved);
        for effect in self.base(saved).iter().filter(|effect| touched.contains(&effect.id)) {
            match before.iter().find(|own| own.id == effect.id) {
                Some(own) => self.go(effect, &was.applied(own), true, fade, now),
                // (It keeps its settings while it goes.)
                None => self.go(effect, effect, false, fade, now),
            }
        }
        refused
    }

    /// Lets go of these values, so that the saved ones are heard again.
    fn drop_where(&mut self, which: impl Fn(&LiveValue) -> bool) {
        let gone = self.values.iter().filter(|value| which(value)).map(|value| (value.effect, value.part));
        self.dropped.extend(gone);
        self.values.retain(|value| !which(value));
    }

    pub(crate) fn clear(&mut self) {
        self.drop_where(|_| true);
        self.added.clear();
        self.chosen.clear();
    }

    pub(crate) fn drop_part(&mut self, effect: EffectId, part: Part) {
        self.drop_where(|value| (value.effect, value.part) == (effect, part));
    }

    /// Lets go of what lies over a value that was edited since, or is gone; of all but the switch of an effect in which
    /// something else was chosen; and of what was added, if the chain has it itself by now or has no room for it.
    pub(crate) fn drop_edited(&mut self, saved: &[Effect]) {
        self.added.retain(|added| added.name.find(saved).is_none());
        self.added.truncate(MAX_EFFECTS.saturating_sub(saved.len()));
        let chain = self.base(saved);
        let find = |id: EffectId| chain.iter().find(|effect| effect.id == id);
        let mut edited = Vec::new();
        self.chosen.retain(|chosen| {
            let stays = find(chosen.effect).is_some_and(|effect| effect.kind.has_choices_of(&chosen.own));
            if !stays {
                edited.push(chosen.effect);
            }
            stays
        });
        self.drop_where(|value| {
            let Some(effect) = find(value.effect) else { return true };
            let other_kind = value.part != Part::On && edited.contains(&value.effect);
            other_kind || value.part.of(effect) != value.own
        });
    }

    /// The same before the engine has any of it.
    pub(crate) fn keep_unedited(&mut self, saved: &[Effect]) {
        self.drop_edited(saved);
        self.dropped.clear();
    }

    /// The chain `saved` with these in place of its own values, where they are or go, and with what was added.
    pub(crate) fn over(&self, saved: &[Effect]) -> Vec<Effect> {
        self.base(saved).iter().map(|effect| self.applied(effect)).collect()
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
        }
        carried.settle(now);
        for value in &mut carried.values {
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
        // What was added comes into the chain silent, or it would be all there before its move begins.
        let comes = |effect: &EffectParams| {
            let moves = |value: &LiveValue| {
                id_of(value.effect) == effect.id && value.part == Part::On && value.due == Some(Due::Move)
            };
            effect.on && !told.iter().any(|told| told.id == effect.id) && self.values.iter().any(moves)
        };
        if wanted.iter().any(comes) {
            let first: Vec<_> = (wanted.iter())
                .map(|effect| match told.iter().find(|told| told.id == effect.id) {
                    Some(told) => *told,
                    None => EffectParams { on: effect.on && !comes(effect), ..*effect },
                })
                .collect();
            engine.set_effects(target, &first)?;
            *told = first;
        }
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
#[derive(Clone, Debug)]
pub(crate) enum Done {
    /// Brought them to the state of this cue.
    Applied(Arc<EffectCue>, Fade),
    /// Paused the cue that made the move with this number, or resumed it.
    Held(u64, bool),
    /// Ended that move where it was.
    Frozen(u64),
}

impl LiveEffects {
    /// Does to them what was done in a fast-forward (each with how long before its end), from where they are now.
    /// `sounds`: the engine has to get there smoothly. Gives what there was no room for.
    pub(crate) fn replay(
        &mut self,
        saved: &[Effect],
        steps: &[(Duration, Done)],
        sounds: bool,
        now: Instant,
    ) -> Vec<EffectRef> {
        self.settle(now);
        let before = self.values.clone();
        let named = steps.iter().filter_map(|(_, done)| match done {
            Done::Applied(cue, _) => Some(cue.included().into_iter().map(|(name, _)| name)),
            _ => None,
        });
        let moved: Vec<EffectId> =
            named.flatten().filter_map(|name| Some(self.find(saved, name)?.id)).collect();
        for value in self.values.iter_mut().filter(|value| moved.contains(&value.effect)) {
            value.glide = Glide::resting(value.glide.value(now));
        }
        let rested = self.values.clone();
        let mut refused = Vec::new();
        for (ago, done) in steps {
            let at = now.checked_sub(*ago).unwrap_or(now);
            match done {
                Done::Applied(cue, fade) => {
                    for name in self.apply(saved, cue, *fade, at).refused {
                        if !refused.contains(&name) {
                            refused.push(name);
                        }
                    }
                }
                Done::Held(id, held) => drop(self.hold(*id, *held, at)),
                Done::Frozen(id) => self.freeze(*id, false, at),
            }
        }
        for value in &mut self.values {
            let same = |other: &&LiveValue| (other.effect, other.part) == (value.effect, value.part);
            let was = before.iter().find(same);
            if let (Some(was), true) = (was, rested.contains(value)) {
                // Nothing on the way was about it.
                value.glide = was.glide;
                continue;
            }
            // (A band sets in where it is by now.)
            let sets_in = value.part != Part::On && value.due == Some(Due::Put);
            let from = was.map(|was| was.glide.value(now)).or(value.own.map(|own| value.part.scaled(own)));
            let (true, false, Some(from)) = (sounds, sets_in, from) else {
                value.due = Some(Due::Put);
                continue;
            };
            let between = value.rests_between(now);
            value.glide = Glide {
                from,
                time: value.glide.left(now).max(PARAM_SMOOTHING),
                done: Duration::ZERO,
                since: (!value.held).then_some(now),
                ..value.glide
            };
            value.due = Some(if between { Due::Put } else { Due::Move });
        }
        refused
    }
}
