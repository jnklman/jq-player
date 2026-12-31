//! The cue that brings effects of other cues or of a bus into a state of its own ([`EffectCue`]).

use serde::{Deserialize, Serialize};

use super::{Chain, ChainOwner, Effect, EffectId, EffectRef, MAX_EFFECTS};
use crate::bus::{Bus, sends_to};
use crate::curve::FadeCurve;
use crate::model::{
    Cue, CueKind, Show, Targets, default_plain_curve, omit_default_plain_curve, omit_in_file, with_inner,
};

/// Holds a chain, and fades the effects of its targets, or of a bus itself ([`Targets::BusEffects`]), from what they are
/// to what they are in it. An effect of it is matched with one of a target by [`EffectRef`]; one the target lacks is
/// blended in there for as long as it runs, unless it is off.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectCue {
    pub targets: Targets,
    /// The state it fades to, with the presets it is from.
    #[serde(flatten)]
    pub chain: Chain,
    /// The effects of [`EffectCue::chain`] that it leaves as they are in its targets.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub left_alone: Vec<EffectId>,
    /// Seconds; 0 = at once (with a short smoothing).
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: f64,
    #[serde(default = "default_plain_curve", skip_serializing_if = "omit_default_plain_curve")]
    pub curve: FadeCurve,
}

impl EffectCue {
    /// One that holds nothing yet.
    pub fn new(targets: Targets) -> Self {
        Self {
            targets,
            chain: Chain::default(),
            left_alone: Vec::new(),
            duration: 0.0,
            curve: default_plain_curve(),
        }
    }

    /// The bus (its id) whose own effects it fades, if it does not act on cues.
    pub fn fades_bus(&self) -> Option<&str> {
        match &self.targets {
            Targets::BusEffects { bus_effects } => Some(bus_effects),
            _ => None,
        }
    }

    /// Whether it changes the effect `id` of its chain in its targets.
    pub fn includes(&self, id: EffectId) -> bool {
        !self.left_alone.contains(&id)
    }

    /// Includes the effect `id` of its chain, or leaves it alone.
    pub fn set_included(&mut self, id: EffectId, included: bool) {
        self.left_alone.retain(|own| *own != id);
        if !included {
            self.left_alone.push(id);
        }
        self.settle();
    }

    /// The effects it changes, each with what it is matched by.
    pub fn included(&self) -> Vec<(EffectRef, &Effect)> {
        let named = EffectRef::all(&self.chain).into_iter().zip(self.chain.iter());
        named.filter(|(_, effect)| self.includes(effect.id)).collect()
    }

    pub fn changes_nothing(&self) -> bool {
        self.chain.iter().all(|effect| !self.includes(effect.id))
    }

    /// Takes over the state `from`, as a copy. What was left alone and has a counterpart in it stays so.
    pub fn take_state(&mut self, from: &Chain) {
        let mut chain = from.copy();
        chain.keep_ids(&self.chain);
        self.chain = chain;
        self.settle();
    }

    /// [`Chain::keep_ids`] of its state.
    pub fn keep_ids(&mut self, old: &[Effect]) {
        let included: Vec<bool> = self.chain.iter().map(|effect| self.includes(effect.id)).collect();
        self.chain.keep_ids(old);
        let left_alone = self.chain.iter().zip(included).filter(|(_, included)| !included);
        self.left_alone = left_alone.map(|(effect, _)| effect.id).collect();
    }

    /// Forgets what was left alone and is gone, and has the rest in the order of the chain: after that was changed.
    pub fn settle(&mut self) {
        let left_alone = self.chain.iter().map(|effect| effect.id).filter(|id| !self.includes(*id));
        self.left_alone = left_alone.collect();
    }

    /// Repairs what a file edited by hand can have ([`Chain::mend`]).
    pub(crate) fn mend(&mut self) {
        self.chain.mend();
        self.settle();
    }

    /// Whether all it adds has room in a target with the chain `own`.
    pub(crate) fn fits(&self, own: &[Effect]) -> bool {
        let added =
            self.included().into_iter().filter(|(name, effect)| !effect.off && name.find(own).is_none());
        own.len() + added.count() <= MAX_EFFECTS
    }
}

impl CueKind {
    /// The chain it has: that it goes through ([`CueKind::chain`]), or the state an effect cue holds.
    pub fn own_chain(&self) -> Option<&Chain> {
        match self {
            CueKind::Effect(cue) => Some(&cue.chain),
            _ => self.chain(),
        }
    }

    /// [`CueKind::own_chain`], to be changed.
    pub fn own_chain_mut(&mut self) -> Option<&mut Chain> {
        match self {
            CueKind::Effect(cue) => Some(&mut cue.chain),
            _ => self.effects_mut(),
        }
    }
}

impl Show {
    /// The chains, as saved, that the targets of the control cue `cue` go through, also empty ones: of the chosen cues
    /// with what is in groups, of the previous one, of the one with the trigger, of all or those of a bus, or that of a bus itself.
    pub fn target_chains(&self, cue: &Cue) -> Vec<&Chain> {
        self.owners_of_target_chains(cue).into_iter().map(|(_, chain)| chain).collect()
    }

    /// [`Show::target_chains`] with whose each is.
    pub fn owners_of_target_chains(&self, cue: &Cue) -> Vec<(ChainOwner, &Chain)> {
        let Some(targets) = cue.kind.targets() else { return Vec::new() };
        let (found, bus) = match targets {
            Targets::BusEffects { bus_effects } => {
                let of = |bus: &Bus| ChainOwner::Bus(bus.id.clone());
                return self.bus(bus_effects).map(|bus| (of(bus), &bus.effects)).into_iter().collect();
            }
            Targets::BusFader { .. } => return Vec::new(),
            Targets::All(_) => (self.all(), None),
            Targets::Bus { bus } => (self.all(), Some(bus)),
            Targets::Previous(_) | Targets::Trigger(_) | Targets::Cues(_) => {
                let chosen = self.chosen_targets(cue.id, targets);
                (with_inner(chosen.into_iter().filter_map(|id| self.cue(id))), None)
            }
        };
        let on_bus = |cue: &&Cue| {
            let sends = cue.kind.busses().unwrap_or_default();
            bus.is_none_or(|bus| sends_to(&self.heard_sends(sends), bus))
        };
        let chains = found.into_iter().filter(on_bus);
        chains.filter_map(|cue| Some((ChainOwner::Cue(cue.id), cue.kind.chain()?))).collect()
    }

    /// Lets the effect cue `cue` start with the state of its first target that has effects, if it holds none yet.
    pub fn fill_effect_cue(&self, cue: &mut Cue) {
        if !matches!(&cue.kind, CueKind::Effect(effect) if effect.chain.is_empty()) {
            return;
        }
        let from = self.target_chains(cue).into_iter().find(|chain| !chain.is_empty()).cloned();
        if let (CueKind::Effect(effect), Some(from)) = (&mut cue.kind, from) {
            effect.take_state(&from);
        }
    }
}
