//! The effects of running cues, and what rings on of them: a cue is over when what it plays is, whether or not the
//! tail of its effects is still heard. What follows it starts then, as without effects, and its voice goes on as one of
//! the runner's `tails`. Those obey stops, fades and pauses of their cue, volume, pan and reset cues, ducks and edits,
//! but no question of what runs or takes its time counts them. And what effect cues do to the effects of cues and busses.

use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_engine::{
    Curve, EffectId, EffectParams, EffectPart, EffectTarget, Held, PARAM_SMOOTHING, VoiceId, gain_to_db,
};
use jq_show::{CueId, Effect, EffectCue, EffectRef, Show};

use super::action::EffectTo;
use super::active::{Active, ChainMove, ChainOf, FadeLeft, Way, find_voice};
use super::ducks::ROOM_KEPT;
use super::preview::Preview;
use super::state::TailState;
use super::targets::Hit;
use super::{Runner, engine_shape, secs};
use crate::ducks::Way as DuckWay;
use crate::effects::live::{self, Fade, LiveEffects, Part};
use crate::effects::{self, Budget};
use crate::meters::MeterOf;
use crate::mirror::ValueOf;
use crate::notice::{CueName, Notice};

impl Runner {
    /// What the voice `self.active[i]` plays is over, and with it its cue or item: what waits for that starts. With
    /// `rings` the tail of its effects goes on.
    pub(super) fn end_source(&mut self, i: usize, rings: bool, now: Instant) {
        self.note_faded_out(i, now);
        let mut a = self.active.remove(i);
        let ended = a.end(now);
        if rings {
            a.rings = true;
            let fed = a.ducked.feeds != 0;
            self.tails.push(a);
            if fed {
                // Its tail lowers nothing.
                self.sync_ducks(DuckWay::SMOOTH);
            }
        }
        self.note_in_groups(ended.cue, now);
        self.follow_ended(&ended, now);
        if let Some((step, carry)) = ended.next {
            self.next_item(ended.cue, step, carry, now, ended.go);
        }
    }

    /// The tail of `voice` is over, if it was one.
    pub(super) fn end_tail(&mut self, voice: VoiceId) {
        self.tails.retain(|a| a.voice != voice);
    }

    /// Ends these tails at once.
    pub(super) fn stop_tails(&mut self, which: impl Fn(&Active) -> bool) {
        let ended = self.tails.iter_mut().filter(|a| which(a) && !a.is_cut_off());
        let voices: Vec<VoiceId> = ended
            .map(|a| {
                a.cut_off();
                a.voice
            })
            .collect();
        for v in voices {
            self.take_over(v, Held::Gain);
            self.send(|e| e.stop(v));
        }
    }

    /// Fades these tails out over the time `over` gives; one on its way out already keeps its fade.
    pub(super) fn fade_tails(
        &mut self,
        which: impl Fn(&Active) -> bool,
        over: impl Fn(&Active) -> Duration,
        curve: Curve,
        now: Instant,
    ) {
        let fading = self.tails.iter_mut().filter(|a| which(a) && !a.stopping);
        let voices: Vec<(VoiceId, Duration)> = fading
            .map(|a| {
                let fade = over(a);
                a.fade_to_stop(fade, now);
                (a.voice, fade)
            })
            .collect();
        for (v, fade) in voices {
            self.take_over(v, Held::Gain);
            self.send(|e| e.fade_out(v, fade, curve));
        }
    }

    /// [`Runner::set_paused`], also of what rings on of these cues.
    pub(super) fn pause(&mut self, ids: Option<&[CueId]>, pause: bool, now: Instant) {
        self.set_paused(ids, pause, now);
        self.pause_tails(|a| ids.is_none_or(|ids| ids.contains(&a.cue)), pause, now);
    }

    /// Pauses or resumes these tails.
    pub(super) fn pause_tails(&mut self, which: impl Fn(&Active) -> bool, pause: bool, now: Instant) {
        let hit = self.tails.iter_mut().filter(|a| which(a) && a.paused_at.is_some() != pause);
        let voices: Vec<VoiceId> = hit
            .map(|a| {
                a.paused_at = pause.then_some(now);
                a.stand_effects(now);
                if let Some(left) = &mut a.fade_left {
                    left.hold(pause, now);
                }
                for way in &mut a.send_ways {
                    if let Way::Moves(left) = &mut way.way {
                        left.hold(pause, now);
                    }
                }
                a.voice
            })
            .collect();
        for v in voices {
            self.send(|e| if pause { e.pause(v) } else { e.resume(v) });
        }
    }

    /// Whether toggling the pause of the cues `ids` (`None` = all) pauses them: if anything of them plays. What only
    /// rings on decides where nothing else runs.
    pub(super) fn toggle_pauses(&self, ids: Option<&[CueId]>) -> bool {
        let hit = |a: &&Active| ids.is_none_or(|ids| ids.contains(&a.cue));
        self.is_playing(ids)
            || (!self.is_paused(ids) && self.tails.iter().filter(hit).any(|a| a.paused_at.is_none()))
    }

    /// Lets the running cues, and what rings on of others, have the effects the show gives them now, with what effect
    /// cues made of them; a value that was edited is as the show has it. One that is deleted keeps those it has. What
    /// there is no room for is sent by the next [`Runner::tick`].
    pub(super) fn sync_effects(&mut self) {
        // (What a fast-forward leaves gets them in `hand_over`.)
        if self.forward.is_some() {
            return;
        }
        let known = std::mem::take(&mut self.effects_behind);
        let mut failed = None;
        let mut waits = false;
        let (budget, mut reverbs, now) = (self.reverb_budget(), self.reverbs_running(), self.now);
        let mut refused = Vec::new();
        for a in self.active.iter_mut().chain(&mut self.tails).filter(|a| !a.is_cut_off()) {
            if let Some(cue) = self.show.cue(a.cue) {
                let saved = cue.kind.effects().unwrap_or_default();
                if a.chain != saved {
                    a.chain = saved.to_vec();
                    a.live_effects.drop_edited(saved);
                }
            }
            a.live_effects.settle(now);
            let mut wanted = effects::params(&a.live_effects.over(&a.chain), |bus| self.slots.slot_of(bus));
            let others = reverbs - a.reverbs(now);
            let dry = budget.fit(&mut wanted, &a.effects, &a.dry, others);
            let newly_dry = dry.iter().any(|id| !a.dry.contains(id)).then_some((a.cue, a.voice));
            if wanted == a.effects && !a.live_effects.is_due() {
                a.dry = dry;
                refused.extend(newly_dry);
                continue;
            }
            if self.engine.room() < ROOM_KEPT {
                waits = true;
                break;
            }
            let (target, engine) = (EffectTarget::Voice(a.voice), &mut self.engine);
            match a.live_effects.tell(engine, target, wanted, &mut a.effects, now) {
                Ok(()) => {
                    a.dry = dry;
                    reverbs = others + a.reverbs(now);
                    refused.extend(newly_dry);
                }
                Err(e) => failed = Some(e),
            }
        }
        if let Err(e) = self.sync_preview_effects() {
            failed = Some(e);
        }
        // Told once; [`Runner::tick`] tries again.
        self.effects_behind = waits || failed.is_some();
        if let Some(e) = failed.filter(|_| !known) {
            self.notices.push(Notice::EngineFailed { error: e.detail() });
        }
        for (cue, voice) in refused {
            self.tell_dry_reverbs(cue, voice);
        }
        self.end_gone_meters();
    }

    /// Whether something that was moved has come to its end, and is to be taken out ([`LiveEffects::settle`]).
    pub(super) fn effects_settle(&self) -> bool {
        self.active.iter().chain(&self.tails).any(|a| !a.is_cut_off() && a.live_effects.settles(self.now))
    }

    /// A compressor or limiter takes `db` away.
    pub(super) fn reduction(&mut self, target: EffectTarget, effect: jq_engine::EffectId, db: f32) {
        let of = match target {
            EffectTarget::Bus(slot) => {
                let Some(bus) = self.slots.bus_in(slot).and_then(|id| self.show.bus(id)) else { return };
                let chain = self.faders.effects(&bus.id).map(|live| live.base(&bus.effects));
                let Some(effect) = effects::named(chain.as_deref().unwrap_or(&bus.effects), effect) else {
                    return;
                };
                MeterOf::BusEffect(bus.id.clone(), effect)
            }
            EffectTarget::Voice(voice) => {
                let voices = self.active.iter().chain(&self.tails).map(|a| (a.cue, Some(a.voice)));
                let mut voices = voices.chain(self.preview.iter().map(|p| (p.cue, p.voice)));
                let Some((cue, _)) = voices.find(|(_, of)| *of == Some(voice)) else { return };
                // Only one voice of a cue has the meter.
                if self.metered_voice(cue) != Some(voice) {
                    return;
                }
                let own = effects_of(&self.show, self.preview.as_ref(), cue);
                let heard = || self.active.iter().chain(&self.tails).find(|a| a.voice == voice);
                let added = || effects::named(&heard()?.live_effects.base(&[]), effect);
                let Some(effect) = effects::named(own, effect).or_else(added) else { return };
                if !self.reduced.contains(&(cue, voice)) {
                    self.end_gone_reductions();
                    self.reduced.push((cue, voice));
                }
                MeterOf::CueEffect(cue, effect)
            }
        };
        self.meters.add(&of, [db; 2]);
    }

    /// The voice of a cue whose reductions are metered: the one that runs, or else what rings on (the latest), or else
    /// its preview.
    pub(super) fn metered_voice(&self, cue: CueId) -> Option<VoiceId> {
        let latest = |voices: &[Active]| voices.iter().rfind(|a| a.cue == cue).map(|a| a.voice);
        let preview = || self.preview.as_ref().filter(|p| p.cue == cue).and_then(|p| p.voice);
        latest(&self.active).or_else(|| latest(&self.tails)).or_else(preview)
    }

    /// The reductions of voices that are gone, or that another voice of their cue came after, go to 0.
    pub(super) fn end_gone_reductions(&mut self) {
        let gone = |(cue, voice): &(CueId, VoiceId)| self.metered_voice(*cue) != Some(*voice);
        if !self.reduced.iter().any(gone) {
            return;
        }
        self.reduced = self.reduced.iter().copied().filter(|of| !gone(of)).collect();
        self.end_gone_meters();
    }

    /// An effect cue brings the effects of the voices `hit` has to its state over `duration`, with a short smoothing at
    /// least. Returns how long that takes, and the chains it moves.
    pub(super) fn apply_effects(
        &mut self,
        hit: &Hit,
        cue: &EffectCue,
        duration: Duration,
    ) -> (Duration, Vec<ChainMove>) {
        let (fade, now) = (self.effect_fade(cue, duration), self.clock());
        let (mut chains, mut plays, mut refused) = (Vec::new(), false, Vec::new());
        for a in self.active.iter_mut().chain(&mut self.tails) {
            if a.is_cut_off() || !a.sounds() || !hit.hits(a.cue, &a.busses) {
                continue;
            }
            // (The engine does it at once on a paused voice.)
            let fade = if a.paused_at.is_some() { Fade { time: Duration::ZERO, ..fade } } else { fade };
            let applied = a.live_effects.apply(&a.chain, cue, fade, now);
            for (name, _) in cue.included().into_iter().filter(|(_, goal)| !goal.off) {
                // Tried anew if there was no room for it.
                if let Some(own) = a.live_effects.find(&a.chain, name) {
                    a.dry.retain(|id| *id != effects::id_of(own.id));
                }
            }
            if !applied.refused.is_empty() {
                refused.push((a.cue, applied.refused));
            }
            if applied.moved {
                plays |= a.paused_at.is_none() && !a.rings;
                chains.push(ChainMove { of: ChainOf::Voice(a.voice), id: fade.id, loaded: false });
            }
        }
        for (id, effects) in refused {
            if let Some(cue) = self.show.cue(id) {
                self.notices.push(Notice::EffectsNotAdded { cue: CueName::of(&self.show, cue), effects });
            }
        }
        self.sync_effects();
        (if plays { duration } else { Duration::ZERO }, chains)
    }

    /// The way an effect cue moves something, with a number of its own.
    fn effect_fade(&mut self, cue: &EffectCue, duration: Duration) -> Fade {
        self.last_effect_move += 1;
        let curve = Curve::amplitude(engine_shape(&cue.curve.shape));
        Fade { id: self.last_effect_move, time: duration.max(PARAM_SMOOTHING), curve }
    }

    /// Whether the effects named, each of a cue and what is inside it, are all on, as far as they run: toggling them
    /// together switches them off then.
    pub fn effects_are_on(&self, named: &[(CueId, EffectRef)]) -> bool {
        named.iter().all(|&(cue, effect)| self.is_effect_on(&self.cue_hit(cue), effect))
    }

    pub(super) fn is_effect_on(&self, hit: &Hit, effect: EffectRef) -> bool {
        let voices = self.active.iter().chain(&self.tails);
        let mut voices = voices.filter(|a| !a.is_cut_off() && hit.hits(a.cue, &a.busses));
        voices.all(|a| {
            let own = a.live_effects.find(&a.chain, effect);
            own.is_none_or(|own| !a.live_effects.is_off(own.id).unwrap_or(own.off))
        })
    }

    /// Moves what [`super::Control::CueEffect`] names, over `duration`.
    pub(super) fn move_effects(&mut self, hit: &Hit, effect: EffectRef, to: EffectTo, duration: Duration) {
        let to = match to {
            EffectTo::On(None) => EffectTo::On(Some(!self.is_effect_on(hit, effect))),
            to => to,
        };
        let now = self.clock();
        let mirror = &mut self.mirror;
        for a in self.active.iter_mut().chain(&mut self.tails) {
            if a.is_cut_off() || !hit.hits(a.cue, &a.busses) {
                continue;
            }
            let Some(own) = a.live_effects.find(&a.chain, effect) else { continue };
            let Some((part, mut goal)) = goal(&own, &a.live_effects, to) else { continue };
            if is_step(to) {
                goal = mirror.value(|| ValueOf::Effect(a.name()), goal);
            }
            let to = goal;
            if part == Part::On && to > 0.5 {
                a.dry.retain(|id| *id != effects::id_of(own.id));
            }
            // (The engine does it at once on a paused voice, where anything on its way would stand.)
            let fade = by_hand(duration);
            let fade = if a.paused_at.is_some() { Fade { time: Duration::ZERO, ..fade } } else { fade };
            a.live_effects.start(&own, part, to, fade, now);
        }
        self.sync_effects();
    }

    /// The same for [`super::Control::BusEffect`]; [`Runner::flush_busses`] tells the engine.
    pub(super) fn move_bus_effect(
        &mut self,
        bus: &str,
        effect: EffectRef,
        to: EffectTo,
        duration: Duration,
        now: Instant,
    ) {
        let Some(saved) = self.show.bus(bus) else { return };
        let live = self.faders.effects_mut(bus);
        let Some(own) = live.find(&saved.effects, effect) else { return };
        if let Some((part, mut goal)) = goal(&own, live, to) {
            if is_step(to) {
                goal = self.mirror.value(|| ValueOf::BusEffect(bus.to_owned()), goal);
            }
            live.start(&own, part, goal, by_hand(duration), now);
        }
    }

    /// Brings the effects of a voice back to its cue's own, for a reset cue; whether anything lay over them.
    pub(super) fn reset_effects(&mut self, voices: &[VoiceId], duration: Duration) -> Vec<ChainMove> {
        self.last_effect_move += 1;
        let fade = Fade { id: self.last_effect_move, time: duration.max(PARAM_SMOOTHING), curve: Curve::S };
        let now = self.clock();
        let mut chains = Vec::new();
        for &voice in voices {
            let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) else { continue };
            let fade = if a.paused_at.is_some() { Fade { time: Duration::ZERO, ..fade } } else { fade };
            let chain = std::mem::take(&mut a.chain);
            if a.live_effects.back(&chain, fade, now) {
                chains.push(ChainMove { of: ChainOf::Voice(voice), id: fade.id, loaded: false });
            }
            a.chain = chain;
        }
        if !chains.is_empty() {
            self.sync_effects();
        }
        chains
    }

    /// An effect cue brings the effects of `bus` itself to its state: returns how long it takes. None for a bus that is
    /// gone, or where there is nothing to do, so the chain goes on.
    pub(super) fn fade_bus_effects(
        &mut self,
        id: CueId,
        bus: &str,
        cue: &EffectCue,
        now: Instant,
        go: u64,
    ) -> Duration {
        let duration = secs(cue.duration);
        let fade = self.effect_fade(cue, duration);
        let Some(saved) = self.show.bus(bus) else { return Duration::ZERO };
        let clock = self.clock();
        let applied = self.faders.effects_mut(bus).apply(&saved.effects, cue, fade, clock);
        if self.forward.is_some() {
            self.bus_log.note_effect(bus, clock, live::Done::Applied(Arc::new(cue.clone()), fade));
        } else if !applied.refused.is_empty() {
            let (bus, effects) = (saved.name.clone(), applied.refused);
            self.notices.push(Notice::BusEffectsNotAdded { bus, effects });
        }
        if !applied.moved {
            self.flush_busses();
            return Duration::ZERO;
        }
        let chain = ChainMove { of: ChainOf::Bus(bus.to_owned()), id: fade.id, loaded: false };
        self.fading_for(id, now, go, duration, Vec::new(), vec![chain]);
        self.flush_busses();
        duration
    }

    /// The effects moved by cues that are paused stand, the others go on; so do those of paused voices.
    pub(super) fn hold_effects(&mut self) {
        let now = self.clock();
        let mut on_voices = false;
        for f in &self.fading {
            let held = f.paused_at.is_some();
            for chain in f.chains.iter().filter(|chain| !chain.loaded) {
                match &chain.of {
                    ChainOf::Voice(voice) => {
                        if let Some(a) = find_voice(&mut self.active, &mut self.tails, *voice) {
                            on_voices |= a.live_effects.hold(chain.id, held, now);
                        }
                    }
                    ChainOf::Bus(bus) => {
                        let stands = |live: &live::LiveEffects| live.has(chain.id);
                        if self.faders.effects(bus).is_some_and(stands)
                            && self.faders.effects_mut(bus).hold(chain.id, held, now)
                            && self.forward.is_some()
                        {
                            self.bus_log.note_effect(bus, now, live::Done::Held(chain.id, held));
                        }
                    }
                }
            }
        }
        self.active.iter_mut().chain(&mut self.tails).for_each(|a| a.stand_effects(now));
        if on_voices {
            self.sync_effects();
        }
        self.flush_busses();
    }

    /// Cues that moved effects were ended: these stay where they are.
    pub(super) fn freeze_effects(&mut self, ended: &[ChainMove]) {
        if ended.is_empty() {
            return;
        }
        let (now, ask) = (self.clock(), self.forward.is_none());
        for chain in ended {
            match &chain.of {
                ChainOf::Voice(voice) => {
                    if let Some(a) = find_voice(&mut self.active, &mut self.tails, *voice) {
                        a.live_effects.freeze(chain.id, ask, now);
                    }
                }
                ChainOf::Bus(bus) if chain.loaded => {
                    if let Some(held) = &mut self.held_effects {
                        held.busses.end_effects(bus, chain.id);
                    }
                }
                ChainOf::Bus(bus) => {
                    if !self.faders.effects(bus).is_some_and(|live| live.has(chain.id)) {
                        continue;
                    }
                    self.faders.effects_mut(bus).freeze(chain.id, ask, now);
                    if !ask {
                        self.bus_log.note_effect(bus, now, live::Done::Frozen(chain.id));
                    }
                }
            }
        }
        self.sync_effects();
        self.flush_busses();
    }

    /// The engine ended the move of a part of an effect at `value`.
    pub(super) fn effect_frozen(
        &mut self,
        target: EffectTarget,
        effect: jq_engine::EffectId,
        part: EffectPart,
        value: f32,
    ) {
        match target {
            EffectTarget::Voice(voice) => {
                if let Some(a) = find_voice(&mut self.active, &mut self.tails, voice) {
                    a.live_effects.ended_at(effect, part, value);
                    self.sync_effects();
                }
            }
            EffectTarget::Bus(slot) => {
                if let Some(bus) = self.slots.bus_in(slot) {
                    self.faders.effects_mut(bus).ended_at(effect, part, value);
                }
            }
        }
    }

    /// The cues get only as many reverbs from now on as a computer has room for on which one costs `cost`
    /// ([`Runner::own_reverb_cost`]), if that is dearer than here. What runs keeps its reverbs. `None`: as many as this one
    /// has room for.
    pub fn set_reverb_cost(&mut self, cost: Option<f64>) {
        self.reverb_cost = cost;
    }

    /// The share of real time one reverb takes on this machine.
    pub fn own_reverb_cost(&self) -> f64 {
        self.engine.config().reverb_cost
    }

    pub(super) fn reverb_budget(&self) -> Budget {
        let own = self.own_reverb_cost();
        Budget { cost: self.reverb_cost.map_or(own, |cost| own.max(cost)) }
    }

    /// Switches those reverbs of a voice of `cue` that begins off there is no room for, `more` of others not yet being among
    /// those that run, and gives them.
    pub(super) fn fit_reverbs(
        &mut self,
        cue: CueId,
        wanted: &mut [EffectParams],
        more: usize,
    ) -> Vec<EffectId> {
        if effects::reverbs(wanted) == 0 {
            return Vec::new();
        }
        let others = self.mirror.reverbs(cue, self.reverbs_running() + more);
        self.reverb_budget().fit(wanted, &[], &[], others)
    }

    /// The reverbs of all cues that are heard. (What is cut off has only its last moment.)
    pub(super) fn reverbs_running(&self) -> usize {
        let heard = self.active.iter().chain(&self.tails).filter(|a| !a.is_cut_off());
        heard.map(|a| a.reverbs(self.now)).sum()
    }

    /// Tells that `voice` of cue `id` plays without a reverb there was no room for, if so.
    pub(super) fn tell_dry_reverbs(&mut self, id: CueId, voice: VoiceId) {
        let mut voices = self.active.iter().chain(&self.tails);
        if voices.any(|a| a.voice == voice && !a.dry.is_empty())
            && let Some(cue) = self.show.cue(id)
        {
            self.notices.push(Notice::TooManyReverbs { cue: CueName::of(&self.show, cue) });
        }
    }

    /// What rings on, each cue once.
    pub(super) fn tail_states(&self, now: Instant) -> Vec<TailState> {
        let mut states: Vec<TailState> = Vec::new();
        for a in self.tails.iter().filter(|a| !a.is_cut_off()) {
            let left = |left: FadeLeft| left.at(now).as_secs_f64();
            let state = TailState {
                cue: a.cue,
                level_db: gain_to_db(a.gain),
                paused: a.paused_at.is_some(),
                fading_out: a.fade_left.map(left),
            };
            match states.iter_mut().find(|other| other.cue == a.cue) {
                Some(other) => {
                    other.level_db = other.level_db.max(state.level_db);
                    other.paused &= state.paused;
                    other.fading_out = other.fading_out.zip(state.fading_out).map(|(a, b)| a.max(b));
                }
                None => states.push(state),
            }
        }
        states
    }
}

/// The way of a value moved by a command or from outside, by no cue.
fn by_hand(duration: Duration) -> Fade {
    Fade { id: 0, time: duration.max(PARAM_SMOOTHING), curve: Curve::S }
}

fn is_step(to: EffectTo) -> bool {
    matches!(to, EffectTo::Value { relative: true, .. })
}

/// What of `effect` goes where, if it has it; `live` lies over what is saved of it.
fn goal(effect: &Effect, live: &LiveEffects, to: EffectTo) -> Option<(Part, f64)> {
    Some(match to {
        EffectTo::On(on) => {
            let on = on.unwrap_or_else(|| live.is_off(effect.id).unwrap_or(effect.off));
            (Part::On, f64::from(u8::from(on)))
        }
        EffectTo::Value { value, to, relative } => {
            let from = if relative { live.applied(effect).kind.value(value)? } else { 0.0 };
            (Part::Value(value), value.clamp_in(effect.kind.of(), from + to))
        }
    })
}

/// The effects of cue `id` as they are heard: those of the draft that is previewed, or the show's.
pub(super) fn effects_of<'a>(show: &'a Show, preview: Option<&'a Preview>, id: CueId) -> &'a [Effect] {
    match preview.filter(|p| p.cue == id).and_then(|p| p.draft.as_ref()) {
        Some(draft) => draft.cue.kind.effects().unwrap_or_default(),
        None => show.cue(id).and_then(|cue| cue.kind.effects()).unwrap_or_default(),
    }
}
