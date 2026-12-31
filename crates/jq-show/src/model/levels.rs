//! The limits of a show's levels ([`LevelLimits`]) and bringing the levels of cues and busses into them.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::control::VolumeAction;
use super::cue::{Cue, CueKind};
use super::mark::{Mark, MarkTrigger};
use super::{CueId, Show};

/// Volume that is silence whatever the limits (the bottom of a fader).
pub const SILENCE_DB: f64 = -120.0;

/// The levels of the own cues of the triggers among `marks`.
fn own_levels<'a>(
    marks: impl Iterator<Item = &'a mut Vec<Mark>>,
) -> impl Iterator<Item = (CueId, LevelOf, &'a mut f64)> {
    let triggers = marks.flatten().filter_map(Mark::as_trigger_mut);
    triggers.filter_map(MarkTrigger::own_cue_mut).flat_map(Cue::levels_mut)
}

impl Cue {
    /// The volumes this cue, a group's cues and the own cues of triggers set, by cue: a sound's,
    /// live cue's or playlist's volume, a fade's target (without one it fades to silence).
    pub fn levels(&self) -> Vec<(CueId, f64)> {
        let mut cue = self.clone();
        cue.levels_mut().into_iter().map(|(id, _, db)| (id, *db)).collect()
    }

    /// Each with the cue it is of and what it is a level of.
    fn levels_mut(&mut self) -> Vec<(CueId, LevelOf, &mut f64)> {
        let id = self.id;
        match &mut self.kind {
            CueKind::Sound(s) => {
                let own = own_levels(std::iter::once(&mut s.marks));
                std::iter::once((id, LevelOf::Cue, &mut s.volume_db)).chain(own).collect()
            }
            CueKind::Live(l) => vec![(id, LevelOf::Cue, &mut l.volume_db)],
            CueKind::Playlist(p) => {
                let own = own_levels(p.items.iter_mut().map(|item| &mut item.marks));
                std::iter::once((id, LevelOf::Cue, &mut p.volume_db)).chain(own).collect()
            }
            // A step is no level, and one the cue does not fade to sets nothing.
            CueKind::Volume(f)
                if f.action == VolumeAction::FadeBy || !(f.fades_level() || f.fades_bus().is_some()) =>
            {
                Vec::new()
            }
            CueKind::Volume(f) => {
                let of = if f.fades_bus().is_some() { LevelOf::Bus } else { LevelOf::Cue };
                f.volume_db.as_mut().map(|db| (id, of, db)).into_iter().collect()
            }
            CueKind::Group(g) => g.cues.iter_mut().flat_map(Cue::levels_mut).collect(),
            _ => Vec::new(),
        }
    }

    /// Lowers volumes above the maximum of `limits` (that of
    /// [`LevelLimits::of_busses`] where a bus is faded) to it, those that
    /// differ from `before` (the cue as it was; `None` = all) in the level or
    /// what it is of: a volume read from a show file stays as it is (it plays
    /// at the maximum) until it is changed. The same goes for its sends, or
    /// those it fades, and their range ([`crate::bus::BusSend::RANGE`],
    /// [`super::VolumeCue::send_range`]).
    pub fn cap_changed_levels(&mut self, before: Option<&Cue>, limits: LevelLimits) {
        let mut before_ = before.cloned();
        let old: HashMap<CueId, (LevelOf, f64)> =
            (before_.iter_mut().flat_map(Cue::levels_mut)).map(|(id, of, db)| (id, (of, *db))).collect();
        for (id, of, db) in self.levels_mut() {
            if old.get(&id) != Some(&(of, *db)) {
                *db = db.min(of.limits(limits).max_db);
            }
        }
        self.cap_changed_sends(before);
    }
}

/// What a level is of, which says the limits it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LevelOf {
    Cue,
    /// The fader of a bus.
    Bus,
}

impl LevelOf {
    fn limits(self, limits: LevelLimits) -> LevelLimits {
        match self {
            Self::Cue => limits,
            Self::Bus => limits.of_busses(),
        }
    }
}

/// What [`Show::clamp_levels`] changed (cues inside groups by their own id).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LevelChanges {
    /// Lowered (or raised, if they played capped at a lower maximum before)
    /// to the new maximum.
    pub capped: Vec<CueId>,
    /// Cues that fade a bus, lowered to the maximum of busses.
    pub capped_bus_fades: Vec<CueId>,
    /// Audible before, silent now.
    pub silenced: Vec<CueId>,
    /// The names of busses whose faders were lowered to the maximum of theirs.
    pub capped_busses: Vec<String>,
    /// Those of busses audible before, silent now.
    pub silenced_busses: Vec<String>,
}

impl Show {
    /// Brings every volume (the busses' levels, and those cues fade them to,
    /// into [`LevelLimits::of_busses`]) into new limits after the old ones: above the
    /// maximum to it; at or below either minimum to [`SILENCE_DB`], so what
    /// was silent stays so when the minimum goes down, and what the new one
    /// silences stays so when it goes down again later.
    pub fn clamp_levels(&mut self, old: LevelLimits, new: LevelLimits) -> LevelChanges {
        let mut changes = LevelChanges::default();
        for (id, of, db) in self.hosts_mut().flat_map(Cue::levels_mut) {
            match clamp_level(db, of.limits(old), of.limits(new)) {
                Some(Clamped::Capped) if of == LevelOf::Bus => changes.capped_bus_fades.push(id),
                Some(Clamped::Capped) => changes.capped.push(id),
                Some(Clamped::Silenced) => changes.silenced.push(id),
                None => {}
            }
        }
        changes.capped.dedup();
        changes.silenced.dedup();
        for bus in &mut self.busses {
            match clamp_level(&mut bus.level_db, old.of_busses(), new.of_busses()) {
                Some(Clamped::Capped) => changes.capped_busses.push(bus.name.clone()),
                Some(Clamped::Silenced) => changes.silenced_busses.push(bus.name.clone()),
                None => {}
            }
        }
        changes
    }
}

/// What [`Show::clamp_levels`] did to a level that is worth saying.
enum Clamped {
    Capped,
    Silenced,
}

fn clamp_level(db: &mut f64, old: LevelLimits, new: LevelLimits) -> Option<Clamped> {
    if *db > new.max_db {
        *db = new.max_db;
        return Some(Clamped::Capped);
    }
    if *db > SILENCE_DB && (*db <= new.min_db || *db <= old.min_db) {
        let audible = *db > old.min_db;
        *db = SILENCE_DB;
        return audible.then_some(Clamped::Silenced);
    }
    None
}

/// Loudest and quietest level a cue plays at, dB.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LevelLimits {
    /// Nothing plays louder, whatever the cue says.
    pub max_db: f64,
    /// A volume at or below this is silence.
    pub min_db: f64,
}

impl Default for LevelLimits {
    fn default() -> Self {
        Self { max_db: 6.0, min_db: -60.0 }
    }
}

impl LevelLimits {
    /// The range the limits may be set in, dB.
    pub const RANGE: std::ops::RangeInclusive<f64> = -100.0..=24.0;
    /// The minimum is at least this far below the maximum, dB.
    pub const MIN_GAP: f64 = 6.0;

    /// The limits brought into [`Self::RANGE`] and [`Self::MIN_GAP`] apart;
    /// valid ones stay as they are.
    pub fn in_range(self) -> Self {
        let (lowest, highest) = Self::RANGE.into_inner();
        let max_db = self.max_db.clamp(lowest + Self::MIN_GAP, highest);
        Self { max_db, min_db: self.min_db.clamp(lowest, max_db - Self::MIN_GAP) }
    }

    /// True if a volume is below the minimum without being set to silence
    /// ([`SILENCE_DB`]): silent, though it was hardly meant to be.
    pub fn silences(&self, volume_db: f64) -> bool {
        volume_db > SILENCE_DB && volume_db <= self.min_db
    }

    /// True if a volume plus normalization offset plays capped at `max_db`.
    pub fn caps(&self, volume_db: f64, normalize_db: f64) -> bool {
        self.level(volume_db, normalize_db).is_some_and(|db| db < volume_db + normalize_db)
    }

    /// The level played for a cue volume plus its normalization offset:
    /// at most `max_db`; `None` (silence) for a volume at or below
    /// `min_db`, whatever the offset.
    pub fn level(&self, volume_db: f64, normalize_db: f64) -> Option<f64> {
        // NaN is silence too.
        if volume_db.is_nan() || volume_db <= self.min_db {
            return None;
        }
        let db = volume_db + if normalize_db.is_finite() { normalize_db } else { 0.0 };
        Some(db.min(self.max_db))
    }
}
