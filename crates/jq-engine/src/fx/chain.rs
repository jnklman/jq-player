//! Effects one after the other, and how one chain takes over from another while they sound.

use crate::bus::{BLOCK_FRAMES, Frame};
use crate::meter::peak_of;
use crate::ramp::{Curve, Ramp};

use super::settings::{EffectChange, EffectId, EffectPart, MAX_EFFECTS, NewEffect};
use super::tap::Tap;
use super::unit::Unit;

/// Up to this (−90 dB) a sound or tail counts as silence.
pub(super) const QUIET: f32 = 3.2e-5;

/// Room for the effects of a chain and as many on their way out.
const ROOM: usize = MAX_EFFECTS * 2;

pub(crate) struct Chain {
    // Boxed, as they change places on the audio thread.
    #[allow(clippy::vec_box)]
    units: Vec<Box<Unit>>,
    /// Those this chain no longer needs, to be freed with it.
    #[allow(clippy::vec_box)]
    spare: Vec<Box<Unit>>,
    dry: Box<[Frame]>,
    /// Frames for which something may still come out of it.
    rings: u32,
    hush: Option<Hush>,
}

/// The level of a chain on its way to silence, where it is cleared, and back up from there.
#[derive(Clone, Copy)]
struct Hush {
    level: Ramp,
    /// Length of either way.
    frames: u32,
}

impl std::fmt::Debug for Chain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Chain")
    }
}

impl Chain {
    /// On the control thread: it allocates.
    pub(crate) fn new<E: Into<NewEffect>>(effects: impl IntoIterator<Item = E>, sample_rate: u32) -> Self {
        let mut units = Vec::with_capacity(ROOM);
        let effects = effects.into_iter().take(MAX_EFFECTS).map(Into::into);
        units.extend(effects.map(|effect| Box::new(Unit::new(effect, sample_rate as f32))));
        Self {
            units,
            spare: Vec::with_capacity(ROOM + MAX_EFFECTS),
            dry: vec![[0.0; 2]; BLOCK_FRAMES].into(),
            rings: 0,
            hush: None,
        }
    }

    /// Takes over from `before` over `frames`. The effects both have go on with what they hold, those only one of them
    /// has blend in or out; one that begins anew in another place blends in once its old self is gone, so it is never
    /// heard twice, and its values go on from where they were. `before` then holds what is to be freed.
    pub(crate) fn take_over(&mut self, mut before: Option<&mut Self>, frames: u32) {
        for unit in &mut self.units {
            let before = before.as_deref().map_or(&[][..], |before| &before.units);
            if let Some(same) = before.iter().find(|same| same.can_become(unit)) {
                unit.follow(same, frames);
            }
        }
        let mut at = 0;
        while at < self.units.len() {
            let same = before
                .as_mut()
                .and_then(|before| before.units.iter().position(|unit| unit.can_become(&self.units[at])));
            if let (Some(before), Some(same)) = (before.as_deref_mut(), same) {
                at = self.let_go(before, same, at, frames);
                let mut unit = before.units.remove(0);
                unit.grow(&mut self.units[at]);
                let Unit { params, changed, .. } = *self.units[at];
                unit.set(params, changed, (frames, Curve::LINEAR), false);
                std::mem::swap(&mut unit, &mut self.units[at]);
                before.spare.push(unit);
            } else {
                let id = self.units[at].params.id;
                let before = before.as_deref().map_or(&[][..], |before| &before.units);
                let anew =
                    self.units[..at].iter().chain(before).any(|unit| unit.params.id == id && unit.is_heard());
                self.units[at].enter(frames, if anew { frames } else { 0 });
            }
            at += 1;
        }
        if let Some(before) = before {
            self.let_go(before, before.units.len(), at, frames);
            (self.rings, self.hush) = (before.rings, before.hush.take());
            self.ring_on();
            self.keep_taps(before);
        }
    }

    /// An effect that begins anew in another place is looked at there.
    fn keep_taps(&mut self, before: &mut Self) {
        for at in 0..self.units.len() {
            if self.units[at].is_leaving() || self.units[at].tap.is_some() {
                continue;
            }
            let id = self.units[at].params.id;
            let mut others = self.units.iter_mut().chain(&mut before.spare);
            let tap = others.find_map(|unit| if unit.params.id == id { unit.tap.take() } else { None });
            self.units[at].tap = tap;
        }
    }

    /// Lets the effect `id` be looked at through `tap`, or no longer. Gives back what is to be freed: the tap before, or
    /// this one if there is no such effect.
    pub(crate) fn set_tap(&mut self, id: EffectId, tap: Option<Box<Tap>>) -> Option<Box<Tap>> {
        // (One that was taken out may still be there, and have it.)
        let of = |unit: &Unit| unit.params.id == id;
        let before = self.units.iter_mut().find_map(|unit| if of(unit) { unit.tap.take() } else { None });
        let at = self.units.iter().position(|unit| unit.is(id));
        match at.or_else(|| self.units.iter().position(|unit| of(unit))) {
            Some(at) => {
                self.units[at].tap = tap;
                before
            }
            None => tap,
        }
    }

    /// Takes the first `count` effects of `before` in at `at`, to blend them out; gives the place behind them.
    fn let_go(&mut self, before: &mut Self, count: usize, mut at: usize, frames: u32) -> usize {
        for _ in 0..count {
            let mut unit = before.units.remove(0);
            if frames > 0 && unit.is_heard() && self.units.len() < ROOM {
                unit.leave(frames);
                self.units.insert(at, unit);
                at += 1;
            } else {
                before.spare.push(unit);
            }
        }
        at
    }

    pub(crate) fn change(&mut self, id: EffectId, change: EffectChange) {
        let Some(unit) = self.units.iter_mut().find(|unit| unit.is(id)) else { return };
        match change {
            EffectChange::Set { params, parts, frames, curve, fade } => {
                unit.set(params, parts, (frames, curve), fade);
            }
            EffectChange::Hold { parts, held } => unit.hold(parts, held),
            EffectChange::Freeze(parts) => unit.freeze(parts),
            EffectChange::Put { part, ramp } => unit.put(part, ramp),
        }
        self.ring_on();
    }

    /// What was ended where it was (see [`crate::Event::EffectFrozen`]). Each counts as told once the iterator gives
    /// it.
    pub(crate) fn take_frozen(&mut self) -> impl Iterator<Item = (EffectId, EffectPart, f32)> {
        self.units.iter_mut().flat_map(|unit| unit.take_frozen())
    }

    /// Frames for which silence may come out of it before what it still holds does.
    fn memory(&self) -> u32 {
        self.units.iter().map(|unit| unit.memory()).sum()
    }

    /// After a change that may have made its way longer.
    fn ring_on(&mut self) {
        if self.rings > 0 {
            self.rings = self.rings.max(self.memory());
        }
    }

    /// Something may still come out of it.
    pub(crate) fn rings(&self) -> bool {
        self.rings > 0
    }

    /// Forgets all it has heard.
    pub(crate) fn clear(&mut self) {
        self.units.iter_mut().for_each(|unit| unit.clear());
        (self.rings, self.hush) = (0, None);
    }

    /// The effects that hold nothing yet take in what they hear from silence up, over `frames`: a sound that is blended
    /// in only behind them.
    pub(crate) fn begin(&mut self, frames: u32) {
        self.units.iter_mut().for_each(|unit| unit.begin(frames));
    }

    /// Lowers what comes out of it to silence over `frames` and clears it then. What is still fed to it after that comes
    /// back up over as many.
    pub(crate) fn silence(&mut self, frames: u32) {
        if self.memory() == 0 {
            return;
        }
        let mut level = self.hush.map_or(Ramp::constant(1.0), |hush| hush.level);
        if self.hush.is_none() || level.target() > 0.0 {
            level.start(0.0, frames, Curve::LINEAR);
            self.hush = Some(Hush { level, frames });
        }
    }

    /// Lets time pass in which nothing sounds.
    pub(crate) fn skip(&mut self, frames: usize) {
        self.units.iter_mut().for_each(|unit| unit.skip(frames));
    }

    /// Runs `frames` through it, which must be real numbers.
    pub(crate) fn run(&mut self, frames: &mut [Frame]) {
        let mut from = 0;
        while from < frames.len() {
            let rest = &mut frames[from..];
            let mut length = rest.len().min(BLOCK_FRAMES);
            if let Some(hush) = &self.hush {
                // Up to where it is silent, or back.
                length = length.min(hush.level.left().max(1) as usize);
            }
            self.run_block(&mut rest[..length]);
            from += length;
        }
    }

    fn run_block(&mut self, frames: &mut [Frame]) {
        let is_loud = |frames: &[Frame]| peak_of(frames).iter().any(|&peak| peak > QUIET);
        // What goes in may come out only much later.
        let mut loud = is_loud(frames);
        for unit in &mut self.units {
            unit.run(frames, &mut self.dry);
        }
        loud |= is_loud(frames);
        let memory = self.memory();
        self.rings = if loud { memory } else { self.rings.saturating_sub(frames.len() as u32).min(memory) };
        let Some(hush) = &mut self.hush else { return };
        for frame in frames {
            let gain = hush.level.tick();
            *frame = frame.map(|sample| sample * gain);
        }
        if !hush.level.is_done() {
            return;
        }
        let Hush { mut level, frames } = *hush;
        let fallen = level.target() == 0.0;
        self.hush = None;
        if fallen {
            self.clear();
            self.begin(frames);
            level.start(1.0, frames, Curve::LINEAR);
            self.hush = (frames > 0).then_some(Hush { level, frames });
        }
    }

    /// What its compressors and limiters have taken away, in dB (see [`crate::Event::Reduction`]). Each counts as
    /// reported once the iterator gives it.
    pub(crate) fn take_reductions(&mut self) -> impl Iterator<Item = (EffectId, f32)> {
        self.units.iter_mut().filter_map(|unit| unit.take_reduction())
    }
}
