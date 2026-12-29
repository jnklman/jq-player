//! The question before the show is closed or replaced: what leaving would interrupt (show mode, running cues, files
//! being copied in, unsaved changes, on a backup the end of the redundancy), and Cancel, focused so Enter never leaves
//! by accident; with unsaved changes "… without saving" and "Save and …", else "Quit", "Switch" or "Close". An alert
//! dialog: no ×, the overlay does not close it, Esc cancels where the settings let Esc close dialogs. While it leaves,
//! its buttons rest; a failure (saving, say) is an error notice and keeps the show open.

use gpui_kit::component::Disableable as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Render, SharedString, TestSupportExt,
    Window, div, rgb,
};
use jq_backend::backend::CloseCheck;

use crate::i18n::t;
use crate::shows::{LeaveKind, Leaving, Proceed};
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{
    DialogView, destructive, dialog_box, dialog_footer, dialog_header, fit_buttons, outline, primary,
};

pub struct LeaveDialog {
    store: Entity<Store>,
    kind: LeaveKind,
    check: CloseCheck,
    /// See [`Leaving::parts`].
    parts: bool,
    proceed: Proceed,
    /// Leaving is under way.
    busy: bool,
    cancel: FocusHandle,
}

impl EventEmitter<DismissEvent> for LeaveDialog {}

/// Why leaving asks, one line each.
pub fn reasons(check: &CloseCheck) -> Vec<String> {
    let mut reasons = Vec::new();
    if check.show_mode {
        reasons.push(t!("leave.show_mode"));
    }
    if check.running > 0 {
        reasons.push(t!("leave.running", count = check.running));
    }
    if check.imports > 0 {
        reasons.push(t!("leave.imports", count = check.imports));
    }
    if check.dirty {
        reasons.push(t!("leave.dirty"));
    }
    if check.other_lacks_changes {
        reasons.push(t!("leave.other_lacks_changes"));
    }
    reasons
}

impl LeaveDialog {
    pub fn new(store: Entity<Store>, leaving: Leaving, cx: &mut Context<Self>) -> Self {
        let Leaving { kind, check, parts, proceed } = leaving;
        Self { store, kind, check, parts, proceed, busy: false, cancel: cx.focus_handle() }
    }

    fn quitting(&self) -> bool {
        self.kind == LeaveKind::Quit
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.quitting() {
            self.store.update(cx, |store, _| store.quitting = false);
        }
        cx.emit(DismissEvent);
    }

    /// Leaves, saving first with `save`.
    fn leave(&mut self, save: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let left = (self.proceed)(save, cx);
        cx.spawn(async move |this, cx| {
            let result = left.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => cx.emit(DismissEvent),
                    // E.g. saving failed: the show stays open.
                    Err(e) => this.store.update(cx, |store, cx| store.fail(e, cx)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn title(&self) -> String {
        match self.kind {
            LeaveKind::Quit => t!("leave.title_quit"),
            LeaveKind::Switch => t!("leave.title_switch"),
            LeaveKind::Close => t!("leave.title_close"),
        }
    }

    /// The buttons after Cancel: (label, saves, primary).
    fn choices(&self) -> Vec<(String, bool, bool)> {
        let (leave, discard, save) = match self.kind {
            LeaveKind::Quit => (t!("leave.quit"), t!("leave.discard_quit"), t!("leave.save_quit")),
            LeaveKind::Switch => (t!("leave.switch"), t!("leave.discard_switch"), t!("leave.save_switch")),
            LeaveKind::Close => (t!("leave.close"), t!("leave.discard_close"), t!("leave.save_close")),
        };
        if self.check.dirty {
            vec![(discard, false, false), (save, true, true)]
        } else {
            vec![(leave, false, false)]
        }
    }
}

impl DialogView for LeaveDialog {
    fn label(&self, _: &App) -> SharedString {
        self.title().into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.cancel.clone()
    }

    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.cancel(cx);
    }

    fn closes_on_escape(&self, _: &App) -> bool {
        true
    }

    fn alert(&self) -> bool {
        true
    }
}

impl Render for LeaveDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = !self.busy;
        let cancel_label = t!("common.cancel");
        let cancel_button = outline("leave-cancel", enabled)
            .labelled(cancel_label.clone())
            .track_focus(&self.cancel)
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)));
        let choices = self.choices();
        let labels = [(cancel_label.as_str(), false)].into_iter();
        let width =
            fit_buttons(labels.chain(choices.iter().map(|(label, _, main)| (label.as_str(), *main))), window);
        let choices = choices.into_iter().enumerate().map(|(i, (label, save, main))| {
            let id = ("leave-choice", i);
            let button = if main { primary(id).disabled(!enabled) } else { destructive(id, enabled) };
            button.labelled(label).on_click(cx.listener(move |this, _, _, cx| this.leave(save, cx)))
        });
        let parts = self.parts.then(|| t!("leave.redundancy_off"));
        // The reasons, one per line, 13 px in `fg_2`.
        let reasons = div()
            .flex()
            .flex_col()
            .gap(space(1.5))
            .p(space(4.0))
            .text(text::arbitrary(13.0))
            .text_color(rgb(color::FG_2))
            .children(reasons(&self.check).into_iter().chain(parts).map(|reason| div().child(reason)));
        dialog_box("leave", width, window)
            .child(dialog_header(self.title()))
            .child(reasons)
            .child(dialog_footer().child(cancel_button).children(choices))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_every_reason_in_order() {
        let calm = CloseCheck {
            show_mode: false,
            show_mode_locked: false,
            dirty: false,
            running: 0,
            imports: 0,
            other_lacks_changes: false,
        };
        assert!(reasons(&calm).is_empty());
        let all = CloseCheck {
            show_mode: true,
            show_mode_locked: false,
            dirty: true,
            running: 2,
            imports: 1,
            other_lacks_changes: true,
        };
        assert_eq!(
            reasons(&all),
            [
                t!("leave.show_mode"),
                t!("leave.running", count = 2),
                t!("leave.imports", count = 1),
                t!("leave.dirty"),
                t!("leave.other_lacks_changes")
            ]
        );
    }
}
