//! The cue that fades effects of other cues or of a bus ([`EffectCue`]).

use serde::{Deserialize, Serialize};

use super::{Effect, EffectRef, EffectValue};
use crate::bus::sends_to;
use crate::curve::FadeCurve;
use crate::model::{
    Cue, Show, Targets, default_plain_curve, omit_default_plain_curve, omit_in_file, with_inner,
};

/// Fades effects of its targets, or of a bus itself ([`Targets::BusEffects`]), to other values and switches them on or
/// off. A target without one of the effects is left as it is there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectCue {
    pub targets: Targets,
    /// What it changes, one entry for each effect.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fades: Vec<EffectFade>,
    /// Seconds; 0 = at once (with a short smoothing).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: f64,
    #[serde(default = "default_plain_curve", skip_serializing_if = "omit_default_plain_curve")]
    pub curve: FadeCurve,
}

/// What an effect cue changes of one effect; what is not listed stays as it is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectFade {
    #[serde(flatten)]
    pub effect: EffectRef,
    /// Switches it on or off, blending over the cue's time; `None` leaves it as it is.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub on: Option<bool>,
    /// One entry for each value.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub values: Vec<ValueFade>,
}

/// A value of an effect and where it is faded.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ValueFade {
    #[serde(flatten)]
    pub value: EffectValue,
    /// Within [`EffectValue::range`].
    pub to: f64,
}

impl EffectFade {
    /// Of `effect`, changing nothing yet.
    pub fn new(effect: EffectRef) -> Self {
        Self { effect, on: None, values: Vec::new() }
    }

    pub fn changes_nothing(&self) -> bool {
        self.on.is_none() && self.values.is_empty()
    }

    /// Changes the effect it is of in a chain to what it is at the end of the fade; nothing if there is none such.
    pub fn apply(&self, effects: &mut [Effect]) {
        let Some(effect) = self.effect.place(effects).map(|i| &mut effects[i]) else { return };
        if let Some(on) = self.on {
            effect.off = !on;
        }
        for fade in &self.values {
            effect.kind.set_value(fade.value, fade.to);
        }
    }

    /// Leaves one entry for each value, the first, of those that effects of its kind have, in their ranges.
    fn mend(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.values.retain(|fade| fade.value.is_of(self.effect.kind) && seen.insert(fade.value));
        self.values.iter_mut().for_each(|fade| fade.to = fade.value.clamp(fade.to));
    }
}

impl EffectCue {
    /// One that changes nothing yet.
    pub fn new(targets: Targets) -> Self {
        Self { targets, fades: Vec::new(), duration: 0.0, curve: default_plain_curve() }
    }

    /// The bus (its id) whose own effects it fades, if it does not act on cues.
    pub fn fades_bus(&self) -> Option<&str> {
        match &self.targets {
            Targets::BusEffects { bus_effects } => Some(bus_effects),
            _ => None,
        }
    }

    /// What it changes of `effect`.
    pub fn fade_of(&self, effect: EffectRef) -> Option<&EffectFade> {
        self.fades.iter().find(|fade| fade.effect == effect)
    }

    pub fn changes_nothing(&self) -> bool {
        self.fades.iter().all(EffectFade::changes_nothing)
    }

    /// The chain `effects` as it is at the end of the fade, with the same ids.
    pub fn applied(&self, effects: &[Effect]) -> Vec<Effect> {
        let mut effects = effects.to_vec();
        self.fades.iter().for_each(|fade| fade.apply(&mut effects));
        effects
    }

    /// Repairs what a file edited by hand can have: several entries for one effect or value, of which the first counts,
    /// values that an effect of the kind does not have, or out of range.
    pub(crate) fn mend(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.fades.retain(|fade| seen.insert(fade.effect));
        self.fades.iter_mut().for_each(EffectFade::mend);
    }
}

impl Show {
    /// The chains, as saved, that the targets of the control cue `cue` go through, also empty ones: of the chosen cues
    /// with what is in groups, of the previous one, of all or those of a bus, or that of a bus itself.
    pub fn target_effects(&self, cue: &Cue) -> Vec<&[Effect]> {
        let Some(targets) = cue.kind.targets() else { return Vec::new() };
        let (found, bus) = match targets {
            Targets::BusEffects { bus_effects } => {
                return self.bus(bus_effects).map(|bus| &bus.effects[..]).into_iter().collect();
            }
            Targets::BusFader { .. } => return Vec::new(),
            Targets::All(_) => (self.all(), None),
            Targets::Bus { bus } => (self.all(), Some(bus)),
            Targets::Previous(_) | Targets::Cues(_) => {
                let chosen = self.chosen_targets(cue.id, targets);
                (with_inner(chosen.into_iter().filter_map(|id| self.cue(id))), None)
            }
        };
        let on_bus = |cue: &&Cue| {
            let sends = cue.kind.busses().unwrap_or_default();
            bus.is_none_or(|bus| sends_to(&self.heard_sends(sends), bus))
        };
        found.into_iter().filter(on_bus).filter_map(|cue| cue.kind.effects()).collect()
    }
}
