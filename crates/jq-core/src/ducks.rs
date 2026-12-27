//! Which running cue ducks which ([`Ducks`]), and the engine's duck slots that go with it ([`DuckSlots`]).
//!
//! A duck lasts as long as its cue runs and reaches every cue in its scope, whenever that starts; exempt are the cue's
//! own tree, the cues of the same GO and those that ignore the others ([`Cue::ignore_others`]).
//! Of two cues that would duck each other only one gives way: one that ducks only while it sounds (a key,
//! [`jq_show::DuckKey`]) wins over one that always does, else the one started later. So what a voice is lowered by
//! follows from the ducks there are ([`Ducks::wanted`]); the runner compares that with what the
//! engine was told of the voice ([`Ducked`]) whenever something of it may have changed, and never on a mere tick.
//!
//! A duck without a key is each reached voice's own duck. One with a key has a slot of the engine, which its cue's
//! voices feed and the reached ones obey: there the engine decides when they are lowered. A slot let go is still obeyed
//! until it is back at 0 dB, which the engine tells, and only then given to another cue. With all slots taken a duck
//! with a key lowers the others all along, as one without: rather too quiet than drowning out what the show asked to
//! hear. It gets the first slot that becomes free.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use jq_engine::{Controller, Curve, DuckSettings, EngineError, MAX_DUCKS, PARAM_SMOOTHING, db_to_gain};
use jq_show::{
    BusSend, Cue, CueId, FadeCurve, OthersAction, OthersEffect, OthersScope, Show, share_bus, with_inner,
};

use crate::runner::secs;

/// Which cues the effect of a cue on the others is meant for, whatever GO they belong to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Reach {
    cue: CueId,
    /// The cue with everything inside it.
    tree: HashSet<CueId>,
    scope: OthersScope,
    /// Where the tree is heard.
    busses: Vec<BusSend>,
    /// The soundboard's cues, if they are the scope.
    board: HashSet<CueId>,
    /// The cues that ignore what others do.
    ignoring: HashSet<CueId>,
}

impl Reach {
    pub(crate) fn of(show: &Show, cue: &Cue, scope: OthersScope) -> Self {
        let inner = with_inner([cue]);
        let tree = inner.iter().map(|cue| cue.id).collect();
        let busses = (inner.iter())
            .filter_map(|cue| cue.kind.busses())
            .flat_map(|sends| show.heard_sends(sends))
            .collect();
        let board = match scope {
            OthersScope::Board => with_inner(show.board_cues()).into_iter().map(|cue| cue.id).collect(),
            OthersScope::All | OthersScope::Bus => HashSet::new(),
        };
        Self { cue: cue.id, tree, scope, busses, board, ignoring: show.ignoring_others() }
    }

    pub(crate) fn cue(&self) -> CueId {
        self.cue
    }

    pub(crate) fn tree(&self) -> &HashSet<CueId> {
        &self.tree
    }

    /// `cue`, heard on `busses`, is one of the others it is meant for.
    pub(crate) fn hits(&self, cue: CueId, busses: &[BusSend]) -> bool {
        !self.tree.contains(&cue)
            && !self.ignoring.contains(&cue)
            && match self.scope {
                OthersScope::All => true,
                OthersScope::Bus => share_bus(&self.busses, busses),
                OthersScope::Board => self.board.contains(&cue),
            }
    }
}

/// A move of a voice's own duck.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Way {
    pub(crate) time: Duration,
    pub(crate) curve: Curve,
}

impl Way {
    /// Where nothing says how: no jump.
    pub(crate) const SMOOTH: Self = Self { time: PARAM_SMOOTHING, curve: Curve::LINEAR };

    fn new(seconds: f64, curve: Curve) -> Self {
        Self { time: secs(seconds).max(PARAM_SMOOTHING), curve }
    }

    /// What is left of it after `gone`.
    fn after(self, gone: Duration) -> Self {
        Self { time: self.time.saturating_sub(gone).max(PARAM_SMOOTHING), ..self }
    }
}

/// How a duck lowers those it reaches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lowering {
    gain: f32,
    down: Way,
    back: Way,
    /// Only while the cue sounds: what its slot is set to.
    key: Option<DuckSettings>,
}

impl Lowering {
    /// Of an effect that ducks; `curve` and `frames` are the engine's form of a curve and a time.
    pub(crate) fn of(
        effect: &OthersEffect,
        curve: impl Fn(&FadeCurve) -> Curve,
        frames: impl Fn(Duration) -> u32,
    ) -> Option<Self> {
        if effect.effect != OthersAction::Duck {
            return None;
        }
        let gain = db_to_gain(effect.duck_db.min(0.0) as f32);
        let (attack, release) = (curve(&effect.curve()), curve(&effect.curve().reversed()));
        let Some(key) = effect.key.map(jq_show::DuckKey::clamped) else {
            let (down, back) = (Way::new(effect.fade, attack), Way::new(effect.fade, release));
            return Some(Self { gain, down, back, key: None });
        };
        let (down, back) = (Way::new(key.attack, attack), Way::new(key.release, release));
        let settings = DuckSettings {
            gain,
            threshold: db_to_gain(key.threshold_db as f32),
            release_threshold: db_to_gain((key.threshold_db - key.hysteresis_db) as f32),
            hold_frames: frames(secs(key.hold)),
            attack_frames: frames(down.time),
            attack_curve: attack,
            release_frames: frames(back.time),
            release_curve: release,
            low_cut: key.low_cut,
        };
        Some(Self { gain, down, back, key: Some(settings) })
    }
}

/// What a voice's ducking is in the engine: its own duck and the slots it feeds and obeys, a bit for each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ducked {
    pub(crate) gain: f32,
    pub(crate) feeds: u64,
    pub(crate) obeys: u64,
}

impl Default for Ducked {
    /// Of a voice that has nothing to do with any duck.
    fn default() -> Self {
        Self { gain: 1.0, feeds: 0, obeys: 0 }
    }
}

/// The others lowered by a running cue.
#[derive(Debug)]
pub(crate) struct Duck {
    pub(crate) by: CueId,
    /// The GO that started it.
    pub(crate) go: u64,
    /// The larger, the later it started.
    number: u64,
    /// Its cue is loaded at a time and does not play yet, so it lowers nothing.
    pub(crate) held: bool,
    /// When it started, and how long it had run by then where a load or start at a time took it over.
    since: Instant,
    age: Duration,
    reach: Reach,
    lowers: Lowering,
    /// The slot of one with a key; without one it lowers the others all along.
    slot: Option<usize>,
}

impl Duck {
    pub(crate) fn tree(&self) -> &HashSet<CueId> {
        self.reach.tree()
    }

    /// Its start later by `by` (see [`crate::runner`]'s `RepeatSkip`).
    pub(crate) fn shift(&mut self, by: Duration) {
        self.since += by;
    }

    /// It would lower the cues of `other`.
    fn reaches(&self, other: &Self) -> bool {
        self.go != other.go
            && !other.tree().contains(&self.by)
            && self.reach.hits(other.by, &other.reach.busses)
    }

    /// Where they would duck each other, this one wins.
    fn wins_over(&self, other: &Self) -> bool {
        (self.lowers.key.is_some(), self.number) > (other.lowers.key.is_some(), other.number)
    }
}

/// The ducks of the running cues.
#[derive(Default)]
pub(crate) struct Ducks {
    ducks: Vec<Duck>,
    /// The number of the last one started.
    last: u64,
    pub(crate) slots: DuckSlots,
    /// The engine had no room for something, so what it was told has to be compared again.
    pub(crate) behind: bool,
}

impl Ducks {
    pub(crate) fn is_empty(&self) -> bool {
        self.ducks.is_empty()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &Duck> {
        self.ducks.iter()
    }

    /// They count as started in this order; what is not in it, last.
    pub(crate) fn order_as(&mut self, order: &[CueId]) {
        self.ducks.sort_by_key(|duck| order.iter().position(|by| *by == duck.by).unwrap_or(usize::MAX));
        let first = self.last + 1;
        self.last += self.ducks.len() as u64;
        for (duck, number) in self.ducks.iter_mut().zip(first..) {
            duck.number = number;
        }
    }

    /// Takes all ducks out (a fast-forward has its own); the slots stay with the engine.
    pub(crate) fn set_aside(&mut self) -> Vec<Duck> {
        std::mem::take(&mut self.ducks)
    }

    pub(crate) fn put_back(&mut self, ducks: Vec<Duck>) {
        self.ducks = ducks;
    }

    /// The cue of `reach`, started as part of GO `go`, ducks from now on; returns how. In a fast-forward (`plays`
    /// false) it takes no slot yet.
    pub(crate) fn start(
        &mut self,
        reach: Reach,
        lowers: Lowering,
        go: u64,
        held: bool,
        now: Instant,
        plays: bool,
    ) -> Way {
        let by = reach.cue;
        self.end(by);
        self.last += 1;
        let slot = lowers.key.filter(|_| plays).and_then(|key| self.slots.take(key));
        let (number, age) = (self.last, Duration::ZERO);
        self.ducks.push(Duck { by, go, number, held, since: now, age, reach, lowers, slot });
        lowers.down
    }

    /// Takes on a duck a fast-forward left; returns how it goes on (once it plays, if it is `held`).
    pub(crate) fn join(&mut self, mut duck: Duck, held: bool, now: Instant) -> Way {
        self.end(duck.by);
        (duck.held, duck.age) = (held, now.saturating_duration_since(duck.since));
        duck.slot = duck.lowers.key.and_then(|key| self.slots.take(key));
        let way = duck.lowers.down.after(duck.age);
        self.ducks.push(duck);
        way
    }

    /// The next held duck whose GO `plays` lowers the others from now on; returns how.
    pub(crate) fn release_held(&mut self, plays: impl Fn(u64) -> bool) -> Option<Way> {
        let duck = self.ducks.iter_mut().find(|duck| duck.held && plays(duck.go))?;
        duck.held = false;
        Some(duck.lowers.down.after(duck.age))
    }

    /// The cue `by` ducks no longer; returns how the others come back.
    pub(crate) fn end(&mut self, by: CueId) -> Option<Way> {
        let duck = self.ducks.remove(self.ducks.iter().position(|duck| duck.by == by)?);
        if let Some(slot) = duck.slot {
            self.slots.let_go(slot);
        }
        Some(duck.lowers.back)
    }

    /// The duck of a running cue as the show has it now. Returns how the others move if it has got a key or lost it.
    pub(crate) fn change(&mut self, reach: Reach, lowers: Lowering) -> Option<Way> {
        let duck = self.ducks.iter_mut().find(|duck| duck.by == reach.cue)?;
        let before = std::mem::replace(&mut duck.lowers, lowers);
        duck.reach = reach;
        match (before.key, lowers.key, duck.slot) {
            (_, Some(key), Some(slot)) => {
                self.slots.set(slot, key);
                None
            }
            (None, Some(key), None) => {
                duck.slot = self.slots.take(key);
                Some(before.back)
            }
            (_, None, Some(slot)) => {
                duck.slot = None;
                self.slots.let_go(slot);
                Some(lowers.down)
            }
            _ => None,
        }
    }

    /// The engine has `slot` free again. A duck with a key that waits for one gets it: returns how the others come up
    /// to what that asks for.
    pub(crate) fn free(&mut self, slot: usize) -> Option<Way> {
        self.slots.free(slot);
        let duck = self.ducks.iter_mut().find(|duck| duck.slot.is_none() && duck.lowers.key.is_some())?;
        duck.slot = self.slots.take(duck.lowers.key?);
        Some(duck.lowers.back)
    }

    /// The cue whose key `slot` listens to.
    pub(crate) fn cue_of(&self, slot: usize) -> Option<CueId> {
        self.ducks.iter().find(|duck| duck.slot == Some(slot)).map(|duck| duck.by)
    }

    /// The cue `cue` has a slot that listens to it.
    pub(crate) fn listens_to(&self, cue: CueId) -> bool {
        self.ducks.iter().any(|duck| duck.by == cue && duck.slot.is_some())
    }

    /// What a voice of `cue`, part of GO `go` and heard on `busses`, has to be told; `told` is what it was. Slots the
    /// engine has not been told of are left out until it was.
    pub(crate) fn wanted(&self, cue: CueId, go: u64, busses: &[BusSend], told: Ducked) -> Ducked {
        let mut wanted = Ducked::default();
        if told.obeys != 0 {
            wanted.obeys = told.obeys & self.slots.returning();
        }
        let known = if self.ducks.is_empty() { 0 } else { self.slots.known() };
        for duck in &self.ducks {
            let bit = duck.slot.map_or(0, |slot| 1 << slot) & known;
            if duck.tree().contains(&cue) {
                wanted.feeds |= bit;
            } else if !duck.held
                && duck.go != go
                && duck.reach.hits(cue, busses)
                && !self.gives_way(duck, cue)
            {
                match duck.slot {
                    Some(_) => wanted.obeys |= bit,
                    None => wanted.gain = wanted.gain.min(duck.lowers.gain),
                }
            }
        }
        wanted
    }

    /// `duck`, which reaches `cue`, is itself ducked by one that `cue` belongs to, and that one wins.
    fn gives_way(&self, duck: &Duck, cue: CueId) -> bool {
        let mut of_cue = self.ducks.iter().filter(|other| !other.held && other.tree().contains(&cue));
        of_cue.any(|other| other.reaches(duck) && other.wins_over(duck))
    }
}

/// One of the engine's duck slots.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Slot {
    #[default]
    Free,
    Used {
        settings: DuckSettings,
        /// The engine has it in use, and with these settings.
        known: bool,
        told: bool,
    },
    /// On its way back to 0 dB, until the engine says it is there.
    Returning { told: bool },
}

/// Which of the engine's duck slots are in use. They belong to one engine and go with it.
pub(crate) struct DuckSlots {
    slots: [Slot; MAX_DUCKS],
    /// The engine has something to be told.
    untold: bool,
}

impl Default for DuckSlots {
    fn default() -> Self {
        Self { slots: [Slot::Free; MAX_DUCKS], untold: false }
    }
}

impl DuckSlots {
    fn take(&mut self, settings: DuckSettings) -> Option<usize> {
        let slot = self.slots.iter().position(|slot| *slot == Slot::Free)?;
        self.slots[slot] = Slot::Used { settings, known: false, told: false };
        self.untold = true;
        Some(slot)
    }

    fn set(&mut self, slot: usize, new: DuckSettings) {
        if let Some(Slot::Used { settings, told, .. }) = self.slots.get_mut(slot)
            && *settings != new
        {
            (*settings, *told) = (new, false);
            self.untold = true;
        }
    }

    fn let_go(&mut self, slot: usize) {
        if let Some(slot) = self.slots.get_mut(slot) {
            // One the engine never heard of gives no answer.
            let known = matches!(slot, Slot::Used { known: true, .. });
            *slot = if known { Slot::Returning { told: false } } else { Slot::Free };
            self.untold |= known;
        }
    }

    fn free(&mut self, slot: usize) {
        if let Some(slot) = self.slots.get_mut(slot).filter(|slot| matches!(slot, Slot::Returning { .. })) {
            *slot = Slot::Free;
        }
    }

    fn mask(&self, which: impl Fn(&Slot) -> bool) -> u64 {
        let bits = self.slots.iter().enumerate().filter(|(_, slot)| which(slot));
        bits.fold(0, |mask, (at, _)| mask | 1 << at)
    }

    /// The slots in use that voices can be linked with.
    fn known(&self) -> u64 {
        self.mask(|slot| matches!(slot, Slot::Used { known: true, .. }))
    }

    /// Those on their way back.
    fn returning(&self) -> u64 {
        self.mask(|slot| matches!(slot, Slot::Returning { .. }))
    }

    /// Tells the engine what it does not know yet. What it has no room for stays for the next call.
    pub(crate) fn tell(&mut self, engine: &mut Controller) -> Result<(), EngineError> {
        if !self.untold {
            return Ok(());
        }
        for (at, slot) in self.slots.iter_mut().enumerate() {
            match slot {
                Slot::Used { settings, known, told } if !*told => {
                    engine.set_duck_slot(at, *settings)?;
                    (*known, *told) = (true, true);
                }
                Slot::Returning { told } if !*told => {
                    engine.release_duck_slot(at)?;
                    *told = true;
                }
                _ => {}
            }
        }
        self.untold = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use jq_engine::{EngineConfig, engine};

    use super::*;

    fn settings(gain: f32) -> DuckSettings {
        DuckSettings {
            gain,
            threshold: 0.1,
            release_threshold: 0.1,
            hold_frames: 0,
            attack_frames: 0,
            attack_curve: Curve::LINEAR,
            release_frames: 0,
            release_curve: Curve::LINEAR,
            low_cut: false,
        }
    }

    #[test]
    fn a_slot_is_known_once_the_engine_has_room_and_free_once_it_says_so() {
        let (mut ctl, mut mixer) = engine(EngineConfig::new(1000, 2));
        let mut slots = DuckSlots::default();
        // One taken back before the engine heard of it is free at once.
        let slot = slots.take(settings(0.5)).unwrap();
        slots.let_go(slot);
        assert_eq!((slots.take(settings(0.5)), slots.known()), (Some(0), 0));
        while ctl.stop_all().is_ok() {}
        assert!(slots.tell(&mut ctl).is_err());
        assert_eq!(slots.known(), 0);
        mixer.process(&mut [0.0; 512]);
        slots.tell(&mut ctl).unwrap();
        assert_eq!(slots.known(), 1);
        // A change leaves it known.
        slots.set(0, settings(0.2));
        assert!(slots.untold && slots.known() == 1);
        slots.let_go(0);
        assert_eq!((slots.known(), slots.returning()), (0, 1));
        assert_eq!(slots.take(settings(0.5)), Some(1), "0 is still on its way back");
        slots.tell(&mut ctl).unwrap();
        slots.free(0);
        assert_eq!((slots.returning(), slots.take(settings(0.5))), (0, Some(0)));
    }

    #[test]
    fn a_lowering_is_what_the_effect_says() {
        let lowering = |effect: &OthersEffect| {
            Lowering::of(effect, |_| Curve::LINEAR, |time| (time.as_secs_f64() * 1000.0).round() as u32)
        };
        let mut effect = OthersEffect { fade: 3.0, ..OthersEffect::default() };
        assert_eq!(lowering(&effect), None);
        effect.effect = OthersAction::Duck;
        let made = lowering(&effect).unwrap();
        assert_eq!((made.down.time, made.back.time, made.key), (secs(3.0), secs(3.0), None));
        // Out of range as in a file edited by hand; 0 seconds do not click.
        effect.key = Some(jq_show::DuckKey { attack: 0.0, hold: f64::NAN, ..Default::default() });
        let made = lowering(&effect).unwrap();
        assert_eq!((made.down.time, made.back.time), (PARAM_SMOOTHING, secs(1.0)));
        let key = made.key.unwrap();
        assert_eq!((key.attack_frames, key.hold_frames, key.release_frames), (20, 800, 1000));
        assert_eq!((key.threshold, key.release_threshold), (db_to_gain(-40.0), db_to_gain(-44.0)));
        assert!(key.low_cut && key.gain == db_to_gain(-10.0));
    }
}
