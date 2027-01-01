//! Starting cues: the GO, chains and follows, and what each type of cue does when it fires.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{
    AudioBuffer, Curve, END_BLEND, Held, LoopRegion, PARAM_SMOOTHING, VoiceId, VoiceOut, VoiceParams,
    db_to_gain,
};
use jq_i18n::Detail;
use jq_show::{
    BusSend, Cue, CueId, CueKind, FadeCurve, FollowWhen, GoToCue, GroupMode, LiveCue, LoopLevel,
    OthersAction, OthersEffect, PositionTo, Repeat, SILENCE_DB, SecondTrigger, SoundCue, StartFade,
    StartStopAction,
};

use super::action::Action;
use super::active::{
    Active, Carry, ChainMove, Ended, Fading, GroupFollow, Kept, LiveVoice, Move, Next, OnExit, Seeks,
    SpeedSet, Timer, TimerKind, at_end, cancel_follow, near_end,
};
use super::standby::ready_at;
use super::state::{cue_busses, gap_busses};
use super::triggers::{engine_triggers, triggers_of};
use super::ways::{FadeIn, Ways};
use super::{ROOTS_KEPT, Runner, curve_from, frames_of, normalize_of, secs};
use crate::busses::LiveSend;
use crate::ducks::{Ducked, Reach};
use crate::inputs::{self, InputEngine};
use crate::mirror::{Choice, GoWay, Started};
use crate::notice::{CueName, Notice};
use crate::{effects, midi, osc, parts};

pub(super) const LOOP_CROSSFADE: Duration = Duration::from_millis(5);
/// Longest a streamed cue waits for the part it starts with before it plays
/// (silence where that part is missing).
pub(super) const START_WAIT: Duration = Duration::from_secs(2);

/// Longest crossfade of a position cue's jump.
const MAX_CROSSFADE: Duration = Duration::from_secs(10);

/// Go-to cues that start their target, one inside the other, before a
/// chain counts as an endless loop and is broken off.
pub(super) const GOTO_DEPTH: u32 = 16;

/// Where a start cue starts a sound cue instead of its start position, and
/// how it fades in there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct StartFrom {
    /// Seconds in cue time.
    pub(super) secs: f64,
    pub(super) fade: StartFade,
    /// Its own time for [`StartFade::Here`], not the cue's.
    pub(super) fade_in: Option<f64>,
}

impl StartFrom {
    /// Where start cue `c` starts its targets, if not at their start.
    fn of(c: &jq_show::StartStopCue) -> Option<Self> {
        c.from.map(|secs| Self { secs, fade: c.start_fade, fade_in: c.fade_in })
    }
}

impl Runner {
    /// Tells that `cue`, just started, reaches no channel of the device: its busses are routed to none that exists, or
    /// silent. Its own volume does not count, which may still be raised. Of several at once one is named. While a chain
    /// of cues is started this waits for its end: one of them may fade the bus in, or the cue's send to it. A send in a
    /// fade counts as heard: it is, or will be.
    pub(super) fn tell_unheard(&mut self, id: CueId) {
        if self.firing > 0 {
            return self.maybe_unheard.push(id);
        }
        let channels = self.engine.config().channels;
        let Some(cue) = self.show.cue(id).map(|cue| CueName::of(&self.show, cue)) else { return };
        let Some(a) = self.active.iter().rev().find(|a| a.cue == id) else { return };
        let fading = a.send_ways.iter().filter(|way| a.send_left(way.slot, self.now) > PARAM_SMOOTHING);
        let sends = fading.fold(a.sends, |sends, way| sends.with(way.slot, 1.0));
        if self.slots.reach(&sends, channels, self.now) {
            return;
        }
        let told = self.notices.iter_mut().find_map(|notice| match notice {
            Notice::NotHeard { others, .. } => Some(others),
            _ => None,
        });
        match told {
            Some(others) => *others += 1,
            None => self.notices.push(Notice::NotHeard { cue, others: 0 }),
        }
    }

    /// A new GO number, starting with cue `id` (`direct`: see [`Runner::roots`]).
    pub(super) fn new_go(&mut self, id: CueId, direct: bool) -> u64 {
        // (The same as where the command comes from.)
        self.last_go_id = self.mirror.go().unwrap_or(self.last_go_id + 1);
        if self.roots.len() == ROOTS_KEPT {
            self.roots.remove(0);
        }
        self.roots.push((self.last_go_id, id, direct));
        self.last_go_id
    }

    /// GO `go` was a direct start (see [`Runner::roots`]).
    fn is_direct_go(&self, go: u64) -> bool {
        self.roots.iter().any(|&(g, _, direct)| g == go && direct)
    }

    /// A GO or direct start of a cue that is already running.
    pub(super) fn second_trigger(&mut self, id: CueId, now: Instant, go: u64) {
        let Some(mode) = self.show.cue(id).map(|c| c.second_trigger) else { return };
        match mode {
            SecondTrigger::Ignore => {}
            SecondTrigger::Pause => self.act(Action::TogglePauseCue(id), now),
            SecondTrigger::Stop => self.act(Action::StopCue(id), now),
            SecondTrigger::FadeOut => self.fade_cue(id, None, now),
            SecondTrigger::Restart => {
                self.remove_now(&self.with_descendants(id));
                self.trigger(id, now, true, go);
            }
            SecondTrigger::ExitLoop { exit } => {
                self.exit_loops(&self.with_descendants(id), exit);
            }
            SecondTrigger::NextItem => self.skip_item(id, now),
        }
    }

    /// Something of cue `cue` started or ended at `at`: the groups it is in
    /// last that long at least.
    pub(super) fn note_in_groups(&mut self, cue: CueId, at: Instant) {
        let show = &self.show;
        for f in &mut self.group_follows {
            if at > f.last && show.cue(f.group).is_some_and(|g| g.descendants().contains(&cue)) {
                f.last = at;
            }
        }
    }

    /// A voice whose sound ended by itself (or never started) starts what still
    /// waits for it: its follow, and a near end or loop exit it never
    /// reported (it was jumped past), so the chain does not break.
    pub(super) fn follow_ended(&mut self, ended: &Ended, now: Instant) {
        if let Some(next) = ended.follow {
            self.start_next(ended.cue, next, now, now, ended.go);
        }
        if let Some((next, _)) = ended.near_end {
            self.trigger(next, now, false, ended.go);
        }
        for &e in &ended.on_exit {
            self.fire_on_exit(e, now);
        }
    }

    /// Cue `after` ended at `at`: starts its next one, or sets the timer for
    /// it if it waits some time longer (pausing the cue that ended holds it).
    pub(super) fn start_next(&mut self, after: CueId, next: Next, at: Instant, now: Instant, go: u64) {
        if next.wait.is_zero() {
            self.trigger(next.cue, at, false, go);
        } else {
            self.add_timer(now, Timer::new(at + next.wait, next.cue, TimerKind::Follow, after, go));
        }
    }

    /// Starts an exit-loop cue's next cue once one of its targets left the
    /// loop; the other targets no longer wait for it.
    pub(super) fn fire_on_exit(&mut self, e: OnExit, now: Instant) {
        for a in &mut self.active {
            a.on_exit.retain(|o| o.exit != e.exit || o.go != e.go);
        }
        self.trigger(e.next, now, false, e.go);
    }

    /// Whether a GO now would come too soon after the last one.
    pub(super) fn is_go_too_soon(&self, now: Instant) -> bool {
        let lockout = secs(self.settings.go_lockout);
        self.last_go.is_some_and(|last| now.saturating_duration_since(last) < lockout)
    }

    /// Whether a GO at the playhead resets the show: it is past the last cue, and the settings say so.
    pub(super) fn go_resets(&self) -> bool {
        self.settings.go_resets_at_end && self.playhead.is_none() && !self.show.cues.is_empty()
    }

    /// A GO now would come too soon after the last one: counts it as refused.
    pub(super) fn go_locked_out(&mut self, now: Instant) -> bool {
        let locked = self.is_go_too_soon(now);
        if locked {
            self.go_rejected = self.go_rejected.wrapping_add(1);
        }
        locked
    }

    pub(super) fn go(&mut self, now: Instant) {
        if self.go_locked_out(now) {
            return;
        }
        match self.playhead {
            Some(i) => self.take_go(i, now),
            None => (self.last_go, self.panic_until) = (Some(now), None),
        }
    }

    /// A GO on cue `i` of the list, where the playhead is.
    pub(super) fn take_go(&mut self, i: usize, now: Instant) {
        self.last_go = Some(now);
        // A panic after this GO fades again, also what it starts.
        self.panic_until = None;
        let told = self.mirror.went();
        let cue = &self.show.cues[i];
        let (id, passes, restarts) = (cue.id, cue.repeat, cue.second_trigger == SecondTrigger::Restart);
        // A GO that plays a load on is the GO an oops takes back.
        let load = self.loaded.filter(|&(go, cue)| cue == id && !self.go_plays(go));
        let repeat_done = self.repeat_done;
        if passes != Repeat::Off {
            // Only a GO that starts the cue anew is a pass; on the running
            // cue the others (fade, stop, pause, ignore) are its second
            // trigger, and the playhead stays. A cue fading out to a stop
            // starts anew.
            let resumes = told.is_none_or(|way| way == GoWay::Resumed);
            let before = self.moment();
            if resumes && self.resume_paused(id, now, told.is_some()) {
                self.note_go(GoWay::Resumed);
                let go = match load.filter(|_| self.loaded.is_none()) {
                    Some((go, _)) => go,
                    None => self.new_go(id, false),
                };
                self.last_list_go = Some((go, id));
                self.note_undo(go, before);
                self.keep_repeat(go, repeat_done);
                return;
            }
            let second = || !restarts && self.is_running_tree(id) && !self.is_fading_out(id);
            if told.map_or_else(second, |way| way == GoWay::Second) {
                self.note_go(GoWay::Second);
                let go = self.new_go(id, false);
                self.last_list_go = Some((go, id));
                self.start_chain(now, go, |r| {
                    r.second_trigger(id, now, go);
                    None
                });
                self.keep_repeat(go, repeat_done);
                return;
            }
            self.repeat_done += 1;
            let stays =
                passes == Repeat::Forever || matches!(passes, Repeat::Times(n) if self.repeat_done < n);
            if told.map_or(stays, |way| way == GoWay::Pass) {
                self.note_go(GoWay::Pass);
                let go = self.new_go(id, false);
                self.last_list_go = Some((go, id));
                self.trigger(id, now, true, go);
                self.keep_repeat(go, repeat_done);
                self.arm();
                return;
            }
        }
        self.note_go(GoWay::On);
        let go = self.new_go(id, false);
        self.last_list_go = Some((go, id));
        self.go_on(i, now, go, true);
        self.keep_repeat(go, repeat_done);
        if let Some((load, _)) = load.filter(|_| self.loaded.is_none()) {
            self.last_list_go = Some((load, id));
            if self.undo.go == go {
                self.undo.go = load;
            }
        }
    }

    /// An oops of the GO `go` brings the count of passes back to what it was before it.
    fn keep_repeat(&mut self, go: u64, repeat_done: u32) {
        if let Some(undo) = self.undo_of(go) {
            undo.repeat_done = repeat_done;
        }
    }

    /// Starts top-level cue `index` as GO `go` does, with the playhead set
    /// beforehand to the cue after the chain this starts (so a go-to cue in
    /// the chain can move it elsewhere).
    pub(super) fn go_on(&mut self, index: usize, now: Instant, go: u64, direct: bool) {
        let Some(index) = self.show.playable_from(index) else { return };
        // A chain runs on past scene markers, and past disarmed cues as they go on themselves.
        let mut last = index;
        while self.show.cues[last].follow.active
            && let Some(next) = (last + 1..self.show.cues.len()).find(|&i| !self.show.cues[i].is_scene())
        {
            last = next;
        }
        // Not `set_playhead`: arming from there now would drop the files
        // about to start.
        self.move_playhead(last + 1);
        self.trigger(self.show.cues[index].id, now, direct, go);
        self.arm();
    }

    /// Starts a cue, honouring its pre-wait, as part of GO `go`. `direct`:
    /// by a GO or a direct start (hotkey, OSC, MIDI), not by a chain or a
    /// group.
    pub(super) fn trigger(&mut self, id: CueId, now: Instant, direct: bool, go: u64) {
        self.trigger_from(id, now, direct, go, None);
    }

    /// Like [`Runner::trigger`]; a sound cue plays from `from` instead of its
    /// start position.
    pub(super) fn trigger_from(
        &mut self,
        id: CueId,
        now: Instant,
        direct: bool,
        go: u64,
        from: Option<StartFrom>,
    ) {
        self.start_chain(now, go, |r| r.start_one(id, now, direct, go, from));
    }

    /// Starts a first cue by `first` and the ones that follow at once, each
    /// returned by the one before: one after the other, as a long chain
    /// started by recursion would overflow the stack.
    pub(super) fn start_chain(
        &mut self,
        now: Instant,
        go: u64,
        first: impl FnOnce(&mut Self) -> Option<CueId>,
    ) {
        let before = (self.firing == 0 && self.undo_of(go).is_some()).then(|| self.moment());
        self.firing += 1;
        let mut next = first(self);
        while let Some(id) = next {
            next = self.start_one(id, now, false, go, None);
        }
        self.firing -= 1;
        if let Some(before) = before {
            self.note_undo(go, before);
        }
        if self.firing == 0 {
            for id in std::mem::take(&mut self.maybe_unheard) {
                self.tell_unheard(id);
            }
        }
        // What the cues continue to is loaded while they play. Not before
        // the whole group is fired: a later cue in it may not have set the
        // timer yet that keeps its successors armed.
        self.arm();
    }

    /// One cue of a chain (see [`Runner::trigger_from`]); returns the next
    /// one if it starts at once.
    fn start_one(
        &mut self,
        id: CueId,
        now: Instant,
        direct: bool,
        go: u64,
        from: Option<StartFrom>,
    ) -> Option<CueId> {
        let told = self.mirror.started(id);
        let mut again = told == Some(Started::Again);
        // A GO on a cue fading out to a stop breaks the fade off and starts
        // the cue again from the top, whatever its second trigger; so does its
        // chain on a cue that an oops fades out, or that a cue has just stopped.
        again |= told.is_none()
            && ((direct || self.oops_faded.contains(&id)) && self.is_fading_out(id)
                || self.is_just_stopped(id));
        if again {
            self.remove_now(&self.with_descendants(id));
        }
        if direct && matches!(told, Some(Started::Anew | Started::Again)) {
            // (Nothing was left of what a load held.)
            self.loaded = self.loaded.filter(|(_, cue)| *cue != id);
        }
        match told {
            // It has ended there.
            Some(Started::Anew) if self.is_running_tree(id) => self.end_as_there(id, now),
            Some(Started::Resumed) => {
                self.resume_paused(id, now, true);
                return None;
            }
            None if direct
                && self.loaded.is_some_and(|(_, cue)| cue == id)
                && self.resume_paused(id, now, false) =>
            {
                self.mirror.note(|| Choice::Started(id, Started::Resumed));
                return None;
            }
            _ => {}
        }
        let cue = self.show.cue(id)?;
        // A scene marker is only a heading: starting it does nothing.
        if cue.is_scene() {
            return None;
        }
        // A cue runs at most once at a time; the running cue list can show it only once.
        let runs = match told {
            Some(told) => matches!(told, Started::Second | Started::Refused),
            None => self.is_running_tree(id),
        };
        if runs {
            if told.map_or(direct, |told| told == Started::Second) {
                if told.is_none() && self.resume_paused(id, now, false) {
                    self.mirror.note(|| Choice::Started(id, Started::Resumed));
                } else {
                    self.mirror.note(|| Choice::Started(id, Started::Second));
                    self.second_trigger(id, now, go);
                }
                return None;
            }
            self.mirror.note(|| Choice::Started(id, Started::Refused));
            let cue = self.show.cue(id)?;
            self.notices.push(Notice::AlreadyRunning { cue: CueName::of(&self.show, cue) });
            // Like a broken cue, a blocked one must not break the chain; at
            // later points the running instance carries it on.
            return match self.follow_of(cue) {
                Some((next, FollowWhen::Start)) => Some(next),
                _ => None,
            };
        }
        self.mirror.note(|| Choice::Started(id, if again { Started::Again } else { Started::Anew }));
        self.repairs.forget(|cue, _| cue == id);
        if cue.disarmed {
            if direct {
                self.notices.push(Notice::Disarmed { cue: CueName::of(&self.show, cue) });
                return None;
            }
            return self.pass_disarmed(id, now, go);
        }
        if cue.pre_wait > 0.0 || self.waits_for_begin(cue) {
            // What starts together with a cue that only waits for its moment waits for that as well.
            let next = self.follow_of(cue).filter(|(_, at)| cue.pre_wait <= 0.0 && *at == FollowWhen::Start);
            let kind = TimerKind::Fire { direct, from, followed: next.is_some() };
            self.add_timer(now, Timer::new(now + secs(cue.pre_wait), id, kind, id, go));
            next.map(|(next, _)| next)
        } else {
            self.fire(id, now, go, direct, from)
        }
    }

    /// A chain at the disarmed cue `id`: returns the cue it goes on to if that starts at once, or sets the timer for
    /// it. The waits of the disarmed cue stay, so what follows in time with its start does not come early; what the cue
    /// itself would have taken is left out.
    fn pass_disarmed(&mut self, id: CueId, now: Instant, go: u64) -> Option<CueId> {
        let cue = self.show.cue(id)?;
        let (next, at) = self.follow_of(cue)?;
        let wait = match at {
            FollowWhen::After { secs } | FollowWhen::AfterEnd { secs } => secs,
            _ => 0.0,
        };
        let wait = secs(cue.pre_wait) + secs(wait);
        if wait.is_zero() {
            return Some(next);
        }
        self.add_timer(now, Timer::new(now + wait, next, TimerKind::Follow, id, go));
        None
    }

    /// Sets timer `t`; one due at once keeps the go-to/start nesting. What is to follow the same cue at the same moment
    /// already follows once: where start cues lead back to themselves in more than one way it would double each time
    /// round.
    pub(super) fn add_timer(&mut self, now: Instant, mut t: Timer) {
        let same = |other: &Timer| {
            other.kind == TimerKind::Follow
                && (other.cue, other.owner, other.go) == (t.cue, t.owner, t.go)
                && other.is_set_for(t.at)
        };
        if t.kind == TimerKind::Follow && self.timers.iter().any(same) {
            return;
        }
        t.since = Some(now);
        if t.at <= now {
            t.depth = self.goto_depth;
        }
        self.timers.push(t);
    }

    /// The cue `cue` starts by itself, and when (see [`effective_at`]).
    pub(super) fn follow_of(&self, cue: &Cue) -> Option<(CueId, FollowWhen)> {
        if !cue.follow.active {
            return None;
        }
        Some((self.show.next_after(cue.id)?, effective_at(cue)))
    }

    /// What the cue does, its pre-wait over; returns the next one if it
    /// starts at once.
    pub(super) fn fire(
        &mut self,
        id: CueId,
        now: Instant,
        go: u64,
        direct: bool,
        from: Option<StartFrom>,
    ) -> Option<CueId> {
        let cue = self.show.cue(id).cloned()?;
        if self.forward.is_some() {
            self.fired.push((id, now));
        }
        let follow = self.follow_of(&cue);
        // The point the next cue waits for, if the cue's own mechanics measure it.
        let (end_next, near_end) = (at_end(follow), near_end(follow));
        let lead = near_end.map(|(_, lead)| lead);
        // The cue is over at once (or broke): what waits for its end starts now.
        let mut ended = false;
        self.affect_others(&cue, now, go);

        match &cue.kind {
            CueKind::Playlist(_) => {
                self.begin_order(id);
                if !self.start_items_from(id, 0, Carry::default(), go, None) {
                    ended = true;
                } else if self.forward.is_none() {
                    self.tell_unheard(id);
                }
            }
            CueKind::Group(g) => {
                match g.mode {
                    GroupMode::All => g.cues.iter().for_each(|c| self.trigger(c.id, now, false, go)),
                    GroupMode::Sequence => {
                        if let Some(first) = g.cues.first() {
                            self.trigger(first.id, now, false, go);
                        }
                    }
                }
                // The end waits until nothing in the group runs (see `tick`).
                if let Some(next) = end_next {
                    self.group_follows.push(GroupFollow { group: id, next, go, last: now });
                }
            }
            CueKind::Sound(s) if s.is_placeholder() => {
                self.notices.push(Notice::Placeholder { cue: CueName::of(&self.show, &cue) });
                // Like a broken cue: the chain goes on.
                ended = true;
            }
            CueKind::Sound(s) => {
                let (name, speed) = (CueName::of(&self.show, &cue), SpeedSet::default());
                let started =
                    self.start_sound(id, s, &name, None, speed, &Kept::default(), go, lead, from, None);
                ended = !self.voice_started(&cue, started.map(|()| true), end_next, near_end);
            }
            CueKind::Live(live) => {
                let started = self.start_live(id, live, go, lead, from);
                ended = !self.voice_started(&cue, started, end_next, near_end);
            }
            CueKind::Timecode(timecode) => {
                let started = self.start_timecode(id, timecode, go, lead, from);
                ended = !self.voice_started(&cue, started, end_next, near_end);
            }
            CueKind::Volume(f) if let Some(bus) = f.fades_bus() => {
                let duration = self.fade_bus(id, bus, f, now, go);
                self.follow_at_end(id, now, duration, end_next, near_end, go);
            }
            CueKind::Effect(f) if let Some(bus) = f.fades_bus() => {
                let duration = self.fade_bus_effects(id, bus, f, now, go);
                self.follow_at_end(id, now, duration, end_next, near_end, go);
            }
            CueKind::Volume(_)
            | CueKind::Pan(_)
            | CueKind::Rate(_)
            | CueKind::Effect(_)
            | CueKind::Reset(_) => {
                let duration = self.act_on_running(&cue, now, go, Duration::ZERO);
                self.follow_at_end(id, now, duration, end_next, near_end, go);
            }
            CueKind::StartStop(c) if c.action == StartStopAction::Start => {
                let hit = self.hit(id, &c.targets);
                self.start_hit(&cue, &hit, StartFrom::of(c), now, go);
                ended = true;
            }
            CueKind::StartStop(_) | CueKind::Pause(_) | CueKind::Position(_) => {
                if let CueKind::StartStop(c) = &cue.kind
                    && !self.still_going(&self.hit(id, &c.targets)).is_empty()
                {
                    self.done_for_good(go);
                }
                self.act_on_running(&cue, now, go, Duration::ZERO);
                ended = true;
            }
            // A fast-forward leaves the stopwatches alone until it is over (see `Runner::load_at`).
            CueKind::Stopwatch(_) if self.forward.is_some() => ended = true,
            CueKind::Stopwatch(w) => {
                match &w.stopwatch {
                    None => {
                        self.notices.push(Notice::NoStopwatchChosen { cue: CueName::of(&self.show, &cue) })
                    }
                    Some(watch) if self.show.stopwatch(watch).is_none() => {
                        self.notices.push(Notice::StopwatchMissing { cue: CueName::of(&self.show, &cue) });
                    }
                    Some(watch) => self.stopwatch(&watch.clone(), w.action, now),
                }
                ended = true;
            }
            CueKind::ExitLoop(d) => {
                let hit = self.hit(id, &d.targets);
                let ids = self.hit_cues(&hit);
                let voices = self.exit_loops(&ids, d.exit);
                match follow {
                    Some((next, FollowWhen::LoopExit { of })) => {
                        // A cue no longer in the target counts as any target.
                        let of = of.filter(|of| ids.contains(of));
                        let exit = OnExit { exit: id, next, all: d.exit.level == LoopLevel::All, go };
                        let mut waiting = false;
                        for a in self.active.iter_mut().filter(|a| voices.contains(&a.voice)) {
                            if of.is_none_or(|of| a.cue == of) {
                                a.on_exit.push(exit);
                                waiting = true;
                            }
                        }
                        // Nothing to leave: the chain goes on at once.
                        if !waiting {
                            return Some(next);
                        }
                    }
                    _ => ended = true,
                }
            }
            // A fast-forward passes them by: a burst of what they would have sent is no rehearsal.
            CueKind::Osc(_) | CueKind::Midi(_) if self.forward.is_some() => ended = true,
            CueKind::Osc(_) | CueKind::Midi(_) if self.messages.are_held() => {
                self.hold_message(&cue, now);
                self.done_for_good(go);
                ended = true;
            }
            CueKind::Osc(o) => {
                match self.send_osc(o) {
                    Ok(()) => self.done_for_good(go),
                    Err(e) => self.cue_failed(&cue, e),
                }
                ended = true;
            }
            CueKind::Midi(m) => {
                match self.send_midi(&CueName::of(&self.show, &cue), m) {
                    Ok(()) => self.done_for_good(go),
                    Err(e) => self.cue_failed(&cue, e),
                }
                ended = true;
            }
            CueKind::Wait(w) => {
                let duration = secs(w.duration);
                if duration.is_zero() {
                    ended = true;
                } else {
                    self.fading_for(id, now, go, duration, Vec::new(), Vec::new());
                    self.follow_at_end(id, now, duration, end_next, near_end, go);
                }
            }
            CueKind::GoTo(g) => {
                self.go_to(&cue, g, now, go, direct);
                ended = true;
            }
            // Never fired (see `trigger_from`).
            CueKind::Scene(_) => ended = true,
        }

        self.schedule_follow(&cue, follow, ended, now, go)
    }

    /// Sound, live or timecode cue `cue` was started: what is to follow its voice, `Ok(false)` if it has none, and what is wrong
    /// with it. Returns whether it plays: a broken cue must not break the chain.
    fn voice_started(
        &mut self,
        cue: &Cue,
        started: Result<bool, Detail>,
        end_next: Option<Next>,
        near_end: Option<(CueId, f64)>,
    ) -> bool {
        match started {
            Ok(true) => {
                if let Some(a) = self.active.last_mut() {
                    (a.follow, a.near_end) = (end_next, near_end);
                }
                if self.forward.is_none() {
                    self.tell_unheard(cue.id);
                    self.tell_dry(cue.id);
                }
                true
            }
            Ok(false) => false,
            Err(e) => {
                self.cue_failed(cue, e);
                false
            }
        }
    }

    fn cue_failed(&mut self, cue: &Cue, error: Detail) {
        self.notices.push(Notice::CueFailed { cue: CueName::of(&self.show, cue), item: None, error });
    }

    /// What control cue `cue` does to the cues that run: fades, pan, rate, effects and reset, stop, pause and jump
    /// (what starts something, leaves a loop or moves the fader of a bus is not done here). It was started `late` ago
    /// and does it as far as it would have come by now. Returns how long it still takes.
    pub(super) fn act_on_running(&mut self, cue: &Cue, now: Instant, go: u64, late: Duration) -> Duration {
        let Some(targets) = cue.kind.targets() else { return Duration::ZERO };
        let (id, hit) = (cue.id, self.hit(cue.id, targets));
        let left = |duration: f64| secs(duration).saturating_sub(late);
        let mut chains = Vec::new();
        let (duration, moves) = match &cue.kind {
            CueKind::Effect(f) => {
                let (duration, moved) = self.apply_effects(&hit, f, left(f.duration));
                chains = moved;
                (duration, Vec::new())
            }
            CueKind::Volume(f) => self.apply_volume(&hit, f, Some(id), now, late),
            CueKind::Pan(p) => {
                let duration = left(p.duration);
                let voices = self.apply_pan(&hit, p.pan, p.relative, duration, &p.curve);
                (duration, voices.into_iter().map(|voice| (voice, Held::Pan)).collect())
            }
            CueKind::Rate(r) => {
                let (duration, set) = (left(r.duration), SpeedSet { rate: r.rate, transpose: r.transpose });
                let voices = self.apply_rate(&hit, set, r.relative, duration, &r.curve);
                (duration, voices.into_iter().map(|voice| (voice, Held::Speed)).collect())
            }
            CueKind::Reset(r) => {
                let duration = left(r.duration);
                let (moves, moved) = self.apply_reset(&hit, duration);
                chains = moved;
                (duration, moves)
            }
            CueKind::StartStop(_) => {
                self.stop_hit(&hit, Some(id));
                return Duration::ZERO;
            }
            CueKind::Pause(c) => {
                self.pause_hit(&hit, c.action, now);
                return Duration::ZERO;
            }
            CueKind::Position(c) => {
                // Where a jump to a time would be by now; one by a time is the same from where the cue is now.
                let to = match c.to {
                    PositionTo::Absolute { secs } => PositionTo::Absolute { secs: secs + late.as_secs_f64() },
                    to => to,
                };
                let crossfade = self.engine.frames(secs(c.crossfade_ms / 1e3).min(MAX_CROSSFADE));
                self.apply_position(&hit, to, crossfade, now);
                return Duration::ZERO;
            }
            _ => return Duration::ZERO,
        };
        // (Volume and effect cues have seen to it themselves.)
        let duration = match &cue.kind {
            CueKind::Volume(_) | CueKind::Effect(_) => duration,
            _ => self.moving(&moves, duration),
        };
        self.fading_for(id, now, go, duration, moves, chains);
        duration
    }

    /// How long a pan, rate or reset cue of `duration` runs: not at
    /// all if none of the voices it moves plays on (none at all, or all
    /// paused: the engine applies the end value to those at once).
    fn moving(&self, moves: &[(VoiceId, Held)], duration: Duration) -> Duration {
        let moved = |a: &Active| moves.iter().any(|(voice, _)| *voice == a.voice);
        let playing = self.active.iter().any(|a| a.paused_at.is_none() && moved(a));
        if playing { duration } else { Duration::ZERO }
    }

    /// Shows a cue with a duration (volume, pan, rate, effects, reset, wait) as
    /// running for it; a pause holds the moves of `voices` and `chains`.
    pub(super) fn fading_for(
        &mut self,
        cue: CueId,
        now: Instant,
        go: u64,
        duration: Duration,
        voices: Vec<(VoiceId, Held)>,
        chains: Vec<ChainMove>,
    ) {
        if !duration.is_zero() {
            let moves = voices.into_iter().map(|(voice, ramp)| Move { voice, ramp, over: false }).collect();
            self.fading.push(Fading {
                cue,
                started: now,
                duration,
                paused_at: None,
                moves,
                bus: None,
                chains,
                go,
            });
        }
    }

    /// Returns the next cue if it starts together with this one, or sets a
    /// timer for the points measured from its start; `ended`: the cue is
    /// already over, so the points at its end are now too. The rest is up to
    /// the cue's own mechanics (see [`Runner::fire`]).
    fn schedule_follow(
        &mut self,
        cue: &Cue,
        follow: Option<(CueId, FollowWhen)>,
        ended: bool,
        now: Instant,
        go: u64,
    ) -> Option<CueId> {
        let (next, at) = follow?;
        let delay = match at {
            FollowWhen::Start => None,
            FollowWhen::After { secs: after } => Some(after),
            FollowWhen::AfterFadeIn => Some(cue.kind.fade_in()),
            FollowWhen::LoopExit { .. } => return None,
            FollowWhen::AfterEnd { secs: after } if ended => Some(after).filter(|after| *after > 0.0),
            _ if ended => None,
            _ => return None,
        };
        let Some(delay) = delay else { return Some(next) };
        // The cue is the timer's owner, so pausing it holds the time.
        self.add_timer(now, Timer::new(now + secs(delay), next, TimerKind::Follow, cue.id, go));
        None
    }

    /// The next cue of a fade or wait cue, at its end, `near_end` seconds
    /// before or as long after as `end_next` waits.
    fn follow_at_end(
        &mut self,
        id: CueId,
        now: Instant,
        duration: Duration,
        end_next: Option<Next>,
        near_end: Option<(CueId, f64)>,
        go: u64,
    ) {
        let (next, delay) = match (end_next, near_end) {
            (Some(next), _) => (next.cue, duration + next.wait),
            (_, Some((next, lead))) => (next, duration.saturating_sub(secs(lead))),
            _ => return,
        };
        self.add_timer(now, Timer::new(now + delay, next, TimerKind::Follow, id, go));
    }

    /// Moves the playhead to a go-to cue's target, or starts the target as
    /// a GO on it would (with this GO, so an exclusive target spares the
    /// chain that led here).
    fn go_to(&mut self, cue: &Cue, g: &GoToCue, now: Instant, go: u64, direct: bool) {
        let Some(target) = g.target else {
            self.notices.push(Notice::NoTarget { cue: CueName::of(&self.show, cue) });
            return;
        };
        let Some(index) = self.show.index_of(target) else {
            // Only top-level cues can be jumped to; a cue inside a group is not.
            self.notices.push(match self.show.cue(target) {
                Some(inner) => Notice::TargetInGroup {
                    cue: CueName::of(&self.show, cue),
                    target: CueName::of(&self.show, inner),
                },
                None => Notice::TargetMissing { cue: CueName::of(&self.show, cue) },
            });
            return;
        };
        if !g.start {
            self.move_playhead(index);
            return;
        }
        if self.endless == Some((go, now)) {
            return;
        }
        if self.goto_depth >= GOTO_DEPTH {
            self.endless = Some((go, now));
            self.notices.push(Notice::GotoLoop { cue: CueName::of(&self.show, cue) });
            return;
        }
        self.goto_depth += 1;
        self.go_on(index, now, go, direct);
        self.goto_depth -= 1;
    }

    /// What cue `cue` does to the others when it starts. The show's setting stands in only for top-level cues; a
    /// group's cues act on the others by a setting of their own.
    pub(super) fn effect_on_others(&self, cue: &Cue) -> Option<OthersEffect> {
        let top = self.show.index_of(cue.id).is_some();
        let effect = cue.others.clone().or_else(|| top.then(|| self.show.exclusive.effect()))?;
        (effect.effect != OthersAction::None && cue.makes_sound()).then_some(effect)
    }

    /// Applies a starting cue's effect on the others: the cues of another GO, outside its own tree (sharing a bus with
    /// it or the soundboard only, if so set).
    fn affect_others(&mut self, cue: &Cue, now: Instant, go: u64) {
        let Some(effect) = self.effect_on_others(cue) else { return };
        let Some(lowers) = self.lowering(&effect) else { return self.fade_others(cue, &effect, now, go) };
        let reach = Reach::of(&self.show, cue, effect.scope);
        let way = self.ducks.start(reach, lowers, go, false, now, self.forward.is_none());
        self.sync_ducks(way);
    }

    /// Fades out and stops the others that run or ring on, over the effect's time.
    pub(super) fn fade_others(&mut self, cue: &Cue, effect: &OthersEffect, now: Instant, go: u64) {
        let reach = Reach::of(&self.show, cue, effect.scope);
        let hit =
            |others: &[BusSend], other_go: u64, other: CueId| other_go != go && reach.hits(other, others);
        let fade = secs(effect.fade);
        let (voices, mut cues): (Vec<VoiceId>, Vec<CueId>) = self
            .active
            .iter_mut()
            .filter(|a| !a.excluded && hit(&a.busses, a.go, a.cue))
            .map(|a| {
                a.excluded = true;
                a.fade_to_stop(fade, now);
                (cancel_follow(a), a.cue)
            })
            .unzip();
        // Their chains end with them, with the follow timers.
        self.timers.retain(|t| t.kind != TimerKind::Follow || !cues.contains(&t.owner));
        // Playlists waiting in a gap stop as well.
        let show = &self.show;
        self.timers.retain(|t| {
            let stops = gap_busses(show, t).is_some_and(|busses| hit(&busses, t.go, t.cue));
            if stops {
                cues.push(t.cue);
            }
            !stops
        });
        self.repairs.forget(|other, other_go| hit(&cue_busses(show, other), other_go, other));
        self.end_group_chains(&cues, Some(cue.id));
        let c = self.curve(&effect.curve());
        for v in voices {
            self.take_over(v, Held::Gain);
            self.send(|e| e.fade_out(v, fade, c));
        }
        // What of the others only rings on goes with them, but has nothing left to break off.
        self.fade_tails(|a| hit(&a.busses, a.go, a.cue), |_| fade, c, now);
        self.end_cut_ducks(Some(cue.id), &cues);
    }

    /// Plays a sound cue (or playlist item) as part of GO `go`, at `volume`
    /// and with `speed_set` (a rate cue's, for the next playlist item)
    /// instead of its own if given, with `kept` (what cues made of sends and effects, also
    /// for that) in place of those of its own that are still the same, from `from` (seconds in cue time, within
    /// start–end) instead of its start; the engine reports when `near_end`
    /// seconds (real time) are left.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_sound(
        &mut self,
        id: CueId,
        s: &SoundCue,
        name: &CueName,
        volume: Option<f64>,
        speed_set: SpeedSet,
        kept: &Kept,
        go: u64,
        near_end: Option<f64>,
        from: Option<StartFrom>,
        paused: Option<Instant>,
    ) -> Result<(), Detail> {
        let path = self.media.resolve(&s.file);
        if self.importing.contains(&path) {
            return Err(Detail::RunnerStillCopying);
        }
        let (file, loaded_now) =
            self.cache.get_now(&path).map_err(|e| Detail::RunnerFileNotLoadable { error: Box::new(e) })?;
        // With parts the voice plays the file arranged: all below in cue frames.
        let buffer = parts::cue_buffer(s, file);
        // Cues started directly cannot all be armed (no trigger to tell by,
        // or no memory left), so for them this is only reported along with disk underruns.
        if loaded_now && (!self.is_direct_go(go) || self.settings.underrun_warning) {
            self.notices.push(Notice::NotPreloaded { cue: name.clone() });
        }

        self.start_voice(id, s, buffer, path, volume, speed_set, kept, go, near_end, from, paused)
    }

    /// Plays a live cue as part of GO `go`, at once, whatever its input does: a voice on a slot nothing comes from is
    /// silent, and joins in when something does. `from` counts as elapsed already. False if its duration is over by
    /// then, so there is nothing to play.
    pub(super) fn start_live(
        &mut self,
        id: CueId,
        live: &LiveCue,
        go: u64,
        near_end: Option<f64>,
        from: Option<StartFrom>,
    ) -> Result<bool, Detail> {
        let elapsed = from.map_or(0.0, |from| from.secs.max(0.0));
        if live.length().is_some_and(|length| elapsed >= length) {
            return Ok(false);
        }
        let slot = self.inputs.slot(&live.input, InputEngine::Main);
        let buffer = AudioBuffer::live(self.engine.config().sample_rate, slot, AudioBuffer::ENDLESS);
        let (s, buffer) = (inputs::as_sound(live), Arc::new(buffer));
        let (speed, path) = (SpeedSet::default(), PathBuf::new());
        self.start_voice(id, &s, buffer, path, None, speed, &Kept::default(), go, near_end, from, None)?;
        if let Some(a) = self.active.last_mut() {
            a.live = Some(LiveVoice { input: live.input.clone(), lost: slot == inputs::NO_SLOT });
        }
        Ok(true)
    }

    /// The part of [`Runner::start_sound`] that does not depend on where the sound comes from: `buffer`, of the file
    /// `path`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_voice(
        &mut self,
        id: CueId,
        s: &SoundCue,
        buffer: Arc<AudioBuffer>,
        path: PathBuf,
        volume: Option<f64>,
        speed_set: SpeedSet,
        kept: &Kept,
        go: u64,
        near_end: Option<f64>,
        from: Option<StartFrom>,
        paused: Option<Instant>,
    ) -> Result<(), Detail> {
        let rate = self.engine.config().sample_rate as f64;
        let frames = |secs: f64| frames_of(secs, rate);
        let start = frames(s.start);
        let end = s.end.map_or(buffer.frames(), frames).min(buffer.frames());
        let loops = loop_regions(s, start, end, frames);
        let open_loops = loops.iter().filter(|l| l.repeats.is_none()).count();
        let kept_loops = loops.clone();
        let mut marks: Vec<usize> = s.jump_marks().into_iter().map(frames).collect();
        marks.sort_unstable();
        // Vamps before it count as passed. A start behind the file's end stays
        // there, which the engine refuses.
        let play_from = from.map_or(start, |f| frames(f.secs).min(end).max(start));
        let passed = loops.iter().filter(|l| l.repeats.is_none() && l.end <= play_from).count();
        let mut p = VoiceParams::new(buffer);
        p.start = play_from;
        p.end = Some(end);
        p.loops = loops.into();
        p.marks = marks.into();
        let triggers = triggers_of(s, p.buffer.frames() as f64 / rate);
        p.triggers = engine_triggers(&triggers, rate);
        let begin = self.begin.filter(|_| paused.is_none());
        p.begin_at = begin.map(|begin| begin.frame);
        let begins = begin.map_or(self.clock(), |begin| begin.at);
        let normalize_db = normalize_of(s);
        let base_db = self.level_db(s.volume_db, normalize_db);
        p.gain = db_to_gain(volume.map_or(base_db, |v| self.level_db(v, normalize_db)) as f32);
        // Started later in the file by a start cue: fading in there, or as the file does from its start.
        let (fade_in, fade_in_at) = match from {
            Some(StartFrom { fade: StartFade::Here, fade_in, .. }) => {
                (fade_in.unwrap_or(s.fade_in), play_from)
            }
            _ => (s.fade_in, start),
        };
        p.fade_in_frames = self.engine.frames(secs(fade_in));
        p.fade_in_at = fade_in_at;
        p.fade_in_curve = self.curve(&s.curves.fade_in);
        p.end_fade_curve = self.curve(&s.curves.fade_out);
        p.end_fade_frames = if s.end_fade { self.engine.frames(secs(s.fade_out)) } else { 0 };
        p.end_blend_frames = self.engine.frames(END_BLEND);
        p.pan = s.pan.clamp(-1.0, 1.0) as f32;
        p.loop_crossfade_frames = self.engine.frames(LOOP_CROSSFADE);
        let busses = self.show.heard_sends(&s.busses);
        let live_sends: Vec<LiveSend> =
            kept.sends.iter().filter(|live| busses.contains(&live.own)).cloned().collect();
        let sends = self.slots.sends(&self.show, &busses, &live_sends);
        p.out = VoiceOut::Busses(sends);
        p.notify_before_end = near_end.map(frames);
        p.wait_frames = self.engine.frames(START_WAIT) as usize;
        let speed = speed_set.over(s.speed);
        let (rate_factor, pitch_factor) = speed.factors();
        (p.rate, p.pitch) = (rate_factor as f32, pitch_factor as f32);
        // (Of a voice a fast-forward starts, `place` says so.)
        let stretched = p.pitch != p.rate && self.forward.is_none() && self.has_stretcher(id, 0);
        let unstretched = p.pitch != p.rate && self.forward.is_none() && !stretched;
        if unstretched {
            p.pitch = p.rate;
            self.tell_unstretched(id);
        }
        p.paused = paused.is_some();
        let loading = !ready_at(&p.buffer, play_from);
        // Ducked from its first frame on by what runs already.
        let ducked = self.ducks.wanted(id, go, &busses, Ducked::default());
        (p.duck, p.feeds, p.obeys) = (ducked.gain, ducked.feeds, ducked.obeys);
        let mut live_effects = kept.effects.clone();
        live_effects.keep_unedited(&s.effects);
        p.effects = effects::params(&live_effects.over(&s.effects), |bus| self.slots.slot_of(bus));
        // (What a fast-forward leaves is asked in `hand_over`.)
        let dry = match self.forward {
            Some(_) => Vec::new(),
            None => self.fit_reverbs(id, &mut p.effects, 0),
        };
        let effects = p.effects.clone();
        // (One that a fast-forward starts is told it in `place`.)
        let mut timecode = self.sender_for(id);
        if let Some(sender) = timecode.as_mut().filter(|_| self.forward.is_none()) {
            p.timecode = Some(self.first_timecode(sender, start, self.now));
        }

        // A fast-forward's voice starts when its time has got to, from where it plays (see `Event::Started`).
        let mut started = None;
        let voice = match self.forward.as_deref_mut() {
            Some(virtual_engine) => {
                self.engine.validate(&p).map_err(|e| e.detail())?;
                let played = (play_from - start) as f64 / rate / f64::from(p.rate).max(0.01);
                let now = paused.unwrap_or(virtual_engine.now());
                started = Some(now.checked_sub(secs(played)).unwrap_or(now));
                virtual_engine.play(p, path)
            }
            None => {
                let mut ways = Ways::new(
                    VoiceId(0),
                    p.gain,
                    p.pan,
                    (p.rate, p.pitch),
                    sends,
                    p.paused,
                    begins.max(self.now),
                );
                ways.fade_in = FadeIn { frames: p.fade_in_frames, at: p.fade_in_at };
                let voice = self.engine.play(p).map_err(|e| e.detail())?;
                self.ways.begin(ways.of_voice(voice));
                self.follow_from_start(voice, stretched);
                voice
            }
        };
        self.active.push(Active {
            cue: id,
            voice,
            busses,
            live_sends,
            sends,
            send_ways: Vec::new(),
            fade_out: s.fade_out,
            start_frame: start,
            end_frame: end,
            loop_mode: s.loop_mode,
            loops: kept_loops,
            open_loops,
            exits: passed,
            cut_short: false,
            started,
            begins,
            waits: begin.is_some(),
            depth: self.goto_depth,
            triggers,
            triggers_told: None,
            loading,
            frame: play_from,
            repeated: 0,
            gain: 0.0,
            // A loop over the whole range loops from the first frame; vamps
            // report it once playback reaches them.
            looping: s.vamps.is_empty() && s.loop_mode.repeats() != Some(0),
            pass: None,
            gap: None,
            vamps: !s.vamps.is_empty(),
            follow: None,
            near_end: None,
            on_exit: Vec::new(),
            live: None,
            silent: false,
            timecode,
            item: None,
            continues: false,
            continued: false,
            level: None,
            pan_set: None,
            pan_offset: false,
            pan_now: s.pan.clamp(-1.0, 1.0) as f32,
            speed_set,
            rate_offset: false,
            speed: s.speed,
            rate_now: rate_factor as f32,
            pitch_now: pitch_factor as f32,
            speed_moved: false,
            frame_at: None,
            seeks: Seeks::default(),
            stopping: false,
            fade_left: None,
            frozen: Vec::new(),
            normalize_db,
            part_db: s.loudest_part_db(),
            base_db,
            trim_db: 0.0,
            pan: s.pan,
            go,
            paused_at: paused,
            excluded: false,
            ducked,
            chain: s.effects.to_vec(),
            live_effects,
            effects,
            dry,
            unstretched,
            stretched,
            taken_out: None,
            rings: false,
        });
        if self.active.last().is_some_and(|a| a.live_effects.is_due()) {
            self.sync_effects();
        }
        self.tell_dry_reverbs(id, voice);
        Ok(())
    }

    /// The engine curve of a show curve, with its floor at the show's minimum level, which is silence anyway.
    pub(super) fn curve(&self, curve: &FadeCurve) -> Curve {
        curve_from(curve, self.show.level_limits.min_db)
    }

    /// Smoothly in dB: what the operator sets back or keeps playing, which has no curve of its own.
    pub(super) fn smooth(&self) -> Curve {
        self.curve(&FadeCurve::DECIBEL_S)
    }

    /// The level a cue volume plays at with a normalization offset, within
    /// the show's limits; [`SILENCE_DB`] for silence.
    pub(super) fn level_db(&self, volume_db: f64, normalize_db: f64) -> f64 {
        self.show.level_limits.level(volume_db, normalize_db).unwrap_or(SILENCE_DB)
    }

    /// Sends all messages of an OSC cue; stops at the first failure.
    pub(super) fn send_osc(&self, cue: &jq_show::OscCue) -> Result<(), Detail> {
        let (target, out) =
            (self.osc_target(cue)?, self.osc_out.as_ref().ok_or(Detail::RunnerOscUnavailable)?);
        for message in &cue.messages {
            out.send(&target, &osc::encode(message)?)?;
        }
        Ok(())
    }

    /// Where an OSC cue sends to.
    pub(super) fn osc_target(&self, cue: &jq_show::OscCue) -> Result<String, Detail> {
        let device = cue.device.as_deref().ok_or(Detail::RunnerNoOscDevice)?;
        if !self.settings.osc_hosts.contains_key(device)
            && let Some(unset) = self.show.device(device).filter(|known| known.host.trim().is_empty())
        {
            // Added by a library preset; the operator has yet to set it.
            return Err(Detail::RunnerOscNoAddress { device: unset.name.clone() });
        }
        osc::device_target(&self.show, &self.settings, device)
            .ok_or_else(|| Detail::RunnerOscDeviceMissing { device: device.to_owned() })
    }

    /// Hands all messages of MIDI cue `name` to the output, up to the first
    /// one with a value out of range.
    pub(super) fn send_midi(&mut self, name: &CueName, cue: &jq_show::MidiCue) -> Result<(), Detail> {
        let out = self.midi_out.as_mut().ok_or(Detail::RunnerNoMidiOutput)?;
        let mut messages = Vec::with_capacity(cue.messages.len());
        let mut bad = None;
        for message in &cue.messages {
            match midi::encode(message) {
                Ok(bytes) => messages.push(bytes),
                Err(e) => {
                    bad = Some(e);
                    break;
                }
            }
        }
        if !messages.is_empty() {
            out.send(name, messages)?;
        }
        bad.map_or(Ok(()), Err)
    }
}

/// The cue's vamps in frames (sorted, inside start–end, overlaps dropped),
/// or else its loop over the whole range, with its gap between passes.
/// [`jq_show::check_timing`] warns of those it drops by the same rules.
fn loop_regions(s: &SoundCue, start: usize, end: usize, frames: impl Fn(f64) -> usize) -> Vec<LoopRegion> {
    if s.vamps.is_empty() {
        let delay = match s.loop_gap {
            d if d < 0.0 => -(frames(-d) as i64),
            d if d > 0.0 => frames(d) as i64,
            _ => 0,
        };
        return match s.loop_mode.repeats() {
            Some(0) => vec![],
            repeats => vec![LoopRegion { start, end, repeats, delay }],
        };
    }
    let mut vamps: Vec<LoopRegion> = s
        .vamps
        .iter()
        .map(|v| LoopRegion { start: frames(v.start), end: frames(v.end).min(end), repeats: None, delay: 0 })
        // A vamp that ends before the start position is never reached.
        .filter(|l| l.start < l.end && l.end > start)
        .collect();
    vamps.sort_by_key(|l| l.start);
    let mut kept: Vec<LoopRegion> = Vec::with_capacity(vamps.len());
    for l in vamps {
        if kept.last().is_none_or(|k| k.end <= l.start) {
            kept.push(l);
        }
    }
    kept
}

/// [`Cue::effective_follow`] as playback times it: before the fade-out is as long before the end as that takes.
pub(super) fn effective_at(cue: &Cue) -> FollowWhen {
    match cue.effective_follow() {
        FollowWhen::BeforeFadeOut => FollowWhen::BeforeEnd { secs: cue.kind.end_fade_secs() },
        at => at,
    }
}

/// The envelope at which the voice plays at cue volume `volume_db`: that is
/// absolute, so the envelope makes up for the trim.
pub(super) fn level_gain(
    limits: &jq_show::LevelLimits,
    volume_db: f64,
    normalize_db: f64,
    trim_db: f64,
) -> f32 {
    limits.level(volume_db, normalize_db).map_or(0.0, |db| db_to_gain((db - trim_db) as f32))
}

#[cfg(test)]
mod tests {
    use jq_show::{TimingIssue, Vamp, check_timing};

    use super::*;

    /// What the inspector warns of ([`check_timing`]) and what plays are told apart by the same rules, though one counts
    /// in seconds and the other in frames.
    #[test]
    fn the_vamps_without_a_warning_are_those_that_play() {
        const RATE: f64 = 1000.0;
        let vamp = |start, end| Vamp { start, end };
        let vamps = [
            vamp(6.0, 7.0),
            vamp(0.0, 1.0),
            vamp(1.5, 3.0),
            vamp(3.0, 4.0),
            vamp(3.5, 5.0),
            vamp(5.0, 5.0),
            vamp(9.0, 12.0),
            vamp(10.0, 11.0),
        ];
        let sound = SoundCue { start: 1.0, end: Some(10.0), vamps: vamps.to_vec(), ..SoundCue::new("a.wav") };
        let mut warned: Vec<usize> = check_timing(&sound, 20.0)
            .into_iter()
            .filter_map(|issue| match issue {
                TimingIssue::VampEmpty { index }
                | TimingIssue::VampBeforeStart { index }
                | TimingIssue::VampPastEnd { index }
                | TimingIssue::VampOverlap { index, .. } => Some(index),
                _ => None,
            })
            .collect();
        let frames = |secs| frames_of(secs, RATE);
        warned.sort_unstable();
        let playing = loop_regions(&sound, frames(sound.start), frames(10.0), frames);
        let plays = |vamp: &Vamp| playing.iter().any(|region| region.start == frames(vamp.start));
        let silent: Vec<usize> = (0..vamps.len()).filter(|&i| !plays(&vamps[i])).collect();
        assert_eq!(silent, warned);
        assert_eq!(silent, [1, 4, 5, 7]);
    }
}
