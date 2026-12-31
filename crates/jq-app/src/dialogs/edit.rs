//! What every dialog that edits a draft shares: the footer with "Cancel", which discards the draft, and the apply
//! button, which sends it (disabled while it is sent, in show mode and while the draft is not valid, then with a
//! tooltip saying why); closing any other way (×, Esc, a click outside) asks about unsaved changes first ([`leave`]). A
//! dialog that stays open on applying (the settings) has nothing to apply until the next change, and its "Cancel" says
//! "Close" while nothing is changed. What a field still holds is taken into the draft before either.

use std::rc::Rc;

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, Div, Entity, EventEmitter, SharedString, WeakEntity, Window, div,
    px,
};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;

use super::question::{Unsaved, ask_unsaved};
use crate::assets::Icon;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{radius, space};
use crate::widgets::{
    DialogHost, Tip, TipExt, commit_typing_in_place, dialog_footer, ghost, icon, outline, primary,
};

/// The state of a dialog's draft.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    /// It differs from what the dialog was opened with.
    pub dirty: bool,
    /// It can be applied.
    pub valid: bool,
    /// Show mode: nothing can be applied.
    pub locked: bool,
    /// Being sent.
    pub saving: bool,
    /// Applying keeps the dialog open.
    pub stays: bool,
}

impl Draft {
    /// Whether the apply button works.
    pub fn can_apply(&self) -> bool {
        !self.saving && !self.locked && self.valid && (!self.stays || self.dirty)
    }

    /// What the button that discards the draft says: "Close" where applying stays and nothing is changed.
    fn cancel_label(&self) -> String {
        if self.stays && !self.dirty { t!("common.close") } else { t!("common.cancel") }
    }
}

/// A handler of the dialog's view `V`.
type Handler<V> = fn(&mut V, &mut Window, &mut Context<V>);

/// Runs `then` on the dialog once its draft has what the focused field holds: a field sends it only when it is left,
/// and the dialog hears of it after this event.
pub fn after_typing<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    let this = cx.entity().downgrade();
    // Outside the dialog's update: a field may write into the draft at once.
    window.defer(cx, move |window, cx| {
        commit_typing_in_place(window, cx);
        window.defer(cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| then(this, window, cx));
        });
    });
}

/// Sends a dialog's draft as the edit `op` of the show; `saved` then ends its "saving". Done, the dialog closes;
/// refused, the refusal shows as a notice and the dialog stays.
pub fn send_edit<V: EventEmitter<DismissEvent>>(
    store: &Entity<Store>,
    op: EditOp,
    saved: fn(&mut V),
    cx: &mut Context<V>,
) {
    send_edit_then(store, op, saved, |_, _| {}, cx);
}

/// A [`send_edit`] that goes on with `then` once it is done, the dialog closed and the show as edited has arrived.
pub fn send_edit_then<V: EventEmitter<DismissEvent>>(
    store: &Entity<Store>,
    op: EditOp,
    saved: fn(&mut V),
    then: impl FnOnce(&mut Store, &mut Context<Store>) + 'static,
    cx: &mut Context<V>,
) {
    let answer = store.read(cx).request(|reply| Request::Edit(Box::new(op), reply), cx);
    let store = store.clone();
    cx.spawn(async move |this, cx| {
        let result = answer.await;
        let _ = this.update(cx, |this, cx| {
            saved(this);
            match result {
                Some(Ok(revision)) => {
                    cx.emit(DismissEvent);
                    store.update(cx, |store, cx| store.when_shown(revision, then, cx));
                }
                Some(Err(e)) => store.update(cx, |store, cx| store.fail(e, cx)),
                None => {}
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

/// The footer: "Cancel" (`cancel`) and the apply button (`apply`; `invalid_tip` says why it is disabled).
pub fn edit_footer<V: 'static>(
    draft: Draft,
    invalid_tip: String,
    cancel: Handler<V>,
    apply: Handler<V>,
    cx: &mut Context<V>,
) -> Div {
    edit_footer_with(draft, t!("common.apply"), invalid_tip, cancel, apply, cx)
}

/// An [`edit_footer`] whose apply button says `label`.
pub fn edit_footer_with<V: 'static>(
    draft: Draft,
    label: String,
    invalid_tip: String,
    cancel: Handler<V>,
    apply: Handler<V>,
    cx: &mut Context<V>,
) -> Div {
    edit_footer_status(draft, label, invalid_tip, None, cancel, apply, cx)
}

/// An [`edit_footer_with`] with `status` at its left (how much was changed).
pub fn edit_footer_status<V: 'static>(
    draft: Draft,
    label: String,
    invalid_tip: String,
    status: Option<AnyElement>,
    cancel: Handler<V>,
    apply: Handler<V>,
    cx: &mut Context<V>,
) -> Div {
    let enabled = draft.can_apply();
    let apply = primary("dialog-apply")
        .labelled(label)
        .disabled(!enabled)
        .on_click(cx.listener(move |_, _, window, cx| after_typing(window, cx, apply)));
    // The tooltip explains the disabled button, so it sits on a wrapper.
    let apply = div()
        .id("dialog-apply-wrap")
        .flex()
        .when(!draft.valid, |this| this.with_tip(Tip::new(invalid_tip)))
        .child(apply);
    let cancel_label = draft.cancel_label();
    dialog_footer()
        .children(status.map(|status| div().mr_auto().flex().items_center().child(status)))
        .child(
            outline("dialog-cancel", true)
                .labelled(cancel_label)
                .on_click(cx.listener(move |this, _, window, cx| cancel(this, window, cx))),
        )
        .child(apply)
}

/// The buttons for undo and redo in a dialog's draft, for its footer; `works`: whether there is a step back and one
/// forward. `run` is given `true` for redo.
pub fn step_buttons(
    id: &'static str,
    works: (bool, bool),
    run: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Div {
    let run = Rc::new(run);
    let step = |of: &str, glyph: Icon, label: String, keys: &str, enabled: bool, redo: bool| {
        let run = run.clone();
        div()
            .id(SharedString::from(format!("{id}-{of}")))
            .flex()
            .with_tip(Tip::new(label.clone()).keys(format!("{}+{keys}", t!("key.ctrl"))))
            .child(
                ghost(SharedString::from(format!("{id}-{of}-button")), enabled)
                    .size(space(8.0))
                    .rounded(radius::MD)
                    .accessibility_label(label)
                    .on_click(move |_, window, cx| run(redo, window, cx))
                    .child(div().flex().child(icon(glyph, px(17.0)))),
            )
    };
    div()
        .flex()
        .items_center()
        .gap(space(1.0))
        .child(step("undo", Icon::ArrowUUpLeft, t!("header.undo"), "Z", works.0, false))
        .child(step("redo", Icon::ArrowUUpRight, t!("header.redo"), "Y", works.1, true))
}

/// Closes the dialog, but with changes not applied (and not in show mode) asks first whether to keep editing, discard
/// them or apply them (`apply`, offered while the draft is valid).
pub fn leave<V: EventEmitter<DismissEvent>>(
    draft: fn(&V, &App) -> Draft,
    host: &WeakEntity<DialogHost>,
    apply: Handler<V>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let host = host.clone();
    after_typing(window, cx, move |this, window, cx| {
        let draft = draft(this, cx);
        let Some(host) = host.upgrade().filter(|_| draft.dirty && !draft.locked) else {
            cx.emit(DismissEvent);
            return;
        };
        let this = cx.entity().downgrade();
        let answered = move |answer: Unsaved, window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| match answer {
                Unsaved::Apply => apply(this, window, cx),
                Unsaved::Discard => cx.emit(DismissEvent),
                Unsaved::Stay => {}
            });
        };
        ask_unsaved(&host, draft.valid, answered, window, cx);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applying_needs_a_valid_draft_outside_show_mode() {
        let draft = Draft { dirty: true, valid: true, ..Draft::default() };
        assert!(draft.can_apply());
        assert!(!Draft { valid: false, ..draft }.can_apply());
        assert!(!Draft { locked: true, ..draft }.can_apply());
        assert!(!Draft { saving: true, ..draft }.can_apply());
        assert_eq!(draft.cancel_label(), t!("common.cancel"));
        // Staying open: nothing to apply and "Close" until the next change.
        let stays = Draft { dirty: false, stays: true, ..draft };
        assert!(!stays.can_apply());
        assert_eq!(stays.cancel_label(), t!("common.close"));
        assert!(Draft { dirty: true, ..stays }.can_apply());
    }
}
