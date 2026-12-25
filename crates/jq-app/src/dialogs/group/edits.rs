//! What the group dialog does to the group's cues: adding, moving, duplicating, copying, grouping and deleting the
//! picked ones.

use gpui_kit::{App, Context, Window};
use jq_backend::session::EditOp;
use jq_show::{Cue, CueId, CueKind};

use super::{GroupDialog, cues_of};
use crate::commands::{self, Adding, Place};
use crate::widgets::commit_typing;

impl GroupDialog {
    /// Where new cues go: after the picked one, in its list; else at the end of the group.
    pub(super) fn new_place(&self, cx: &App) -> Place {
        match self.picked(cx) {
            Some(picked) => Place::in_group(picked.parent, picked.at + 1),
            None => Place::in_group(self.group, self.cues(cx).len()),
        }
    }

    /// Picks the cue `added` gives once it is there, unless the dialog shows another group by then.
    pub(super) fn select_added(
        &self,
        added: impl Future<Output = Option<CueId>> + 'static,
        cx: &mut Context<Self>,
    ) {
        let group = self.group;
        cx.spawn(async move |this, cx| {
            if let Some(id) = added.await {
                let _ = this.update(cx, |this, cx| {
                    if this.group == group {
                        this.select(Some(id), cx);
                    }
                });
            }
        })
        .detach();
    }

    /// New cues go after the picked one (else at the end) and become picked.
    pub(super) fn add(&mut self, what: Adding, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.new_place(cx);
        self.add_at(what, place, window, cx);
    }

    /// New cues go to `place` and become picked.
    pub(super) fn add_at(&mut self, what: Adding, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked(cx) {
            return;
        }
        let added = commands::add_cue(&self.store, what, place, window, cx);
        self.select_added(added, cx);
    }

    /// The library dialog, to add a cue from a preset at `place` (default: after the picked one).
    pub(super) fn add_from_library(&mut self, place: Option<Place>, cx: &mut Context<Self>) {
        if self.locked(cx) {
            return;
        }
        let place = place.unwrap_or_else(|| self.new_place(cx));
        self.store.update(cx, |store, cx| store.open_dialog(crate::dialogs::DialogKind::Library(place), cx));
    }

    /// The copy goes right after the original, with what is typed in the inspector, and becomes picked.
    pub(super) fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) = self.picked(cx).filter(|_| !self.locked(cx)) else {
            return;
        };
        commit_typing(window, cx);
        let copied = self.store.update(cx, |store, cx| commands::duplicate_cue(store, picked.id, cx));
        self.select_added(copied, cx);
    }

    /// The picked cue one place up (`by` −1) or down in its list.
    pub(super) fn shift(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(picked) = self.picked(cx) else {
            return;
        };
        let Some(to) = picked.at.checked_add_signed(by).filter(|to| *to < picked.len) else {
            return;
        };
        if !self.locked(cx) {
            self.edit(EditOp::Move { ids: vec![picked.id], to }, cx);
        }
    }

    /// Deletes the picked cues (`cut`: onto the clipboard); the cue after the selected one in its list (else the one
    /// before, else the group holding it) is picked, if it stays.
    pub(super) fn remove(&mut self, cut: bool, cx: &mut Context<Self>) {
        let ids = self.picked_outer(cx);
        if ids.is_empty() || self.locked(cx) {
            return;
        }
        let next = self.picked(cx).and_then(|picked| {
            let list = cues_of(self.store.read(cx), picked.parent).unwrap_or_default();
            let stays = |cue: &&Cue| !ids.contains(&cue.id);
            let after = list[picked.at + 1..].iter().find(stays);
            let before = list[..picked.at].iter().rev().find(stays);
            after.or(before).map(|cue| cue.id).or(Some(picked.parent).filter(|&parent| parent != self.group))
        });
        let op = if cut { EditOp::Cut { ids } } else { EditOp::Delete { ids } };
        self.edit(op, cx);
        self.select(next, cx);
    }

    /// Copies the picked cues onto the clipboard the cue list shares.
    pub(super) fn copy(&mut self, cx: &mut Context<Self>) {
        let ids = self.picked_outer(cx);
        if !ids.is_empty() {
            self.edit(EditOp::Copy { ids }, cx);
        }
    }

    /// Pastes the clipboard after the last picked cue, in its list (else at the end of the group); what comes is
    /// picked.
    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        if self.locked(cx) || !self.can_paste(cx) {
            return;
        }
        let op = match self.picked_outer(cx).last() {
            Some(&after) => EditOp::Paste { after: Some(after), linked: false },
            None => EditOp::PasteInto { group: Some(self.group), index: None, linked: false },
        };
        let picked = self.pick_new(cx);
        self.store.update(cx, |store, cx| store.edit(op, picked, cx));
    }

    pub(super) fn can_paste(&self, cx: &App) -> bool {
        self.store.read(cx).show.as_ref().is_some_and(|show| show.view.can_paste)
    }

    /// What grouping offers for the picked cues: a single group is dissolved, cues of one list grouped as far as groups
    /// may nest ([`jq_show::MAX_GROUP_DEPTH`]); `None` where neither can be.
    pub(super) fn grouping(&self, cx: &App) -> Option<bool> {
        let ids = self.picked_outer(cx);
        let store = self.store.read(cx);
        let show = &store.show.as_ref()?.view.show;
        let cues: Vec<&Cue> = ids.iter().filter_map(|&id| show.cue(id)).collect();
        if let [one] = cues.as_slice()
            && matches!(one.kind, CueKind::Group(_))
        {
            return Some(true);
        }
        show.can_group(&ids).then_some(false)
    }

    /// Groups the picked cues, or dissolves the one picked group; what comes out is picked.
    pub(super) fn toggle_group(&mut self, cx: &mut Context<Self>) {
        let (Some(ungroup), false) = (self.grouping(cx), self.locked(cx)) else {
            return;
        };
        let ids = self.picked_outer(cx);
        let op = if ungroup { EditOp::Ungroup { ids } } else { EditOp::Group { ids } };
        let picked = self.pick_new(cx);
        self.store.update(cx, |store, cx| store.edit(op, picked, cx));
    }

    pub(super) fn edit(&self, op: EditOp, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.edit(op, |_, _| {}, cx));
    }
}
