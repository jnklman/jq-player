//! The own cue of a trigger, in a dialog with an inspector of its own: "Trigger at 1:23.4 · Thunder", of a playlist's with its item. It shows a working copy
//! of the cue through a second store ([`Store::on_copy`]), so nothing of it is in the show, or in the draft of the dialog that
//! has the trigger, before "Done". Undo and redo step through the edits of the copy; "Cancel" drops it, a new cue with it.
//!
//! "Done" may have to copy files first: until then all stays open and locked, and "Cancel" gives it up. If a file cannot be
//! copied, the dialog stays with everything in it. What the inspector opens (the waveform, the group dialog, questions)
//! comes up over it, on the same store. If the cue with the trigger or the show goes, it closes with all that is over it.

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Render, SharedString, Subscription,
    TestSupportExt, WeakEntity, Window, div, px,
};
use jq_backend::session::WorkingDone;

use super::edit::{Draft, after_typing, edit_footer_status, leave, step_buttons};
use super::{Take, ask_waiting};
use crate::commands;
use crate::cue::own_title;
use crate::format::position;
use crate::i18n::t;
use crate::own_cues::{Opened, OwnPlace};
use crate::panels::inspector::Inspector;
use crate::store::{Store, StoreEvent};
use crate::theme::space;
use crate::widgets::{DialogHost, DialogView, closer, dialog_header_with, hint, tall_dialog_box};

/// The dialog's size, at most the window less 32 px.
const WIDTH: f32 = 720.0;
const HEIGHT: f32 = 780.0;

pub struct OwnCueDialog {
    /// The store on the working copy.
    store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    place: OwnPlace,
    inspector: Entity<Inspector>,
    close: FocusHandle,
    /// "Done" is on its way.
    saving: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for OwnCueDialog {}

impl OwnCueDialog {
    /// The dialog on the working copy `opened`, unless that is over by now.
    pub fn open(
        main: &Entity<Store>,
        opened: Opened,
        host: WeakEntity<DialogHost>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let store = Store::on_copy(main, opened.event, cx)?;
        let own = store.read(cx).copy()?.own;
        let inspector = cx.new(|cx| Inspector::pinned(store.clone(), own, window, cx));
        Some(cx.new(|cx| Self {
            _subscriptions: vec![
                cx.observe_in(&store, window, |this: &mut Self, _, window, cx| {
                    this.close_if_over(window, cx);
                    cx.notify();
                }),
                cx.subscribe_in(&store, window, |this, store, event: &StoreEvent, window, cx| {
                    let Some(host) = this.host.upgrade() else { return };
                    match *event {
                        StoreEvent::OpenDialog(kind) => super::open(kind, store, &host, window, cx),
                        StoreEvent::Ask => ask_waiting(store, &host, Take::All, window, cx),
                        _ => {}
                    }
                }),
                // Closed in whatever way without "Done", nothing of it stays.
                cx.on_release(|this, cx| this.store.update(cx, |store, cx| store.cancel_copy(cx))),
            ],
            store,
            host,
            place: opened.place,
            inspector,
            close: cx.focus_handle(),
            saving: false,
        }))
    }

    fn is_over(&self, cx: &App) -> bool {
        self.store.read(cx).copy().is_none_or(|copy| copy.over)
    }

    /// Its cue is gone: what lies over the dialog is about nothing any more either. (While "Done" is on its way the answer
    /// decides.)
    fn close_if_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || !self.is_over(cx) {
            return;
        }
        let id = cx.entity_id();
        if let Some(host) = self.host.upgrade() {
            window.defer(cx, move |window, cx| {
                host.update(cx, |host, cx| host.close_from(id, window, cx));
            });
        }
    }

    fn draft_state(&self, cx: &App) -> Draft {
        let store = self.store.read(cx);
        Draft {
            dirty: store.show.as_ref().is_some_and(|show| show.view.dirty),
            valid: true,
            locked: store.locked() && !store.applying(),
            saving: self.saving,
            stays: false,
        }
    }

    fn cancel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        // An answer to "Done" that still comes is for nobody.
        self.saving = false;
        self.store.update(cx, |store, cx| store.cancel_copy(cx));
        cx.emit(DismissEvent);
    }

    /// "Done": the cue into the show or the draft, once its files are there. Unchanged, it just closes.
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft_state(cx);
        if !draft.can_apply() || self.is_over(cx) {
            return;
        }
        if !draft.dirty {
            return self.cancel(window, cx);
        }
        self.saving = true;
        cx.notify();
        let answer = self.store.read(cx).finish_copy(cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Cancelled meanwhile.
                if !std::mem::take(&mut this.saving) {
                    return;
                }
                match answer {
                    Some(Ok(done)) => {
                        if let WorkingDone::Draft(draft) = done {
                            let place = this.place.clone();
                            cx.defer(move |cx| place.take(*draft, cx));
                        }
                        this.store.update(cx, |store, cx| store.end_copy(cx));
                        cx.emit(DismissEvent);
                    }
                    Some(Err(e)) => this.store.update(cx, |store, cx| store.fail(e, cx)),
                    None => {}
                }
                this.close_if_over(window, cx);
                cx.notify();
            });
        })
        .detach();
    }
}

impl DialogView for OwnCueDialog {
    fn label(&self, cx: &App) -> SharedString {
        let store = self.store.read(cx);
        let (Some(copy), Some(show)) = (store.copy(), store.show.as_ref()) else {
            return SharedString::default();
        };
        let title = show.cue(copy.own).map(own_title).unwrap_or_default();
        let time = position(copy.at.at);
        match copy.at.item {
            Some(item) => t!("own_cue.title_item", number = item + 1, time = time, title = title).into(),
            None => t!("own_cue.title", time = time, title = title).into(),
        }
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Also while files are copied: asking would leave them on their way.
        if self.saving {
            return self.cancel(window, cx);
        }
        leave(Self::draft_state, &self.host, Self::apply, window, cx);
    }

    fn claims_undo(&self) -> bool {
        true
    }

    fn undo(&mut self, redo: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| commands::undo(store, redo, cx));
    }
}

impl Render for OwnCueDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft_state(cx);
        let store = self.store.read(cx);
        let locked = store.locked();
        let steps = store
            .show
            .as_ref()
            .map_or((false, false), |show| (show.view.can_undo && !locked, show.view.can_redo && !locked));
        let copying = store.applying();
        let title = self.label(cx);
        let this = cx.entity().downgrade();
        // What a field still holds is an edit of its own, which goes first.
        let step = move |redo, window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |_, cx| {
                after_typing(window, cx, move |this: &mut Self, window, cx| this.undo(redo, window, cx))
            });
        };
        let status = div()
            .flex()
            .items_center()
            .gap(space(3.0))
            .child(step_buttons("own-cue", steps, step))
            .children(copying.then(|| hint(t!("own_cue.copying"))));
        let done = t!("common.done");
        let status = Some(status.into_any_element());
        tall_dialog_box("own-cue-dialog", px(WIDTH), px(HEIGHT), window)
            .child(dialog_header_with(div().min_w_0().truncate().child(title)).child(closer(&self.close, cx)))
            .child(div().flex().flex_col().flex_1().min_h_0().p(space(3.0)).child(self.inspector.clone()))
            .child(edit_footer_status(draft, done, String::new(), status, Self::cancel, Self::apply, cx))
            .test_support()
    }
}

#[cfg(test)]
mod tests;
