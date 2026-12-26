//! Effects one after the other, and how one chain takes over from another while they sound.

use crate::bus::{BLOCK_FRAMES, Frame, MAX_BUSSES};
use crate::memory::{filled, room_for};
use crate::meter::peak_of;
use crate::ramp::{Curve, Ramp};

use super::detector::loudest;
use super::keys::KeyAt;
use super::lofi::Bed;
use super::longest::Longest;
use super::settings::{EffectChange, EffectId, EffectPart, MAX_EFFECTS, NewEffect};
use super::tap::Tap;
use super::unit::Unit;

/// Up to this (−90 dB) a sound or tail counts as silence.
pub(super) const QUIET: f32 = 3.2e-5;

/// Up to this (−140 dB, less than the smallest step of 24 bits) nothing is fed to a bus. So much lower than [`QUIET`],
/// as what an open microphone gives while nobody speaks is something: its level must not come and go.
const NOTHING: f32 = 1e-7;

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
    /// How loud what they make by themselves is in each frame of a block, while there are any that do.
    bed: Box<[f32]>,
    bed_level: Bed,
    /// Frames for which something may still come out of it.
    rings: u32,
    hush: Option<Hush>,
    longest: Longest,
    /// A bit for each bus one of its effects may listen to.
    keys: u64,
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
        let mut units = room_for(ROOM);
        let effects = effects.into_iter().take(MAX_EFFECTS).map(Into::into);
        units.extend(effects.map(|effect| Box::new(Unit::new(effect, sample_rate as f32))));
        let mut chain = Self {
            units,
            spare: room_for(ROOM + MAX_EFFECTS),
            dry: filled([0.0; 2], BLOCK_FRAMES).into(),
            bed: filled(0.0, BLOCK_FRAMES).into(),
            bed_level: Bed::new(sample_rate as f32),
            rings: 0,
            hush: None,
            longest: Longest::new(sample_rate),
            keys: 0,
        };
        chain.note_keys();
        chain
    }

    /// The busses its effects may listen to.
    pub(crate) fn keys(&self) -> u64 {
        self.keys
    }

    fn note_keys(&mut self) {
        let slots = self.units.iter().filter_map(|unit| unit.key()).filter(|&slot| slot < MAX_BUSSES);
        self.keys = slots.fold(0, |keys, slot| keys | 1 << slot);
    }

    /// Takes over from `before` over `frames`. The effects both have go on with what they hold, those only one of them
    /// has blend in or out; one that begins anew in another place blends in once its old self is gone, so it is never
    /// heard twice, and its values go on from where they were. `before` then holds what is to be freed.
    pub(crate) fn take_over(&mut self, mut before: Option<&mut Self>, frames: u32) {
        // (Those that go on themselves need nothing of this, and working out all values of all would take long.)
        let mut passed = 0;
        for unit in &mut self.units {
            let before = before.as_deref().map_or(&[][..], |before| &before.units);
            match before.iter().position(|same| same.can_become(unit)) {
                Some(same) if same >= passed => passed = same + 1,
                Some(same) => unit.follow(&before[same], frames),
                None => {}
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
            (self.longest, self.bed_level) = (before.longest, before.bed_level);
            self.ring_on();
            self.keep_taps(before);
        }
        self.note_keys();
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
        self.note_keys();
        self.ring_on();
    }

    /// What was ended where it was (see [`crate::Event::EffectFrozen`]). Each counts as told once the iterator gives
    /// it.
    pub(crate) fn take_frozen(&mut self) -> impl Iterator<Item = (EffectId, EffectPart, f32)> {
        self.units.iter_mut().flat_map(|unit| unit.take_frozen())
    }

    /// Frames for which silence may come out of it before what it still holds does.
    fn memory(&self) -> u32 {
        let held = self.units.iter().map(|unit| unit.memory()).sum::<u32>();
        if self.units.iter().any(|unit| unit.is_noisy()) { held + self.bed_level.left() } else { held }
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

    /// Forgets all it has heard, while nothing sounds for `frames`; what is taken away is let go over its release.
    pub(crate) fn recover(&mut self, frames: usize) {
        self.units.iter_mut().for_each(|unit| unit.recover(frames, &mut self.dry));
        self.forget();
    }

    /// Forgets all it has heard.
    pub(crate) fn clear(&mut self) {
        self.units.iter_mut().for_each(|unit| unit.clear());
        self.forget();
    }

    fn forget(&mut self) {
        (self.rings, self.hush) = (0, None);
        self.longest.restart(0);
        self.bed_level.close();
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

    /// Lets time pass in which nothing sounds: at most [`BLOCK_FRAMES`], as for [`Chain::attend`].
    pub(crate) fn skip(&mut self, frames: usize, keys: KeyAt) {
        self.units.iter_mut().for_each(|unit| unit.skip(frames, &mut self.dry, keys));
    }

    /// Lets the effects that go by a bus do so for `frames` in which nothing is run through it and all else stands still.
    pub(crate) fn attend(&mut self, frames: usize, keys: KeyAt) {
        if self.keys != 0 && frames > 0 {
            self.units.iter_mut().for_each(|unit| unit.attend(frames, &mut self.dry, keys));
        }
    }

    /// Runs `frames` through it, which must be real numbers. Its tail lasts at most [`super::LONGEST_TAIL`] from the
    /// last one on that is not silent. `keys` is what can be heard of the busses from the first frame on.
    pub(crate) fn run(&mut self, frames: &mut [Frame], keys: KeyAt) {
        self.run_fed(frames, None, keys);
    }

    /// [`Chain::run`] with the first `read` frames from a source, silent or not, and the others from none: its tail
    /// counts from there.
    pub(crate) fn run_source(&mut self, frames: &mut [Frame], read: usize, keys: KeyAt) {
        self.run_fed(frames, Some(read), keys);
    }

    fn run_fed(&mut self, frames: &mut [Frame], read: Option<usize>, keys: KeyAt) {
        let mut from = 0;
        while from < frames.len() {
            let rest = &mut frames[from..];
            let mut length = rest.len().min(BLOCK_FRAMES);
            if let Some(hush) = &self.hush {
                // Up to where it is silent, or back.
                length = length.min(hush.level.left().max(1) as usize);
            }
            let read = read.map(|read| read.saturating_sub(from));
            let (length, silent) = self.unfed(&rest[..length], read);
            self.make_bed(&rest[..length], read);
            self.run_block(&mut rest[..length], keys.from(from));
            if silent < length {
                self.longest.restart(silent);
            } else {
                self.longest.pass(length);
            }
            if self.longest.is_over() {
                self.clear();
            }
            from += length;
        }
    }

    /// How many of `frames` can be run at once, for the longest tail to begin its fade, end and be broken off at the
    /// very frame, and how many of them at their end feed it nothing.
    fn unfed(&mut self, frames: &[Frame], read: Option<usize>) -> (usize, usize) {
        let is_fed = |i: usize| read.map_or_else(|| loudest(frames[i]) > NOTHING, |read| i < read);
        if self.rings == 0 {
            self.longest.restart(0);
        }
        let left = self.longest.left();
        if self.longest.is_fading() || left < frames.len() {
            let silent = (0..frames.len()).position(is_fed).unwrap_or(frames.len());
            if silent > 0 {
                let length = silent.min(left);
                return (length, length);
            }
            if self.longest.is_fading() {
                // What comes is heard as ever, and what is left of the tail as low as it is by now.
                let level = self.longest.level();
                self.units.iter_mut().for_each(|unit| unit.lower(level));
                self.longest.restart(0);
            }
        }
        let silent = (0..frames.len()).rev().take_while(|&i| !is_fed(i)).count();
        (frames.len(), silent)
    }

    /// The level of noise and the like for `frames`, of which the first `read` are from a source, if it is known.
    fn make_bed(&mut self, frames: &[Frame], read: Option<usize>) {
        if !self.units.iter().any(|unit| unit.has_noise()) {
            return;
        }
        for (i, (level, frame)) in self.bed.iter_mut().zip(frames).enumerate() {
            let fed = read.map_or_else(|| loudest(*frame) > NOTHING, |read| i < read);
            *level = self.bed_level.next(fed, read.is_some());
        }
    }

    fn run_block(&mut self, frames: &mut [Frame], keys: KeyAt) {
        let is_loud = |frames: &[Frame]| peak_of(frames).iter().any(|&peak| peak > QUIET);
        // What goes in may come out only much later.
        let mut loud = is_loud(frames);
        for unit in &mut self.units {
            if unit.may_open() {
                // Until then the tail in front of it rings unheard.
                loud |= is_loud(frames);
            }
            unit.run(frames, &mut self.dry, &self.bed, keys);
        }
        loud |= is_loud(frames);
        let memory = self.memory();
        self.rings = if loud { memory } else { self.rings.saturating_sub(frames.len() as u32).min(memory) };
        if self.longest.is_fading() {
            for frame in frames.iter_mut() {
                let level = self.longest.tick();
                *frame = frame.map(|sample| sample * level);
            }
        }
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

    /// What its compressors, limiters and gates have taken away, in dB (see [`crate::Event::Reduction`]). Each counts as
    /// reported once the iterator gives it.
    pub(crate) fn take_reductions(&mut self) -> impl Iterator<Item = (EffectId, f32)> {
        self.units.iter_mut().filter_map(|unit| unit.take_reduction())
    }
}
