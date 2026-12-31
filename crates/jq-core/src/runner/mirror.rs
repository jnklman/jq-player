//! Telling another runner what was done here, and doing what another one tells ([`crate::mirror`]).

use std::collections::hash_map::Entry;
use std::time::{Duration, Instant};

use jq_engine::VoiceId;
use jq_show::{Cue, CueId, ExitLoop, LoopLevel, StopwatchAction};

use super::action::{Action, Control, EffectTo};
use super::active::{Active, TimerKind};
use super::undo::Oops;
use super::{Runner, frames_of};
use crate::mirror::{
    Call, Choice, Did, GoWay, LateExit, Left, Missed, Place, Playhead, Skipped, Started, Told, VoiceName,
};
use crate::order::Order;
use crate::runner::state::carried_on;

/// How long an exit from a loop waits for the voice to come to where the other one was.
const EXIT_WAIT: Duration = Duration::from_millis(150);
/// Items or cues inside a cue that are ended one after the other at most ([`Runner::end_as_there`]).
const MAX_ENDS: usize = 64;

/// Orders are kept for so many starts of a playlist to come: the other computer is only ever a little ahead.
const STARTS_AHEAD: u64 = 64;

/// What a command may change besides what runs.
struct Before {
    playhead: Playhead,
    page: Option<jq_show::PageId>,
    go: u64,
}

impl Runner {
    /// Tells all it does from now on ([`Runner::take_told`] has to be called regularly), with times counted from
    /// `since`; `None`: no more. It begins with the playing orders of the playlists there are.
    pub fn set_telling(&mut self, since: Option<Instant>) {
        let began = self.mirror.telling.is_none() && since.is_some();
        self.mirror.telling = since;
        self.mirror.at = Duration::ZERO;
        if since.is_none() {
            self.mirror.told.clear();
        }
        if began {
            let begun = self.mirror.begun.iter().map(|(cue, start)| (*cue, *start)).collect();
            self.push_told(Did::Begun(begun), None, Vec::new(), None, self.now);
            self.orders.values_mut().chain(self.drawn.values_mut()).for_each(Order::tell_all);
            self.tell_orders(self.now);
        }
    }

    pub fn is_telling(&self) -> bool {
        self.mirror.telling.is_some()
    }

    /// What was done since the last call, in order.
    pub fn take_told(&mut self) -> Vec<Told> {
        std::mem::take(&mut self.mirror.told)
    }

    /// The number of the last [`Told`] that this runner gave or obeyed.
    pub fn told_number(&self) -> u64 {
        self.mirror.number
    }

    #[cfg(test)]
    pub(crate) fn orders_kept(&self) -> usize {
        self.mirror.orders.len()
    }

    fn push_told(
        &mut self,
        did: Did,
        go: Option<u64>,
        choices: Vec<Choice>,
        playhead: Option<Playhead>,
        now: Instant,
    ) {
        let Some(since) = self.mirror.telling else { return };
        self.mirror.number += 1;
        // (A fast-forward goes through what is past.)
        self.mirror.at = self.mirror.at.max(now.saturating_duration_since(since));
        let (number, at) = (self.mirror.number, self.mirror.at);
        self.mirror.told.push(Told { number, at, did, go, choices, playhead });
    }

    /// Tells what was drawn since it was last asked.
    pub(super) fn tell_orders(&mut self, now: Instant) {
        if self.mirror.telling.is_none() {
            return;
        }
        let mut drawn = Vec::new();
        let begun = &self.mirror.begun;
        let running = self.orders.iter_mut().map(|(cue, order)| (*cue, 0, order));
        for (cue, ahead, order) in running.chain(self.drawn.iter_mut().map(|(cue, order)| (*cue, 1, order))) {
            let start = begun.get(&cue).copied().unwrap_or_default() + ahead;
            for (from, files) in order.take_untold() {
                let (count, per_pass) = (order.count(), order.is_per_pass());
                drawn.push(Did::Drawn { cue, start, count, per_pass, from, files });
            }
        }
        for did in drawn {
            self.push_told(did, None, Vec::new(), None, now);
        }
    }

    fn playhead_now(&self) -> Playhead {
        Playhead { cue: self.playhead_cue(), repeat_done: self.repeat_done, go: self.last_list_go }
    }

    /// Does `action`, and tells it if somebody listens.
    pub fn handle(&mut self, action: Action, now: Instant) {
        if self.mirror.telling.is_none() {
            return self.act(action, now);
        }
        let did = self.resolve_action(action, now);
        self.tell(did, now, |r| r.act(action, now));
    }

    /// Applies a remote control's value to a cue, a stopwatch or a bus, and tells it if somebody listens. What is done
    /// to busses the engine is told by the next [`Runner::tick`], or before anything else is done, so of many moves in a
    /// row it only gets the last.
    pub fn control(&mut self, control: Control, now: Instant) {
        if self.mirror.telling.is_none() {
            return self.apply(control, now);
        }
        let did = self.resolve_control(&control);
        self.tell(did, now, |r| r.apply(control, now));
    }

    /// Does a command and tells what came of it; `did`: as what, `None` if it has no effect or is not for others.
    fn tell(&mut self, did: Option<Did>, now: Instant, command: impl FnOnce(&mut Self)) {
        let before = Before { playhead: self.playhead_now(), page: self.page(), go: self.last_go_id };
        self.mirror.call = did.is_some().then(|| Call::Tells { choices: Vec::new(), loaded: None });
        command(self);
        // First: the command may start with them.
        self.tell_orders(now);
        let Some(Call::Tells { choices, loaded }) = self.mirror.call.take() else { return };
        let playhead = Some(self.playhead_now()).filter(|playhead| *playhead != before.playhead);
        let did = did.and_then(|did| self.settle_told(did, &choices, loaded, &before, playhead.is_some()));
        if let Some(did) = did {
            let go = Some(self.last_go_id).filter(|go| *go != before.go);
            self.push_told(did, go, choices, playhead, now);
        }
    }

    /// What is told of a command now that it is done; `None` if nothing came of it.
    fn settle_told(
        &self,
        did: Did,
        choices: &[Choice],
        loaded: Option<bool>,
        before: &Before,
        moved: bool,
    ) -> Option<Did> {
        match did {
            Did::Go { cue, repeat_done } => {
                let went = choices.iter().any(|choice| matches!(choice, Choice::Went(_)));
                // (Refused; or on a disarmed cue, which only takes the playhead.)
                if went { Some(Did::Go { cue, repeat_done }) } else { moved.then_some(Did::Playhead) }
            }
            Did::Playhead => moved.then_some(did),
            Did::Load { .. } => match loaded? {
                true => Some(did),
                false => Some(Did::Unload),
            },
            Did::Act(Action::OpenPage(_)) => {
                let page = self.page().filter(|page| Some(*page) != before.page)?;
                Some(Did::Act(Action::OpenPage(page)))
            }
            Did::Act(Action::StartCue(cue)) => {
                let only_noticed = self.show.cue(cue).is_none_or(|cue| cue.disarmed)
                    && !choices.iter().any(|choice| {
                        matches!(choice, Choice::Started(of, started) if *of == cue && *started != Started::Anew)
                    });
                (!only_noticed).then_some(did)
            }
            Did::Jump => {
                let jumps = |choice: &Choice| matches!(choice, Choice::Jump(places) if !places.is_empty());
                choices.iter().any(jumps).then_some(did)
            }
            Did::Act(Action::NextItem(_)) => {
                choices.iter().any(|choice| matches!(choice, Choice::Skipped(..))).then_some(did)
            }
            Did::Act(Action::ExitLoopCue(_)) => {
                let leaves = |choice: &Choice| matches!(choice, Choice::Left(left) if !left.is_empty());
                choices.iter().any(leaves).then_some(did)
            }
            _ => Some(did),
        }
    }

    /// What `action` is to others, before it is done: `None` if it has no effect. A new action has to be decided here:
    /// whatever of it depends on the moment, the settings or the playhead is resolved, or noted as a [`Choice`] where it is
    /// done.
    fn resolve_action(&self, action: Action, now: Instant) -> Option<Did> {
        let whole = |id: CueId| self.with_descendants(id);
        let same = |tells: bool| tells.then_some(Did::Act(action));
        match action {
            Action::Go if self.go_resets() => {
                (!self.is_go_too_soon(now)).then_some(Did::Act(Action::ResetShow))
            }
            Action::Go => self.playhead_cue().map(|cue| Did::Go { cue, repeat_done: self.repeat_done }),
            // (The playhead passes a scene marker.)
            Action::GoCue(id) => {
                let index = self.show.index_of(id)?;
                let passes_on = !self.show.cues[index].disarmed;
                let index = if passes_on { self.show.playable_from(index) } else { Some(index) };
                index.map_or(Some(Did::Playhead), |index| {
                    Some(Did::Go { cue: self.show.cues[index].id, repeat_done: 0 })
                })
            }
            // Always, also with nothing running: it is then where nothing should run either.
            Action::StopAll | Action::ResetShow => same(true),
            Action::FadeAll => Some(Did::Control(Control::FadeAll { time: self.settings.fade_all })),
            Action::Panic => Some(Did::Panic { secs: self.panic_fade(now) }),
            Action::Oops => {
                let Oops::TakesBack(go, cue) = self.oops(now)? else { return None };
                Some(Did::Oops { go, cue, secs: self.oops_fade(go, now) })
            }
            Action::FadeBoard => self.fading(self.fading_board()),
            Action::StopBoard => self.stopping(self.show.board_cues().map(|cue| cue.id).collect()),
            Action::StopCue(id) => self.stopping(vec![id]),
            Action::FadeCue(id) => self.fading(vec![id]),
            Action::OpenPage(_) | Action::PageNext | Action::PagePrev => {
                Some(Did::Act(Action::OpenPage(self.page()?)))
            }
            Action::PlayheadNext
            | Action::PlayheadPrev
            | Action::SceneNext
            | Action::ScenePrev
            | Action::PlayheadToRunning
            | Action::SetPlayhead(_) => Some(Did::Playhead),
            Action::LoadAt(cue, ms) => Some(Did::Load { cue, secs: ms as f64 / 1000.0, start: false }),
            Action::StartAt(cue, ms) => Some(Did::Load { cue, secs: ms as f64 / 1000.0, start: true }),
            Action::KeepCue(id) => {
                let ids = whole(id);
                let keeps = |a: &Active| ids.contains(&a.cue) && a.fade_left.is_some() && !a.continues;
                same(self.active.iter().chain(&self.tails).any(keeps))
            }
            Action::JumpBack(_) | Action::JumpForward(_) | Action::JumpEnd(_) => Some(Did::Jump),
            Action::StartCue(_) | Action::NextItem(_) | Action::ExitLoopCue(_) => same(true),
            Action::RestartCue(id) => same(self.show.cue(id).is_some()),
            // What a cue plays for the operator alone is no part of the show.
            Action::Preview(_) | Action::StopPreview => None,
            Action::PauseCue(id) => self.pausing(Some(id), true),
            Action::ResumeCue(id) => self.pausing(Some(id), false),
            Action::TogglePauseCue(id) => self.pausing(Some(id), self.toggle_pauses(Some(&whole(id)))),
            Action::PauseAll => self.pausing(None, true),
            Action::ResumeAll => self.pausing(None, false),
            Action::TogglePauseAll => self.pausing(None, self.toggle_pauses(None)),
            Action::ReleaseCue(id) => {
                let acts = |cue: &Cue| cue.second_trigger != jq_show::SecondTrigger::Ignore;
                let runs = self.releases.contains(&id) && self.is_running_tree(id);
                same(runs && self.show.cue(id).is_some_and(acts))
            }
            Action::CancelFollow(id) => {
                let ids = whole(id);
                let waits = |a: &Active| a.follow.is_some() || a.near_end.is_some() || !a.on_exit.is_empty();
                same(
                    self.timers.iter().any(|t| t.kind == TimerKind::Follow && ids.contains(&t.owner))
                        || self.group_follows.iter().any(|f| ids.contains(&f.group))
                        || self.active.iter().any(|a| ids.contains(&a.cue) && waits(a)),
                )
            }
            Action::VolumeUp(_)
            | Action::VolumeDown(_)
            | Action::PanLeft(_)
            | Action::PanRight(_)
            | Action::RateUp(_)
            | Action::RateDown(_) => self.resolve_control(&self.step_of(action)?),
        }
    }

    /// [`Runner::resolve_action`] for a control.
    fn resolve_control(&self, control: &Control) -> Option<Did> {
        let same = |tells: bool| tells.then(|| Did::Control(control.clone()));
        let voice = |cue: CueId, which: &dyn Fn(&Active) -> bool| {
            let ids = self.with_descendants(cue);
            self.active.iter().chain(&self.tails).any(|a| ids.contains(&a.cue) && which(a))
        };
        match control {
            Control::FadeAll { time } => Some(Did::Control(Control::FadeAll { time: time.max(0.0) })),
            &Control::LoadAt { cue, secs } => {
                Some(Did::Load { cue: cue.or_else(|| self.playhead_cue())?, secs, start: false })
            }
            &Control::StartAt { cue, secs } => {
                Some(Did::Load { cue: cue.or_else(|| self.playhead_cue())?, secs, start: true })
            }
            &Control::FadeCue { cue, time } => match self.fading(vec![cue])? {
                Did::Fade { cues, .. } => Some(Did::Fade { cues, secs: time.max(0.0) }),
                other => Some(other),
            },
            Control::Volume { cue, .. } | Control::Reset { cue, .. } => same(voice(*cue, &|a| !a.stopping)),
            Control::Pan { cue, .. } => same(voice(*cue, &|_| true)),
            Control::Rate { cue, rate, transpose, .. } => {
                let sets = rate.is_some() || transpose.is_some();
                same(sets && voice(*cue, &|a| a.plays_file() && !a.rings))
            }
            Control::Position { .. } => Some(Did::Jump),
            Control::Stopwatch { watch, action } => {
                self.show.stopwatch(watch)?;
                let is = self.stopwatches.get(watch).copied().unwrap_or_default();
                same(match action {
                    StopwatchAction::Start => is.since.is_none(),
                    StopwatchAction::Stop => is.since.is_some(),
                    StopwatchAction::Reset => is.since.is_some() || !is.total.is_zero(),
                    StopwatchAction::Restart => true,
                })
            }
            Control::BusLevel { bus, db, relative, .. } => {
                same(self.show.bus(bus).is_some() && super::busses::is_level(*db, *relative))
            }
            Control::BusMute { bus, muted } => {
                self.show.bus(bus)?;
                let is = self.faders.get(bus).muted;
                let muted = muted.unwrap_or(!is);
                (muted != is).then(|| Did::Control(Control::BusMute { bus: bus.clone(), muted: Some(muted) }))
            }
            Control::BusEffectOff { bus: id, effect, off } => {
                let effect = self.faders.effect_of(self.show.bus(id)?, *effect)?;
                Some(Did::BusEffectOff {
                    bus: id.clone(),
                    effect: effect.id,
                    added: self.faders.effects(id).and_then(|live| live.added(effect.id)),
                    off: off.unwrap_or_else(|| !self.faders.is_effect_off(id, &effect)),
                })
            }
            &Control::CueEffect { cue, effect, to, fade } => {
                let to = match to {
                    EffectTo::On(None) => EffectTo::On(Some(!self.is_effect_on(&self.cue_hit(cue), effect))),
                    to => to,
                };
                let has = |a: &Active| !a.is_cut_off() && a.live_effects.find(&a.chain, effect).is_some();
                voice(cue, &has).then_some(Did::Control(Control::CueEffect { cue, effect, to, fade }))
            }
            Control::BusEffect { bus: id, effect, to, fade } => {
                let (bus, live) = (self.show.bus(id)?, self.faders.effects(id));
                let own = match live {
                    Some(live) => live.find(&bus.effects, *effect),
                    None => effect.find(&bus.effects).cloned(),
                }?;
                let to = match *to {
                    EffectTo::On(None) => EffectTo::On(Some(self.faders.is_effect_off(id, &own))),
                    to => to,
                };
                let (bus, effect, fade) = (id.clone(), *effect, *fade);
                Some(Did::Control(Control::BusEffect { bus, effect, to, fade }))
            }
            Control::BusReset { bus } => same(bus.as_ref().is_none_or(|bus| self.show.bus(bus).is_some())),
        }
    }

    /// Those of `cues` that a stop still ends.
    fn stopping(&self, mut cues: Vec<CueId>) -> Option<Did> {
        cues.retain(|cue| {
            let ids = self.with_descendants(*cue);
            let sounds = |a: &Active| ids.contains(&a.cue) && !a.is_cut_off();
            self.active.iter().chain(&self.tails).any(sounds)
                || self.is_pending(&ids)
                || self.ends_a_group(&ids)
        });
        (!cues.is_empty()).then_some(Did::Stop { cues })
    }

    /// Those of `cues` that a fade-out over the time of FADE ALL still ends.
    fn fading(&self, mut cues: Vec<CueId>) -> Option<Did> {
        cues.retain(|cue| {
            let ids = self.with_descendants(*cue);
            let sounds = |a: &Active| ids.contains(&a.cue) && (!a.stopping || a.continues);
            self.active.iter().chain(&self.tails).any(sounds)
                || self.is_pending(&ids)
                || self.ends_a_group(&ids)
        });
        (!cues.is_empty()).then_some(Did::Fade { cues, secs: self.settings.fade_all })
    }

    /// The cues `ids` are on their way out, but a group around them is still to go on to its next cue: a stop of what is
    /// left of it calls that off (see [`Runner::end_group_chains`]).
    fn ends_a_group(&self, ids: &[CueId]) -> bool {
        let follows = self.timers.iter().filter(|t| t.kind == TimerKind::Follow).map(|t| t.owner);
        let mut going = self.group_follows.iter().map(|f| f.group).chain(follows);
        self.active.iter().any(|a| ids.contains(&a.cue))
            && going.any(|group| {
                let inside = self.show.cue(group).map(Cue::descendants).unwrap_or_default();
                ids.iter().any(|id| inside.contains(id))
            })
    }

    /// Something of the cues `ids` waits, is to follow or moves something.
    fn is_pending(&self, ids: &[CueId]) -> bool {
        self.timers.iter().any(|t| ids.contains(&t.cue) || ids.contains(&t.owner))
            || self.fading.iter().any(|f| ids.contains(&f.cue))
            || self.group_follows.iter().any(|f| ids.contains(&f.group))
            || ids.iter().any(|id| self.repairs.awaits(*id))
    }

    /// A pause (or its end) of a cue, or of all, if anything changes by it.
    fn pausing(&self, cue: Option<CueId>, pause: bool) -> Option<Did> {
        let ids = cue.map(|cue| self.with_descendants(cue));
        let hit = |id: CueId| ids.as_ref().is_none_or(|ids| ids.contains(&id));
        let changes =
            self.active.iter().chain(&self.tails).any(|a| hit(a.cue) && a.paused_at.is_some() != pause)
                || self.timers.iter().any(|t| hit(t.owner) && t.paused.is_some() != pause)
                || self.fading.iter().any(|f| hit(f.cue) && f.paused_at.is_some() != pause)
                || self.repairs.turns(hit, pause);
        let action = match (cue, pause) {
            (Some(cue), true) => Action::PauseCue(cue),
            (Some(cue), false) => Action::ResumeCue(cue),
            (None, true) => Action::PauseAll,
            (None, false) => Action::ResumeAll,
        };
        changes.then_some(Did::Act(action))
    }

    /// Does what the runner on the other computer has done, just so: without the GO lockout, and wherever it matters what
    /// runs, the way it went there. An error says that not all could be done here; of what no runner
    /// could have told (`Told::is_sane`) nothing is done, nor does it count as obeyed. Before a load at a time
    /// ([`Told::needs_lengths`]) the files' lengths have to be known ([`Runner::set_file_lengths`]).
    pub fn obey(&mut self, told: &Told, now: Instant) -> Result<(), Missed> {
        self.now = now;
        if !told.is_sane() {
            return Err(Missed::Gone);
        }
        self.mirror.number = told.number;
        self.mirror.call = Some(Call::Obeys { choices: told.choices.clone(), go: told.go, missed: None });
        self.do_told(&told.did, now);
        if let Some(playhead) = told.playhead {
            self.take_playhead(playhead);
        }
        let Some(Call::Obeys { choices, missed, .. }) = self.mirror.call.take() else { return Ok(()) };
        let left = choices.iter().any(|choice| match choice {
            Choice::Jump(places) => !places.is_empty(),
            Choice::Left(left) => !left.is_empty(),
            _ => true,
        });
        missed.or(left.then_some(Missed::NotRunning)).map_or(Ok(()), Err)
    }

    fn do_told(&mut self, did: &Did, now: Instant) {
        // (One taken out of the show may still play.)
        let known = |r: &Self, cue: &CueId| {
            r.show.cue(*cue).is_some() || r.active.iter().chain(&r.tails).any(|a| a.cue == *cue)
        };
        match did {
            Did::Go { cue, repeat_done } => {
                self.flush_busses();
                let Some(index) = self.show.index_of(*cue) else { return self.mirror.miss(Missed::Gone) };
                (self.playhead, self.repeat_done) = (Some(index), *repeat_done);
                self.take_go(index, now);
            }
            Did::Act(action) => {
                let of = match action {
                    Action::StartCue(cue)
                    | Action::RestartCue(cue)
                    | Action::ReleaseCue(cue)
                    | Action::NextItem(cue)
                    | Action::ExitLoopCue(cue)
                    | Action::PauseCue(cue)
                    | Action::ResumeCue(cue)
                    | Action::KeepCue(cue)
                    | Action::CancelFollow(cue) => Some(cue),
                    _ => None,
                };
                if of.is_some_and(|cue| !known(self, cue)) {
                    return self.mirror.miss(Missed::Gone);
                }
                if let Some(cue) = of
                    && !matches!(action, Action::StartCue(_) | Action::RestartCue(_))
                {
                    self.miss_unless_running(*cue);
                }
                self.act(*action, now);
            }
            Did::Control(control) => {
                let there = match control {
                    Control::Volume { cue, .. }
                    | Control::Pan { cue, .. }
                    | Control::Rate { cue, .. }
                    | Control::Reset { cue, .. }
                    | Control::CueEffect { cue, .. } => known(self, cue),
                    Control::BusLevel { bus, .. }
                    | Control::BusMute { bus, .. }
                    | Control::BusEffect { bus, .. }
                    | Control::BusReset { bus: Some(bus) } => self.show.bus(bus).is_some(),
                    Control::Stopwatch { watch, .. } => self.show.stopwatch(watch).is_some(),
                    _ => true,
                };
                if !there {
                    return self.mirror.miss(Missed::Gone);
                }
                if let Control::Volume { cue, .. }
                | Control::Pan { cue, .. }
                | Control::Rate { cue, .. }
                | Control::Reset { cue, .. }
                | Control::CueEffect { cue, .. } = control
                {
                    self.miss_unless_running(*cue);
                }
                self.apply(control.clone(), now);
            }
            Did::Load { cue, secs, start } => {
                self.flush_busses();
                if !self.load_at(*cue, *secs, *start, now) {
                    let gone = self.show.index_of(*cue).is_none();
                    self.mirror.miss(if gone { Missed::Gone } else { Missed::NotRunning });
                }
            }
            Did::Unload => self.drop_load(),
            Did::Panic { secs } => {
                self.flush_busses();
                self.panic(*secs, now);
            }
            Did::Oops { go, cue, secs } => {
                self.flush_busses();
                self.take_back(*go, *cue, *secs, now);
            }
            Did::Stop { cues } => {
                self.flush_busses();
                cues.iter().for_each(|cue| self.miss_unless_running(*cue));
                self.stop_hit(&self.cues_hit(cues.clone()), None);
            }
            Did::Fade { cues, secs } => {
                self.flush_busses();
                cues.iter().for_each(|cue| self.miss_unless_running(*cue));
                cues.iter().for_each(|cue| self.fade_cue(*cue, Some(*secs), now));
            }
            Did::Jump => {
                let places = self.mirror.jump().unwrap_or_default();
                let crossfade = self.engine.frames(super::targets::JUMP_CROSSFADE);
                self.jump_as_told(&places, now, crossfade);
            }
            Did::Playhead => {}
            Did::BusEffectOff { bus: id, effect, added, off } => {
                let own = self.show.bus(id).and_then(|bus| match added {
                    Some(name) => self.faders.effects(id)?.find(&bus.effects, *name),
                    None => self.faders.effect_of(bus, *effect),
                });
                match own {
                    Some(own) => self.faders.switch_effect(id, &own, Some(*off), now),
                    None => self.mirror.miss(Missed::Gone),
                }
            }
            Did::Saved { bus, effect: None } => self.follow_saved_level(bus),
            Did::Saved { bus, effect: Some(effect) } => self.follow_saved_effect(bus, *effect),
            Did::Drawn { cue, start, count, per_pass, from, files } => {
                let order = || Order::told(*count, *per_pass);
                let begun = self.mirror.begun.get(cue).copied().unwrap_or_default();
                if *start == begun {
                    // It plays already, by an order of its own if this one comes late.
                    let before = self.file_playing_in_order(*cue);
                    if let Some(running) = self.orders.get_mut(cue) {
                        if !running.is_like(&order()) {
                            *running = order();
                        }
                        running.take(*from, files);
                        if before.is_some() && self.file_playing_in_order(*cue) != before {
                            self.play_as_ordered(*cue, now);
                        }
                        self.arm();
                    }
                } else if (begun + 1..=begun + STARTS_AHEAD).contains(start) && self.show.cue(*cue).is_some()
                {
                    let order = match self.mirror.orders.entry((*cue, *start)) {
                        Entry::Occupied(told) if *from > 0 => told.into_mut(),
                        entry => entry.insert_entry(order()).into_mut(),
                    };
                    order.take(*from, files);
                    if *start == begun + 1 {
                        self.drawn.remove(cue);
                        self.arm();
                    }
                }
            }
            Did::Begun(begun) => {
                self.mirror.begun = begun.iter().copied().collect();
                self.mirror.orders.clear();
                self.drawn.clear();
            }
        }
    }

    /// Nothing of `cue` is here for the command: it may still be about to start, and would then miss it.
    fn miss_unless_running(&mut self, cue: CueId) {
        let ids = self.with_descendants(cue);
        let sounds = self.active.iter().chain(&self.tails).any(|a| ids.contains(&a.cue));
        if !sounds && !self.is_pending(&ids) {
            self.mirror.miss(Missed::NotRunning);
        }
    }

    pub(super) fn take_playhead(&mut self, told: Playhead) {
        let index = told.cue.and_then(|cue| self.show.index_of(cue));
        if index.is_none() && told.cue.is_some() {
            return self.mirror.miss(Missed::Gone);
        }
        (self.repeat_done, self.last_list_go) = (told.repeat_done, told.go);
        if self.playhead != index {
            self.playhead = index;
            self.arm();
        }
    }

    /// The cue `id` has ended where the command comes from, by itself, and is about to here: ends it, so that what
    /// follows it starts as it has there.
    pub(super) fn end_as_there(&mut self, id: CueId, now: Instant) {
        // None of the command's own.
        let call = self.mirror.call.take();
        let ids = self.with_descendants(id);
        for _ in 0..MAX_ENDS {
            let Some(i) = self.active.iter().position(|a| ids.contains(&a.cue) && !a.stopping) else { break };
            let voice = self.active[i].voice;
            self.end_source(i, false, now);
            self.send(|e| e.stop(voice));
        }
        // What moves something gets there; what follows it waits by a timer.
        self.fading.retain(|f| !ids.contains(&f.cue));
        let (over, kept): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.group_follows).into_iter().partition(|f| ids.contains(&f.group));
        self.group_follows = kept;
        // What is to follow one of them outside is not theirs to lose.
        let (outside, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.timers)
            .into_iter()
            .partition(|t| t.kind == TimerKind::Follow && ids.contains(&t.owner) && !ids.contains(&t.cue));
        self.timers = kept;
        self.remove_now(&ids);
        self.timers.extend(outside);
        for f in over.into_iter().filter(|f| !ids.contains(&f.next.cue)) {
            self.start_next(f.group, f.next, now, now, f.go);
        }
        self.mirror.call = call;
    }

    /// The voice by its name, but for one on its way out that another takes the place of.
    fn voice_named(&self, name: VoiceName) -> Option<&Active> {
        self.active.iter().find(|a| a.name() == name)
    }

    /// Where voice `a` is by now: the loop and pass, and seconds in cue time.
    pub(super) fn pass_of(&self, a: &Active, now: Instant) -> (Option<(usize, u32)>, f64) {
        let rate = f64::from(self.engine.config().sample_rate);
        let pass = a.pass.map(|pass| (pass.index, pass.pass));
        let pass = pass.or((!a.vamps && !a.loops.is_empty()).then_some((0, 1)));
        let per_sec = if a.paused_at.is_none() { rate * f64::from(a.rate_now).max(0.01) } else { 0.0 };
        let on = carried_on(a.frame_at, now) * per_sec;
        let holds = if a.vamps || a.open_loops > 0 {
            pass.is_some_and(|(index, _)| index >= a.exits)
        } else {
            a.counted_left()
        };
        let region = pass.and_then(|(index, _)| a.loops.get(index)).filter(|_| holds);
        let (Some((index, number)), Some(region)) = (pass, region) else {
            return (pass, (a.frame as f64 + on) / rate);
        };
        let (start, end) = (region.start as f64, region.end.min(a.end_frame) as f64);
        let next = |over: f64| (Some((index, number + 1)), (start + over).min(end) / rate);
        match a.gap {
            Some(left) if on >= left as f64 => next(on - left as f64),
            Some(_) => (pass, end / rate),
            None if a.frame as f64 + on >= end && region.gap() == 0 => next(a.frame as f64 + on - end),
            None => (pass, (a.frame as f64 + on).min(end) / rate),
        }
    }

    /// Voice `a` has still to come to where another one was when it was told to leave.
    fn is_behind(&self, a: &Active, left: &Left, now: Instant) -> bool {
        let (pass, at) = self.pass_of(a, now);
        let end = |(index, _): (usize, u32)| {
            let rate = f64::from(self.engine.config().sample_rate);
            a.loops.get(index).map_or(0.0, |region| region.end as f64 / rate)
        };
        match (pass, left.pass) {
            (Some(is), Some(was)) if is != was => is < was,
            (None, Some(was)) => at < end(was) && (was.1 > 1 || at < left.secs),
            (Some(is), None) => left.secs >= end(is),
            _ => at < left.secs,
        }
    }

    /// What one exit made leave loops there: those voices here, each once it is as far (at most [`EXIT_WAIT`] later).
    pub(super) fn exit_as_told(&mut self, told: Vec<Left>, exit: ExitLoop) -> Vec<VoiceId> {
        let now = self.clock();
        let mut voices = Vec::new();
        for left in told {
            let Some(a) = self.voice_named(left.voice) else {
                self.mirror.miss(Missed::NotRunning);
                continue;
            };
            let voice = a.voice;
            if a.exits >= left.exits && !(left.cut_short && a.counted_left()) {
                continue;
            }
            voices.push(voice);
            if a.paused_at.is_none() && self.is_behind(a, &left, now) {
                self.mirror.late_exits.push(LateExit { voice, exit, left, until: now + EXIT_WAIT });
            } else {
                self.leave_as_told(voice, &left, exit);
            }
        }
        voices
    }

    fn leave_as_told(&mut self, voice: VoiceId, left: &Left, exit: ExitLoop) {
        let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) else { return };
        let times = if left.cut_short {
            let leaves = a.counted_left();
            a.cut_short |= leaves;
            usize::from(leaves)
        } else {
            let to = left.exits.min(a.open_loops);
            let more = to.saturating_sub(a.exits);
            a.exits = a.exits.max(to);
            if exit.level == LoopLevel::All { more.min(1) } else { more }
        };
        for _ in 0..times {
            self.send_exit(voice, exit);
        }
    }

    /// The exits that waited for their voice to come to the place.
    pub(super) fn tend_late_exits(&mut self, now: Instant) {
        let waiting = std::mem::take(&mut self.mirror.late_exits);
        for late in waiting {
            let Some(a) = self.active.iter().find(|a| a.voice == late.voice) else { continue };
            if now < late.until && self.is_behind(a, &late.left, now) {
                self.mirror.late_exits.push(late);
            } else {
                self.leave_as_told(late.voice, &late.left, late.exit);
            }
        }
    }

    pub(super) fn jump_as_told(&mut self, places: &[Place], now: Instant, crossfade: u32) {
        let rate = f64::from(self.engine.config().sample_rate);
        // What was to leave a loop before the jump does so first: a jump back makes loops hold again.
        let jumps: Vec<VoiceId> =
            places.iter().filter_map(|place| self.voice_named(place.voice)).map(|a| a.voice).collect();
        let (due, waiting): (Vec<_>, _) = std::mem::take(&mut self.mirror.late_exits)
            .into_iter()
            .partition(|late| jumps.contains(&late.voice));
        self.mirror.late_exits = waiting;
        due.iter().for_each(|late| self.leave_as_told(late.voice, &late.left, late.exit));
        let mut seeks = Vec::new();
        for place in places {
            match self.voice_named(place.voice) {
                Some(a) => seeks.push((a.voice, frames_of(place.secs, rate), Some(*place))),
                None => self.mirror.miss(Missed::NotRunning),
            }
        }
        self.seek_voices(&seeks, now, crossfade);
    }

    /// Sends playlist `id` on as it was there; what it plays here may be one item behind. Returns whether the item it plays
    /// now is to end as usual.
    pub(super) fn skip_as_told(&mut self, id: CueId, skipped: Option<Skipped>, now: Instant) -> bool {
        let Some(skipped) = skipped else { return false };
        let (to, paused) = match skipped {
            Skipped::Ends(step) => (step, false),
            Skipped::Begins { step, paused } => (step, paused),
        };
        // (One that was taken out of the list is called by the step after it, which does not play yet.)
        let ends = matches!(skipped, Skipped::Ends(_));
        let plays =
            |a: &Active| a.name() == (id, Some(to)) && (ends || a.item.is_some_and(|item| !item.removed));
        if !self.active.iter().any(plays) {
            let waits = |t: &super::active::Timer| {
                t.cue == id && matches!(t.kind, TimerKind::Item { step, .. } if step <= to)
            };
            let before = self
                .active
                .iter()
                .position(|a| a.cue == id && a.continues && a.item.is_some_and(|item| item.next() <= to));
            let (carry, go) = if let Some(i) = self.timers.iter().position(waits) {
                let timer = self.timers.remove(i);
                let TimerKind::Item { carry, .. } = timer.kind else { return false };
                (carry, timer.go)
            } else if let Some(i) = before {
                let a = self.active.remove(i);
                self.send(|e| e.stop(a.voice));
                (a.carry(now), a.go)
            } else {
                self.mirror.miss(Missed::NotRunning);
                return false;
            };
            self.next_items_from(id, to, carry, go, paused.then_some(now), now);
        }
        ends
    }

    /// Lets go of every cue that was started by a press and waits for its release, as if all were let go of now: each
    /// does what it is set to do then. For when nobody can tell any more who holds what.
    pub fn release_held(&mut self, now: Instant) {
        for cue in std::mem::take(&mut self.held) {
            self.handle(Action::ReleaseCue(cue), now);
        }
    }

    /// The cues that sound only while something is held down.
    pub fn held_cues(&self) -> &[CueId] {
        &self.held
    }

    /// A GO on the list went this way.
    pub(super) fn note_go(&mut self, way: GoWay) {
        self.mirror.note(|| Choice::Went(way));
    }

    pub(super) fn saved_again(&mut self, bus: &str, effect: Option<jq_show::EffectId>) {
        let live = self.faders.get(bus).last.id != 0 || self.faders.effects(bus).is_some();
        if live {
            self.push_told(Did::Saved { bus: bus.to_owned(), effect }, None, Vec::new(), None, self.now);
        }
    }
}

impl Told {
    /// It is a load at a time, for which the lengths of the files have to be known.
    pub fn needs_lengths(&self) -> bool {
        matches!(self.did, Did::Load { .. })
    }
}

/// What tests compare that no state tells.
#[cfg(test)]
impl Runner {
    pub(crate) fn last_list_go(&self) -> Option<(u64, CueId)> {
        self.last_list_go
    }

    pub(crate) fn watch_secs(&self, watch: &str, now: Instant) -> f64 {
        self.stopwatches.get(watch).map_or(0.0, |is| is.elapsed(now).as_secs_f64())
    }

    /// How often each playlist has started.
    pub(crate) fn list_starts(&self) -> Vec<(CueId, u64)> {
        let mut begun: Vec<_> = self.mirror.begun.iter().map(|(cue, start)| (*cue, *start)).collect();
        begun.sort();
        begun
    }

    /// The order a running playlist plays in.
    pub(crate) fn order_of(&self, list: CueId) -> Option<Order> {
        let mut order = self.orders.get(&list).cloned()?;
        order.take_untold();
        Some(order)
    }
}
