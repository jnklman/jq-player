//! Triggers: marks of a sound cue that start a cue of the list when playback comes to them.
//!
//! The engine tells of each some time before it is heard ([`jq_engine::Event::TriggerAhead`]), with the frame of its
//! output. What sounds is started then and waits for that frame by itself; everything else is held by a timer until it is
//! due. What a trigger starts is asked only now, so that an edit of it counts at once, while where it is, and on which
//! passes it counts, is what the voice was started with.

use std::time::{Duration, Instant};

use jq_engine::{Trigger, TriggerCursor, VoiceId};
use jq_show::{
    Cue, CueId, CueKind, Mark, MarkFunction, MarkTrigger, Passes, Repeat, SecondTrigger, SoundCue,
    StartStopAction, TriggerId,
};
use serde::{Deserialize, Serialize};

use super::active::{Timer, TimerKind, find_voice};
use super::start::GOTO_DEPTH;
use super::{CATCH_UP, Runner, caught_up_to, frames_of};
use crate::notice::{CueName, Notice};

/// A trigger as a voice was started with it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct VoiceTrigger {
    /// Seconds in cue time.
    pub(crate) at: f64,
    pub(crate) id: TriggerId,
    /// Every one where nothing repeats.
    pub(crate) passes: Passes,
}

impl VoiceTrigger {
    /// It as a mark again, for a voice that is to be started with it; what it starts is asked by its id.
    pub(super) fn mark(&self) -> Mark {
        let trigger = MarkTrigger { id: self.id, starts: None, passes: self.passes.clone() };
        Mark { at: self.at, does: MarkFunction::Trigger(trigger) }
    }
}

/// The triggers of a voice, in the order of the engine's.
pub(super) fn triggers_of(sound: &SoundCue, file_secs: f64) -> Vec<VoiceTrigger> {
    let mut triggers: Vec<VoiceTrigger> = sound
        .triggers()
        .map(|(at, trigger)| {
            let repeats = sound.repeat_at(at, file_secs) != Repeat::Off;
            let passes = if repeats { trigger.passes.clone() } else { Passes::Every };
            VoiceTrigger { at, id: trigger.id, passes }
        })
        .collect();
    triggers.sort_by(|left, right| left.at.total_cmp(&right.at));
    triggers
}

/// The same for the engine, which runs at `rate`.
pub(super) fn engine_triggers(triggers: &[VoiceTrigger], rate: f64) -> Vec<Trigger> {
    let of = |trigger: &VoiceTrigger| Trigger {
        at: frames_of(trigger.at, rate),
        passes: match &trigger.passes {
            Passes::Every => None,
            Passes::Only(passes) => Some(passes.as_slice().into()),
        },
    };
    triggers.iter().map(of).collect()
}

/// When what a trigger starts is to begin.
#[derive(Clone, Copy, Debug)]
pub(super) struct Begin {
    /// The frame of the engine's output.
    pub(super) frame: u64,
    pub(super) at: Instant,
}

impl Runner {
    /// Playback of `voice` comes to its trigger `index` at `at`; `told` is how far it has told them with that.
    pub(super) fn trigger_ahead(
        &mut self,
        voice: VoiceId,
        index: usize,
        told: TriggerCursor,
        at: Begin,
        now: Instant,
    ) {
        let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) else { return };
        // On its way out to a stop it starts nothing: what is told then does not count, should it play on.
        if a.stopping {
            return;
        }
        a.triggers_told = Some(told);
        let Some(trigger) = a.triggers.get(index).map(|trigger| trigger.id) else { return };
        let (cue, go) = (a.cue, a.go);
        // Cues that start each other in a circle without time between them would go on forever.
        let at_once = at.at.saturating_duration_since(a.begins) < CATCH_UP;
        let depth = if at_once { a.depth + 1 } else { 0 };
        let Some(starts) = self.started_by(cue, trigger) else { return };
        if depth >= GOTO_DEPTH {
            if let Some(cue) = self.show.cue(cue).map(CueName::of) {
                self.notices.push(Notice::StartLoop { cue });
            }
            return;
        }
        let begin = Begin { at: caught_up_to(at.at, now), ..at };
        if begin.at > now && self.goes_on_by(starts) {
            let timer = Timer { depth, ..Timer::new(begin.at, starts, TimerKind::Trigger, cue, go) };
            self.timers.push(timer);
            return;
        }
        let outer = std::mem::replace(&mut self.goto_depth, depth);
        self.begin = self.forward.is_none().then_some(begin);
        self.trigger(starts, begin.at, true, go);
        self.begin = None;
        self.goto_depth = outer;
    }

    /// The cue that trigger `id` of `cue` starts now.
    fn started_by(&self, cue: CueId, id: TriggerId) -> Option<CueId> {
        let trigger =
            self.show.cue(cue)?.triggers().map(|(_, trigger)| trigger).find(|trigger| trigger.id == id)?;
        self.show.started_by(trigger).filter(|cue| !cue.disarmed).map(|cue| cue.id)
    }

    /// Whether a trigger of `id` does something to what runs of it (its second trigger, or a resume) in place of
    /// starting it from the top.
    fn goes_on_by(&self, id: CueId) -> bool {
        if self.loaded.is_some_and(|(_, cue)| cue == id) {
            return true;
        }
        let ids = self.with_descendants(id);
        let restarts = self.show.cue(id).is_some_and(|cue| cue.second_trigger == SecondTrigger::Restart);
        let resumes = || self.is_paused(Some(&ids)) && !self.is_playing(Some(&ids));
        self.is_running_tree(id) && !self.is_fading_out(id) && (!restarts || resumes())
    }

    /// Whether what `cue` does has to wait for the moment a trigger starts it at: everything but sounds, which wait by
    /// themselves, and what starts other cues.
    pub(super) fn waits_for_begin(&self, cue: &Cue) -> bool {
        self.begin.is_some_and(|begin| begin.at > self.now)
            && match &cue.kind {
                CueKind::Sound(_) | CueKind::Live(_) | CueKind::Playlist(_) | CueKind::Group(_) => false,
                CueKind::StartStop(control) => control.action != StartStopAction::Start,
                CueKind::GoTo(goto) => !goto.start,
                _ => true,
            }
    }

    /// Stops a voice whose cue is started again: at once, or where the new one waits for its moment only then, so there
    /// is no hole between the two.
    pub(super) fn stop_for_next(&mut self, voice: VoiceId) {
        match self.begin.filter(|begin| begin.at > self.now) {
            Some(begin) => self.late_stops.push((begin.at, voice)),
            None => self.send(|e| e.stop(voice)),
        }
    }

    /// Stops the voices whose successors begin now.
    pub(super) fn send_late_stops(&mut self, now: Instant) {
        while let Some(i) = self.late_stops.iter().position(|(at, _)| *at <= now) {
            let (_, voice) = self.late_stops.swap_remove(i);
            self.send(|e| e.stop(voice));
        }
    }

    /// When the engine comes to its frame `frame`, if `given_out` were given out at `then`.
    pub(super) fn instant_of(&self, frame: u64, given_out: u64, then: Instant) -> Instant {
        let rate = f64::from(self.engine.config().sample_rate);
        let time = |frames: u64| Duration::from_secs_f64(frames as f64 / rate).min(CATCH_UP * 10);
        match frame.checked_sub(given_out) {
            Some(ahead) => then + time(ahead),
            None => then.checked_sub(time(given_out - frame)).unwrap_or(then),
        }
    }
}
