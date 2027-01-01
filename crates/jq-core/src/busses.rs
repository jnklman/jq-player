//! The show's busses in the engine: which of its slots each has, and what the engine was told of them (fader, mute,
//! effects and the matrix onto the device's channels).
//!
//! [`Slots::sync`] compares what the engine was told with what the show and the settings say and sends only what
//! differs, so it can be called whenever anything may have changed. What the engine's queue had no room for still
//! differs and goes out with the next call.
//!
//! Each slot follows its fader's way with the engine's own [`Ramp`], so the level a fade has reached is known without
//! asking the engine.
//!
//! A bus keeps its slot for as long as the show has it. The slot of a removed one goes on as it was while a voice uses
//! it; it is free for another bus only once the engine has a matrix without it, so nothing of the old bus is heard
//! where the new one plays, nor the other way round.
//!
//! A side-chain goes by a slot too, so who listens to a bus has to be told anew when that comes or goes
//! ([`Slots::take_moved`]).

use std::time::{Duration, Instant};

use jq_engine::{
    Controller, Crosspoint, Curve, EffectParams, EffectTarget, EngineError, MAX_BUSSES, Matrix,
    PARAM_SMOOTHING, Ramp, Sends, Side, db_to_gain,
};
use jq_show::{Bus, BusSend, SILENCE_DB, Show};

use crate::effects::{self, live::LiveEffects};
use crate::faders::{Faders, Move};
use crate::osc::same_name;
use crate::runner::time_of;
use crate::settings::{BusSide, LocalSettings, OutputLevels, OutputMatrix, Route, routes_of};

/// The bus with this name, in any case, wherever a bus is named (OSC, commands): the first that has it, or else the one
/// with it as its id, by which one that was renamed is still found.
pub(crate) fn bus_named<'a>(show: &'a Show, name: &str) -> Option<&'a Bus> {
    let named = show.busses.iter().find(|bus| same_name(&bus.name, name));
    named.or_else(|| show.bus(name))
}

/// The gain of a send at `level_db`. Whoever tells the engine one takes it from here, so equal levels are equal gains.
pub(crate) fn send_gain(level_db: f64) -> f32 {
    db_to_gain(level_db.clamp(SILENCE_DB, BusSend::MAX_DB) as f32)
}

/// Where a volume cue has set (or is moving) a running voice's send, in place of the cue's own level.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LiveSend {
    /// The cue's own send it lies over; it goes once that is edited.
    pub(crate) own: BusSend,
    pub(crate) level_db: f64,
    /// The gain of `level_db` as the engine has it.
    pub(crate) gain: f32,
}

#[derive(Debug, PartialEq)]
enum Use {
    Free,
    /// The show's bus with this id.
    Bus(String),
    /// A bus the show no longer has, which a voice may still use.
    Gone(String),
    /// No voice uses it any more; a matrix without it is on its way.
    Clearing,
}

struct Slot {
    used: Use,
    /// Where the engine's fader was sent.
    gain: f32,
    /// The [`Move`] that sent it there, by its number.
    moved_by: u64,
    /// The way there as the engine goes it, as of `since`.
    ramp: Ramp,
    since: Instant,
    /// That way is a fade, not only smoothing.
    fades: bool,
    /// The engine was told to let it stand on that way.
    held: bool,
    /// The engine was told to end the way where it was ([`Event::BusFrozen`](jq_engine::Event::BusFrozen) tells where).
    frozen: bool,
    /// Since when it goes to where the fade of its move starts ([`Move::smooth`]), which is sent once it is there.
    leads_in: Option<Instant>,
    /// Whether the engine was told to mute it.
    muted: bool,
    /// Its effects as the engine was told.
    effects: Vec<EffectParams>,
    /// The engine's last report of it was of a signal.
    sounds: bool,
    /// The next report still has the sound of the bus before in it.
    stale: bool,
}

impl Slot {
    fn ramp_at(&self, now: Instant, rate: u32) -> Ramp {
        let mut ramp = self.ramp;
        if self.held {
            return ramp;
        }
        let secs = now.saturating_duration_since(self.since).as_secs_f64();
        ramp.skip((secs * f64::from(rate)).round() as u64);
        ramp
    }

    /// The way of the fade it is in.
    fn fade(&self, now: Instant, rate: u32) -> Option<Ramp> {
        Some(self.ramp_at(now, rate)).filter(|ramp| self.fades && !ramp.is_done())
    }

    /// Tells the engine to move this slot's fader (`index`) to `gain`; `fades`: see [`Slot::fades`].
    fn send(
        &mut self,
        engine: &mut Controller,
        index: usize,
        gain: f32,
        (time, curve): (Duration, Curve),
        fades: bool,
        now: Instant,
    ) -> Result<(), EngineError> {
        engine.set_bus(index, gain, time, curve)?;
        let mut ramp = self.ramp_at(now, engine.config().sample_rate);
        ramp.start(gain, engine.frames(time), curve);
        (self.gain, self.ramp, self.since, self.fades) = (gain, ramp, now, fades);
        (self.held, self.frozen, self.leads_in) = (false, false, None);
        Ok(())
    }

    /// Brings the fader to `gain` the way of `last`, if it is not there or on that way already, and lets it stand there
    /// while its cue is paused. `fresh`: nothing sounds there yet. `max` is the loudest it may be.
    #[allow(clippy::too_many_arguments)]
    fn steer(
        &mut self,
        engine: &mut Controller,
        index: usize,
        gain: f32,
        max: f32,
        last: &Move,
        fresh: bool,
        now: Instant,
    ) -> Result<(), EngineError> {
        self.go(engine, index, gain, max, last, fresh, now)?;
        let rate = engine.config().sample_rate;
        // (Whatever was sent let go of it.) It stands on its way, not before it is there.
        if self.held != last.held && self.leads_in.is_none() && self.fade(now, rate).is_some() {
            engine.hold_bus(index, last.held)?;
            (self.ramp, self.since, self.held) = (self.ramp_at(now, rate), now, last.held);
        }
        Ok(())
    }

    /// [`Slot::steer`] but for the pause.
    #[allow(clippy::too_many_arguments)]
    fn go(
        &mut self,
        engine: &mut Controller,
        index: usize,
        gain: f32,
        max: f32,
        last: &Move,
        fresh: bool,
        now: Instant,
    ) -> Result<(), EngineError> {
        const JUMP: (Duration, Curve) = (Duration::ZERO, Curve::LINEAR);
        const SMOOTH: (Duration, Curve) = (PARAM_SMOOTHING, Curve::LINEAR);
        let rate = engine.config().sample_rate;
        if fresh {
            if self.ramp.target() != gain || !self.ramp_at(now, rate).is_done() {
                self.send(engine, index, gain, JUMP, false, now)?;
            }
            // As told: nothing of the bus before.
            (self.gain, self.frozen, self.leads_in) = (gain, false, None);
        } else if self.moved_by != last.id && last.freeze {
            engine.freeze_bus(index)?;
            (self.ramp, self.since) = (Ramp::constant(self.ramp_at(now, rate).value()), now);
            // It is where it should be.
            (self.gain, self.fades, self.held, self.frozen, self.leads_in) = (gain, false, false, true, None);
        } else if self.moved_by != last.id {
            match last.from {
                Some(from) if last.smooth => {
                    self.send(engine, index, from, SMOOTH, true, now)?;
                    (self.moved_by, self.leads_in) = (last.id, Some(now));
                    return Ok(());
                }
                Some(from) => self.send(engine, index, from, JUMP, false, now)?,
                None => {}
            }
            if self.ramp.target() != gain || self.fade(now, rate).is_some() {
                self.send(engine, index, gain, last.time.unwrap_or(SMOOTH), last.time.is_some(), now)?;
            }
            (self.gain, self.frozen) = (gain, false);
        } else if let Some(since) = self.leads_in {
            if self.led_in(now) {
                let (time, curve) = last.time.unwrap_or(SMOOTH);
                let late = if last.held { Duration::ZERO } else { now.saturating_duration_since(since) };
                let left = time.saturating_sub(late).max(PARAM_SMOOTHING);
                self.send(engine, index, gain, (left, curve), true, now)?;
            }
        } else {
            // The show's limits or its saved level changed. A fade goes on to where it may, in the time it has left.
            let fade = self.fade(now, rate).zip(last.time);
            let too_loud = fade.is_some_and(|(ramp, _)| ramp.value() > max * 1.0001);
            if self.gain == gain && !too_loud {
                return Ok(());
            }
            match fade {
                Some((ramp, (_, curve))) => {
                    if too_loud {
                        self.send(engine, index, max, JUMP, true, now)?;
                    }
                    self.send(engine, index, gain, (time_of(ramp.left(), rate), curve), true, now)?;
                }
                None => self.send(engine, index, gain, SMOOTH, false, now)?,
            }
        }
        self.moved_by = last.id;
        Ok(())
    }

    /// It has come to where its fade starts, which is to be sent.
    fn led_in(&self, now: Instant) -> bool {
        self.leads_in.is_some_and(|since| now.saturating_duration_since(since) >= PARAM_SMOOTHING)
    }
}

/// See the module's documentation.
pub(crate) struct Slots {
    /// Heard in place of the settings' matrix ([`crate::Runner::hear_matrix`]).
    pub tried: Option<OutputMatrix>,
    slots: Vec<Slot>,
    /// The crosspoints of the matrix set last.
    points: Vec<Crosspoint>,
    /// Another bus than before is in some slot.
    moved: bool,
    /// The engine's queue had no room for something.
    behind: bool,
    /// The engine's sample rate.
    rate: u32,
}

impl Slots {
    /// Of a new engine: all at 0 dB and open, the matrix empty.
    pub(crate) fn new(rate: u32, now: Instant) -> Self {
        let slot = || Slot {
            used: Use::Free,
            gain: 1.0,
            moved_by: 0,
            ramp: Ramp::constant(1.0),
            since: now,
            fades: false,
            held: false,
            frozen: false,
            leads_in: None,
            muted: false,
            effects: Vec::new(),
            sounds: false,
            stale: false,
        };
        Self {
            tried: None,
            slots: (0..MAX_BUSSES).map(|_| slot()).collect(),
            points: Vec::new(),
            moved: false,
            behind: false,
            rate,
        }
    }

    /// The slot of a bus of the show; `None` for one that is not mixed ([`Show::mixed_busses`]) or waits for a slot.
    pub(crate) fn slot_of(&self, bus: &str) -> Option<usize> {
        self.slots.iter().position(|slot| matches!(&slot.used, Use::Bus(id) if id == bus))
    }

    /// [`Slots::slot_of`], or else the slot of a removed bus which a voice still uses.
    pub(crate) fn last_slot_of(&self, bus: &str) -> Option<usize> {
        let gone = || self.slots.iter().position(|slot| matches!(&slot.used, Use::Gone(id) if id == bus));
        self.slot_of(bus).or_else(gone)
    }

    /// Whether the bus has a slot.
    pub(crate) fn has(&self, bus: &str) -> bool {
        self.slot_of(bus).is_some()
    }

    /// The gain a bus's fader has reached in the fade `last`, and the time that has left; `None` once it is over, or if
    /// it is none. One not sent yet has its whole time to go.
    pub(crate) fn fade(&self, bus: &str, last: &Move, now: Instant) -> Option<(f32, Duration)> {
        let slot = &self.slots[self.slot_of(bus)?];
        let (time, _) = last.time?;
        if slot.moved_by != last.id {
            return Some((last.from.unwrap_or_else(|| slot.ramp_at(now, self.rate).value()), time));
        }
        if let Some(since) = slot.leads_in {
            let left = time.saturating_sub(now.saturating_duration_since(since));
            return Some((slot.ramp_at(now, self.rate).value(), left));
        }
        slot.fade(now, self.rate).map(|ramp| (ramp.value(), time_of(ramp.left(), self.rate)))
    }

    /// Whether a bus's fade is under way, and not paused.
    pub(crate) fn is_fading(&self, now: Instant) -> bool {
        self.slots.iter().any(|slot| !slot.held && slot.fade(now, self.rate).is_some())
    }

    /// The gain a bus's fader has reached; `None` without a slot.
    pub(crate) fn gain(&self, bus: &str, now: Instant) -> Option<f32> {
        Some(self.slots[self.slot_of(bus)?].ramp_at(now, self.rate).value())
    }

    /// The engine ended the way of `slot` at `gain`. The bus and the move that ended it so, if that was the last.
    pub(crate) fn frozen_at(&mut self, slot: usize, gain: f32, now: Instant) -> Option<(String, u64)> {
        let slot = self.slots.get_mut(slot).filter(|slot| slot.frozen)?;
        (slot.ramp, slot.since) = (Ramp::constant(gain), now);
        match &slot.used {
            Use::Bus(id) => Some((id.clone(), slot.moved_by)),
            _ => None,
        }
    }

    /// The level of a frozen bus is now known to be `gain`: there is nothing to tell the engine.
    pub(crate) fn settle(&mut self, bus: &str, gain: f32) {
        if let Some(slot) = self.slot_of(bus) {
            self.slots[slot].gain = gain;
        }
    }

    /// The bus an engine's report of `slot` is about, `sounds`: of a signal. `None` for one the show no longer has, and
    /// for the rest of what sounded there before the bus came.
    pub(crate) fn metered(&mut self, slot: usize, sounds: bool) -> Option<&str> {
        let slot = self.slots.get_mut(slot)?;
        slot.sounds = sounds;
        if std::mem::take(&mut slot.stale) {
            return None;
        }
        match &slot.used {
            Use::Bus(id) => Some(id),
            _ => None,
        }
    }

    /// Whether a bus was heard by its last report, if only by the tail of its effects.
    pub(crate) fn sound(&self) -> bool {
        self.slots.iter().any(|slot| slot.sounds)
    }

    /// The bus of the show in `slot`.
    pub(crate) fn bus_in(&self, slot: usize) -> Option<&str> {
        match &self.slots.get(slot)?.used {
            Use::Bus(id) => Some(id),
            _ => None,
        }
    }

    /// The gains of a voice that goes to `busses` ([`Show::heard_sends`]), with those in `live` in place of the cue's
    /// own. One without a slot gets none: silent is safer than heard in the wrong place.
    pub(crate) fn sends(&self, show: &Show, busses: &[BusSend], live: &[LiveSend]) -> Sends {
        let max = db_to_gain(show.level_limits.max_db as f32);
        busses.iter().fold(Sends::NONE.with_max(max), |sends, send| match self.slot_of(&send.bus) {
            Some(slot) => {
                let live = live.iter().find(|live| live.own.bus == send.bus);
                sends.with(slot, live.map_or_else(|| send_gain(send.level_db), |live| live.gain))
            }
            None => sends,
        })
    }

    /// Whether a voice with these sends reaches any of the device's `channels`, whatever its own level.
    /// A bus in a fade counts as heard: it is, or will be.
    pub(crate) fn reach(&self, sends: &Sends, channels: usize, now: Instant) -> bool {
        self.points.iter().any(|point| {
            let slot = &self.slots[point.slot];
            point.gain > 0.0
                && point.channel < channels
                && sends.gain(point.slot) > 0.0
                && (slot.gain > 0.0 || slot.fade(now, self.rate).is_some())
                && !slot.muted
        })
    }

    /// Whether a bus got a slot or lost its own since the last call.
    pub(crate) fn take_moved(&mut self) -> bool {
        std::mem::take(&mut self.moved)
    }

    /// Something could not be sent.
    pub(crate) fn is_behind(&self) -> bool {
        self.behind
    }

    /// Whether [`Slots::sync`] has something to do although neither show nor settings changed. `in_use`: a voice goes
    /// to this slot, or is still fading out of it.
    pub(crate) fn is_due(&self, engine: &Controller, now: Instant, in_use: impl Fn(usize) -> bool) -> bool {
        self.behind
            || self.slots.iter().any(|slot| slot.led_in(now))
            || self.slots.iter().enumerate().any(|(i, slot)| match slot.used {
                Use::Gone(_) => !in_use(i),
                Use::Clearing => engine.matrix_settled(),
                Use::Free | Use::Bus(_) => false,
            })
    }

    /// Brings the engine in line with the show's busses, their live state and the settings' routing. The error is the
    /// first of what could not be sent.
    pub(crate) fn sync(
        &mut self,
        show: &Show,
        faders: &mut Faders,
        settings: &LocalSettings,
        engine: &mut Controller,
        now: Instant,
        in_use: impl Fn(usize) -> bool,
    ) -> Result<(), EngineError> {
        let busses = show.mixed_busses();
        let settled = engine.matrix_settled();
        let known = |slot: &Slot| matches!(slot.used, Use::Bus(_));
        for (i, slot) in self.slots.iter_mut().enumerate() {
            let has = |id: &str| busses.iter().any(|(bus, _)| *bus == id);
            let was_known = known(slot);
            slot.used = match std::mem::replace(&mut slot.used, Use::Free) {
                Use::Clearing if !settled => Use::Clearing,
                Use::Free | Use::Clearing => Use::Free,
                Use::Bus(id) | Use::Gone(id) if has(&id) => Use::Bus(id),
                Use::Bus(id) | Use::Gone(id) if in_use(i) => Use::Gone(id),
                Use::Bus(_) | Use::Gone(_) => Use::Clearing,
            };
            self.moved |= known(slot) != was_known;
        }

        let limits = show.level_limits.of_busses();
        let max = db_to_gain(limits.max_db as f32);
        let mut result = Ok(());
        // Nothing of the bus before rings where the next one plays.
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if matches!(slot.used, Use::Clearing | Use::Free) {
                let nothing = &mut LiveEffects::default();
                let target = EffectTarget::Bus(i);
                result = result.and(nothing.tell(engine, target, Vec::new(), &mut slot.effects, now));
            }
        }
        // A removed bus with a voice on it goes on, but its effects stop listening where another bus is about to be.
        let is_heard = self.slots.iter().map(|slot| matches!(slot.used, Use::Bus(_) | Use::Gone(_)));
        let is_heard: Vec<bool> = is_heard.collect();
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if matches!(slot.used, Use::Gone(_)) {
                let wanted = effects::hearing_only(&slot.effects, |key| is_heard[key]);
                let nothing = &mut LiveEffects::default();
                result =
                    result.and(nothing.tell(engine, EffectTarget::Bus(i), wanted, &mut slot.effects, now));
            }
        }
        // All have their slots before any is told of its effects, as those may go by another bus.
        let mut places = Vec::with_capacity(busses.len());
        for (id, saved) in busses {
            if let Some(slot) = self.slot_of(id) {
                places.push((id, saved, slot, false));
            } else if let Some(slot) = self.slots.iter().position(|slot| slot.used == Use::Free) {
                let taken = &mut self.slots[slot];
                (taken.used, taken.stale) = (Use::Bus(id.to_owned()), taken.sounds);
                self.moved = true;
                places.push((id, saved, slot, true));
            }
            // (Else it gets one as soon as that of a removed bus is free.)
        }
        for (id, saved, slot, fresh) in places {
            let fader = faders.get(id);
            let (gain, muted) = (fader.gain(saved, limits), fader.muted);
            let told = &mut self.slots[slot];
            result = result.and(told.steer(engine, slot, gain, max, &fader.last, fresh, now));
            if told.muted != muted {
                match engine.mute_bus(slot, muted) {
                    Ok(()) => told.muted = muted,
                    Err(e) => result = result.and(Err(e)),
                }
            }
            let saved = show.bus(id).map_or(&[][..], |bus| &bus.effects);
            let live = faders.effects_mut(id);
            live.settle(now);
            if fresh {
                live.anew(now);
            }
            let wanted = effects::params(&live.over(saved), |bus| self.slot_of(bus));
            let target = EffectTarget::Bus(slot);
            let told = &mut self.slots[slot];
            result = result.and(live.tell(engine, target, wanted, &mut told.effects, now));
        }
        self.behind = result.is_err();

        let (routing, levels) = match &self.tried {
            Some(tried) => (&tried.routing, &tried.levels),
            None => (&settings.output_routing, &settings.output_levels),
        };
        let taken = settings.taken_channels();
        let points: Vec<Crosspoint> = (self.slots.iter().enumerate())
            .filter_map(|(i, slot)| match &slot.used {
                Use::Bus(id) | Use::Gone(id) => Some((i, id)),
                Use::Free | Use::Clearing => None,
            })
            .flat_map(|(slot, id)| {
                let routes = routes_of(routing, id).iter();
                // (What is routed onto the pilot tone's channel would keep a changeover unit from noticing that it is gone.)
                let free = routes.filter(move |route| !taken.contains(&Some(route.channel)));
                free.filter_map(move |route| crosspoint(slot, route, levels))
            })
            .collect();
        if points != self.points {
            // Kept by the controller until there is room for it.
            engine.set_matrix(Matrix::new(points.iter().copied()));
            self.points = points;
        }
        result
    }
}

/// `route` at the level it is heard at; the engine plays none louder than +24 dB.
fn crosspoint(slot: usize, route: &Route, levels: &OutputLevels) -> Option<Crosspoint> {
    let side = match route.side {
        BusSide::Left => Side::Left,
        BusSide::Right => Side::Right,
    };
    let gain = db_to_gain(levels.heard(route) as f32);
    Some(Crosspoint { slot, side, channel: route.channel.checked_sub(1)?, gain })
}
