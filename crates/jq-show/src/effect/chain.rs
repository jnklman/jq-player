//! The effects a cue or a bus goes through ([`Chain`]), and the library presets some of them were taken from
//! ([`ChainRef`]).
//!
//! A chain holds all it needs to play itself. With the note of a preset it also keeps what the preset was then, so it can
//! tell, and take back, what was changed since, on computers without the library too. Nothing is noted when an
//! effect is edited: whether it still is as in the preset is found by comparing. So one that is changed back, or undone,
//! follows its preset again.
//!
//! Which bus a side-chain goes by is the show's, so it is no change of a preset, and what follows one keeps it.

use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut, Range};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Effect, EffectId, MAX_EFFECTS, keep_effect_ids, keep_side_chains, mend_effects};
use crate::model::{Cue, CueId, CueKind, Show, omit_in_file};

/// The effects of a cue or a bus, in their order, with notes of the presets among them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "FileChain", into = "FileChain")]
pub struct Chain {
    effects: Vec<Effect>,
    /// Each stands for some of the effects, none for one of another's; the other effects are the chain's own.
    presets: Vec<ChainRef>,
}

/// The preset of a cue library that effects of a chain were taken from.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainRef {
    /// The library's id.
    pub library: Uuid,
    /// The preset's id within the library.
    pub preset: String,
    /// The preset's revision they were taken from or last followed.
    pub revision: u32,
    /// Its name then, for computers without the library.
    pub name: String,
    /// The revision that was followed and taken back by an undo: only a later one is followed again by itself.
    pub declined: Option<u32>,
    /// The effects as the preset had them, each with the id of the one in the chain it became.
    pub effects: Vec<Effect>,
}

/// The effects without their ids and side-chains are the same.
fn alike(one: &[Effect], other: &[Effect]) -> bool {
    let same = |(one, other): (&Effect, &Effect)| one.off == other.off && one.kind.is_like(&other.kind);
    one.len() == other.len() && one.iter().zip(other).all(same)
}

/// `effects` under the ids of `named`, as many.
fn with_ids_of(effects: &[Effect], named: &[Effect]) -> Vec<Effect> {
    effects.iter().zip(named).map(|(effect, named)| Effect { id: named.id, ..effect.clone() }).collect()
}

impl ChainRef {
    /// Whether the preset is in both the same, whatever its revision: also in what goes by a bus.
    pub fn is_like(&self, other: &Self) -> bool {
        let keyed = |preset: &Self| -> Vec<bool> {
            preset.effects.iter().map(|effect| effect.kind.side_chain().is_some()).collect()
        };
        alike(&self.effects, &other.effects) && keyed(self) == keyed(other)
    }

    /// Whether it is about the same preset.
    pub fn is_of(&self, other: &Self) -> bool {
        (self.library, &self.preset) == (other.library, &other.preset)
    }

    fn has(&self, id: EffectId) -> bool {
        self.effects.iter().any(|effect| effect.id == id)
    }
}

/// A chain of effects of its own, from no preset.
impl From<Vec<Effect>> for Chain {
    fn from(effects: Vec<Effect>) -> Self {
        Self { effects, presets: Vec::new() }
    }
}

impl FromIterator<Effect> for Chain {
    fn from_iter<T: IntoIterator<Item = Effect>>(effects: T) -> Self {
        Vec::from_iter(effects).into()
    }
}

/// The effects of a preset, noted as from there.
impl From<ChainRef> for Chain {
    fn from(preset: ChainRef) -> Self {
        Self { effects: preset.effects.clone(), presets: vec![preset] }
    }
}

impl Deref for Chain {
    type Target = Vec<Effect>;

    fn deref(&self) -> &Vec<Effect> {
        &self.effects
    }
}

/// However its effects are changed, what was taken from a preset is known by the ids.
impl DerefMut for Chain {
    fn deref_mut(&mut self) -> &mut Vec<Effect> {
        &mut self.effects
    }
}

impl Chain {
    /// The presets effects of it were taken from. One whose effects were all removed counts until the chain is brought
    /// into order ([`Chain::mend`]).
    pub fn presets(&self) -> &[ChainRef] {
        &self.presets
    }

    /// Adds `other`, whose effects have ids of their own, after what there is.
    pub fn append(&mut self, other: Self) {
        self.effects.extend(other.effects);
        self.presets.extend(other.presets);
    }

    /// The same settings and presets, each effect under a new id.
    pub fn copy(&self) -> Self {
        let mut copy = self.clone();
        let of_presets = self.presets.iter().flat_map(|preset| &preset.effects);
        let ids = self.effects.iter().chain(of_presets).map(|effect| (effect.id, EffectId::new())).collect();
        copy.rename(&ids);
        copy
    }

    /// Gives its effects the ids of their counterparts in `old`, whose place it takes ([`keep_effect_ids`]), and those
    /// that go by a bus without a name the bus of these ([`keep_side_chains`]).
    pub fn keep_ids(&mut self, old: &[Effect]) {
        let mut kept = self.effects.clone();
        keep_effect_ids(&mut kept, old);
        self.rename(&self.effects.iter().zip(&kept).map(|(was, now)| (was.id, now.id)).collect());
        keep_side_chains(&mut self.effects, old);
    }

    fn rename(&mut self, ids: &HashMap<EffectId, EffectId>) {
        let of_presets = self.presets.iter_mut().flat_map(|preset| &mut preset.effects);
        for effect in self.effects.iter_mut().chain(of_presets) {
            effect.id = ids.get(&effect.id).copied().unwrap_or(effect.id);
        }
    }

    /// Brings it into what can be set ([`mend_effects`]) and drops presets none of whose effects are left.
    pub fn mend(&mut self) {
        mend_effects(&mut self.effects);
        let mut seen = HashSet::new();
        for preset in &mut self.presets {
            preset.effects.retain(|effect| effect.id != EffectId::NONE && seen.insert(effect.id));
            mend_effects(&mut preset.effects);
        }
        self.presets.retain(|preset| self.effects.iter().any(|effect| preset.has(effect.id)));
    }

    /// Which effects are between the first and the last from the preset at `at`.
    pub fn span(&self, at: usize) -> Option<Range<usize>> {
        let preset = self.presets.get(at)?;
        let own = |effect: &Effect| preset.has(effect.id);
        let first = self.effects.iter().position(own)?;
        let last = self.effects.iter().rposition(own)?;
        Some(first..last + 1)
    }

    /// The effects from the preset at `at`, with whatever lies between them.
    pub fn block(&self, at: usize) -> &[Effect] {
        self.span(at).map_or(&[], |span| &self.effects[span])
    }

    /// Whether the effects from the preset at `at` are not what the preset had: a value or a switch is another one, one was
    /// removed or moved, or another effect lies between them. A side-chain and those before and after them do not count.
    pub fn is_changed(&self, at: usize) -> bool {
        self.presets.get(at).is_some_and(|preset| {
            let ids = |effects: &[Effect]| effects.iter().map(|effect| effect.id).collect::<Vec<_>>();
            let block = self.block(at);
            ids(block) != ids(&preset.effects) || !alike(block, &preset.effects)
        })
    }

    /// Whether the effects from the preset at `at` are as in `other`, though perhaps not as they were taken.
    pub fn is_as_in(&self, at: usize, other: &ChainRef) -> bool {
        alike(self.block(at), &other.effects)
    }

    /// The effect of a preset that the effect `id` was, as the preset had it.
    pub fn original(&self, id: EffectId) -> Option<&Effect> {
        self.presets.iter().flat_map(|preset| &preset.effects).find(|effect| effect.id == id)
    }

    /// Whether the effects from the preset at `at` can be replaced by those of `new`.
    pub fn has_room_for(&self, at: usize, new: &ChainRef) -> bool {
        self.presets.get(at).is_some_and(|old| {
            let others = self.effects.iter().filter(|effect| !old.has(effect.id)).count();
            others + new.effects.len() <= MAX_EFFECTS
        })
    }

    /// Puts `new` in the place of the effects from the preset at `at`. Effects that stay go on under their ids, and other
    /// effects between them come after them; a side-chain that was chosen here, other than the preset had it, is kept.
    /// Whether there was room.
    pub fn take(&mut self, at: usize, new: &ChainRef) -> bool {
        let Some(span) = self.span(at).filter(|_| self.has_room_for(at, new)) else { return false };
        let old = &self.presets[at];
        let (own, others): (Vec<_>, Vec<_>) =
            self.effects[span.clone()].iter().cloned().partition(|effect| old.has(effect.id));
        let mut new = new.clone();
        keep_effect_ids(&mut new.effects, &own);
        let chosen = |effect: &Effect| {
            let own = own.iter().find(|own| own.id == effect.id)?;
            let was = old.effects.iter().find(|was| was.id == effect.id)?;
            (own.kind.side_chain() != was.kind.side_chain()).then(|| own.kind.side_chain().map(String::from))
        };
        let mut taken = new.effects.clone();
        for effect in &mut taken {
            if let Some(bus) = chosen(effect) {
                effect.kind.set_side_chain(bus);
            }
        }
        self.effects.splice(span, taken.into_iter().chain(others));
        self.presets[at] = ChainRef { declined: None, ..new };
        true
    }

    /// Notes that the effects from the preset at `at`, which are as in `new`, are from there.
    pub fn adopt(&mut self, at: usize, new: &ChainRef) {
        if self.is_as_in(at, new) {
            let effects = with_ids_of(&new.effects, self.block(at));
            self.presets[at] = ChainRef { declined: None, effects, ..new.clone() };
        }
    }

    /// Notes that the revision `revision` of the preset at `at` is not wanted.
    pub fn decline(&mut self, at: usize, revision: u32) {
        if let Some(preset) = self.presets.get_mut(at) {
            preset.declined = Some(revision);
        }
    }

    /// Forgets that effects are from the preset at `at`; they stay as they are.
    pub fn detach(&mut self, at: usize) {
        if at < self.presets.len() {
            self.presets.remove(at);
        }
    }

    /// Notes that the whole chain is `new`, if it is; the notes of other presets go.
    pub fn attach(&mut self, new: &ChainRef) -> bool {
        let same = alike(&self.effects, &new.effects);
        if same {
            let effects = with_ids_of(&new.effects, &self.effects);
            self.presets = vec![ChainRef { declined: None, effects, ..new.clone() }];
        }
        same
    }
}

/// A chain in the file: the effects, and beside them where some are from.
#[derive(Default, Serialize, Deserialize)]
struct FileChain {
    #[serde(default, skip_serializing_if = "omit_in_file")]
    effects: Vec<Effect>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    effect_presets: Vec<FileRef>,
}

/// A [`ChainRef`] in the file, with only those effects of the preset that the chain has otherwise.
#[derive(PartialEq, Serialize, Deserialize)]
struct FileRef {
    library: Uuid,
    preset: String,
    revision: u32,
    #[serde(default)]
    name: String,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    declined: Option<u32>,
    /// The ids of all of its effects, in their order.
    ids: Vec<EffectId>,
    #[serde(default, skip_serializing_if = "omit_in_file")]
    original: Vec<Effect>,
}

impl From<FileChain> for Chain {
    fn from(FileChain { effects, effect_presets }: FileChain) -> Self {
        let preset = |FileRef { library, preset, revision, name, declined, ids, original }: FileRef| {
            let known =
                |id: &EffectId| original.iter().chain(&effects).find(|effect| effect.id == *id).cloned();
            let effects = ids.iter().filter_map(known).collect();
            ChainRef { library, preset, revision, name, declined, effects }
        };
        let presets = effect_presets.into_iter().map(preset).collect();
        Self { effects, presets }
    }
}

impl From<Chain> for FileChain {
    fn from(Chain { effects, presets }: Chain) -> Self {
        let preset = |ChainRef { library, preset, revision, name, declined, effects: own }: ChainRef| {
            let ids = own.iter().map(|effect| effect.id).collect();
            let original = own.into_iter().filter(|own| !effects.contains(own)).collect();
            FileRef { library, preset, revision, name, declined, ids, original }
        };
        let effect_presets = presets.into_iter().map(preset).collect();
        Self { effects, effect_presets }
    }
}

/// Whose chain it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ChainOwner {
    Cue(CueId),
    /// By its id.
    Bus(String),
}

impl Show {
    /// The chains of all cues ([`CueKind::own_chain`]) and busses that have effects from presets.
    pub fn preset_chains(&self) -> Vec<(ChainOwner, &Chain)> {
        let of_cues =
            self.all().into_iter().filter_map(|cue| Some((ChainOwner::Cue(cue.id), cue.kind.own_chain()?)));
        let of_busses = self.busses.iter().map(|bus| (ChainOwner::Bus(bus.id.clone()), &bus.effects));
        of_cues.chain(of_busses).filter(|(_, chain)| !chain.presets.is_empty()).collect()
    }

    /// The chain of `owner`, to be changed.
    pub fn chain_mut(&mut self, owner: &ChainOwner) -> Option<&mut Chain> {
        match owner {
            ChainOwner::Cue(id) => self.cue_mut(*id)?.kind.own_chain_mut(),
            ChainOwner::Bus(id) => Some(&mut self.bus_mut(id)?.effects),
        }
    }
}

impl CueKind {
    /// The effects a sound, live or playlist cue goes through, with the presets they are from; `None` for one that cannot
    /// have any, a group too.
    pub fn chain(&self) -> Option<&Chain> {
        match self {
            CueKind::Sound(sound) => Some(&sound.effects),
            CueKind::Live(live) => Some(&live.effects),
            CueKind::Playlist(playlist) => Some(&playlist.effects),
            _ => None,
        }
    }
}

impl Cue {
    /// Forgets which presets its effects, and those of a group's cues, are from.
    pub fn detach_chains(&mut self) {
        if let Some(chain) = self.kind.own_chain_mut() {
            chain.presets.clear();
        }
        if let CueKind::Group(group) = &mut self.kind {
            group.cues.iter_mut().for_each(Cue::detach_chains);
        }
    }
}
