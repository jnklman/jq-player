//! The show's logical outputs (`OutputsDialog.svelte`): edited as a whole in a draft and applied as one undo step
//! (`set_outputs`). A row per output: its name and its remove button (the main output stays: its button is disabled,
//! with a tooltip saying so); "+ Output" adds "Output n". Every output needs a name; an output still used by cues is
//! refused by the backend (a notice) and the dialog stays. In show mode everything is disabled.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Render, ScrollHandle, SharedString,
    Subscription, TestSupportExt, WeakEntity, Window, div, px,
};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_show::Output;

use super::edit::{Draft, edit_footer, leave};
use crate::assets::Icon;
use crate::i18n::t;
use crate::layout::Mode;
use crate::store::Store;
use crate::theme::space;
use crate::widgets::{
    DIALOG_WIDTH, DialogHost, DialogView, HoverBar, Tip, TipExt, close_button, dialog_body, dialog_box,
    dialog_header, field, ghost, hint, icon, outline, outline_content, text_input,
};

/// An output of the draft.
struct Row {
    id: String,
    name: Entity<InputState>,
    _subscription: Subscription,
}

pub struct OutputsDialog {
    store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    /// The outputs it was opened with.
    initial: Vec<Output>,
    rows: Vec<Row>,
    close: FocusHandle,
    saving: bool,
    scroll: ScrollHandle,
    bar: HoverBar,
    _observe: Subscription,
}

impl EventEmitter<DismissEvent> for OutputsDialog {}

impl OutputsDialog {
    pub fn new(
        store: Entity<Store>,
        host: WeakEntity<DialogHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial =
            store.read(cx).show.as_ref().map(|show| show.view.show.outputs.clone()).unwrap_or_default();
        let rows = initial.iter().map(|output| Self::row(output.clone(), window, cx)).collect();
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            host,
            initial,
            rows,
            close: cx.focus_handle(),
            saving: false,
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            _observe: observe,
        }
    }

    fn row(output: Output, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(output.name));
        let subscription = cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Row { id: output.id, name, _subscription: subscription }
    }

    /// The draft as the show keeps it.
    fn draft_outputs(&self, cx: &App) -> Vec<Output> {
        self.rows
            .iter()
            .map(|row| Output { id: row.id.clone(), name: row.name.read(cx).value().to_string() })
            .collect()
    }

    fn draft(&self, cx: &App) -> Draft {
        let outputs = self.draft_outputs(cx);
        Draft {
            dirty: outputs != self.initial,
            valid: outputs.iter().all(|output| !output.name.trim().is_empty()),
            locked: self.locked(cx),
            saving: self.saving,
            stays: false,
        }
    }

    fn locked(&self, cx: &App) -> bool {
        self.store.read(cx).show.as_ref().is_some_and(|show| show.mode() == Mode::Show)
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let output = Output {
            id: jq_backend::remote::clients::random_hex(4),
            name: t!("outputs.name_numbered", number = self.rows.len() + 1),
        };
        let row = Self::row(output, window, cx);
        self.rows.push(row);
        cx.notify();
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        if id != Output::MAIN {
            self.rows.retain(|row| row.id != id);
            cx.notify();
        }
    }

    fn cancel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Sends the draft; done, the dialog closes, refused, the refusal shows as a notice and the dialog stays.
    fn apply(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.draft(cx).can_apply() {
            return;
        }
        self.saving = true;
        let op = EditOp::SetOutputs { outputs: self.draft_outputs(cx) };
        let answer = self.store.read(cx).request(|reply| Request::Edit(Box::new(op), reply), cx);
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Some(Ok(_)) => cx.emit(DismissEvent),
                    Some(Err(e)) => this.store.update(cx, |store, cx| store.fail(&e, cx)),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn row_view(&self, i: usize, row: &Row, locked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let name = row.name.read(cx).value().to_string();
        let main = row.id == Output::MAIN;
        let id = row.id.clone();
        let remove = ghost(("output-remove", i), !locked && !main)
            .size(space(7.0))
            .flex_none()
            .rounded(crate::theme::radius::MD)
            .accessibility_label(t!("outputs.remove", name = name.as_str()))
            .on_click(cx.listener(move |this, _, _, cx| this.remove(&id, cx)))
            .child(div().flex().child(icon(Icon::X, px(19.2))));
        // The tooltip explains the disabled button, so it sits on a wrapper.
        let remove = div()
            .id(("output-remove-wrap", i))
            .flex()
            .flex_none()
            .when(main, |this| this.with_tip(Tip::new(t!("outputs.main_stays"))))
            .child(remove);
        div()
            .id(("output-row", i))
            .flex()
            .items_end()
            .gap(space(2.0))
            .child(
                field(
                    t!("outputs.name"),
                    text_input(&row.name, locked).aria_label(SharedString::from(t!("outputs.name"))),
                )
                .flex_1()
                .min_w_0(),
            )
            .child(remove)
            .test_support()
    }
}

impl DialogView for OutputsDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("outputs.title").into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        leave(self.draft(cx), &self.host, Self::apply, window, cx);
    }
}

impl Render for OutputsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft(cx);
        let locked = draft.locked;
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| self.row_view(i, row, locked, cx).into_any_element())
            .collect();
        let content = div()
            .flex()
            .flex_col()
            .gap(space(3.0))
            .p(space(4.0))
            .child(hint(t!("outputs.text")))
            .children(rows)
            .child(
                div().flex().child(
                    outline("output-add", !locked)
                        .accessibility_label(t!("outputs.add"))
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx)))
                        .child(outline_content().child(t!("outputs.add"))),
                ),
            );
        let body = dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx);
        dialog_box("outputs-dialog", DIALOG_WIDTH, window)
            .child(
                dialog_header(t!("outputs.title")).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(body)
            .child(edit_footer(draft, t!("outputs.invalid_tip"), Self::cancel, Self::apply, cx))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowHandle};
    use jq_backend::channel::Backend;

    use super::*;
    use crate::model::{ShowModel, View};

    fn main_output() -> Output {
        Output { id: Output::MAIN.into(), name: "Main".into() }
    }

    fn dialog(
        cx: &mut TestAppContext,
        outputs: Vec<Output>,
        show_mode: bool,
    ) -> (WindowHandle<OutputsDialog>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut view = View::default();
        view.show.outputs = outputs;
        view.settings.show_mode = show_mode;
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window =
            cx.add_window(|window, cx| OutputsDialog::new(store, WeakEntity::new_invalid(), window, cx));
        (window, rx)
    }

    fn edits(rx: &Receiver<Request>) -> Vec<EditOp> {
        rx.try_iter()
            .filter_map(|request| match request {
                Request::Edit(op, _) => Some(*op),
                _ => None,
            })
            .collect()
    }

    /// Adds, renames and removes outputs and applies it all as one edit; the main output can't be removed.
    #[gpui_kit::test]
    fn edits_the_outputs_and_applies_them_together(cx: &mut TestAppContext) {
        let foyer = Output { id: "foyer".into(), name: "Foyer".into() };
        let (window, rx) = dialog(cx, vec![main_output(), foyer], false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("output-remove", 0usize), cx);
            window.click("output-add", cx);
            window.render_frame(cx);
            assert!(window.try_find(("output-row", 0usize)).is_some());
            assert!(window.try_find(("output-row", 2usize)).is_some());
        })
        .unwrap();
        window
            .update(cx, |dialog, window, cx| {
                assert_eq!(
                    dialog.rows[2].name.read(cx).value().as_ref(),
                    t!("outputs.name_numbered", number = 3)
                );
                dialog.rows[0].name.update(cx, |name, cx| name.set_value("Hall", window, cx));
                assert!(dialog.draft(cx).dirty);
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("output-remove", 1usize), cx);
            window.render_frame(cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        let ops = edits(&rx);
        cx.run_until_parked();
        let [EditOp::SetOutputs { outputs }] = &ops[..] else {
            panic!("one edit: {ops:?}");
        };
        assert_eq!(outputs.len(), 2);
        assert_eq!(outputs[0], Output { id: Output::MAIN.into(), name: "Hall".into() });
        assert_eq!(outputs[1].name, t!("outputs.name_numbered", number = 3));
    }

    /// An output without a name can't be applied.
    #[gpui_kit::test]
    fn every_output_needs_a_name(cx: &mut TestAppContext) {
        let (window, rx) = dialog(cx, vec![main_output()], false);
        window
            .update(cx, |dialog, window, cx| {
                dialog.rows[0].name.update(cx, |name, cx| name.set_value(" ", window, cx));
                assert!(!dialog.draft(cx).valid);
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        assert!(edits(&rx).is_empty());
    }

    /// Show mode: nothing can be changed or applied.
    #[gpui_kit::test]
    fn show_mode_locks_it(cx: &mut TestAppContext) {
        let foyer = Output { id: "foyer".into(), name: "Foyer".into() };
        let (window, rx) = dialog(cx, vec![main_output(), foyer], true);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("output-add", cx);
            window.click(("output-remove", 1usize), cx);
            window.click("dialog-apply", cx);
            window.render_frame(cx);
            assert!(window.try_find(("output-row", 1usize)).is_some());
            assert!(window.try_find(("output-row", 2usize)).is_none());
        })
        .unwrap();
        assert!(edits(&rx).is_empty());
    }
}
