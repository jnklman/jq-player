//! The "Effects" tab of the cues that can have effects: their chains, handed to the view that edits them
//! ([`super::effects`]) with the inspector's way of writing.

use std::rc::Rc;

use gpui_kit::App;
use jq_show::{Cue, CueKind, Effect, sends_to};

use super::edit::{CueEdit, patch};
use super::effects::{Chains, Owner, chain_notes};
use super::rows::Rows;
use crate::cue::cue_label;
use crate::i18n::t;

/// The chains of the edited cues, all of which can have one.
pub(super) fn chains(edit: &CueEdit, rows: &Rows, cx: &App) -> Chains {
    let cues = edit.cues();
    let owner = match edit.single() {
        Some(cue) => Owner::Cue(cue.id),
        None => Owner::Cues(cues.iter().map(cue_label).collect()),
    };
    let chain = |cue: &Cue| cue.kind.chain().cloned().unwrap_or_default();
    let chains: Vec<_> = cues.iter().map(chain).collect();
    let show = rows.store.read(cx).show.as_ref().map(|show| &show.view.show);
    // Of a bus the show does not have, the cue is heard on the main one.
    let on_effects = |cue: &Cue| {
        let (Some(show), Some(sends)) = (show, cue.kind.busses()) else { return false };
        let heard = show.heard_sends(sends);
        let sounding = |bus: &&jq_show::Bus| bus.effects.iter().any(|effect| !effect.off);
        show.busses.iter().filter(sounding).any(|bus| sends_to(&heard, &bus.id))
    };
    let normalized = cues.iter().any(|cue| !matches!(cue.kind, CueKind::Live(_)));
    let mut notes = chain_notes(&chains, normalized, cues.iter().any(on_effects));
    let by_bus = |effect: &Effect| !effect.off && effect.kind.side_chain().is_some();
    if chains.iter().any(|chain| chain.iter().any(by_bus)) {
        notes.push(t!("effects.note_side_chain"));
    }
    let setter = rows.setter.clone();
    let write = move |change: super::effects::Change, live: bool, cx: &mut App| {
        let change = patch(move |cue| {
            if let Some(effects) = cue.kind.effects_mut() {
                change(effects);
            }
        });
        setter.set(change, live, cx);
    };
    Chains { owner, chains, write: Rc::new(write), notes, state: None }
}
