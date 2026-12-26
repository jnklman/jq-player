//! The effects somebody looks at: what goes into them and comes out is tapped in the engine where they are heard, and
//! handed on. Whoever shows them says which ([`Runner::watch_effects`]); a cue's are those of the voice whose reductions
//! are metered, so its newest one, what rings on of it, or its preview.

use jq_engine::{Controller, EffectTarget, EngineError, TapHandle, TapReader};
use jq_show::EffectType;

use super::Runner;
use super::ducks::ROOM_KEPT;
use super::effects::effects_of;
use crate::effects;
use crate::meters::MeterOf;

/// An effect that is looked at from now on, in place of an earlier tap of the same.
pub struct EffectTap {
    /// [`MeterOf::CueEffect`] or [`MeterOf::BusEffect`].
    pub of: MeterOf,
    pub kind: EffectType,
    pub reader: TapReader,
}

/// Where an effect is heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    /// In the engine of the separate preview device.
    preview: bool,
    target: EffectTarget,
    effect: jq_engine::EffectId,
}

struct Tapped {
    of: MeterOf,
    place: Place,
    handle: TapHandle,
}

#[derive(Default)]
pub(super) struct Taps {
    watched: Vec<MeterOf>,
    tapped: Vec<Tapped>,
    /// Not fetched yet.
    new: Vec<EffectTap>,
}

impl Runner {
    /// Lets these effects be looked at, and no others: each one as soon as it is heard, wherever that is, until another
    /// call.
    pub fn watch_effects(&mut self, of: &[MeterOf]) {
        if self.taps.watched != of {
            self.taps.watched = of.to_vec();
        }
    }

    /// The effects that have come to be heard since the last call, each to be looked at.
    pub fn take_taps(&mut self) -> Vec<EffectTap> {
        std::mem::take(&mut self.taps.new)
    }

    /// Brings the taps in line with what is watched and where it is heard. What fails is tried again by the next tick, as
    /// nothing but a picture depends on it.
    pub(super) fn sync_taps(&mut self) {
        if self.taps.watched.is_empty() && self.taps.tapped.is_empty() {
            return;
        }
        let taps = &self.taps;
        let places: Vec<_> =
            taps.watched.iter().filter_map(|of| Some((of.clone(), self.place_of(of)?))).collect();
        let mut tapped = std::mem::take(&mut self.taps.tapped);
        tapped.retain(|tap| {
            let stays = places.iter().any(|(of, (place, _))| (of, place) == (&tap.of, &tap.place));
            // (Whoever looked away and back again between two ticks has let go of the reader.)
            let stays = stays && tap.handle.is_read();
            tap.handle.is_open() && (stays || self.untap(tap.place).is_err())
        });
        for (of, (place, kind)) in places {
            if tapped.iter().any(|tap| tap.of == of && tap.place == place) {
                continue;
            }
            let Some(engine) = self.engine_with_room(place.preview) else { continue };
            if let Ok(Some(reader)) = engine.tap_effect(place.target, place.effect) {
                tapped.push(Tapped { of: of.clone(), place, handle: reader.handle() });
                self.taps.new.retain(|tap| tap.of != of);
                self.taps.new.push(EffectTap { of, kind, reader });
            }
        }
        self.taps.tapped = tapped;
    }

    fn untap(&mut self, place: Place) -> Result<(), EngineError> {
        // (With the device its taps are gone.)
        if place.preview && self.preview_engine.is_none() {
            return Ok(());
        }
        let engine = self.engine_with_room(place.preview).ok_or(EngineError::QueueFull)?;
        engine.untap_effect(place.target, place.effect)
    }

    /// What is only looked at leaves the queue to what is heard.
    fn engine_with_room(&mut self, preview: bool) -> Option<&mut Controller> {
        let engine = if preview { self.preview_engine.as_mut() } else { Some(&mut self.engine) };
        engine.filter(|engine| engine.room() >= ROOM_KEPT)
    }

    fn place_of(&self, of: &MeterOf) -> Option<(Place, EffectType)> {
        let (preview, target, id, kind) = match of {
            MeterOf::CueEffect(cue, id) => {
                let voice = self.metered_voice(*cue)?;
                let previewed = self.preview.as_ref().is_some_and(|preview| preview.voice == Some(voice));
                let own = effects_of(&self.show, self.preview.as_ref(), *cue).iter();
                let heard = self.active.iter().chain(&self.tails).find(|a| a.voice == voice);
                let mut own = own.chain(heard.into_iter().flat_map(|a| a.live_effects.all_added()));
                let kind = own.find(|effect| effect.id == *id)?.kind.of();
                (previewed && self.preview_engine.is_some(), EffectTarget::Voice(voice), *id, kind)
            }
            MeterOf::BusEffect(bus, id) => {
                let kind = self.faders.effect_of(self.show.bus(bus)?, *id)?.kind.of();
                (false, EffectTarget::Bus(self.slots.slot_of(bus)?), *id, kind)
            }
            _ => return None,
        };
        Some((Place { preview, target, effect: effects::id_of(id) }, kind))
    }
}
