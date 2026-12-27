//! What the operator and the show do to the busses while it runs: a level over the saved one, mutes, and effects faded or
//! switched on or off. It is never saved. How the engine gets there is up to [`crate::busses::Slots`]: here is only
//! what is wanted, so however often a fader moves between two ticks, the engine is told once, of the last move.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use jq_engine::{Curve, Ramp, db_to_gain, gain_to_db};
use jq_show::{Bus, Effect, EffectId, LevelLimits, SILENCE_DB, Show};

use crate::effects::live::{self, Fade, LiveEffects, Part};

/// A level a fader is sent to: in dB, or that much above (below) the one it stands at or is going to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Step {
    pub(crate) db: f64,
    pub(crate) relative: bool,
}

impl Step {
    /// The level it comes to from `current`, between the limits of busses.
    pub(crate) fn level(self, current: f64, limits: LevelLimits) -> f64 {
        let to = if self.relative {
            // As for a cue: from silence a step up starts at the minimum.
            (current.max(limits.min_db) + self.db).max(limits.min_db)
        } else {
            self.db
        };
        limits.level(to, 0.0).unwrap_or(SILENCE_DB)
    }
}

/// A fader's gain as a level.
pub(crate) fn level_of(gain: f32) -> f64 {
    f64::from(gain_to_db(gain)).max(SILENCE_DB)
}

/// The way a fader takes to its level. Every move has a number of its own, so one to where the fader is going already
/// still counts as a new one (it ends a fade there).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Move {
    /// 0: never moved.
    pub(crate) id: u64,
    /// A fade over this time along the curve; `None`: smoothed only.
    pub(crate) time: Option<(Duration, Curve)>,
    /// The gain it starts at whatever the engine has: that of the device before, or where a load has it by then.
    pub(crate) from: Option<f32>,
    /// Something sounds on the bus: it gets to `from` smoothly, not at once.
    pub(crate) smooth: bool,
    /// Its cue is paused: the fader stands on its way.
    pub(crate) held: bool,
    /// Its cue was ended: the fader stays wherever the engine has it, which the level says as well as is known.
    pub(crate) freeze: bool,
}

/// A bus's live state.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Fader {
    /// The level in dB that takes the place of the saved one; `None`: that one.
    level: Option<f64>,
    pub(crate) muted: bool,
    pub(crate) last: Move,
}

/// What was done to a fader ([`Fader::over`]).
pub(crate) struct LevelOver {
    pub(crate) level_db: Option<f64>,
    pub(crate) muted: bool,
}

impl Fader {
    pub(crate) fn over(&self) -> LevelOver {
        let Self { level, muted, last: _ } = *self;
        LevelOver { level_db: level, muted }
    }

    /// Where the fader stands or is going, dB; `saved` is the show's level.
    pub(crate) fn level(&self, saved: f64, limits: LevelLimits) -> f64 {
        limits.level(self.level.unwrap_or(saved), 0.0).unwrap_or(SILENCE_DB)
    }

    /// The same as a gain.
    pub(crate) fn gain(&self, saved: f64, limits: LevelLimits) -> f32 {
        db_to_gain(self.level(saved, limits) as f32)
    }
}

/// See the module's documentation. Only busses that were touched have an entry.
#[derive(Default)]
pub(crate) struct Faders {
    busses: HashMap<String, Fader>,
    /// What lies over the saved effects, by bus.
    effects: HashMap<String, LiveEffects>,
    last_move: u64,
    /// Something is to be told to the engine.
    pub(crate) changed: bool,
}

impl Faders {
    pub(crate) fn get(&self, bus: &str) -> Fader {
        self.busses.get(bus).copied().unwrap_or_default()
    }

    /// Moves a bus's fader to `level` (dB; `None`: the saved one). Returns the move's number.
    pub(crate) fn set_level(
        &mut self,
        bus: &str,
        level: Option<f64>,
        time: Option<(Duration, Curve)>,
    ) -> u64 {
        self.set(bus, level, Move { time, ..Move::default() })
    }

    /// The same the way of `way`, whose number does not matter.
    pub(crate) fn set(&mut self, bus: &str, level: Option<f64>, way: Move) -> u64 {
        let last = self.next_move(way);
        let fader = self.busses.entry(bus.to_owned()).or_default();
        (fader.level, fader.last) = (level, last);
        last.id
    }

    /// Lets the fade a bus's fader is in stand, or go on.
    pub(crate) fn hold(&mut self, bus: &str, held: bool) {
        if let Some(fader) = self.busses.get_mut(bus).filter(|fader| fader.last.held != held) {
            fader.last.held = held;
            self.changed = true;
        }
    }

    /// Ends the fade a bus's fader is in where it is: at about `level`.
    pub(crate) fn freeze(&mut self, bus: &str, level: Option<f64>) {
        self.set(bus, level, Move { freeze: true, ..Move::default() });
    }

    /// The engine tells where the fader stopped at the end of the move `id` (see [`Faders::freeze`]).
    pub(crate) fn frozen_at(&mut self, bus: &str, id: u64, level: Option<f64>) {
        if let Some(fader) = self.busses.get_mut(bus).filter(|fader| fader.last.id == id) {
            fader.level = level;
        }
    }

    pub(crate) fn set_muted(&mut self, bus: &str, muted: bool) {
        self.busses.entry(bus.to_owned()).or_default().muted = muted;
        self.changed = true;
    }

    /// What lies over the saved effects of a bus.
    pub(crate) fn effects(&self, bus: &str) -> Option<&LiveEffects> {
        self.effects.get(bus)
    }

    /// The same to be changed, which the engine is to be told.
    pub(crate) fn effects_mut(&mut self, bus: &str) -> &mut LiveEffects {
        self.changed = true;
        self.effects.entry(bus.to_owned()).or_default()
    }

    /// An effect of `bus` by itself, its own or one that a cue added.
    pub(crate) fn effect_of(&self, bus: &Bus, id: EffectId) -> Option<Effect> {
        let own =
            bus.effects.iter().chain(self.effects(&bus.id).into_iter().flat_map(LiveEffects::all_added));
        own.into_iter().find(|effect| effect.id == id).cloned()
    }

    /// Whether an effect of a bus is off now.
    pub(crate) fn is_effect_off(&self, bus: &str, effect: &Effect) -> bool {
        self.effects(bus).and_then(|live| live.is_off(effect.id)).unwrap_or(effect.off)
    }

    /// Switches an effect of a bus off or on; back to the saved state, `None` or the same, nothing lies over that.
    pub(crate) fn switch_effect(&mut self, bus: &str, effect: &Effect, off: Option<bool>, now: Instant) {
        let live = self.effects_mut(bus);
        match off.filter(|off| *off != effect.off) {
            Some(off) => {
                live.start(effect, Part::On, if off { 0.0 } else { 1.0 }, Fade::SMOOTH, now);
            }
            None => live.drop_part(effect.id, Part::On),
        }
    }

    /// Whether something that was moved has come to its end, and is to be taken out ([`LiveEffects::settle`]).
    pub(crate) fn settles(&self, now: Instant) -> bool {
        self.effects.values().any(|live| live.settles(now))
    }

    /// The saved level and effects, unmuted: of one bus, or of all.
    pub(crate) fn reset(&mut self, bus: Option<&str>) {
        let last = self.next_move(Move::default());
        for (_, fader) in self.busses.iter_mut().filter(|(id, _)| bus.is_none_or(|bus| bus == *id)) {
            *fader = Fader { last, ..Fader::default() };
        }
        let hit = self.effects.iter_mut().filter(|(id, _)| bus.is_none_or(|bus| bus == *id));
        hit.for_each(|(_, live)| live.clear());
    }

    fn next_move(&mut self, way: Move) -> Move {
        self.changed = true;
        self.last_move += 1;
        Move { id: self.last_move, ..way }
    }

    /// The show was edited: a level saved anew takes the place of the live one, and what was done to a bus that is
    /// gone is forgotten. A saved level that only new limits (or undoing them) moved was not edited: the live one
    /// stays, within these limits too. What lies over a value of an effect goes the same way.
    pub(crate) fn follow_edit(&mut self, before: &Show, after: &Show) {
        let (old, new) = (before.level_limits.of_busses(), after.level_limits.of_busses());
        let alike = |limits: LevelLimits, a: f64, b: f64| limits.level(a, 0.0) == limits.level(b, 0.0);
        self.busses.retain(|id, _| after.bus(id).is_some());
        self.effects.retain(|id, live| {
            let bus = after.bus(id);
            bus.is_some_and(|bus| {
                live.drop_edited(&bus.effects);
                true
            })
        });
        let edited = |id: &str| match (before.bus(id), after.bus(id)) {
            (Some(was), Some(is)) => {
                let (was, is) = (was.level_db, is.level_db);
                was != is && (old == new || !(alike(old, was, is) || alike(new, was, is)))
            }
            _ => false,
        };
        let live = self.busses.iter().filter(|(id, fader)| fader.level.is_some() && edited(id));
        let replaced: Vec<String> = live.map(|(id, _)| id.clone()).collect();
        for id in replaced {
            self.set_level(&id, None, None);
        }
    }

    /// For a new engine, whose faders have not moved yet: each jumps to where it was. `fade`: where a bus's fader is
    /// in a fade still running, and what is left of its time. The moves keep their numbers, by which cues know theirs.
    /// `now` is the time here and there.
    pub(crate) fn carried(
        &self,
        show: &Show,
        fade: impl Fn(&str, &Move) -> Option<(f32, Duration)>,
        now: (Instant, Instant),
    ) -> Self {
        let limits = show.level_limits.of_busses();
        let mut carried = Self { last_move: self.last_move, changed: true, ..Self::default() };
        for (id, fader) in &self.busses {
            let Some(bus) = show.bus(id) else { continue };
            let (from, time) =
                match fader.last.time.and_then(|(_, curve)| Some((fade(id, &fader.last)?, curve))) {
                    Some(((from, left), curve)) => (from, Some((left, curve))),
                    None => (fader.gain(bus.level_db, limits), None),
                };
            let last = match fader.last {
                Move { id: 0, .. } => Move::default(),
                Move { id, held, .. } => Move { id, time, from: Some(from), held, ..Move::default() },
            };
            carried.busses.insert(id.clone(), Fader { last, ..*fader });
        }
        let effects = self.effects.iter().filter(|(id, _)| show.bus(id).is_some());
        carried.effects = effects.map(|(id, live)| (id.clone(), live.moved_over(now.0, now.1))).collect();
        carried
    }
}

/// What a fast-forward did to a bus.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Done {
    /// Sent it to a level: the move with this number among those of the fast-forward.
    Moved(u64, Step, Option<(Duration, Curve)>),
    /// Paused the cue that fades it, or resumed it.
    Held(bool),
    /// Ended the fade where it was.
    Frozen,
}

/// What the cues on the way of a fast-forward did to the busses, and at which frame. Where a fader comes to depends on
/// where it stands when the load plays, so nothing is worked out before.
#[derive(Debug, Default)]
pub(crate) struct BusLog {
    steps: Vec<(String, u64, Done)>,
    /// What was done to effects, and when by the clock of the fast-forward.
    effects: Vec<(String, Instant, live::Done)>,
    /// That clock at the end.
    ended: Option<Instant>,
    /// The frame the fast-forward ended at.
    pub(crate) end: u64,
}

/// Where a fader is by the end of a [`BusLog`].
pub(crate) struct Played {
    /// Where it stands or is going, dB.
    pub(crate) level: f64,
    /// The way it is on there.
    pub(crate) ramp: Ramp,
    pub(crate) curve: Curve,
    /// The number of the move it is on, among those of the fast-forward; `None` if that was ended.
    pub(crate) last: Option<u64>,
}

impl BusLog {
    pub(crate) fn note(&mut self, bus: &str, frame: u64, done: Done) {
        self.steps.push((bus.to_owned(), frame, done));
    }

    pub(crate) fn note_effect(&mut self, bus: &str, at: Instant, done: live::Done) {
        self.effects.push((bus.to_owned(), at, done));
    }

    /// The fast-forward is over, by its clocks.
    pub(crate) fn finish(&mut self, frame: u64, now: Instant) {
        (self.end, self.ended) = (frame, Some(now));
    }

    /// The cue that made the move `id` of effects was ended after the fast-forward, before it plays.
    pub(crate) fn end_effects(&mut self, bus: &str, id: u64) {
        if let Some(ended) = self.ended {
            self.note_effect(bus, ended, live::Done::Frozen(id));
        }
    }

    /// The busses whose effects something was done to, each once.
    pub(crate) fn effect_busses(&self) -> Vec<String> {
        let mut busses: Vec<String> = Vec::new();
        for (bus, ..) in &self.effects {
            if !busses.contains(bus) {
                busses.push(bus.clone());
            }
        }
        busses
    }

    /// What was done to the effects of `bus`, and how long before the end.
    pub(crate) fn effects_of(&self, bus: &str) -> Vec<(Duration, live::Done)> {
        let ago = |at: Instant| self.ended.map_or(Duration::ZERO, |end| end.saturating_duration_since(at));
        self.effects
            .iter()
            .filter(|(id, ..)| id == bus)
            .map(|(_, at, done)| (ago(*at), done.clone()))
            .collect()
    }

    /// The cue that made the move `id` was ended after the fast-forward, before it plays.
    pub(crate) fn end_move(&mut self, bus: &str, id: u64) {
        let last = self.steps.iter().rev().find_map(|(b, _, done)| match done {
            Done::Moved(id, ..) if b == bus => Some(*id),
            _ => None,
        });
        if last == Some(id) {
            self.note(bus, self.end, Done::Frozen);
        }
    }

    /// The busses something was done to, each once.
    pub(crate) fn busses(&self) -> Vec<String> {
        let mut busses: Vec<String> = Vec::new();
        for (bus, ..) in &self.steps {
            if !busses.contains(bus) {
                busses.push(bus.clone());
            }
        }
        busses
    }

    /// Does to a fader that is at `gain`, standing at or going to `level`, what was done to `bus`. `frames`: how many
    /// a time takes.
    pub(crate) fn play(
        &self,
        bus: &str,
        gain: f32,
        level: f64,
        limits: LevelLimits,
        frames: impl Fn(Duration) -> u32,
    ) -> Played {
        let mut played = Played { level, ramp: Ramp::constant(gain), curve: Curve::LINEAR, last: None };
        let (mut at, mut held) = (0, false);
        for &(_, frame, done) in self.steps.iter().filter(|(b, ..)| b == bus) {
            if !held {
                played.ramp.skip(frame.saturating_sub(at));
            }
            at = frame;
            match done {
                Done::Moved(id, step, time) => {
                    played.level = step.level(played.level, limits);
                    let (time, curve) = time.unwrap_or((Duration::ZERO, Curve::LINEAR));
                    played.ramp.start(db_to_gain(played.level as f32), frames(time), curve);
                    (played.curve, played.last, held) = (curve, Some(id), false);
                }
                Done::Held(now) => held = now,
                Done::Frozen => {
                    if !played.ramp.is_done() {
                        played.ramp = Ramp::constant(played.ramp.value());
                        played.level = level_of(played.ramp.value());
                    }
                    (played.last, held) = (None, false);
                }
            }
        }
        if !held {
            played.ramp.skip(self.end.saturating_sub(at));
        }
        played
    }
}
