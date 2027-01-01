//! What control cues and direct controls do to the cues they are for: stop, start, pause, fade, reset, jump, leave loops.

use std::time::{Duration, Instant};

use jq_engine::{Curve, Held, LoopExit, LoopRegion, PARAM_SMOOTHING, VoiceId, gain_to_db};
use jq_show::{
    BusSend, Cue, CueId, CueKind, ExitLoop, ExitMode, FadeCurve, LoopLevel, PauseAction, PositionTo,
    RATE_MAX, RATE_MIN, Show, TRANSPOSE_MAX, Targets, VolumeAction, VolumeCue, sends_to,
};

use super::active::{
    Active, ChainMove, Move, SpeedSet, Timer, TimerKind, Way, cancel_follow, envelope_trim_db, find_voice,
    own_gain, own_pan, own_volume,
};
use super::busses::{SendTold, send_step};
use super::start::{GOTO_DEPTH, LOOP_CROSSFADE, StartFrom, level_gain};
use super::state::{carried_on, cue_busses, gap_busses};
use super::ways::Leaving;
use super::{Runner, engine_shape, frames_of, secs};
use crate::busses::{LiveSend, send_gain};
use crate::mirror::{Choice, Left, Place, Started, ValueOf, VoiceName};
use crate::notice::{CueName, FadingIgnores, Notice};

/// Crossfade of an exit "immediate" from the current position to the exit.
const EXIT_CROSSFADE: Duration = Duration::from_millis(50);
/// Crossfade of rehearsal jumps within a running cue.
pub(super) const JUMP_CROSSFADE: Duration = Duration::from_millis(20);
/// How fast a cue comes back to its level when its fade-out is broken off.
const KEEP_FADE: Duration = Duration::from_millis(500);

/// A position cue to the previous mark within this many seconds after a
/// mark goes to the one before it.
const PREVIOUS_MARK_GRACE: f64 = 0.5;

/// What a control cue's targets resolve to.
pub(super) enum Hit {
    /// The cues as chosen (`targets`), and with everything inside them (`ids`).
    Cues {
        targets: Vec<CueId>,
        ids: Vec<CueId>,
    },
    All,
    /// Whatever goes to this bus.
    Bus(String),
}

impl Hit {
    /// True for a voice of cue `cue` that goes to `busses`.
    pub(super) fn hits(&self, cue: CueId, busses: &[BusSend]) -> bool {
        match self {
            Hit::Cues { ids, .. } => ids.contains(&cue),
            Hit::All => true,
            Hit::Bus(bus) => sends_to(busses, bus),
        }
    }
}

/// A voice so near (seconds) to where a jump that was told leads is there already.
const THERE: f64 = 0.01;

impl Runner {
    /// Whether toggling the pause of `cues` together pauses them: if any of them still plays; else it resumes them all.
    pub fn toggling_pauses(&self, cues: &[CueId]) -> bool {
        let ids: Vec<CueId> = cues.iter().flat_map(|cue| self.with_descendants(*cue)).collect();
        self.toggle_pauses(Some(&ids))
    }

    /// FADE ALL over `time` seconds.
    pub(super) fn fade_all(&mut self, time: f64, now: Instant) {
        self.fade_all_out(secs(time), self.curve(&self.settings.fade_all_curve), now);
    }

    /// Everything fades out over `fade` along `curve` and stops, with nothing more to start. What ends sooner by a
    /// fade-out under way keeps that (the engine finds the same, see [`jq_engine::Controller::fade_all`]).
    pub(super) fn fade_all_out(&mut self, fade: Duration, curve: Curve, now: Instant) {
        self.cancel_all();
        self.end_timecode_test();
        let all = self.active.iter_mut().chain(&mut self.tails);
        all.filter(|a| !a.ends_within(fade, now)).for_each(|a| a.fade_to_stop(fade, now));
        self.send(|e| e.fade_all(fade, curve));
        self.end_cut_ducks(None, &[]);
    }

    /// Pauses or resumes the voices, pre-waits, playlist gaps, follow
    /// timers and fade/wait progress of the cues `ids` (`None` = all);
    /// their times stand still meanwhile.
    pub(super) fn set_paused(&mut self, ids: Option<&[CueId]>, pause: bool, now: Instant) {
        let hit = |id: CueId| ids.is_none_or(|ids| ids.contains(&id));
        self.repairs.pause(hit, pause, now);
        let mut voices = Vec::new();
        for a in self.active.iter_mut().filter(|a| hit(a.cue)) {
            match (pause, a.paused_at) {
                (true, None) => a.paused_at = Some(now),
                (false, Some(at)) => {
                    a.paused_at = None;
                    if let Some(started) = a.started.as_mut() {
                        *started += now.saturating_duration_since(at);
                    }
                    if let Some(since) = a.seeks.since.as_mut() {
                        *since += now.saturating_duration_since(at);
                    }
                }
                _ => continue,
            }
            voices.push(a.voice);
        }
        for t in self.timers.iter_mut().filter(|t| hit(t.owner)) {
            match (pause, t.paused) {
                (true, None) => t.paused = Some(t.at.saturating_duration_since(now)),
                (false, Some(left)) => (t.at, t.paused) = (now + left, None),
                _ => {}
            }
        }
        let mut held = Vec::new();
        for f in self.fading.iter_mut().filter(|f| hit(f.cue)) {
            match (pause, f.paused_at) {
                (true, None) => f.paused_at = Some(now),
                (false, Some(at)) => {
                    f.started += now.saturating_duration_since(at);
                    f.paused_at = None;
                }
                _ => continue,
            }
            held.extend(f.moves.iter().filter(|m| !m.over).copied());
        }
        // A fade to a stop and the move of a send stand with their voice, and with the cue that does them.
        let fades = self.fading.iter().filter(|f| f.paused_at.is_some()).flat_map(|f| &f.moves);
        let standing: Vec<(VoiceId, Held)> = fades.filter(|m| !m.over).map(|m| (m.voice, m.ramp)).collect();
        for a in self.active.iter_mut().chain(&mut self.tails) {
            let (voice, paused) = (a.voice, a.paused_at.is_some());
            let held = |ramp| paused || standing.contains(&(voice, ramp));
            if let Some(left) = &mut a.fade_left {
                left.hold(held(Held::Gain), now);
            }
            for way in &mut a.send_ways {
                if let Way::Moves(left) = &mut way.way {
                    left.hold(held(Held::Send(way.slot)), now);
                }
            }
        }
        // The busses first: what plays on finds them where they should be. So do those a load ducks from now on.
        if !pause {
            self.release_held_effects(now);
            self.release_held_ducks();
        }
        self.hold_busses();
        self.hold_effects();
        for &v in &voices {
            self.send(|e| if pause { e.pause(v) } else { e.resume(v) });
        }
        if !pause {
            self.timecode_goes_on(&voices);
            self.sync_timecode(self.now);
            self.send_pending_moves(&voices);
        }
        // A paused volume or pan cue holds its move; the cues it moves play on.
        for Move { voice: v, ramp, .. } in held {
            if let Held::Send(slot) = ramp {
                self.tell_send(v, slot, SendTold::Hold(pause));
                continue;
            }
            self.send(|e| match ramp {
                Held::Gain => e.hold_fade(v, pause),
                Held::Pan => e.hold_pan(v, pause),
                Held::Speed => e.hold_speed(v, pause),
                Held::Send(_) => Ok(()),
            });
        }
    }

    /// True if anything of the cues `ids` (`None` = all) runs and is not paused.
    pub(super) fn is_playing(&self, ids: Option<&[CueId]>) -> bool {
        let hit = |id: CueId| ids.is_none_or(|ids| ids.contains(&id));
        self.active.iter().any(|a| hit(a.cue) && a.paused_at.is_none())
            || self.timers.iter().any(|t| hit(t.owner) && t.paused.is_none())
            || self.fading.iter().any(|f| hit(f.cue) && f.paused_at.is_none())
            || self.repairs.turns(hit, true)
    }

    /// True if anything of the cues `ids` (`None` = all) is paused.
    pub(super) fn is_paused(&self, ids: Option<&[CueId]>) -> bool {
        let hit = |id: CueId| ids.is_none_or(|ids| ids.contains(&id));
        self.active.iter().any(|a| hit(a.cue) && a.paused_at.is_some())
            || self.timers.iter().any(|t| hit(t.owner) && t.paused.is_some())
            || self.fading.iter().any(|f| hit(f.cue) && f.paused_at.is_some())
            || self.repairs.turns(hit, false)
    }

    /// A GO or direct start of a cue that is paused, with nothing of it playing: resumes it together with what the
    /// GOs that started it started (its chain), whatever its second trigger. False if it is not paused so (nothing of
    /// it runs, or some of it still plays: then its second trigger applies). `told`: it is so where the command comes from,
    /// whatever plays here.
    pub(super) fn resume_paused(&mut self, id: CueId, now: Instant, told: bool) -> bool {
        // A cue loaded to a time: what the load holds, also when the cue itself has ended by then.
        if let Some((go, cue)) = self.loaded
            && cue == id
        {
            self.loaded = None;
            let held = self.cues_of_gos(&[go]);
            // (Resumed some other way meanwhile, it is a running cue like any other.)
            if !held.is_empty() && !self.go_plays(go) {
                self.pause(Some(&held), false, now);
                return true;
            }
        }
        let ids = self.with_descendants(id);
        if !told && (!self.is_paused(Some(&ids)) || self.is_playing(Some(&ids))) {
            return false;
        }
        let mut gos: Vec<u64> = (self.active.iter().filter(|a| ids.contains(&a.cue)).map(|a| a.go))
            .chain(self.timers.iter().filter(|t| ids.contains(&t.owner)).map(|t| t.go))
            .chain(self.fading.iter().filter(|f| ids.contains(&f.cue)).map(|f| f.go))
            .collect();
        gos.sort_unstable();
        gos.dedup();
        // The load is resumed so as well (its cue may be a scene marker, which GO passes on).
        if self.loaded.is_some_and(|(go, _)| gos.contains(&go)) {
            self.loaded = None;
        }
        let mut chain = self.cues_of_gos(&gos);
        chain.extend(ids);
        self.pause(Some(&chain), false, now);
        true
    }

    /// What the targets of control cue `id` resolve to.
    pub(super) fn hit(&self, id: CueId, targets: &Targets) -> Hit {
        match targets {
            Targets::All(_) => Hit::All,
            Targets::Bus { bus } => Hit::Bus(bus.clone()),
            chosen => self.cues_hit(self.show.chosen_targets(id, chosen)),
        }
    }

    /// One cue and everything inside it.
    pub(super) fn cue_hit(&self, id: CueId) -> Hit {
        self.cues_hit(vec![id])
    }

    pub(super) fn cues_hit(&self, targets: Vec<CueId>) -> Hit {
        // A group as target means everything inside it.
        let ids = targets.iter().flat_map(|id| self.with_descendants(*id)).collect();
        Hit::Cues { targets, ids }
    }

    /// The cues a hit means: the chosen ones with what is inside them, or
    /// all running cues or those that go to one bus.
    pub(super) fn hit_cues(&self, hit: &Hit) -> Vec<CueId> {
        match hit {
            Hit::Cues { ids, .. } => ids.clone(),
            _ => {
                let mut ids: Vec<CueId> =
                    self.active.iter().filter(|a| hit.hits(a.cue, &a.busses)).map(|a| a.cue).collect();
                ids.dedup();
                ids
            }
        }
    }

    /// Ends what the cues `ids` have not started yet, their waits and the
    /// moves of volume, pan, rate and reset cues under way.
    fn drop_pending(&mut self, ids: &[CueId]) {
        self.timers.retain(|t| !ids.contains(&t.cue) && !ids.contains(&t.owner));
        self.group_follows.retain(|f| !ids.contains(&f.group));
        self.repairs.forget(|cue, _| ids.contains(&cue));
        self.end_moves(ids);
    }

    /// Ends the running volume, pan, rate, reset and wait cues among `ids`:
    /// what they move stays where it is, also on its way to a stop (the voice
    /// then plays on).
    pub(super) fn end_moves(&mut self, ids: &[CueId]) {
        let ended = self.end_fadings(|f| ids.contains(&f.cue));
        for m in ended.into_iter().flat_map(|f| f.moves).filter(|m| !m.over) {
            // Ended by `end_fadings`.
            if matches!(m.ramp, Held::Send(_)) {
                continue;
            }
            let Some(a) = find_voice(&mut self.active, &mut self.tails, m.voice) else { continue };
            let back = (m.ramp == Held::Gain && a.excluded).then_some(a.cue);
            if m.ramp == Held::Gain {
                a.keep();
            }
            if !a.frozen.contains(&m.ramp) {
                a.frozen.push(m.ramp);
            }
            self.send(|e| e.freeze(m.voice, m.ramp));
            if let Some(cue) = back {
                self.resume_duck(cue);
            }
        }
    }

    /// Breaks off the fade-outs to a stop of the cues `ids` (see
    /// [`super::Action::KeepCue`]); an item fading to the next one goes on doing so.
    pub(super) fn keep(&mut self, ids: &[CueId]) {
        let limits = self.show.level_limits;
        let mut resumed = Vec::new();
        let back: Vec<(VoiceId, f32)> = (self.active.iter_mut())
            .chain(&mut self.tails)
            .filter(|a| ids.contains(&a.cue) && a.fade_left.is_some() && !a.continues)
            .map(|a| {
                if a.excluded {
                    resumed.push(a.cue);
                }
                a.keep();
                (
                    a.voice,
                    a.level.map_or_else(
                        || own_gain(a),
                        |db| level_gain(&limits, db, a.normalize_db, envelope_trim_db(a)),
                    ),
                )
            })
            .collect();
        if back.is_empty() {
            return;
        }
        // As after a GO: something plays on again, which a panic fades.
        self.panic_until = None;
        let c = self.smooth();
        for (v, gain) in back {
            self.take_over(v, Held::Gain);
            self.send(|e| e.ramp(v, gain, KEEP_FADE, c, false));
        }
        for cue in resumed {
            self.resume_duck(cue);
        }
    }

    /// Something new moves `ramp` of voice `voice` (or stops it): the cues
    /// that moved it no longer hold or end that move.
    pub(super) fn take_over(&mut self, voice: VoiceId, ramp: Held) {
        for m in self.fading.iter_mut().flat_map(|f| &mut f.moves) {
            m.over |= m.voice == voice && m.ramp == ramp;
        }
        if let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) {
            a.frozen.retain(|r| *r != ramp);
        }
    }

    /// A move of voice `voice` was ended at these values (`speed`: rate and
    /// pitch): they count as set by the cue that moved it, except where they
    /// are the cue's own.
    pub(super) fn frozen_at(
        &mut self,
        voice: VoiceId,
        ramp: Held,
        envelope: f32,
        pan: f32,
        speed: (f32, f32),
    ) {
        let show = &self.show;
        let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) else { return };
        // Moved again meanwhile: that move's value counts.
        if !a.frozen.contains(&ramp) {
            return;
        }
        let unless_own = |set: f64, own: f64, near: f64| ((set - own).abs() > near).then_some(set);
        match ramp {
            Held::Gain => {
                let volume = gain_to_db(envelope) as f64 + envelope_trim_db(a) - a.normalize_db;
                a.level = unless_own(volume, own_volume(show, a), 0.01);
            }
            Held::Pan => a.pan_set = unless_own(pan as f64, own_pan(show, a), 1e-3),
            Held::Speed => {
                let own = a.speed.clamped();
                let (rate, pitch) = (speed.0 as f64, speed.1 as f64);
                let shift = if own.preserve_pitch { pitch } else { pitch / rate.max(0.01) };
                a.speed_set = SpeedSet {
                    rate: unless_own(rate * 100.0, own.rate, 0.01),
                    transpose: unless_own(12.0 * shift.max(0.01).log2(), own.transpose, 1e-3),
                };
            }
            // See `send_frozen`.
            Held::Send(_) => {}
        }
    }

    /// Ends what the hit cues have not started yet (pre-waits, a group's
    /// later cues, playlist gaps), like a stopped cue.
    fn stop_pending(&mut self, hit: &Hit) {
        match hit {
            Hit::Cues { ids, .. } => self.drop_pending(ids),
            _ => {
                // Playlists waiting in a gap stop as well.
                let show = &self.show;
                self.timers.retain(|t| gap_busses(show, t).is_none_or(|busses| !hit.hits(t.cue, &busses)));
                self.repairs.forget(|cue, _| hit.hits(cue, &cue_busses(show, cue)));
            }
        }
    }

    /// Their chains end with the voices of these cues, with the follow timers.
    fn end_chains(&mut self, voices: &[VoiceId]) {
        let cues: Vec<CueId> =
            self.active.iter().filter(|a| voices.contains(&a.voice)).map(|a| a.cue).collect();
        self.timers.retain(|t| t.kind != TimerKind::Follow || !cues.contains(&t.owner));
    }

    /// The hit cues that run or have something still to come, so that a stop
    /// ends something.
    pub(super) fn still_going(&self, hit: &Hit) -> Vec<CueId> {
        if let Hit::Cues { ids, .. } = hit {
            let waits = |id: CueId| self.timers.iter().any(|t| t.cue == id || t.owner == id);
            let goes = |id: CueId| self.is_running(id) || waits(id) || self.repairs.awaits(id);
            return ids.iter().copied().filter(|id| goes(*id)).collect();
        }
        self.hit_cues(hit).into_iter().chain(self.in_gap(hit)).collect()
    }

    /// The hit playlists that wait in a gap between two items.
    fn in_gap(&self, hit: &Hit) -> impl Iterator<Item = CueId> {
        let waits = |t: &&Timer| gap_busses(&self.show, t).is_some_and(|busses| hit.hits(t.cue, &busses));
        self.timers.iter().filter(waits).map(|t| t.cue)
    }

    /// Groups in which the stop of the cues `stopped` leaves nothing but
    /// voices on their way to a stop start no next cue either. A stop by one
    /// of the group's own cues (`by`) is part of its course: it goes on.
    pub(super) fn end_group_chains(&mut self, stopped: &[CueId], by: Option<CueId>) {
        /// The groups with what is inside them, inner ones first.
        fn groups<'a>(cues: impl IntoIterator<Item = &'a Cue>, out: &mut Vec<(CueId, Vec<CueId>)>) {
            for cue in cues {
                if let CueKind::Group(g) = &cue.kind {
                    groups(&g.cues, out);
                    out.push((cue.id, cue.descendants()));
                }
            }
        }
        if stopped.is_empty() {
            return;
        }
        let mut all = Vec::new();
        groups(self.show.roots(), &mut all);
        let plays_on = |a: &Active| !a.stopping || a.continues;
        for (group, inside) in all {
            if !inside.iter().any(|id| stopped.contains(id)) || by.is_some_and(|by| inside.contains(&by)) {
                continue;
            }
            let goes_on = self.active.iter().any(|a| inside.contains(&a.cue) && plays_on(a))
                || self.timers.iter().any(|t| inside.contains(&t.cue))
                || self.group_follows.iter().any(|f| inside.contains(&f.group))
                || inside.iter().any(|id| self.repairs.awaits(*id))
                // A fade ends with the voices it moves.
                || self.fading.iter().any(|f| {
                    let plays = |voice| self.active.iter().find(|a| a.voice == voice && plays_on(a));
                    inside.contains(&f.cue) && f.goes_on(&self.faders, plays)
                });
            if !goes_on {
                self.group_follows.retain(|f| f.group != group);
                self.timers.retain(|t| t.kind != TimerKind::Follow || t.owner != group);
            }
        }
    }

    /// Stops the hit cues at once (with the short stop blend), also what only rings on of them, and what they
    /// would still start; all: like STOP ALL. `by`: the cue that does it.
    pub(super) fn stop_hit(&mut self, hit: &Hit, by: Option<CueId>) {
        if let Hit::All = hit {
            self.stop_all();
            return;
        }
        let stopped = self.still_going(hit);
        self.stop_pending(hit);
        let voices: Vec<VoiceId> = self
            .active
            .iter_mut()
            .filter(|a| hit.hits(a.cue, &a.busses))
            .map(|a| {
                a.cut_off();
                cancel_follow(a)
            })
            .collect();
        self.end_chains(&voices);
        self.end_group_chains(&stopped, by);
        for v in voices {
            self.take_over(v, Held::Gain);
            self.send(|e| e.stop(v));
        }
        self.stop_tails(|a| hit.hits(a.cue, &a.busses));
        self.end_cut_ducks(by, &stopped);
    }

    /// Starts the chosen cues as part of GO `go` (a sound cue from `from`,
    /// seconds in the file), without moving the playhead; paused ones go
    /// on. A running cue is no second trigger: it plays on, with a warning.
    pub(super) fn start_hit(&mut self, cue: &Cue, hit: &Hit, from: Option<StartFrom>, now: Instant, go: u64) {
        let Hit::Cues { targets, .. } = hit else { return };
        for &target in targets {
            if self.endless == Some((go, now)) {
                return;
            }
            let runs = self.is_running_tree(target) && !self.is_just_stopped(target);
            let told = self.mirror.target(target);
            if told.map_or(!runs, |told| told == Started::Anew) {
                // Like one that starts it by hand: nothing of it, nor of its chain.
                if let Some(cue) = self.show.cue(target).filter(|cue| cue.disarmed) {
                    self.notices.push(Notice::Disarmed { cue: CueName::of(&self.show, cue) });
                    continue;
                }
                // A start cue starting itself (or one that starts it) would never end.
                if self.goto_depth >= GOTO_DEPTH {
                    self.endless = Some((go, now));
                    self.notices.push(Notice::StartLoop { cue: CueName::of(&self.show, cue) });
                    return;
                }
                self.goto_depth += 1;
                self.trigger_from(target, now, false, go, from);
                self.goto_depth -= 1;
                continue;
            }
            let ids = self.with_descendants(target);
            let resumes = || self.is_paused(Some(&ids)) && !self.is_playing(Some(&ids));
            if told.map_or_else(resumes, |told| told == Started::Resumed) {
                self.mirror.note(|| Choice::Started(target, Started::Resumed));
                self.pause(Some(&ids), false, now);
            } else if let Some(cue) = self.show.cue(target) {
                self.mirror.note(|| Choice::Started(target, Started::Refused));
                self.notices.push(Notice::AlreadyRunning { cue: CueName::of(&self.show, cue) });
            }
        }
    }

    pub(super) fn pause_hit(&mut self, hit: &Hit, action: PauseAction, now: Instant) {
        let ids: Option<Vec<CueId>> = match hit {
            Hit::All => None,
            Hit::Cues { ids, .. } => Some(ids.clone()),
            Hit::Bus(_) => {
                let mut ids = self.hit_cues(hit);
                // Playlists waiting in a gap that go to the bus too.
                ids.extend(self.in_gap(hit));
                Some(ids)
            }
        };
        let pause = match action {
            PauseAction::Pause => true,
            PauseAction::Resume => false,
            PauseAction::Toggle => match hit {
                Hit::Bus(_) => {
                    self.is_playing(ids.as_deref())
                        || (!self.is_paused(ids.as_deref())
                            && self.tails.iter().any(|a| hit.hits(a.cue, &a.busses) && a.paused_at.is_none()))
                }
                _ => self.toggle_pauses(ids.as_deref()),
            },
        };
        let pause = if action == PauseAction::Toggle { self.mirror.pauses(pause) } else { pause };
        self.pause(ids.as_deref(), pause, now);
        // (What rings on there of cues that no longer run.)
        self.pause_tails(|a| hit.hits(a.cue, &a.busses), pause, now);
    }

    /// Applies a volume cue (a step is added to each target's current level,
    /// between the show's limits) and returns how long it takes and what it fades of which voices.
    /// No running target counts as success. `by`: the cue that does it. `late`: it was due so long ago (see
    /// [`Runner::replay_on_live`]); its fades are shorter by that.
    pub(super) fn apply_volume(
        &mut self,
        hit: &Hit,
        f: &VolumeCue,
        by: Option<CueId>,
        now: Instant,
        late: Duration,
    ) -> (Duration, Vec<(VoiceId, Held)>) {
        let mut longest = Duration::ZERO;
        let stop = f.action == VolumeAction::FadeOut;
        let stopped = if stop { self.still_going(hit) } else { Vec::new() };
        // Before the voices are marked as stopping: it ends the moves of the
        // hit cues, also those to a stop.
        if stop {
            self.stop_pending(hit);
        }
        if !stop {
            let by = f.action == VolumeAction::FadeBy;
            self.warn_stopping(hit, if by { FadingIgnores::FadeByStep } else { FadingIgnores::FadeToLevel });
        }
        let show = &self.show;
        let targets: Vec<(VoiceId, VoiceName, f64, f64, f64, f64, bool)> = (self.active.iter_mut())
            .chain(&mut self.tails)
            // "Fade to" would undo a fade to a stop.
            .filter(|a| hit.hits(a.cue, &a.busses) && (stop || (!a.stopping && a.sounds())))
            // "Fade to" leaves the cue running, so what follows it stays.
            .map(|a| {
                let current = a.level.unwrap_or_else(|| own_volume(show, a));
                a.stopping |= stop;
                (
                    if stop { cancel_follow(a) } else { a.voice },
                    a.name(),
                    a.fade_out,
                    envelope_trim_db(a),
                    a.normalize_db,
                    current,
                    a.paused_at.is_none() && !a.rings,
                )
            })
            .collect();
        let voices: Vec<VoiceId> = targets.iter().map(|(voice, ..)| *voice).collect();
        if stop {
            self.end_chains(&voices);
            self.end_group_chains(&stopped, by);
        }
        let c = self.curve(&f.curve);
        let mut moved = Vec::new();
        for (voice, name, own_fade, trim_db, normalize_db, current, plays) in targets {
            let d = secs(f.duration.unwrap_or(own_fade)).saturating_sub(late);
            let slots = self.fade_sends(voice, f, d, c);
            // The engine applies a fade to a paused voice at once. What only rings on is moved as well, but the cue does
            // not take its time for it.
            if plays && (f.fades_level() || !slots.is_empty()) {
                longest = longest.max(d);
            }
            moved.extend(slots.into_iter().map(|slot| (voice, Held::Send(slot))));
            if !f.fades_level() {
                continue;
            }
            self.take_over(voice, Held::Gain);
            moved.push((voice, Held::Gain));
            match f.action {
                VolumeAction::FadeTo | VolumeAction::FadeBy => {
                    let volume = if f.action == VolumeAction::FadeBy {
                        // From silence, a step up starts at the minimum; below it
                        // nothing is counted that steps up would have to undo.
                        let min = self.show.level_limits.min_db;
                        let to = (current.max(min) + f.volume_db.unwrap_or(0.0)).max(min);
                        self.mirror.value(|| ValueOf::Level(name), to)
                    } else {
                        f.volume_db.unwrap_or(f64::NEG_INFINITY)
                    };
                    let volume = volume.min(self.show.level_limits.max_db);
                    let gain = level_gain(&self.show.level_limits, volume, normalize_db, trim_db);
                    if let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) {
                        a.level = Some(volume);
                    }
                    self.send(|e| e.ramp(voice, gain, d, c, false));
                }
                VolumeAction::FadeOut => {
                    if let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) {
                        a.fade_to_stop(d, now);
                    }
                    self.send(|e| e.fade_out(voice, d, c));
                }
            }
        }
        self.end_cut_ducks(by, &[]);
        (longest, moved)
    }

    /// Fades the sends volume cue `f` names over `d`, those voice `voice` goes to; a step of 0 leaves one as it is
    /// going. Returns the slots of those that move.
    fn fade_sends(&mut self, voice: VoiceId, f: &VolumeCue, d: Duration, curve: Curve) -> Vec<usize> {
        let (least, most) = f.send_range().into_inner();
        let min = self.show.level_limits.min_db;
        let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) else { return Vec::new() };
        let mut moves = Vec::new();
        for send in f.faded_sends() {
            // (A deleted cue may still go to a bus that is gone too.)
            let own = a.busses.iter().find(|own| own.bus == send.bus && self.show.bus(&own.bus).is_some());
            let Some(own) = own.cloned() else { continue };
            let mut level_db = send.level_db.clamp(least, most);
            if f.action == VolumeAction::FadeBy {
                if level_db == 0.0 {
                    continue;
                }
                let going = a.live_send(&own.bus).map_or(own.level_db, |live| live.level_db);
                let to = || ValueOf::Send(a.name(), own.bus.clone());
                level_db = self.mirror.value(to, send_step(going, level_db, min));
            }
            let gain = send_gain(level_db);
            // One without a slot is silent, and gets this gain with its slot.
            moves.extend(self.slots.slot_of(&own.bus).map(|slot| (slot, gain)));
            a.set_live_send(LiveSend { own, level_db, gain });
        }
        for &(slot, gain) in &moves {
            self.move_send(voice, slot, gain, d, curve);
        }
        moves.into_iter().map(|(slot, _)| slot).collect()
    }

    /// Warns about chosen targets fading out to a stop, which the action leaves
    /// alone (it would undo the stop); like starting a running cue. Targets
    /// "all" and a bus take such cues in by nature and stay quiet.
    fn warn_stopping(&mut self, hit: &Hit, ignores: FadingIgnores) {
        let Hit::Cues { ids, .. } = hit else { return };
        let mut fading: Vec<CueId> = Vec::new();
        for a in self.active.iter().filter(|a| a.stopping && ids.contains(&a.cue)) {
            if !fading.contains(&a.cue) {
                fading.push(a.cue);
            }
        }
        for id in fading {
            if let Some(cue) = self.show.cue(id) {
                self.notices.push(Notice::FadingNoEffect { cue: CueName::of(&self.show, cue), ignores });
            }
        }
    }

    /// Moves the balance of the hit cues to `pan` over `d`; returns the
    /// voices it moves.
    pub(super) fn apply_pan(
        &mut self,
        hit: &Hit,
        pan: f64,
        relative: bool,
        d: Duration,
        curve: &FadeCurve,
    ) -> Vec<VoiceId> {
        let pan = if pan.is_nan() { 0.0 } else { pan };
        let mirror = &mut self.mirror;
        let moves: Vec<(VoiceId, f64)> = (self.active.iter_mut())
            .chain(&mut self.tails)
            .filter(|a| a.sounds() && hit.hits(a.cue, &a.busses))
            .map(|a| {
                let to = if relative { a.pan_set.unwrap_or(a.pan) + pan } else { pan };
                let mut to = to.clamp(-1.0, 1.0);
                if relative {
                    to = mirror.value(|| ValueOf::Pan(a.name()), to);
                }
                // Steps from the item's own pan carry over as steps; a value set (a cue's) as that value.
                a.pan_offset = relative && (a.pan_set.is_none() || a.pan_offset);
                a.pan_set = Some(to);
                (a.voice, to)
            })
            .collect();
        let curve = Curve::amplitude(engine_shape(&curve.shape));
        // A jump would click.
        let d = d.max(PARAM_SMOOTHING);
        for &(v, to) in &moves {
            self.take_over(v, Held::Pan);
            self.send(|e| e.pan_to(v, to as f32, d, curve));
        }
        moves.into_iter().map(|(v, _)| v).collect()
    }

    /// Moves rate and transposition of the hit cues (each `None` part stays;
    /// with `relative` both are added to each cue's current ones) over
    /// `d`; whether the pitch follows the rate is each cue's own setting.
    /// Returns the voices it moves. A live cue has neither.
    pub(super) fn apply_rate(
        &mut self,
        hit: &Hit,
        set: SpeedSet,
        relative: bool,
        d: Duration,
        curve: &FadeCurve,
    ) -> Vec<VoiceId> {
        let set = SpeedSet {
            rate: set.rate.filter(|r| !r.is_nan()),
            transpose: set.transpose.filter(|t| !t.is_nan()),
        };
        let mirror = &mut self.mirror;
        let moves: Vec<(VoiceId, f32, f32)> = self
            .active
            .iter_mut()
            .filter(|a| a.plays_file() && hit.hits(a.cue, &a.busses))
            .map(|a| {
                let current = a.speed_set.over(a.speed).clamped();
                let rate = set.rate.map(|r| match relative {
                    true => mirror.value(|| ValueOf::Rate(a.name()), current.rate + r),
                    false => r,
                });
                // A step stays in the range, so nothing beyond it is counted that steps back would have to undo.
                let transpose = set.transpose.map(|t| match relative {
                    true => mirror.value(
                        || ValueOf::Transpose(a.name()),
                        (current.transpose + t).clamp(-TRANSPOSE_MAX, TRANSPOSE_MAX),
                    ),
                    false => t,
                });
                if rate.is_some() {
                    a.rate_offset = relative && (a.speed_set.rate.is_none() || a.rate_offset);
                }
                a.speed_set = SpeedSet {
                    rate: rate.map(|r| r.clamp(RATE_MIN, RATE_MAX)).or(a.speed_set.rate),
                    transpose: transpose.or(a.speed_set.transpose),
                };
                a.speed_moved = true;
                let (rate, pitch) = a.speed_set.over(a.speed).factors();
                (a.voice, rate as f32, pitch as f32)
            })
            .collect();
        let curve = Curve::amplitude(engine_shape(&curve.shape));
        // A jump would click.
        let d = d.max(PARAM_SMOOTHING);
        for &(v, rate, pitch) in &moves {
            self.take_over(v, Held::Speed);
            let pitch = self.pitch_for(v, rate, pitch);
            self.send(|e| e.speed_to(v, rate, pitch, d, curve));
        }
        moves.into_iter().map(|(v, ..)| v).collect()
    }

    /// Brings the level and pan of the hit cues, and what was moved of their
    /// speed, sends and effects, back to their cues' own over `d`; cues fading out to a stop are left alone. Returns the
    /// voices it moves, and those whose effects it moves.
    pub(super) fn apply_reset(&mut self, hit: &Hit, d: Duration) -> (Vec<(VoiceId, Held)>, Vec<ChainMove>) {
        self.warn_stopping(hit, FadingIgnores::Reset);
        let show = &self.show;
        /// Where a voice goes back to: gain, pan, rate and pitch if a rate
        /// cue moved them, and the sends (by slot) volume cues moved.
        type Back = (VoiceId, f32, f32, Option<(f32, f32)>, Vec<(usize, f32)>);
        let (slots, now) = (&self.slots, self.clock());
        let targets: Vec<Back> = (self.active.iter_mut())
            .chain(&mut self.tails)
            .filter(|a| !a.stopping && a.sounds() && hit.hits(a.cue, &a.busses))
            .map(|a| {
                a.level = None;
                (a.pan_set, a.pan_offset, a.rate_offset) = (None, false, false);
                let pan = own_pan(show, a);
                let gain = own_gain(a);
                // Rate and transposition back to the cue's own, if a rate cue moved them.
                let speed = (a.speed_set != SpeedSet::default()).then(|| {
                    a.speed_set = SpeedSet::default();
                    let (rate, pitch) = a.speed.factors();
                    (rate as f32, pitch as f32)
                });
                let sends = (a.busses.iter())
                    .filter_map(|own| Some((slots.slot_of(&own.bus)?, own)))
                    .filter(|(slot, own)| {
                        // Also one on its way back already.
                        let moves = a.send_ends(*slot) || !a.send_left(*slot, now).is_zero();
                        moves || a.live_send(&own.bus).is_some()
                    })
                    .map(|(slot, own)| (slot, send_gain(own.level_db)))
                    .collect();
                a.live_sends.clear();
                (a.voice, gain, pan.clamp(-1.0, 1.0) as f32, speed, sends)
            })
            .collect();
        let d = d.max(PARAM_SMOOTHING);
        let c = self.smooth();
        let voices: Vec<VoiceId> = targets.iter().map(|(voice, ..)| *voice).collect();
        let chains = self.reset_effects(&voices, d);
        let mut moved = Vec::new();
        for (v, gain, pan, speed, sends) in targets {
            self.take_over(v, Held::Gain);
            self.take_over(v, Held::Pan);
            self.send(|e| e.ramp(v, gain, d, c, false));
            self.send(|e| e.pan_to(v, pan, d, Curve::S));
            moved.extend([(v, Held::Gain), (v, Held::Pan)]);
            if let Some((rate, pitch)) = speed {
                self.take_over(v, Held::Speed);
                let pitch = self.pitch_for(v, rate, pitch);
                self.send(|e| e.speed_to(v, rate, pitch, d, Curve::S));
                moved.push((v, Held::Speed));
            }
            for (slot, gain) in sends {
                self.move_send(v, slot, gain, d, c);
                moved.push((v, Held::Send(slot)));
            }
        }
        (moved, chains)
    }

    /// Jumps within the hit cues' voices; a playlist only relative, within
    /// its current item.
    pub(super) fn apply_position(&mut self, hit: &Hit, to: PositionTo, crossfade: u32, now: Instant) {
        if let Some(places) = self.mirror.jump() {
            return self.jump_as_told(&places, now, crossfade);
        }
        let rate = self.engine.config().sample_rate as f64;
        let mut seeks = Vec::new();
        let mut missing = Vec::new();
        for a in self.active.iter().filter(|a| hit.hits(a.cue, &a.busses)) {
            match position_target(&self.show, a, to, rate) {
                Some(Some(t)) => seeks.push((a.voice, t, None)),
                Some(None) => missing.push(a.cue),
                None => {}
            }
        }
        for cue in missing {
            if let Some(c) = self.show.cue(cue) {
                self.notices.push(Notice::MarkMissing { cue: CueName::of(&self.show, c) });
            }
        }
        self.seek_voices(&seeks, now, crossfade);
    }

    /// Moves a running cue to the frame `to` returns (given `by` seconds in
    /// frames). Of a live cue only the time elapsed moves, and only if it has a duration.
    pub(super) fn jump(&mut self, id: CueId, now: Instant, by: f64, to: impl Fn(&Active, usize) -> usize) {
        let rate = self.engine.config().sample_rate as f64;
        let step = frames_of(by, rate);
        let ids = self.with_descendants(id);
        let hit = self.active.iter().filter(|a| ids.contains(&a.cue) && !a.is_endless());
        let seeks: Vec<_> = hit.map(|a| (a.voice, to(a, step), None)).collect();
        let crossfade = self.engine.frames(JUMP_CROSSFADE);
        self.seek_voices(&seeks, now, crossfade);
    }

    /// Moves voices to frames; vamps jumped over count as left, and a
    /// jump back before vamps left already holds there again (as does a
    /// counted loop left early). What it comes to is told with the frame, or
    /// goes by where the voice is.
    pub(super) fn seek_voices(
        &mut self,
        seeks: &[(VoiceId, usize, Option<Place>)],
        now: Instant,
        crossfade: u32,
    ) {
        let rate = self.engine.config().sample_rate as f64;
        let mut sends = Vec::new();
        let mut places = Vec::new();
        for &(voice, to, told) in seeks {
            let Some(a) = self.active.iter_mut().find(|a| a.voice == voice) else { continue };
            let target = to.min(a.end_frame);
            let at = a.paused_at.unwrap_or(now);
            // (One before it that is not heard yet never will be.)
            let unheard = a.seeks.since.take();
            if let Some(since) = unheard {
                a.leave_out_wait(at.saturating_duration_since(since));
            }
            // Elapsed time follows the jump (in real time at the cue's rate).
            // (From where it is by now, not at the last report.)
            let runs = a.started.is_some() && a.paused_at.is_none() && a.gap.is_none();
            let since_report = if runs { carried_on(a.frame_at, now) } else { 0.0 };
            let delta =
                (target as f64 - a.frame as f64) / rate / (a.rate_now as f64).max(0.01) - since_report;
            if let Some(started) = a.started {
                a.started = Some(if delta >= 0.0 {
                    started.checked_sub(secs(delta)).unwrap_or(started)
                } else {
                    (started + secs(-delta)).min(at)
                });
            }
            if let Some(told) = told {
                a.started = a.started.map(|started| at.checked_sub(secs(told.elapsed)).unwrap_or(started));
            }
            let back = told.map_or(target < a.frame, |told| told.back);
            let elapsed =
                a.started.map_or(0.0, |started| at.saturating_duration_since(started).as_secs_f64());
            places.push(Place { voice: a.name(), secs: target as f64 / rate, back, elapsed });
            let passed = a.loops.iter().filter(|l| l.repeats.is_none() && l.end <= target).count();
            let exits = if back { passed } else { a.exits.max(passed) };
            // It may only just have begun, so that it is there: another jump would be heard. (A stretched one is read well
            // ahead of what is heard: there it goes back by all of that, so it has to here.)
            let near = (target as f64 - a.frame as f64).abs() < THERE * rate && !a.stretched;
            if told.is_some()
                && near
                && (exits, a.cut_short && !back) == (a.exits, a.cut_short)
                && a.pass.is_none()
            {
                a.seeks.since = unheard.map(|_| at);
                continue;
            }
            a.exits = exits;
            a.repeated = a.repeated_at(target);
            // A counted loop left early holds again for the passes it had
            // left (the engine keeps its pass).
            a.cut_short &= !back;
            if self.forward.is_some() {
                (a.frame, a.frame_at) = (target, Some(now));
            } else {
                (a.frame, a.frame_at, a.gap) = (target, None, None);
                a.seeks.send(at);
            }
            // What lies from there on comes (again).
            a.triggers_told = None;
            sends.push((a.voice, target, back));
        }
        self.mirror.note(|| Choice::Jump(places));
        for (v, frame, back) in sends {
            self.no_longer_there(v);
            self.send(
                |e| if back { e.seek_rearming(v, frame, crossfade) } else { e.seek(v, frame, crossfade) },
            );
        }
    }

    /// Leaves the innermost loop or vamp (or all of them) of the running
    /// cues `ids`: the next vamp not yet released, an endless loop, or a
    /// counted loop with passes left (it ends after the pass it is on; on
    /// its last pass there is nothing to leave). None running counts as
    /// success. Exit-loop cues and second triggers share it. Returns the
    /// voices that leave a loop.
    pub(super) fn exit_loops(&mut self, ids: &[CueId], exit: ExitLoop) -> Vec<VoiceId> {
        if let Some(left) = self.mirror.left() {
            return self.exit_as_told(left, exit);
        }
        let all = exit.level == LoopLevel::All;
        let leaves = |a: &Active| ids.contains(&a.cue) && (a.exits < a.open_loops || a.counted_left());
        let mut left: Vec<Left> = Vec::new();
        if self.mirror.call.is_some() {
            let now = self.clock();
            left.extend(self.active.iter().filter(|a| leaves(a)).map(|a| {
                let (pass, secs) = self.pass_of(a, now);
                Left { voice: a.name(), exits: 0, cut_short: false, pass, secs }
            }));
        }
        let voices: Vec<VoiceId> = self
            .active
            .iter_mut()
            .filter(|a| leaves(a))
            .map(|a| {
                if a.exits < a.open_loops {
                    a.exits = if all { a.open_loops } else { a.exits + 1 };
                } else {
                    a.cut_short = true;
                }
                if let Some(left) = left.iter_mut().find(|left| left.voice == a.name()) {
                    (left.exits, left.cut_short) = (a.exits, a.cut_short);
                }
                a.voice
            })
            .collect();
        self.mirror.note(|| Choice::Left(left));
        for &v in &voices {
            self.send_exit(v, exit);
        }
        voices
    }

    pub(super) fn send_exit(&mut self, voice: VoiceId, exit: ExitLoop) {
        let (all, stop) = (exit.level == LoopLevel::All, exit.stop);
        // (Before the loop, or in the silence after a pass, there is no mark to leave it at.)
        let inside = self.active.iter().find(|a| a.voice == voice).is_some_and(|a| {
            let around = |region: &LoopRegion| (region.start..region.end).contains(&a.frame);
            a.gap.is_none() && a.loops.iter().any(around)
        });
        let at_mark = inside && exit.mode == ExitMode::NextMark;
        self.ways.leave(voice, Leaving { at_mark, stop });
        let exit = match exit.mode {
            ExitMode::LoopEnd => LoopExit::AtLoopEnd,
            ExitMode::NextMark => {
                LoopExit::AtNextMark { crossfade_frames: self.engine.frames(LOOP_CROSSFADE) }
            }
            ExitMode::Immediate => {
                LoopExit::Immediate { crossfade_frames: self.engine.frames(EXIT_CROSSFADE) }
            }
        };
        self.send(|e| e.exit_loop(voice, exit, all, stop));
    }

    /// Fades one cue out and stops it, or what rings on of it, over `time` seconds or else its own fade-out time
    /// (FADE ALL time if 0), along the curve of FADE ALL.
    pub(super) fn fade_cue(&mut self, id: CueId, time: Option<f64>, now: Instant) {
        let hit = self.cue_hit(id);
        let ids = self.hit_cues(&hit);
        let stopped = self.still_going(&hit);
        // What follows it does not start any more: the operator broke off the chain.
        self.drop_pending(&ids);
        let fade_all = self.settings.fade_all;
        // Voices already on their way out keep their fade: starting
        // it anew from the current level would only drag it out.
        let running = self.active.iter().chain(&self.tails).any(|a| ids.contains(&a.cue));
        // A playlist on its way to its next item ends with that fade instead.
        let mut ended = false;
        for a in self.active.iter_mut().filter(|a| ids.contains(&a.cue) && a.stopping && a.continues) {
            a.end_items();
            ended = true;
        }
        let voices: Vec<_> = (self.active.iter_mut())
            .chain(&mut self.tails)
            .filter(|a| ids.contains(&a.cue) && !a.stopping)
            .map(|a| {
                let own = if a.fade_out > 0.0 { a.fade_out } else { fade_all };
                let d = secs(time.unwrap_or(own));
                a.fade_to_stop(d, now);
                (cancel_follow(a), d)
            })
            .collect();
        if running
            && voices.is_empty()
            && !ended
            && let Some(cue) = self.show.cue(id)
        {
            self.notices.push(Notice::AlreadyFading { cue: CueName::of(&self.show, cue) });
        }
        self.end_group_chains(&stopped, None);
        let c = self.curve(&self.settings.fade_all_curve);
        for (v, d) in voices {
            self.take_over(v, Held::Gain);
            self.send(|e| e.fade_out(v, d, c));
        }
        self.end_cut_ducks(None, &stopped);
    }
}

/// Where a position cue's `to` moves voice `a` (inside its start–end), at
/// `rate` frames a second. `None`: the voice is not moved (a playlist moves
/// only relative, a live cue not at all); `Some(None)`: the mark it names does not exist.
pub(super) fn position_target(show: &Show, a: &Active, to: PositionTo, rate: f64) -> Option<Option<usize>> {
    if !a.plays_file() {
        return None;
    }
    let frames = |secs: f64| frames_of(secs, rate);
    let marks: Vec<usize> = match show.cue(a.cue).map(|c| &c.kind) {
        Some(CueKind::Sound(s)) if a.item.is_none() => {
            let mut marks: Vec<usize> = s.jump_marks().into_iter().map(frames).collect();
            marks.sort_unstable();
            marks
        }
        _ if matches!(to, PositionTo::Relative { .. }) => Vec::new(),
        _ => return None,
    };
    let target = match to {
        PositionTo::Absolute { secs } => Some(frames(secs)),
        PositionTo::Relative { secs } if secs >= 0.0 => Some(a.frame + frames(secs)),
        PositionTo::Relative { secs } => Some(a.frame.saturating_sub(frames(-secs))),
        PositionTo::Mark { index } => marks.get(index.wrapping_sub(1)).copied(),
        PositionTo::NextMark => marks.iter().copied().find(|&m| m > a.frame),
        PositionTo::PreviousMark => {
            // Right after a mark, the one before it (like a player's "back").
            let before = a.frame.saturating_sub(frames(PREVIOUS_MARK_GRACE));
            marks.iter().copied().rev().find(|&m| m < before)
        }
    };
    Some(target.map(|t| t.clamp(a.start_frame, a.end_frame)))
}
