//! What every dialog that edits a draft shares (`EditDialog.svelte`): the footer with "Cancel", which discards the
//! draft, and the apply button, which sends it (disabled while it is sent, in show mode and while the draft is not
//! valid, then with a tooltip saying why); closing any other way (×, Esc, a click outside) asks about unsaved changes
//! first ([`leave`]). A dialog that stays open on applying (`closeOnApply={false}`, the settings) has nothing to apply
//! until the next change, and its "Cancel" says "Close" while nothing is changed.

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, DismissEvent, Div, EventEmitter, WeakEntity, Window, div};

use super::question::{Unsaved, ask_unsaved};
use crate::i18n::t;
use crate::theme::space;
use crate::widgets::{DialogHost, Tip, TipExt, dialog_footer, outline, outline_content, primary};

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
    /// Applying keeps the dialog open (`closeOnApply={false}`).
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

/// An [`edit_footer`] whose apply button says `label` (`applyLabel`).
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

/// An [`edit_footer_with`] with `status` at its left (`status`: how much was changed).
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
    let apply = primary("dialog-apply", cx)
        .min_h(space(8.0))
        .px(space(3.0))
        .accessibility_label(label.clone())
        .disabled(!enabled)
        .when(!enabled, |this| this.opacity(0.45).cursor_not_allowed())
        .on_click(cx.listener(move |this, _, window, cx| apply(this, window, cx)))
        .child(outline_content().child(label));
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
            outline("dialog-cancel", true, cx)
                .accessibility_label(cancel_label.clone())
                .on_click(cx.listener(move |this, _, window, cx| cancel(this, window, cx)))
                .child(outline_content().child(cancel_label)),
        )
        .child(apply)
}

/// `leave`: closes the dialog, but with changes not applied (and not in show mode) asks first whether to keep editing,
/// discard them or apply them (`apply`, offered while the draft is valid).
pub fn leave<V: EventEmitter<DismissEvent>>(
    draft: Draft,
    host: &WeakEntity<DialogHost>,
    apply: Handler<V>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let host = host.upgrade();
    let Some(host) = host.filter(|_| draft.dirty && !draft.locked) else {
        cx.emit(DismissEvent);
        return;
    };
    let this = cx.entity().downgrade();
    let answered = move |answer: Unsaved, window: &mut Window, cx: &mut gpui_kit::App| {
        let _ = this.update(cx, |this, cx| match answer {
            Unsaved::Apply => apply(this, window, cx),
            Unsaved::Discard => cx.emit(DismissEvent),
            Unsaved::Stay => {}
        });
    };
    ask_unsaved(&host, draft.valid, answered, window, cx);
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
