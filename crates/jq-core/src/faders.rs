//! What the operator and the show do to the busses' faders while it runs: a level over the saved one, and mutes. It is
//! never saved. How the engine gets there is up to [`crate::busses::Slots`]: here is only what is wanted, so however
//! often a fader moves between two ticks, the engine is told once, of the last move.

use std::collections::HashMap;
use std::time::Duration;

use jq_engine::{Curve, db_to_gain};
use jq_show::{LevelLimits, SILENCE_DB, Show};

/// The way a fader takes to its level. Every move has a number of its own, so one to where the fader is going already
/// still counts as a new one (it ends a fade there).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Move {
    /// 0: never moved.
    pub(crate) id: u64,
    /// A fade over this time along the curve; `None`: smoothed only.
    pub(crate) time: Option<(Duration, Curve)>,
    /// The gain it starts at whatever the engine has: that of the device before.
    pub(crate) from: Option<f32>,
}

/// A bus's live state.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Fader {
    /// The level in dB that takes the place of the saved one; `None`: that one.
    level: Option<f64>,
    pub(crate) muted: bool,
    pub(crate) last: Move,
}

impl Fader {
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
    last_move: u64,
    /// Something is to be told to the engine.
    pub(crate) changed: bool,
}

impl Faders {
    pub(crate) fn get(&self, bus: &str) -> Fader {
        self.busses.get(bus).copied().unwrap_or_default()
    }

    /// Moves a bus's fader to `level` (dB; `None`: the saved one).
    pub(crate) fn set_level(&mut self, bus: &str, level: Option<f64>, time: Option<(Duration, Curve)>) {
        let last = self.next_move(time, None);
        let fader = self.busses.entry(bus.to_owned()).or_default();
        (fader.level, fader.last) = (level, last);
    }

    pub(crate) fn set_muted(&mut self, bus: &str, muted: bool) {
        self.busses.entry(bus.to_owned()).or_default().muted = muted;
        self.changed = true;
    }

    /// The saved level, unmuted: of one bus, or of all.
    pub(crate) fn reset(&mut self, bus: Option<&str>) {
        let last = self.next_move(None, None);
        for (_, fader) in self.busses.iter_mut().filter(|(id, _)| bus.is_none_or(|bus| bus == *id)) {
            *fader = Fader { last, ..Fader::default() };
        }
    }

    fn next_move(&mut self, time: Option<(Duration, Curve)>, from: Option<f32>) -> Move {
        self.changed = true;
        self.last_move += 1;
        Move { id: self.last_move, time, from }
    }

    /// The show was edited: a level saved anew takes the place of the live one, and what was done to a bus that is
    /// gone is forgotten. A saved level that only new limits (or undoing them) moved was not edited: the live one
    /// stays, within these limits too.
    pub(crate) fn follow_edit(&mut self, before: &Show, after: &Show) {
        let (old, new) = (before.level_limits.of_busses(), after.level_limits.of_busses());
        let alike = |limits: LevelLimits, a: f64, b: f64| limits.level(a, 0.0) == limits.level(b, 0.0);
        self.busses.retain(|id, _| after.bus(id).is_some());
        let edited = |id: &str| match (before.bus(id), after.bus(id)) {
            (Some(was), Some(is)) => {
                let (was, is) = (was.level_db, is.level_db);
                was != is && (old == new || !(alike(old, was, is) || alike(new, was, is)))
            }
            _ => false,
        };
        let live = self.busses.iter().filter(|(id, fader)| fader.level.is_some() && edited(id));
        let replaced: Vec<String> = live.map(|(id, _)| id.clone()).collect();
        replaced.iter().for_each(|id| self.set_level(id, None, None));
    }

    /// For a new engine, whose faders have not moved yet: each jumps to where it was. `fade`: where a bus's fader is
    /// in a fade still running, and what is left of its time.
    pub(crate) fn carried(&self, show: &Show, fade: impl Fn(&str, &Move) -> Option<(f32, Duration)>) -> Self {
        let limits = show.level_limits.of_busses();
        let mut carried = Self::default();
        for (id, fader) in &self.busses {
            let Some(bus) = show.bus(id) else { continue };
            let (from, time) =
                match fader.last.time.and_then(|(_, curve)| Some((fade(id, &fader.last)?, curve))) {
                    Some(((from, left), curve)) => (from, Some((left, curve))),
                    None => (fader.gain(bus.level_db, limits), None),
                };
            let last = carried.next_move(time, Some(from));
            carried.busses.insert(id.clone(), Fader { last, ..*fader });
        }
        carried
    }
}
