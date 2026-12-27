//! What lies over the effects of a voice or bus as another runner is told of it: effects by what they are called on both.

use std::time::{Duration, Instant};

use jq_show::{Effect, EffectId, EffectKind, EffectRef, MAX_EFFECTS, mend_effects};
use serde::{Deserialize, Serialize};

use super::{Added, Chosen, Due, Glide, LiveEffects, LiveValue, Part};
use crate::mirror::ToldCurve;
use crate::runner::secs;

/// Counts of values at most.
const MOST_VALUES: usize = 1024;

/// An effect over a chain: a saved one, or one that a cue has added, whose id is another one everywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Which {
    Saved(EffectId),
    Added(EffectRef),
}

/// [`LiveEffects`], with times in seconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToldEffects {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    values: Vec<ToldValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    added: Vec<ToldAdded>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    chosen: Vec<ToldChosen>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ToldValue {
    effect: Which,
    part: Part,
    to: f64,
    /// The saved value, for one that has the same without anything over it.
    own: Option<f64>,
    /// Scaled, as it moves.
    from: f32,
    end: f32,
    time: f64,
    done: f64,
    curve: ToldCurve,
    held: bool,
    /// The number of the move there.
    id: u64,
    /// It was ended, and it is not known yet where.
    ended: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ToldAdded {
    name: EffectRef,
    effect: Effect,
    after: Vec<Which>,
    leaving: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ToldChosen {
    effect: Which,
    kind: EffectKind,
    then: Option<(u64, EffectKind)>,
}

impl ToldValue {
    fn left(&self, age: Duration) -> Duration {
        let age = if self.held { Duration::ZERO } else { age };
        secs(self.time).saturating_sub(secs(self.done)).saturating_sub(age)
    }

    /// Nothing but what is saved.
    fn is_own(&self) -> bool {
        self.left(Duration::ZERO).is_zero()
            && self.own.is_some_and(|own| near(self.part, own, self.part.scaled(own), self.end))
    }
}

/// Both `one`, whose scaled value is `scaled`, and what is `other` as scaled are the same to the ear.
fn near(part: Part, one: f64, scaled: f32, other: f32) -> bool {
    let whole = match part {
        Part::On => 1.0,
        Part::Value(value) => {
            let (min, max) = value.range().into_inner();
            (part.scaled(max) - part.scaled(min)).abs()
        }
    };
    one.is_finite() && (scaled - other).abs() <= 0.02 * whole
}

impl ToldEffects {
    /// Both come to the same at the same time, `age` after `theirs` was told, up to `late` seconds apart.
    pub(crate) fn is_like(&self, theirs: &Self, age: Duration, late: f64) -> bool {
        let names = |told: &Self| -> Vec<EffectRef> { told.added.iter().map(|added| added.name).collect() };
        let (mut mine, mut there) = (names(self), names(theirs));
        for names in [&mut mine, &mut there] {
            names.sort_by_key(|name| format!("{name:?}"));
        }
        // (Of one that is about to go, the values say so.)
        if mine != there {
            return false;
        }
        let chosen = |told: &Self, which: Which| {
            told.chosen.iter().find(|chosen| chosen.effect == which).map(|chosen| {
                let kind = chosen.then.as_ref().map_or(&chosen.kind, |(_, kind)| kind);
                kind.clone()
            })
        };
        for which in self.chosen.iter().chain(&theirs.chosen).map(|chosen| chosen.effect) {
            match (chosen(self, which), chosen(theirs, which)) {
                (Some(mine), Some(there)) if mine.has_choices_of(&there) => {}
                _ => return false,
            }
        }
        let find = |told: &Self, of: &ToldValue| {
            let same = |value: &&ToldValue| (value.effect, value.part) == (of.effect, of.part);
            told.values.iter().find(same).cloned()
        };
        let mut all = self.values.iter().chain(&theirs.values);
        all.all(|of| match (find(self, of), find(theirs, of)) {
            (Some(mine), Some(there)) => {
                let (left, there_left) = (mine.left(Duration::ZERO), there.left(age));
                let apart = left.abs_diff(there_left).as_secs_f64();
                let stands = mine.held != there.held && left.max(there_left).as_secs_f64() > late;
                mine.ended
                    || there.ended
                    || (near(of.part, there.to, mine.end, there.end) && apart <= late && !stands)
            }
            _ => of.ended || of.is_own(),
        })
    }
}

impl LiveEffects {
    /// What another runner is told of them.
    pub(crate) fn told(&self, now: Instant) -> ToldEffects {
        let Self { values, added, chosen, dropped: _ } = self;
        let which = |id: EffectId| self.which(id);
        let values = values.iter().map(|value| {
            // (What the engine has still to be told is up to each.)
            let LiveValue { effect, part, own, to, id, glide, held, ended, due: _, told_held: _ } = value;
            let (time, done) = match glide.left(now) {
                Duration::ZERO => (0.0, 0.0),
                _ => (glide.time.as_secs_f64(), glide.passed(now).as_secs_f64()),
            };
            ToldValue {
                effect: which(*effect),
                part: *part,
                to: *to,
                own: *own,
                from: glide.from,
                end: glide.to,
                time,
                done,
                curve: ToldCurve::of(glide.curve),
                held: *held,
                id: *id,
                ended: *ended,
            }
        });
        let added = added.iter().map(|Added { effect, name, after, leaving }| ToldAdded {
            name: *name,
            effect: effect.clone(),
            after: after.iter().map(|id| which(*id)).collect(),
            leaving: *leaving,
        });
        let chosen = chosen.iter().map(|Chosen { effect, own: _, kind, then }| ToldChosen {
            effect: which(*effect),
            kind: kind.clone(),
            then: then.clone(),
        });
        ToldEffects { values: values.collect(), added: added.collect(), chosen: chosen.collect() }
    }

    /// What the effect `id` over these is called.
    pub(crate) fn which(&self, id: EffectId) -> Which {
        self.added(id).map_or(Which::Saved(id), Which::Added)
    }

    /// The effect of that name; a saved one need not be there.
    pub(crate) fn id_of(&self, which: Which) -> Option<EffectId> {
        match which {
            Which::Saved(id) => Some(id),
            Which::Added(name) => {
                self.added.iter().find(|added| added.name == name).map(|added| added.effect.id)
            }
        }
    }

    /// Becomes what `told` was `age` ago, over the chain `saved`, going there from where it is. `number` gives the numbers
    /// moves have here. `stands`: the voice is paused.
    pub(crate) fn become_told(
        &mut self,
        saved: &[Effect],
        told: &ToldEffects,
        number: impl Fn(u64) -> u64,
        (now, age): (Instant, Duration),
        stands: bool,
    ) {
        let before = std::mem::take(self);
        self.dropped = before.dropped.clone();
        // The names first, as they are told by each other.
        for of in &told.added {
            if of.name.find(saved).is_some() || saved.len() + self.added.len() >= MAX_EFFECTS {
                continue;
            }
            let known = before.added.iter().find(|added| added.name == of.name);
            let mut effect = vec![Effect { off: true, ..of.effect.copy() }];
            mend_effects(&mut effect);
            let Some(mut effect) = effect.pop() else { continue };
            if let Some(known) = known {
                effect.id = known.effect.id;
            }
            let leaving = of.leaving.map(&number);
            self.added.push(Added { effect, name: of.name, after: Vec::new(), leaving });
        }
        let places: Vec<(EffectRef, Vec<EffectId>)> = (told.added.iter())
            .map(|of| {
                (of.name, of.after.iter().take(MAX_EFFECTS).filter_map(|after| self.id_of(*after)).collect())
            })
            .collect();
        for added in &mut self.added {
            if let Some((_, after)) = places.iter().find(|(name, _)| *name == added.name) {
                added.after = after.clone();
            }
        }
        let chain = self.base(saved);
        let find = |which: Which| {
            let id = self.id_of(which)?;
            chain.iter().find(|effect| effect.id == id)
        };
        let mended = |own: &Effect, kind: &EffectKind| {
            let mut effect = vec![Effect { id: own.id, off: false, kind: kind.clone() }];
            mend_effects(&mut effect);
            effect.pop().map(|effect| effect.kind).filter(|kind| kind.of() == own.kind.of())
        };
        let mut chosen: Vec<Chosen> = Vec::new();
        for of in told.chosen.iter().take(MAX_EFFECTS) {
            let Some(own) = find(of.effect) else { continue };
            let Some(kind) = mended(own, &of.kind) else { continue };
            let then = of.then.as_ref().and_then(|(id, kind)| Some((number(*id), mended(own, kind)?)));
            chosen.push(Chosen { effect: own.id, own: own.kind.clone(), kind, then });
        }
        let mut values: Vec<LiveValue> = Vec::new();
        for of in told.values.iter().take(MOST_VALUES) {
            let Some(own) = find(of.effect) else { continue };
            let kind = own.kind.of();
            let applied = chosen.iter().find(|chosen| chosen.effect == own.id).map(|chosen| &chosen.kind);
            let there = match of.part {
                Part::On => true,
                Part::Value(value) => applied.unwrap_or(&own.kind).value(value).is_some(),
            };
            if !there || values.iter().any(|value| (value.effect, value.part) == (own.id, of.part)) {
                continue;
            }
            let sane = |value: f64| match of.part {
                Part::On if value.is_nan() => 0.0,
                Part::On => value.clamp(0.0, 1.0),
                Part::Value(part) => part.clamp_in(kind, value),
            };
            let scaled = |value: f32| of.part.scaled(sane(f64::from(of.part.engine().unscaled(value))));
            let (time, done) = (secs(of.time), secs(of.done));
            let moving = !(stands || of.held);
            let done = (done + if moving { age } else { Duration::ZERO }).min(time);
            let glide = Glide {
                from: scaled(of.from),
                to: scaled(of.end),
                curve: of.curve.curve(),
                time,
                done,
                since: moving.then_some(now),
            };
            values.push(LiveValue {
                effect: own.id,
                part: of.part,
                own: of.part.of(own),
                to: sane(of.to),
                id: number(of.id),
                glide,
                held: of.held,
                ended: false,
                due: None,
                told_held: false,
            });
        }
        for value in &mut values {
            let same = |other: &&LiveValue| (other.effect, other.part) == (value.effect, value.part);
            let was = before.values.iter().find(same);
            value.told_held = was.is_some_and(|was| was.told_held);
            // Standing on its way, it can only be put there.
            let rests = value.glide.left(now).is_zero();
            let put = value.rests_between(now) || (value.glide.since.is_none() && !rests);
            value.due = Some(if put { Due::Put } else { Due::Move });
        }
        for value in &before.values {
            let same = |other: &LiveValue| (other.effect, other.part) == (value.effect, value.part);
            let of = (value.effect, value.part);
            if !values.iter().any(same) && !self.dropped.contains(&of) {
                self.dropped.push(of);
            }
        }
        (self.values, self.chosen) = (values, chosen);
    }
}
