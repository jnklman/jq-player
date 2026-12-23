//! The show's busses in the engine: which of its slots each has, and what the engine was told of them (fader, mute and
//! the matrix onto the device's channels).
//!
//! [`Slots::sync`] compares what the engine was told with what the show and the settings say and sends only what
//! differs, so it can be called whenever anything may have changed. What the engine's queue had no room for still
//! differs and goes out with the next call.
//!
//! A bus keeps its slot for as long as the show has it. The slot of a removed one goes on as it was while a voice uses
//! it; it is free for another bus only once the engine has a matrix without it, so nothing of the old bus is heard
//! where the new one plays, nor the other way round.

use std::time::Duration;

use jq_engine::{
    Controller, Crosspoint, Curve, EngineError, MAX_BUSSES, Matrix, PARAM_SMOOTHING, Sends, Side, db_to_gain,
};
use jq_show::{BusSend, SILENCE_DB, Show};

use crate::settings::{BusSide, LocalSettings, Route};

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
    /// Whether the engine was told to mute it.
    muted: bool,
}

/// See the module's documentation.
pub(crate) struct Slots {
    slots: Vec<Slot>,
    /// The crosspoints of the matrix set last.
    points: Vec<Crosspoint>,
    /// The engine's queue had no room for something.
    behind: bool,
}

impl Slots {
    /// Of a new engine: all at 0 dB and open, the matrix empty.
    pub(crate) fn new() -> Self {
        let slot = || Slot { used: Use::Free, gain: 1.0, muted: false };
        Self { slots: (0..MAX_BUSSES).map(|_| slot()).collect(), points: Vec::new(), behind: false }
    }

    /// The slot of a bus of the show; `None` for one that is not mixed ([`Show::mixed_busses`]) or waits for a slot.
    fn slot_of(&self, bus: &str) -> Option<usize> {
        self.slots.iter().position(|slot| matches!(&slot.used, Use::Bus(id) if id == bus))
    }

    /// The gains of a voice that goes to `busses` ([`Show::heard_sends`]). One without a slot gets none: silent is
    /// safer than heard in the wrong place.
    pub(crate) fn sends(&self, show: &Show, busses: &[BusSend]) -> Sends {
        let max = db_to_gain(show.level_limits.max_db as f32);
        busses.iter().fold(Sends::NONE.with_max(max), |sends, send| match self.slot_of(&send.bus) {
            Some(slot) => {
                sends.with(slot, db_to_gain(send.level_db.clamp(SILENCE_DB, BusSend::MAX_DB) as f32))
            }
            None => sends,
        })
    }

    /// Whether a voice with these sends reaches any of the device's `channels`, whatever its own level.
    pub(crate) fn reach(&self, sends: &Sends, channels: usize) -> bool {
        self.points.iter().any(|point| {
            let slot = &self.slots[point.slot];
            point.gain > 0.0
                && point.channel < channels
                && sends.gain(point.slot) > 0.0
                && slot.gain > 0.0
                && !slot.muted
        })
    }

    /// Something could not be sent.
    pub(crate) fn is_behind(&self) -> bool {
        self.behind
    }

    /// Whether [`Slots::sync`] has something to do although neither show nor settings changed. `in_use`: a voice goes
    /// to this slot.
    pub(crate) fn is_due(&self, engine: &Controller, in_use: impl Fn(usize) -> bool) -> bool {
        self.behind
            || self.slots.iter().enumerate().any(|(i, slot)| match slot.used {
                Use::Gone(_) => !in_use(i),
                Use::Clearing => engine.matrix_settled(),
                Use::Free | Use::Bus(_) => false,
            })
    }

    /// Brings the engine in line with the show's busses and the settings' routing. The error is the first of what could
    /// not be sent.
    pub(crate) fn sync(
        &mut self,
        show: &Show,
        settings: &LocalSettings,
        engine: &mut Controller,
        in_use: impl Fn(usize) -> bool,
    ) -> Result<(), EngineError> {
        let busses = show.mixed_busses();
        let settled = engine.matrix_settled();
        for (i, slot) in self.slots.iter_mut().enumerate() {
            let has = |id: &str| busses.iter().any(|(bus, _)| *bus == id);
            slot.used = match std::mem::replace(&mut slot.used, Use::Free) {
                Use::Clearing if !settled => Use::Clearing,
                Use::Free | Use::Clearing => Use::Free,
                Use::Bus(id) | Use::Gone(id) if has(&id) => Use::Bus(id),
                Use::Bus(id) | Use::Gone(id) if in_use(i) => Use::Gone(id),
                Use::Bus(_) | Use::Gone(_) => Use::Clearing,
            };
        }

        let limits = show.level_limits.of_busses();
        let mut result = Ok(());
        for (id, level_db) in busses {
            let (slot, smoothing) = match self.slot_of(id) {
                Some(slot) => (slot, PARAM_SMOOTHING),
                // Nothing sounds there yet.
                None => match self.slots.iter().position(|slot| slot.used == Use::Free) {
                    Some(slot) => {
                        self.slots[slot].used = Use::Bus(id.to_owned());
                        (slot, Duration::ZERO)
                    }
                    // It gets one as soon as that of a removed bus is free.
                    None => continue,
                },
            };
            // A bus's live level and mute take the place of the saved level here.
            let gain = limits.level(level_db, 0.0).map_or(0.0, |db| db_to_gain(db as f32));
            let muted = false;
            let told = &mut self.slots[slot];
            if told.gain != gain {
                match engine.set_bus(slot, gain, smoothing, Curve::LINEAR) {
                    Ok(()) => told.gain = gain,
                    Err(e) => result = result.and(Err(e)),
                }
            }
            if told.muted != muted {
                match engine.mute_bus(slot, muted) {
                    Ok(()) => told.muted = muted,
                    Err(e) => result = result.and(Err(e)),
                }
            }
        }
        self.behind = result.is_err();

        let points: Vec<Crosspoint> = (self.slots.iter().enumerate())
            .filter_map(|(i, slot)| match &slot.used {
                Use::Bus(id) | Use::Gone(id) => Some((i, id)),
                Use::Free | Use::Clearing => None,
            })
            .flat_map(|(slot, id)| {
                settings.routes(id).iter().filter_map(move |route| crosspoint(slot, route))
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

fn crosspoint(slot: usize, route: &Route) -> Option<Crosspoint> {
    let side = match route.side {
        BusSide::Left => Side::Left,
        BusSide::Right => Side::Right,
    };
    let gain = db_to_gain(route.db.clamp(SILENCE_DB, Route::MAX_DB) as f32);
    Some(Crosspoint { slot, side, channel: route.channel.checked_sub(1)?, gain })
}
