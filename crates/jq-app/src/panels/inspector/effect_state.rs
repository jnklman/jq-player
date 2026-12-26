//! The state an effect cue holds: a chain that starts as a copy of its target's, edited by the same view as a cue's
//! ([`super::effects`]). Each effect of it is either included, and then fades to what is set here, or left alone. "Copy
//! from target" takes the chain of a target over again.
//!
//! The cue gets the chain of the first target that has effects as soon as it has targets, as long as it holds nothing
//! ([`with_state`]); after that, other targets change nothing of it.

use std::rc::Rc;

use gpui_kit::App;
use jq_show::{Chain, ChainOwner, Cue, CueKind, EffectCue, EffectId, Show};

use super::edit::{CueEdit, Patch, patch};
use super::effects::{Chains, Change, Owner, State};
use super::rows::Rows;
use crate::cue::cue_label;
use crate::i18n::t;

/// The chains to copy, of the targets of `cue` that have effects, each with whose it is.
fn sources(show: &Show, cue: &Cue) -> Vec<(String, Chain)> {
    let name = |owner: &ChainOwner| match owner {
        ChainOwner::Cue(id) => {
            t!("effects.unify_cue", cue = show.cue(*id).map(cue_label).unwrap_or_default())
        }
        ChainOwner::Bus(id) => t!("effect_state.bus", bus = show.bus_name(id)),
    };
    let chains = show.owners_of_target_chains(cue).into_iter();
    chains
        .filter(|(_, chain)| !chain.is_empty())
        .map(|(owner, chain)| (name(&owner), chain.clone()))
        .collect()
}

/// A change to an effect cue.
fn of_state(change: impl Fn(&mut EffectCue) + 'static) -> Patch {
    patch(move |cue| {
        if let CueKind::Effect(effect) = &mut cue.kind {
            change(effect);
        }
    })
}

/// What the edited cue holds, if it is one effect cue.
pub(super) fn chains(edit: &CueEdit, rows: &Rows, cx: &App) -> Option<Chains> {
    let cue = edit.single()?;
    let CueKind::Effect(effect) = &cue.kind else { return None };
    let show = &rows.store.read(cx).show.as_ref()?.view.show;
    let sources = sources(show, cue);
    let none = if !sources.is_empty() {
        t!("effect_state.none")
    } else if show.target_chains(cue).is_empty() {
        t!("effect_state.no_targets")
    } else {
        t!("effect_state.no_effects")
    };
    let setter = rows.setter.clone();
    let write = move |change: Change, live: bool, cx: &mut App| {
        let change = move |effect: &mut EffectCue| {
            change(&mut effect.chain);
            effect.settle();
        };
        setter.set(of_state(change), live, cx);
    };
    let setter = rows.setter.clone();
    let include = move |id: EffectId, included: bool, cx: &mut App| {
        setter.set(of_state(move |effect| effect.set_included(id, included)), false, cx);
    };
    let setter = rows.setter.clone();
    let take = move |chain: Chain, cx: &mut App| {
        setter.set(of_state(move |effect| effect.take_state(&chain)), false, cx);
    };
    let notes = if effect.chain.is_empty() { Vec::new() } else { vec![t!("effect_state.hint")] };
    Some(Chains {
        owner: Owner::State { cue: cue.id, on_bus: effect.fades_bus().is_some() },
        chains: vec![effect.chain.clone()],
        write: Rc::new(write),
        notes,
        state: Some(State {
            left_alone: effect.left_alone.clone(),
            include: Rc::new(include),
            sources,
            take: Rc::new(take),
            none,
        }),
    })
}

/// `change`, which gives `cue` other targets, and for an effect cue that holds nothing yet the state of the first of
/// them.
pub(super) fn with_state(cue: &Cue, change: Patch, rows: &Rows, cx: &App) -> Patch {
    let mut filled = cue.clone();
    change(&mut filled);
    if let Some(show) = &rows.store.read(cx).show {
        show.view.show.fill_effect_cue(&mut filled);
    }
    let CueKind::Effect(filled) = filled.kind else { return change };
    patch(move |cue| {
        change(cue);
        if let CueKind::Effect(effect) = &mut cue.kind
            && effect.chain.is_empty()
        {
            effect.chain.clone_from(&filled.chain);
        }
    })
}
