//! The show's inputs, which its live cues play ([`RowsDialog`], `EditOp::SetInputs`). A row per input with its name; its
//! order is that of the settings and of the inspector's select. "+ Input" adds "Input n", up to [`MAX_INPUTS`]. Every
//! input needs a name; removing one still used by cues is refused by the backend (a notice) and the dialog stays. A
//! button applies the changes and leads on to the settings, where the inputs get their sources.

use jq_backend::session::EditOp;
use jq_show::{Input, MAX_INPUTS, Show};

use super::DialogKind;
use super::named::{Named, NamedRow};
use super::rows::{Look, Onward, RowsDialog};
use super::settings::SettingsTab;
use crate::i18n::t;
use crate::widgets::DIALOG_WIDTH;

pub type InputsDialog = RowsDialog<NamedRow<Input>>;

impl Named for Input {
    const MAX: usize = MAX_INPUTS;

    fn look() -> Look {
        Look {
            dialog: "inputs-dialog",
            width: DIALOG_WIDTH,
            title: t!("inputs.title"),
            text: t!("inputs.text"),
            empty: Some(("inputs-none", t!("inputs.none"))),
            row: "input-row",
            remove: "input-remove",
            add: "input-add",
            add_label: t!("inputs.add"),
            invalid_tip: t!("inputs.invalid_tip"),
        }
    }

    fn items(show: &Show) -> &[Input] {
        &show.inputs
    }

    fn edit(inputs: Vec<Input>) -> EditOp {
        EditOp::SetInputs { inputs }
    }

    fn numbered(number: usize) -> Input {
        Input::new(jq_backend::random::random_hex(4), t!("inputs.name_numbered", number = number))
    }

    fn id(&self) -> &str {
        &self.id
    }

    fn name(&mut self) -> &mut String {
        &mut self.name
    }

    fn full() -> String {
        t!("inputs.full", max = MAX_INPUTS)
    }

    fn onward() -> Onward {
        Onward {
            id: "input-routing",
            label: t!("inputs.routing"),
            tip: t!("inputs.routing_tip"),
            to: DialogKind::Settings(Some(SettingsTab::Inputs)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext, WeakEntity, WindowHandle};
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;
    use jq_backend::error::{AppError, Error};

    use super::*;
    use crate::dialogs::rows::DraftRow;
    use crate::model::{ShowModel, View};
    use crate::store::{Store, StoreEvent};

    fn dialog(
        cx: &mut TestAppContext,
        inputs: &[(&str, &str)],
        show_mode: bool,
    ) -> (WindowHandle<InputsDialog>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut view = View::default();
        view.show.inputs = inputs.iter().map(|(id, name)| Input::new(*id, *name)).collect();
        view.settings.show_mode = show_mode;
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window =
            cx.add_window(|window, cx| InputsDialog::new(store, WeakEntity::new_invalid(), window, cx));
        (window, rx)
    }

    /// The inputs sent, each edit answered with `answer`.
    fn sent(rx: &Receiver<Request>, answer: Option<Result<u64, Error>>) -> Vec<Vec<Input>> {
        rx.try_iter()
            .filter_map(|request| match request {
                Request::Edit(op, reply) => {
                    let EditOp::SetInputs { inputs } = *op else { panic!("another edit") };
                    if let Some(answer) = answer.clone() {
                        let _ = reply.send(answer);
                    }
                    Some(inputs)
                }
                _ => None,
            })
            .collect()
    }

    fn click(
        window: WindowHandle<InputsDialog>,
        id: impl Into<gpui_kit::ElementId>,
        cx: &mut TestAppContext,
    ) {
        let id = id.into();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
            window.render_frame(cx);
        })
        .unwrap();
    }

    fn found(
        window: WindowHandle<InputsDialog>,
        id: impl Into<gpui_kit::ElementId>,
        cx: &mut TestAppContext,
    ) -> bool {
        let id = id.into();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    }

    fn rename(window: WindowHandle<InputsDialog>, row: usize, name: &'static str, cx: &mut TestAppContext) {
        window
            .update(cx, |dialog, window, cx| {
                dialog.rows[row].name.update(cx, |field, cx| field.set_value(name, window, cx));
            })
            .unwrap();
    }

    /// Adds, renames, moves and removes inputs and applies it all as one edit.
    #[gpui_kit::test]
    fn the_list_is_applied_as_one_edit(cx: &mut TestAppContext) {
        let (window, rx) = dialog(cx, &[("mic", "Lectern"), ("line", "Projector")], false);
        click(window, ("row-down", 0usize), cx);
        click(window, ("input-remove", 1usize), cx);
        click(window, "input-add", cx);
        rename(window, 0, "Screen", cx);
        let new = window
            .update(cx, |dialog, _, cx| {
                assert!(dialog.draft(cx).dirty);
                dialog.rows[1].id().to_owned()
            })
            .unwrap();
        click(window, "dialog-apply", cx);
        let inputs = sent(&rx, None);
        cx.run_until_parked();
        let numbered = Input::new(new, t!("inputs.name_numbered", number = 2));
        assert_eq!(inputs, [vec![Input::new("line", "Screen"), numbered]]);
    }

    /// An input a cue uses: the backend refuses the edit, and the dialog stays with its draft.
    #[gpui_kit::test]
    fn an_input_in_use_is_not_removed(cx: &mut TestAppContext) {
        let (window, rx) = dialog(cx, &[("mic", "Lectern")], false);
        let closed = Rc::new(RefCell::new(false));
        let view = window.update(cx, |_, _, cx| cx.entity()).unwrap();
        let _subscription = cx.update(|cx| {
            let closed = closed.clone();
            cx.subscribe(&view, move |_, _: &gpui_kit::DismissEvent, _| *closed.borrow_mut() = true)
        });
        click(window, ("input-remove", 0usize), cx);
        click(window, "dialog-apply", cx);
        assert_eq!(sent(&rx, Some(Err(Error::from(AppError::NoShow)))), [vec![]]);
        cx.run_until_parked();
        assert!(!*closed.borrow());
        window
            .update(cx, |dialog, _, cx| {
                assert!(dialog.rows.is_empty() && dialog.draft(cx).can_apply());
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn every_input_needs_a_name(cx: &mut TestAppContext) {
        let (window, rx) = dialog(cx, &[("mic", "Lectern")], false);
        rename(window, 0, " ", cx);
        window.update(cx, |dialog, _, cx| assert!(!dialog.draft(cx).valid)).unwrap();
        click(window, "dialog-apply", cx);
        assert!(sent(&rx, None).is_empty());
    }

    /// Show mode: nothing can be changed or applied.
    #[gpui_kit::test]
    fn show_mode_locks_it(cx: &mut TestAppContext) {
        let (window, rx) = dialog(cx, &[("mic", "Lectern"), ("line", "Projector")], true);
        click(window, "input-add", cx);
        for id in ["input-remove", "row-down"] {
            click(window, (id, 0usize), cx);
        }
        click(window, "dialog-apply", cx);
        assert!(sent(&rx, None).is_empty());
        window
            .update(cx, |dialog, _, _| {
                let ids: Vec<_> = dialog.rows.iter().map(|row| row.id()).collect();
                assert_eq!(ids, ["mic", "line"]);
            })
            .unwrap();
    }

    /// The first input is added to the empty dialog; at the most a show can have, no more.
    #[gpui_kit::test]
    fn adds_up_to_the_most_a_show_can_have(cx: &mut TestAppContext) {
        let (window, _rx) = dialog(cx, &[], false);
        assert!(found(window, "inputs-none", cx));
        click(window, "input-add", cx);
        assert!(found(window, ("input-row", 0usize), cx) && !found(window, "inputs-none", cx));
        window
            .update(cx, |dialog, window, cx| {
                for _ in 0..MAX_INPUTS {
                    dialog.add(window, cx);
                }
                assert_eq!(dialog.rows.len(), MAX_INPUTS);
                assert!(NamedRow::full(&dialog.rows).unwrap().contains(&MAX_INPUTS.to_string()));
            })
            .unwrap();
    }

    /// The button to the sources applies the changes first, and the settings wait for the show to have them.
    #[gpui_kit::test]
    fn leads_on_to_the_sources(cx: &mut TestAppContext) {
        let (window, rx) = dialog(cx, &[("mic", "Lectern")], false);
        let store = window.update(cx, |dialog, _, _| dialog.store.clone()).unwrap();
        let opened = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|cx| {
            let opened = opened.clone();
            cx.subscribe(&store, move |_, event: &StoreEvent, _| {
                if let StoreEvent::OpenDialog(kind) = event {
                    opened.borrow_mut().push(*kind);
                }
            })
        });
        let routing = DialogKind::Settings(Some(SettingsTab::Inputs));
        click(window, "input-routing", cx);
        cx.run_until_parked();
        assert_eq!((opened.take(), sent(&rx, None).len()), (vec![routing], 0), "nothing to apply");
        click(window, "input-add", cx);
        click(window, "input-routing", cx);
        assert_eq!(sent(&rx, Some(Ok(1))).len(), 1);
        cx.run_until_parked();
        assert_eq!(opened.take(), []);
        store.update(cx, |store, cx| {
            let mut show = ShowModel::new(store.show.as_ref().unwrap().view.clone());
            show.revision = 1;
            store.set_show(Some(show), cx);
        });
        assert_eq!(opened.take(), [routing]);
    }

    #[gpui_kit::test]
    fn the_dialog_follows_the_language(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let (tx, _) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(View::default()))));
        crate::i18n::testing::follows_the_language(cx, |window, cx| {
            InputsDialog::new(store.clone(), WeakEntity::new_invalid(), window, cx)
        });
    }
}
