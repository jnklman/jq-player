//! The autosave found after a crash (`RecoveryDialog.svelte`): asked while the show has a recovery not yet decided on
//! (`view.recovery`), whether to restore it or discard it (`recover_autosave`). A question with no ×; neither Esc nor
//! the overlay answers it. Both buttons stay disabled from the choice until the show no longer has the recovery,
//! when the dialog closes itself (a refusal is an error notice and lets choose again). As in the web UI the focus
//! starts on the first button, "Discard" (bits-ui's alert dialog focuses its first control).

use gpui_kit::component::Disableable as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Render, SharedString, Subscription,
    TestSupportExt, Window,
};
use jq_backend::backend::Request;

use crate::i18n::t;
use crate::store::Store;
use crate::theme::space;
use crate::widgets::{
    DIALOG_WIDTH, DialogView, destructive, dialog_box, dialog_description, dialog_footer, dialog_header,
    outline_content, primary,
};

pub struct RecoveryDialog {
    store: Entity<Store>,
    /// When the autosave was written (milliseconds since 1970), as it was when the dialog opened.
    saved_at: u64,
    busy: bool,
    discard: FocusHandle,
    restore: FocusHandle,
    _observe: Subscription,
}

impl EventEmitter<DismissEvent> for RecoveryDialog {}

/// Whether the show waits for the recovery to be decided (`ui.view.recovery != null`).
pub fn pending(store: &Store) -> Option<u64> {
    store.show.as_ref().and_then(|show| show.view.recovery)
}

impl RecoveryDialog {
    pub fn new(store: Entity<Store>, saved_at: u64, cx: &mut Context<Self>) -> Self {
        // Closes itself once the show no longer has the recovery (decided, here or elsewhere, or another show).
        let observe = cx.observe(&store, |this: &mut Self, store, cx| match pending(store.read(cx)) {
            None => cx.emit(DismissEvent),
            Some(at) if at != this.saved_at => {
                this.saved_at = at;
                cx.notify();
            }
            Some(_) => cx.notify(),
        });
        Self {
            store,
            saved_at,
            busy: false,
            discard: cx.focus_handle(),
            restore: cx.focus_handle(),
            _observe: observe,
        }
    }

    /// `decide`: restores (`apply`) or discards the autosave.
    fn decide(&mut self, apply: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let answer = self.store.read(cx).request(|reply| Request::Recover(apply, reply), cx);
        cx.spawn(async move |this, cx| {
            if let Some(Err(e)) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    this.busy = false;
                    this.store.update(cx, |store, cx| store.fail(&e, cx));
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl DialogView for RecoveryDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("recovery.title").into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.discard.clone()
    }

    /// Only the answer closes it.
    fn request_close(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn closes_on_escape(&self, _: &App) -> bool {
        false
    }

    fn alert(&self) -> bool {
        true
    }
}

impl Render for RecoveryDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let when = crate::format::date_time_short(self.saved_at);
        let text = t!("recovery.text", when = when, undo = format!("{}+Z", t!("key.ctrl")));
        let enabled = !self.busy;
        dialog_box("recovery-dialog", DIALOG_WIDTH, window)
            .child(dialog_header(t!("recovery.title")))
            .child(dialog_description(text))
            .child(
                dialog_footer()
                    .child(
                        destructive("recovery-discard", enabled)
                            .track_focus(&self.discard)
                            .accessibility_label(t!("unsaved.discard"))
                            .on_click(cx.listener(|this, _, _, cx| this.decide(false, cx)))
                            .child(outline_content().child(t!("unsaved.discard"))),
                    )
                    .child(
                        primary("recovery-restore")
                            .min_h(space(8.0))
                            .px(space(3.0))
                            .disabled(!enabled)
                            .track_focus(&self.restore)
                            .accessibility_label(t!("recovery.restore"))
                            .on_click(cx.listener(|this, _, _, cx| this.decide(true, cx)))
                            .child(outline_content().child(t!("recovery.restore"))),
                    ),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;
    use jq_backend::channel::Backend;

    use super::*;
    use crate::model::{ShowModel, View};

    /// Each button asks once; while the answer is out both are disabled.
    #[gpui_kit::test]
    fn restores_or_discards_once(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let view = View { recovery: Some(1_700_000_000_000), ..View::default() };
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window(|_, cx| RecoveryDialog::new(store, 1_700_000_000_000, cx));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("recovery-restore", cx);
            window.render_frame(cx);
            assert_eq!(window.find("recovery-discard").disabled(), Some(true));
            window.click("recovery-discard", cx);
        })
        .unwrap();
        let asked: Vec<bool> = rx
            .try_iter()
            .filter_map(|request| match request {
                Request::Recover(apply, _) => Some(apply),
                _ => None,
            })
            .collect();
        assert_eq!(asked, [true]);
    }
}
