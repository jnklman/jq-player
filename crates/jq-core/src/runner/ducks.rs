//! Which running cue ducks which ([`crate::ducks`]), kept in step with the engine.

use std::collections::HashSet;

use jq_show::{Cue, CueId, OthersAction, OthersEffect};

use super::Runner;
use super::active::{Active, Fading, GroupFollow, Timer, TimerKind};
use crate::ducks::{Duck, Ducked, Lowering, Reach, Way as DuckWay};
use crate::notice::Notice;

/// Commands the engine's queue keeps room for when the ducks of many voices change at once, so that the cues started
/// meanwhile play; the rest of the voices is told by the next tick.
pub(super) const ROOM_KEPT: usize = 512;

impl Runner {
    /// Ducks whose cue no longer runs end.
    pub(super) fn end_ducks(&mut self) {
        if self.ducks.is_empty() {
            return;
        }
        let (active, timers, fading, follows) =
            (&self.active, &self.timers, &self.fading, &self.group_follows);
        let over: Vec<CueId> = (self.ducks.iter())
            .filter(|duck| !still_ducks(duck.by, duck.tree(), active, timers, fading, follows))
            .filter(|duck| !duck.tree().iter().any(|cue| self.repairs.awaits(*cue)))
            .map(|duck| duck.by)
            .collect();
        self.end_ducks_of(|duck| over.contains(&duck.by));
    }

    /// Ends the ducks of cues just cut off, so what the same chain starts next is not ducked by them any more. Not one
    /// whose cue is only starting: what it plays is still to come, or what cuts something off (`by`) is inside it.
    /// `stopped` are cues that lost what they only waited for, such as a playlist in a gap.
    pub(super) fn end_cut_ducks(&mut self, by: Option<CueId>, stopped: &[CueId]) {
        if self.ducks.is_empty() {
            return;
        }
        let (active, timers, fading, follows) =
            (&self.active, &self.timers, &self.fading, &self.group_follows);
        let cut = |duck: &&Duck| {
            let tree = duck.tree();
            by.is_none_or(|by| !tree.contains(&by))
                && (active.iter().any(|a| tree.contains(&a.cue))
                    || stopped.iter().any(|id| tree.contains(id)))
                && !still_ducks(duck.by, tree, active, timers, fading, follows)
        };
        let over: Vec<CueId> = self.ducks.iter().filter(cut).map(|duck| duck.by).collect();
        self.end_ducks_of(|duck| over.contains(&duck.by));
    }

    /// Ends these ducks; what they lowered comes back over each one's time, to what the remaining ones ask for.
    pub(super) fn end_ducks_of(&mut self, which: impl Fn(&Duck) -> bool) {
        let ended: Vec<CueId> = self.ducks.iter().filter(|duck| which(duck)).map(|duck| duck.by).collect();
        if ended.is_empty() {
            return;
        }
        for by in ended {
            if let Some(way) = self.ducks.end(by) {
                self.sync_ducks(way);
            }
        }
        self.end_gone_meters();
    }

    /// Brings the engine in line with the ducks there are; only what differs from what it was told is sent. A voice
    /// whose own duck changes moves by `way`.
    pub(super) fn sync_ducks(&mut self, way: DuckWay) {
        // Nothing in a fast-forward ducks anything else in it.
        if self.forward.is_some() {
            return;
        }
        let known = std::mem::take(&mut self.ducks.behind);
        let mut failed = self.ducks.slots.tell(&mut self.engine).err();
        let mut waits = false;
        for a in self.active.iter_mut().chain(&mut self.tails) {
            let mut wanted = self.ducks.wanted(a.cue, a.go, &a.busses, a.ducked);
            if a.rings {
                // It lowers nothing any more, but is lowered.
                wanted.feeds = 0;
            }
            if wanted != a.ducked && self.engine.room() < ROOM_KEPT {
                waits = true;
                break;
            }
            if wanted.gain != a.ducked.gain {
                match self.engine.set_duck(a.voice, wanted.gain, way.time, way.curve) {
                    Ok(()) => a.ducked.gain = wanted.gain,
                    Err(e) => failed = Some(e),
                }
            }
            if (wanted.feeds, wanted.obeys) != (a.ducked.feeds, a.ducked.obeys) {
                match self.engine.set_duck_links(a.voice, wanted.feeds, wanted.obeys) {
                    Ok(()) => a.ducked = Ducked { gain: a.ducked.gain, ..wanted },
                    Err(e) => failed = Some(e),
                }
            }
        }
        // Told once; [`Runner::tick`] tries again.
        self.ducks.behind = waits || failed.is_some();
        if let Some(e) = failed.filter(|_| !known) {
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
    }

    /// The engine has a duck slot free again.
    pub(super) fn duck_slot_free(&mut self, slot: usize) {
        // (It has already taken it out of the voices' links.)
        for a in self.active.iter_mut().chain(&mut self.tails) {
            a.ducked.feeds &= !(1 << slot);
            a.ducked.obeys &= !(1 << slot);
        }
        if let Some(way) = self.ducks.free(slot) {
            self.sync_ducks(way);
        }
    }

    /// How a cue with this effect ducks the others, if it does.
    pub(super) fn lowering(&self, effect: &OthersEffect) -> Option<Lowering> {
        Lowering::of(effect, |curve| self.curve(curve), |time| self.engine.frames(time))
    }

    /// The cues of the show that duck the others.
    pub(super) fn ducking_cues(&self) -> HashSet<CueId> {
        let ducks = |cue: &&Cue| {
            cue.others.as_ref().is_some_and(|others| others.effect == OthersAction::Duck) && cue.makes_sound()
        };
        self.show.all().into_iter().filter(ducks).map(|cue| cue.id).collect()
    }

    /// The ducks of the running cues follow edits, so threshold, reduction and times can be set by ear: one switched on
    /// (`before`: the cues that ducked before the edit) begins, one switched off ends. That of a deleted cue goes on.
    pub(super) fn follow_duck_edits(&mut self, before: &HashSet<CueId>) {
        let after = self.ducking_cues();
        let running: Vec<CueId> = self.ducks.iter().map(|duck| duck.by).collect();
        let (show, gone) = (&self.show, |id| !after.contains(&id));
        let off: Vec<CueId> =
            running.iter().copied().filter(|id| gone(*id) && show.cue(*id).is_some()).collect();
        self.end_ducks_of(|duck| off.contains(&duck.by));
        for id in after {
            let Some(cue) = self.show.cue(id) else { continue };
            let Some(effect) = &cue.others else { continue };
            let Some(lowers) = self.lowering(effect) else { continue };
            let reach = Reach::of(&self.show, cue, effect.scope);
            if running.contains(&id) {
                if let Some(way) = self.ducks.change(reach, lowers) {
                    self.sync_ducks(way);
                }
            } else if !before.contains(&id) {
                self.duck_from_now(reach, lowers);
            }
        }
        if !running.is_empty() {
            // Those keys that are gone, and what other busses, scopes and reductions make of the rest.
            self.end_gone_meters();
            self.sync_ducks(DuckWay::SMOOTH);
        }
    }

    /// Lets the cue of `reach` duck from now on if it runs already.
    fn duck_from_now(&mut self, reach: Reach, lowers: Lowering) {
        let Some(go) = self.go_running(reach.cue(), reach.tree()) else { return };
        let held = self.loaded.is_some_and(|(loaded, _)| loaded == go) && !self.go_plays(go);
        let way = self.ducks.start(reach, lowers, go, held, self.now, true);
        self.sync_ducks(way);
    }

    /// The cue `id` plays on after all, having faded out for an exclusive cue: it ducks again, if it ducks, and so do
    /// the groups around it.
    pub(super) fn resume_duck(&mut self, id: CueId) {
        let mut next = self.show.cue(id).cloned();
        while let Some(cue) = next {
            next = self.show.parent(cue.id).cloned();
            if self.ducks.iter().any(|duck| duck.by == cue.id) {
                continue;
            }
            let Some(effect) = self.effect_on_others(&cue) else { continue };
            let Some(lowers) = self.lowering(&effect) else { continue };
            self.duck_from_now(Reach::of(&self.show, &cue, effect.scope), lowers);
        }
    }

    /// The last GO that started something of the running cue `id`, with `tree` inside it; none if it does not run or
    /// waits to start.
    fn go_running(&self, id: CueId, tree: &HashSet<CueId>) -> Option<u64> {
        let waits = |t: &Timer| t.cue == id && matches!(t.kind, TimerKind::Fire { .. });
        if self.timers.iter().any(waits)
            || !still_ducks(id, tree, &self.active, &self.timers, &self.fading, &self.group_follows)
        {
            return None;
        }
        (self.active.iter().filter(|a| tree.contains(&a.cue)).map(|a| a.go))
            .chain(self.timers.iter().filter(|t| tree.contains(&t.cue)).map(|t| t.go))
            .chain(self.fading.iter().filter(|f| tree.contains(&f.cue)).map(|f| f.go))
            .chain(self.group_follows.iter().filter(|f| f.group == id).map(|f| f.go))
            .max()
    }

    /// What a load holds ducks the others once it plays (whatever played it on).
    pub(super) fn release_held_ducks(&mut self) {
        let held: HashSet<u64> = self.ducks.iter().filter(|duck| duck.held).map(|duck| duck.go).collect();
        let playing: HashSet<u64> = held.into_iter().filter(|go| self.go_plays(*go)).collect();
        while let Some(way) = self.ducks.release_held(|go| playing.contains(&go)) {
            self.sync_ducks(way);
        }
    }
}

/// The cue `by` with what is inside it (`tree`) still runs or has something to come. What was cut off no longer counts:
/// a cue started right after a stop is not ducked by the last moment of what that ended. Nor does what fades out for an
/// exclusive cue, which is at its full level from its first frame.
fn still_ducks(
    by: CueId,
    tree: &HashSet<CueId>,
    active: &[Active],
    timers: &[Timer],
    fading: &[Fading],
    follows: &[GroupFollow],
) -> bool {
    active.iter().any(|a| tree.contains(&a.cue) && !a.is_cut_off() && !a.excluded)
        || fading.iter().any(|f| tree.contains(&f.cue))
        || follows.iter().any(|f| f.group == by)
        // (A follow timer that starts it again is none of this run.)
        || timers.iter().any(|t| {
            tree.contains(&t.cue) && (t.runs() || t.cue != by && t.kind == TimerKind::Follow)
        })
}
