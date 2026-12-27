//! The busses while the show runs: their faders, the sends of the voices into them, and the meters.

use std::time::{Duration, Instant};

use jq_engine::{Curve, Held, PARAM_SMOOTHING, VoiceId, db_to_gain};
use jq_show::{BusSend, CueId, EffectId, FadeCurve, SILENCE_DB, VolumeAction, VolumeCue};

use super::active::{BusMove, FadeLeft, Fading, Way, find_voice};
use super::effects::effects_of;
use super::ways::Noted;
use super::{Runner, curve_from, secs, time_of};
use crate::busses::{LiveSend, send_gain};
use crate::faders::{self, BusLog, Done, Step};
use crate::forward::Voices;
use crate::meters::{LevelMeter, MeterOf};
use crate::mirror::ValueOf;
use crate::notice::Notice;
use crate::settings::OutputMatrix;

/// How long the engine has to tell where it ended the move of a send before it is asked again (its answer is lost if
/// nobody took its reports for long).
const FREEZE_ANSWER: Duration = Duration::from_secs(1);

/// What the engine is told of one send of a voice.
#[derive(Clone, Copy, Debug)]
pub(super) enum SendTold {
    /// Moves it to this gain, in the time its [`super::active::SendWay`] has left.
    Move(f32, Curve),
    Hold(bool),
    Freeze,
}

/// What the engine's queue had no room for, sent by the next [`Runner::tick`] that finds some.
pub(super) struct LostSend {
    voice: VoiceId,
    slot: usize,
    told: SendTold,
}

impl Runner {
    /// Brings the engine's busses and matrix in line with the show and the settings; only what changed is sent (see
    /// [`crate::busses::Slots`]).
    pub(super) fn sync_busses(&mut self) {
        // Told once; [`Runner::tick`] tries again.
        let known = self.slots.is_behind();
        let (active, tails, now) = (&self.active, &self.tails, self.now);
        let in_use = |slot| active.iter().chain(tails).any(|a| a.uses_slot(slot, now));
        let (show, faders, settings) = (&self.show, &mut self.faders, &self.settings);
        let synced = self.slots.sync(show, faders, settings, &mut self.engine, self.now, in_use);
        self.faders.changed = false;
        self.end_gone_meters();
        if let Err(e) = synced
            && !known
        {
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
        if self.slots.take_moved() {
            // Their side-chains may go by a bus that came or went.
            self.sync_effects();
        }
    }

    /// The meters of what is gone go to 0.
    pub(super) fn end_gone_meters(&mut self) {
        let (slots, inputs, ducks) = (&self.slots, &self.inputs, &self.ducks);
        let (show, preview, reduced) = (&self.show, self.preview.as_ref(), &self.reduced);
        self.meters.retain(|of| match of {
            MeterOf::Bus(bus) => slots.has(bus),
            MeterOf::Input(input) => inputs.has(input),
            MeterOf::Channel(_) => true,
            MeterOf::Key(cue) => ducks.listens_to(*cue),
            MeterOf::CueEffect(cue, effect) => {
                let voices = reduced.iter().filter(|(of, _)| of == cue);
                let added = |voice: VoiceId| {
                    let mut heard = self.active.iter().chain(&self.tails);
                    heard.any(|a| a.voice == voice && a.live_effects.added(*effect).is_some())
                };
                let own = || effects_of(show, preview, *cue).iter().any(|own| own.id == *effect);
                voices.into_iter().any(|(_, voice)| own() || added(*voice))
            }
            MeterOf::BusEffect(bus, effect) => {
                show.bus(bus).is_some_and(|bus| self.faders.effect_of(bus, *effect).is_some())
                    && slots.has(bus)
            }
        });
    }

    /// Tells the engine of faders and mutes moved since the last tick, before something else is done: a cue started
    /// after them finds them set. (Those of a fast-forward are none of the engine's.)
    pub(super) fn flush_busses(&mut self) {
        if self.faders.changed && self.forward.is_none() {
            self.sync_busses();
        }
    }

    /// [`super::Control::BusLevel`].
    pub(super) fn move_bus(&mut self, id: &str, db: f64, fade: f64, relative: bool) {
        if !is_level(db, relative) {
            return;
        }
        self.step_bus(id, Step { db, relative }, fade, &FadeCurve::default());
    }

    /// Moves a bus's fader over `fade` seconds (at once, but smoothly, if that is no time). A step counts from where
    /// the fader is going. Returns the move's number; `None` if the show has no such bus.
    fn step_bus(&mut self, id: &str, step: Step, fade: f64, curve: &FadeCurve) -> Option<u64> {
        let saved = self.show.bus(id)?.level_db;
        let limits = self.show.level_limits.of_busses();
        let time = (fade.is_finite() && fade > 0.0)
            .then(|| (secs(fade).max(PARAM_SMOOTHING), curve_from(curve, limits.min_db)));
        let mut level = step.level(self.faders.get(id).level(saved, limits), limits);
        if step.relative {
            level = self.mirror.value(|| ValueOf::Bus(id.to_owned()), level);
        }
        let number = self.faders.set_level(id, Some(level), time);
        self.note_bus(id, Done::Moved(number, step, time));
        Some(number)
    }

    /// In a fast-forward: what is done to a bus, for when it plays.
    fn note_bus(&mut self, bus: &str, done: Done) {
        if let Some(virtual_engine) = &self.forward {
            self.bus_log.note(bus, virtual_engine.clock(), done);
        }
    }

    /// A volume cue moves the fader of `bus`: returns how long it takes. A bus the show does not have (any more) takes
    /// no time, so the chain goes on.
    pub(super) fn fade_bus(
        &mut self,
        id: CueId,
        bus: &str,
        f: &VolumeCue,
        now: Instant,
        go: u64,
    ) -> Duration {
        let relative = f.action == VolumeAction::FadeBy;
        let db = f.volume_db.unwrap_or(if relative { 0.0 } else { f64::NEG_INFINITY });
        let duration = f.duration.unwrap_or(0.0);
        let Some(number) = self.step_bus(bus, Step { db, relative }, duration, &f.curve) else {
            return Duration::ZERO;
        };
        let duration = secs(duration);
        self.fading_for(id, now, go, duration, Vec::new(), Vec::new());
        if !duration.is_zero()
            && let Some(fading) = self.fading.last_mut()
        {
            fading.bus = Some(BusMove { bus: bus.to_owned(), id: Some(number), loaded: false });
        }
        // What the same GO starts next finds the bus on its way.
        self.flush_busses();
        duration
    }

    /// The cues that fade busses let the faders stand while they are paused.
    pub(super) fn hold_busses(&mut self) {
        let mut noted = Vec::new();
        for f in &self.fading {
            let Some(bus) = f.bus.as_ref().and_then(|bus| bus.moving(&self.faders)) else { continue };
            let held = f.paused_at.is_some();
            if self.faders.get(bus).last.held != held {
                noted.push((bus.to_owned(), held));
            }
        }
        for (bus, held) in noted {
            self.faders.hold(&bus, held);
            self.note_bus(&bus, Done::Held(held));
        }
        self.flush_busses();
    }

    /// A cue that faded a bus was ended: the fader stays where it is.
    pub(super) fn freeze_bus(&mut self, ended: &BusMove) {
        if ended.loaded {
            if let (Some(held), Some(id)) = (&mut self.held_effects, ended.id) {
                held.busses.end_move(&ended.bus, id);
            }
            return;
        }
        let Some(id) = ended.moving(&self.faders) else { return };
        if self.forward.is_some() {
            // (A new move, so the one that ended is over.)
            self.faders.freeze(id, None);
            self.note_bus(id, Done::Frozen);
            return;
        }
        // Without a fade under way it has arrived.
        let Some((gain, _)) = self.slots.fade(id, &self.faders.get(id).last, self.now) else { return };
        self.faders.freeze(id, self.live_level(id, gain));
        self.flush_busses();
    }

    /// The live level of a bus whose fader was found at `gain`: none if that is the saved one.
    fn live_level(&self, bus: &str, gain: f32) -> Option<f64> {
        let saved = self.show.bus(bus)?.level_db;
        let saved = self.show.level_limits.of_busses().level(saved, 0.0).unwrap_or(SILENCE_DB);
        Some(faders::level_of(gain)).filter(|level| (level - saved).abs() > 0.01)
    }

    /// Where the engine ended the way of the bus in `slot` ([`Runner::freeze_bus`]).
    pub(super) fn bus_frozen(&mut self, slot: usize, gain: f32) {
        let Some((bus, id)) = self.slots.frozen_at(slot, gain, self.now) else { return };
        let Some(saved) = self.show.bus(&bus).map(|bus| bus.level_db) else { return };
        if self.faders.get(&bus).last.id == id {
            let level = self.live_level(&bus, gain);
            self.faders.frozen_at(&bus, id, level);
            let gain = self.faders.get(&bus).gain(saved, self.show.level_limits.of_busses());
            self.slots.settle(&bus, gain);
        }
    }

    /// Does to the busses what the cues on the way of the load `go` did to them, from where they stand now. The fades
    /// still under way among `fading`, which came from the load, move them from now on. So with their effects.
    pub(super) fn play_bus_log(&mut self, log: &BusLog, go: u64, fading: &mut [Fading]) {
        let limits = self.show.level_limits.of_busses();
        for id in log.busses() {
            let last = self.show.bus(&id).map(|bus| bus.level_db).map(|saved| {
                let fader = self.faders.get(&id);
                let gain = self.slots.gain(&id, self.now).unwrap_or_else(|| fader.gain(saved, limits));
                let level = fader.level(saved, limits);
                let played = log.play(&id, gain, level, limits, |time| self.engine.frames(time));
                let left = time_of(played.ramp.left(), self.engine.config().sample_rate);
                let sounds = self.sounds_beside(&id, go);
                let stands = fading.iter().any(|f| {
                    f.paused_at.is_some() && f.bus.as_ref().is_some_and(|b| b.loaded && b.bus == id)
                });
                let mut start = played.ramp;
                if sounds && !stands {
                    // Where the fade is once the fader has got to it.
                    start.skip(self.engine.frames(PARAM_SMOOTHING).into());
                }
                let time = (!start.is_done()).then_some((left, played.curve));
                let way = faders::Move {
                    time,
                    from: (time.is_some() || !sounds).then(|| start.value()),
                    smooth: sounds,
                    ..faders::Move::default()
                };
                (played.last, self.faders.set(&id, Some(played.level), way))
            });
            for bus in fading.iter_mut().filter_map(|f| f.bus.as_mut()).filter(|b| b.loaded && b.bus == id) {
                let number = last.and_then(|(of, number)| (of.is_some() && of == bus.id).then_some(number));
                (bus.id, bus.loaded) = (number, false);
            }
        }
        for id in log.effect_busses() {
            let sounds = self.sounds_beside(&id, go);
            if let Some(bus) = self.show.bus(&id) {
                let (steps, live) = (log.effects_of(&id), self.faders.effects_mut(&id));
                let effects = live.replay(&bus.effects, &steps, sounds, self.now);
                if !effects.is_empty() {
                    self.notices.push(Notice::BusEffectsNotAdded { bus: bus.name.clone(), effects });
                }
            }
        }
        for chain in fading.iter_mut().flat_map(|f| &mut f.chains) {
            chain.loaded = false;
        }
    }

    /// Something plays on a bus already that is none of the load `go`: it must not click, while what the load starts is
    /// at its level at once.
    fn sounds_beside(&self, bus: &str, go: u64) -> bool {
        self.slots.slot_of(bus).is_some_and(|slot| {
            let voices = self.active.iter().chain(&self.tails);
            let mut playing = voices.filter(|a| a.go != go && a.paused_at.is_none());
            playing.any(|a| a.uses_slot(slot, self.now))
        })
    }

    /// The saved level of a bus was set, if only to what it was: it takes the place of a live one.
    pub fn follow_saved_level(&mut self, bus: &str) {
        self.saved_again(bus, None);
        self.faders.set_level(bus, None, None);
    }

    /// The saved switch of an effect of a bus was set, if only to what it was: it takes the place of a live one.
    pub fn follow_saved_effect(&mut self, bus: &str, effect: EffectId) {
        self.saved_again(bus, Some(effect));
        let effects = self.show.bus(bus).map_or(&[][..], |bus| &bus.effects);
        if let Some(effect) = effects.iter().find(|own| own.id == effect) {
            self.faders.switch_effect(bus, effect, None, self.now);
        }
    }

    /// Whether [`Runner::take_meters`] has something new.
    pub fn has_meters(&self) -> bool {
        self.meters.is_due()
    }

    /// The peaks of the busses, channels and keys since the last call, the loudest of each. Of one that fell silent
    /// meanwhile the next call gives the 0.
    pub fn take_meters(&mut self) -> Vec<LevelMeter> {
        self.meters.take()
    }

    /// Whether a meter is up: more is to come from the engine, or to be taken.
    pub fn is_metering(&self) -> bool {
        self.meters.is_up()
    }

    /// The runner ends: the meters still up go to 0.
    pub fn end_meters(&mut self) -> Vec<LevelMeter> {
        self.meters.retain(|_| false);
        self.meters.take()
    }

    /// The time between two reports of the engine: more often no meter changes.
    pub fn report_interval(&self) -> Duration {
        Duration::from_secs(1) / self.engine.config().report_rate_hz.max(1)
    }

    /// Lets the running cues (and what rings on of others) go to their busses as the show has it now, at most at its
    /// maximum level. One that is deleted goes on where it went. A send whose level in the cue changed, or that is
    /// gone from it, takes the place of what a volume cue made of it; the others stay as those have them. What there
    /// is no room for is sent by the next [`Runner::tick`].
    pub(super) fn apply_sends(&mut self) {
        let mut changed = Vec::new();
        for a in self.active.iter_mut().chain(&mut self.tails) {
            let Some(busses) = self.show.cue(a.cue).and_then(|cue| cue.kind.busses()) else { continue };
            let heard = self.show.heard_sends(busses);
            for old in a.busses.iter().filter(|old| !heard.contains(old)) {
                let Some(slot) = self.slots.last_slot_of(&old.bus) else { continue };
                let new = heard.iter().find(|new| new.bus == old.bus);
                let new = new.filter(|new| self.slots.slot_of(&new.bus).is_some());
                changed.push((a.voice, slot, new.map_or(0.0, |new| send_gain(new.level_db))));
            }
            a.live_sends.retain(|live| heard.contains(&live.own));
            a.busses = heard;
        }
        // Each by itself, as a fade may be on its way to just this gain.
        for (voice, slot, gain) in changed {
            self.move_send(voice, slot, gain, PARAM_SMOOTHING, Curve::LINEAR);
        }

        let mut failed = None;
        let mut waits = false;
        let max = db_to_gain(self.show.level_limits.max_db as f32);
        for a in self.active.iter_mut().chain(&mut self.tails) {
            let sends = match self.show.cue(a.cue).and_then(|cue| cue.kind.busses()) {
                Some(_) => self.slots.sends(&self.show, &a.busses, &a.live_sends),
                None => a.sends.with_max(max),
            };
            if sends == a.sends {
                continue;
            }
            // Not before what is still to be sent, nor while it is unknown where a send was ended: it would be moved on.
            if !self.lost_sends.is_empty() || a.send_ways.iter().any(|way| matches!(way.way, Way::Ends(_))) {
                waits = true;
                continue;
            }
            match self.engine.set_sends(a.voice, sends) {
                Ok(()) => {
                    a.send_ways.retain(|way| sends.gain(way.slot) == a.sends.gain(way.slot));
                    a.sends = sends;
                    self.ways.set_sends(a.voice, sends);
                }
                Err(e) => failed = Some(e),
            }
        }
        let known = std::mem::replace(&mut self.sends_behind, waits || failed.is_some());
        if let Some(e) = failed.filter(|_| !known) {
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
    }

    /// Moves one send of a voice to `gain` over `d` (smoothed at least; a paused voice's at once), in place of whatever
    /// moves it now.
    pub(super) fn move_send(&mut self, voice: VoiceId, slot: usize, gain: f32, d: Duration, curve: Curve) {
        self.take_over(voice, Held::Send(slot));
        let now = self.clock();
        let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) else { return };
        a.sends = a.sends.with(slot, gain);
        let left = FadeLeft { left: d.max(PARAM_SMOOTHING), since: Some(now) };
        a.set_send_way(slot, a.paused_at.is_none().then_some(Way::Moves(left)));
        self.tell_send(voice, slot, SendTold::Move(gain, curve));
    }

    /// Ends the move of a voice's send where it is, which the engine tells ([`Runner::send_frozen`]).
    pub(super) fn freeze_send(&mut self, voice: VoiceId, slot: usize) {
        let now = self.clock();
        let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) else { return };
        a.set_send_way(slot, Some(Way::Ends(now)));
        self.tell_send(voice, slot, SendTold::Freeze);
    }

    /// The engine ended the move of a voice's send at `gain`: that is its live level, unless it is the cue's own.
    pub(super) fn send_frozen(&mut self, voice: VoiceId, slot: usize, gain: f32) {
        let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) else { return };
        // Moved again meanwhile: that move's value counts.
        if !a.send_ends(slot) {
            return;
        }
        a.set_send_way(slot, None);
        a.sends = a.sends.with(slot, gain);
        let own = a.busses.iter().find(|send| self.slots.slot_of(&send.bus) == Some(slot));
        let Some(own) = own.cloned() else { return };
        let level_db = faders::level_of(gain);
        a.live_sends.retain(|live| live.own.bus != own.bus);
        if (level_db - own.level_db.clamp(SILENCE_DB, BusSend::MAX_DB)).abs() > 0.01 {
            a.live_sends.push(LiveSend { own, level_db, gain });
        }
    }

    /// The engine has told where all ended moves of sends stand.
    #[cfg(test)]
    pub(crate) fn sends_known(&self) -> bool {
        self.active.iter().flat_map(|a| &a.send_ways).all(|way| matches!(way.way, Way::Moves(_)))
    }

    /// Tells the engine something of one send, after what it has still to be told.
    pub(super) fn tell_send(&mut self, voice: VoiceId, slot: usize, told: SendTold) {
        let send = LostSend { voice, slot, told };
        if self.lost_sends.is_empty() || self.forward.is_some() {
            let Err(e) = self.try_send(&send) else { return };
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
        // Only the last move counts, or that it was ended, and after it whether it is held.
        self.lost_sends.retain(|lost| {
            let same = (lost.voice, lost.slot) == (voice, slot);
            let stays =
                matches!((told, lost.told), (SendTold::Hold(_), SendTold::Move(..) | SendTold::Freeze));
            !same || stays
        });
        self.lost_sends.push(send);
    }

    fn try_send(&mut self, send: &LostSend) -> Result<(), jq_engine::EngineError> {
        let (voice, slot) = (send.voice, send.slot);
        let now = self.clock();
        let mut engine = Noted { engine: &mut self.engine, ways: &mut self.ways, now };
        let voices: &mut dyn Voices = match self.forward.as_deref_mut() {
            Some(virtual_engine) => virtual_engine,
            None => &mut engine,
        };
        // (The engine knows no voice that has ended.)
        let Some(a) = self.active.iter().chain(&self.tails).find(|a| a.voice == voice) else { return Ok(()) };
        match send.told {
            SendTold::Move(gain, curve) => {
                voices.send_to(voice, slot, gain, a.send_left(slot, now).max(PARAM_SMOOTHING), curve)
            }
            SendTold::Hold(held) => voices.hold_send(voice, slot, held),
            SendTold::Freeze => voices.freeze(voice, Held::Send(slot)),
        }
    }

    /// Tells the engine of single sends what it had no room for, and asks again where it does not answer.
    fn tend_sends(&mut self) {
        while !self.lost_sends.is_empty() {
            let send = self.lost_sends.remove(0);
            if self.try_send(&send).is_err() {
                self.lost_sends.insert(0, send);
                break;
            }
        }
        let mut unanswered = Vec::new();
        for a in self.active.iter().chain(&self.tails) {
            unanswered.extend(a.send_ways.iter().filter_map(|way| match way.way {
                Way::Ends(asked) if self.now.saturating_duration_since(asked) >= FREEZE_ANSWER => {
                    Some((a.voice, way.slot))
                }
                _ => None,
            }));
        }
        for (voice, slot) in unanswered {
            self.freeze_send(voice, slot);
        }
    }

    /// What the busses still need although nothing was changed: what the engine had no room for, and the slots of
    /// removed busses that no voice uses any more.
    pub(super) fn tend_busses(&mut self) {
        self.tend_sends();
        let (active, tails) = (&self.active, &self.tails);
        let waits = !(active.is_empty() && tails.is_empty())
            && self.busses_wait.is_some_and(|until| self.now < until);
        if !waits {
            self.busses_wait = None;
        }
        let in_use = |slot| active.iter().chain(tails).any(|a| a.uses_slot(slot, self.now));
        let due = self.slots.is_due(&self.engine, self.now, in_use)
            || (self.faders.changed && !waits)
            || self.faders.settles(self.now);
        if due {
            self.sync_busses();
        }
        if due || self.sends_behind {
            self.apply_sends();
        }
    }

    /// Lets this matrix be heard in place of the settings', also by what
    /// plays, to try it (settings dialog); `None` = the settings' again.
    /// Never part of the settings.
    pub fn hear_matrix(&mut self, matrix: Option<OutputMatrix>) {
        if self.slots.tried != matrix {
            self.slots.tried = matrix;
            self.sync_busses();
        }
    }
}

/// Whether a fader can be sent there: not to what is no level.
pub(super) fn is_level(db: f64, relative: bool) -> bool {
    !(db.is_nan() || db == f64::INFINITY || (relative && db.is_infinite()))
}

/// Where a step takes a send that is going to `going`. From silence, a step up starts at the show's minimum `min`; one
/// down to it or below is silence.
pub(super) fn send_step(going: f64, step: f64, min: f64) -> f64 {
    let level = going.max(min) + step;
    if level <= min { SILENCE_DB } else { level.min(BusSend::MAX_DB) }
}
