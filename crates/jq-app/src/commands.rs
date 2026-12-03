//! What the operator does to the cue list, shared by the toolbar and the keys (`app/src/lib/commands.ts`): one
//! function per command, so a button and its shortcut do the same, the selection afterwards included. Each sends
//! an edit through [`Store::edit`] and, where the web UI does, selects what came out once its view has arrived.
//! Adding sound and playlist cues needs a file picker, which this frontend does not have yet.

use std::collections::HashSet;

use gpui_kit::Context;
use jq_backend::session::EditOp;
use jq_show::{ControlKind, Cue, CueId, CueKind};

use crate::store::{Scroll, Store, StoreEvent};

/// The cues of `list` whose ids are not in `before`.
fn added(before: &HashSet<CueId>, list: &[Cue]) -> Vec<CueId> {
    list.iter().map(|cue| cue.id).filter(|id| !before.contains(id)).collect()
}

fn main_ids(store: &Store) -> HashSet<CueId> {
    store.show.as_ref().map_or_else(HashSet::new, |show| show.cues().iter().map(|cue| cue.id).collect())
}

/// Selects `ids` and shows the first.
fn select_and_reveal(store: &mut Store, ids: &[CueId], cx: &mut Context<Store>) {
    store.select_all(ids, cx);
    if let Some(&first) = ids.first() {
        cx.emit(StoreEvent::Reveal(first, Scroll::Smooth));
    }
}

/// Copies the selection onto the backend's clipboard (`copyCues`).
pub fn copy(store: &mut Store, cx: &mut Context<Store>) {
    let ids = store.selected();
    if !ids.is_empty() {
        store.edit(EditOp::Copy { ids }, |_, _| {}, cx);
    }
}

/// Cuts (`cut`) or deletes the selection; the cue taking the first one's place is selected (`removeCues`).
pub fn remove(store: &mut Store, cut: bool, cx: &mut Context<Store>) {
    let ids = store.selected();
    let Some(&first) = ids.first() else {
        return;
    };
    let at = store.show.as_ref().and_then(|show| show.position(first));
    let op = if cut { EditOp::Cut { ids } } else { EditOp::Delete { ids } };
    store.edit(
        op,
        move |store, cx| {
            let Some(at) = at else {
                return;
            };
            let next = store.show.as_ref().and_then(|show| {
                let cues = show.cues();
                cues.get(at.min(cues.len().saturating_sub(1))).map(|cue| cue.id)
            });
            store.select(next, cx);
        },
        cx,
    );
}

/// Pastes after the last selected cue (or at the end) and selects what was pasted; `linked` makes the copies
/// instances of their originals (`pasteCues`).
pub fn paste(store: &mut Store, linked: bool, cx: &mut Context<Store>) {
    let after = store.selected().last().copied();
    paste_and_select(store, EditOp::Paste { after, linked }, cx);
}

/// Replaces the selected cues with the clipboard; `swap` puts the replaced ones on the clipboard
/// (`pasteOverCues`).
pub fn paste_over(store: &mut Store, swap: bool, cx: &mut Context<Store>) {
    let ids = store.selected();
    if !ids.is_empty() {
        paste_and_select(store, EditOp::PasteReplace { ids, swap }, cx);
    }
}

fn paste_and_select(store: &mut Store, op: EditOp, cx: &mut Context<Store>) {
    let before = main_ids(store);
    store.edit(
        op,
        move |store, cx| {
            let pasted = store.show.as_ref().map_or_else(Vec::new, |show| added(&before, show.cues()));
            select_and_reveal(store, &pasted, cx);
        },
        cx,
    );
}

/// The cue right after `id` in its list, also inside groups (`cueAfter`): where a duplicate puts its copy.
fn cue_after(list: &[Cue], id: CueId) -> Option<CueId> {
    if let Some(at) = list.iter().position(|cue| cue.id == id) {
        return list.get(at + 1).map(|cue| cue.id);
    }
    list.iter().find_map(|cue| match &cue.kind {
        CueKind::Group(group) => cue_after(&group.cues, id),
        _ => None,
    })
}

/// Duplicates the selected cue; `linked`: the copy is an instance of it. A copy in the main list is selected
/// (`duplicateCue`).
pub fn duplicate(store: &mut Store, linked: bool, cx: &mut Context<Store>) {
    let Some(id) = store.selection.selected else {
        return;
    };
    let in_main = store.show.as_ref().is_some_and(|show| show.position(id).is_some());
    store.edit(
        EditOp::Duplicate { id, linked },
        move |store, cx| {
            let copy = store.show.as_ref().and_then(|show| cue_after(show.cues(), id));
            if let (Some(copy), true) = (copy, in_main) {
                store.select(Some(copy), cx);
                cx.emit(StoreEvent::Reveal(copy, Scroll::Smooth));
            }
        },
        cx,
    );
}

/// The selected cues of every list (groups' included), in show order.
fn selected_cues(store: &Store) -> Vec<&Cue> {
    let Some(show) = store.show.as_ref() else {
        return Vec::new();
    };
    show.all_cues().into_iter().filter(|cue| store.selection.contains(cue.id)).collect()
}

/// The cue whose settings linking the selection would take (the selected one), if the selection can be linked:
/// several cues of its type, no groups or scenes (`linkSource`).
pub fn link_source(store: &Store) -> Option<&Cue> {
    let cues = selected_cues(store);
    let source = cues.iter().copied().find(|cue| Some(cue.id) == store.selection.selected)?;
    if matches!(source.kind, CueKind::Group(_) | CueKind::Scene(_)) || cues.len() < 2 {
        return None;
    }
    let kind = source.kind.type_name();
    cues.iter().all(|cue| cue.kind.type_name() == kind).then_some(source)
}

/// Whether the selected cue can be linked (`canLink`): groups and scene markers cannot.
pub fn can_link(store: &Store) -> bool {
    let selected = store.selection.selected.and_then(|id| store.show.as_ref()?.cue(id));
    selected.is_some_and(|cue| !matches!(cue.kind, CueKind::Group(_) | CueKind::Scene(_)))
}

/// Whether a selected cue is linked (unlinking has something to do).
pub fn any_linked(store: &Store) -> bool {
    selected_cues(store).iter().any(|cue| cue.link.is_some())
}

/// The selected cues take the settings of the link source (`linkCues`).
pub fn link(store: &mut Store, cx: &mut Context<Store>) {
    let Some(source) = link_source(store).map(|cue| cue.id) else {
        return;
    };
    let ids = store.selected();
    store.edit(EditOp::LinkCues { source, ids }, |_, _| {}, cx);
}

/// `unlinkCues()`: the selected cues.
pub fn unlink(store: &mut Store, cx: &mut Context<Store>) {
    let ids = store.selected();
    unlink_cues(store, ids, cx);
}

/// `unlinkCues(ids)`.
pub fn unlink_cues(store: &mut Store, ids: Vec<CueId>, cx: &mut Context<Store>) {
    if !ids.is_empty() {
        store.edit(EditOp::UnlinkCues { ids }, |_, _| {}, cx);
    }
}

/// Writes changed cues as one undo step (`edit({ op: 'update_cues' })`); `refused` runs if the backend refuses.
pub fn update_cues(
    store: &mut Store,
    cues: Vec<Cue>,
    refused: impl FnOnce(&mut Store, &mut Context<Store>) + 'static,
    cx: &mut Context<Store>,
) {
    store.edit_or(EditOp::UpdateCues { cues }, |_, _| {}, refused, cx);
}

/// `renumber`.
pub fn renumber(store: &mut Store, cx: &mut Context<Store>) {
    store.edit(EditOp::Renumber, |_, _| {}, cx);
}

/// What grouping offers for the selection (`groupAction`): a single group is dissolved, anything else grouped;
/// disabled with nothing selected or a scene marker or group among several.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grouping {
    pub ungroup: bool,
    pub enabled: bool,
}

pub fn grouping(store: &Store) -> Grouping {
    let picked = selected_cues(store);
    if let [one] = picked.as_slice()
        && matches!(one.kind, CueKind::Group(_))
    {
        return Grouping { ungroup: true, enabled: true };
    }
    let enabled = !picked.is_empty()
        && picked.iter().all(|cue| !matches!(cue.kind, CueKind::Group(_) | CueKind::Scene(_)));
    Grouping { ungroup: false, enabled }
}

/// Groups the selection or dissolves the single group; what comes out is selected (`toggleGroup`).
pub fn toggle_group(store: &mut Store, cx: &mut Context<Store>) {
    let Grouping { ungroup, enabled } = grouping(store);
    if !enabled {
        return;
    }
    let ids = store.selected();
    if ungroup {
        let groups: Vec<&Cue> = store.show.as_ref().map_or_else(Vec::new, |show| {
            show.cues()
                .iter()
                .filter(|cue| ids.contains(&cue.id) && matches!(cue.kind, CueKind::Group(_)))
                .collect()
        });
        let freed: Vec<CueId> = groups
            .iter()
            .flat_map(|group| match &group.kind {
                CueKind::Group(inner) => inner.cues.iter().map(|cue| cue.id).collect(),
                _ => Vec::new(),
            })
            .collect();
        let ids = groups.iter().map(|group| group.id).collect();
        store.edit(EditOp::Ungroup { ids }, move |store, cx| select_and_reveal(store, &freed, cx), cx);
        return;
    }
    let before = main_ids(store);
    store.edit(
        EditOp::Group { ids },
        move |store, cx| {
            let group = store.show.as_ref().and_then(|show| added(&before, show.cues()).first().copied());
            if let Some(group) = group {
                store.select(Some(group), cx);
                cx.emit(StoreEvent::Reveal(group, Scroll::Smooth));
            }
        },
        cx,
    );
}

/// What the toolbar's add buttons and menu add (`AddItem` without the ones that pick files or open a dialog).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Add {
    Control(ControlKind),
    Placeholder,
    Wait,
    Group,
    GoTo,
    Scene,
    Osc,
    Midi,
}

/// Adds a cue after the selected one (or at the end), selects it and shows it (`addCueAndSelect`). A control cue
/// acts on the selected cues if several are, else on the entry before it.
pub fn add(store: &mut Store, what: Add, cx: &mut Context<Store>) {
    let Some(show) = store.show.as_ref() else {
        return;
    };
    let index = Some(
        store.selection.selected.and_then(|id| show.position(id)).map_or(show.cues().len(), |at| at + 1),
    );
    let marked = store.selected();
    let op = match what {
        Add::Control(kind) => {
            let targets = (marked.len() > 1).then_some(marked);
            EditOp::AddControl { kind, index, targets, group: None }
        }
        Add::Placeholder => EditOp::AddPlaceholder { index, group: None },
        Add::Wait => EditOp::AddWait { index, group: None },
        Add::Group => EditOp::AddGroup { index },
        Add::GoTo => EditOp::AddGoto { index, group: None },
        Add::Scene => EditOp::AddScene { index },
        Add::Osc => EditOp::AddOsc { index, group: None },
        Add::Midi => EditOp::AddMidi { index, group: None },
    };
    let before = main_ids(store);
    store.edit(
        op,
        move |store, cx| {
            let new = store.show.as_ref().and_then(|show| added(&before, show.cues()).first().copied());
            if let Some(new) = new {
                store.select(Some(new), cx);
                cx.emit(StoreEvent::Reveal(new, Scroll::Smooth));
            }
        },
        cx,
    );
}

/// Selects every cue of the main list (`selectEveryCue`).
pub fn select_every_cue(store: &mut Store, cx: &mut Context<Store>) {
    let ids: Vec<CueId> =
        store.show.as_ref().map_or_else(Vec::new, |show| show.cues().iter().map(|cue| cue.id).collect());
    store.select_all(&ids, cx);
}

/// Undo and redo of the show's history.
pub fn undo(store: &mut Store, redo: bool, cx: &mut Context<Store>) {
    store.edit(if redo { EditOp::Redo } else { EditOp::Undo }, |_, _| {}, cx);
}

#[cfg(test)]
mod tests {
    use jq_show::{GroupCue, WaitCue};

    use super::*;

    fn wait() -> Cue {
        Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))
    }

    #[test]
    fn duplicates_land_after_their_original() {
        let inner = wait();
        let copy = wait();
        let group = Cue::new(CueKind::Group(GroupCue {
            cues: vec![inner.clone(), copy.clone()],
            ..GroupCue::default()
        }));
        let list = vec![wait(), group];
        assert_eq!(cue_after(&list, list[0].id), Some(list[1].id));
        assert_eq!(cue_after(&list, inner.id), Some(copy.id));
        assert_eq!(cue_after(&list, copy.id), None);
        let before: HashSet<CueId> = [list[0].id].into();
        assert_eq!(added(&before, &list), [list[1].id]);
    }
}
