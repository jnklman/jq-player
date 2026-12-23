//! The show's busses ([`RowsDialog`], `EditOp::SetBusses`), called outputs here. A row per bus with its name; the main
//! bus stays (its remove button is disabled, with a tooltip saying so); "+ Output" adds "Output n". Every bus needs a
//! name and keeps its level; removing one still used by cues is refused by the backend (a notice) and the dialog stays.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window};
use jq_backend::session::EditOp;
use jq_show::{Bus, Show};

use super::rows::{DraftRow, Look, RowsDialog, follow_typing};
use crate::i18n::t;
use crate::widgets::{DIALOG_WIDTH, field, text_input};

pub type OutputsDialog = RowsDialog<OutputRow>;

/// A bus of the draft.
pub struct OutputRow {
    id: String,
    level_db: f64,
    name: Entity<InputState>,
    _subscription: Subscription,
}

impl DraftRow for OutputRow {
    type Item = Bus;

    fn look() -> Look {
        Look {
            dialog: "outputs-dialog",
            width: DIALOG_WIDTH,
            title: t!("outputs.title"),
            text: t!("outputs.text"),
            empty: None,
            row: "output-row",
            remove: "output-remove",
            add: "output-add",
            add_label: t!("outputs.add"),
            invalid_tip: t!("outputs.invalid_tip"),
        }
    }

    fn items(show: &Show) -> &[Bus] {
        &show.busses
    }

    fn edit(busses: Vec<Bus>) -> EditOp {
        EditOp::SetBusses { busses }
    }

    fn new(bus: Bus, window: &mut Window, cx: &mut Context<OutputsDialog>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(bus.name));
        let subscription = follow_typing(&name, cx);
        Self { id: bus.id, level_db: bus.level_db, name, _subscription: subscription }
    }

    fn added(rows: &[Self], _: &App) -> Bus {
        Bus::new(jq_backend::random::random_hex(4), t!("outputs.name_numbered", number = rows.len() + 1))
    }

    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &Entity<InputState> {
        &self.name
    }

    fn item(&self, cx: &App) -> Option<Bus> {
        let name = self.name.read(cx).value().to_string();
        Some(Bus { id: self.id.clone(), name, level_db: self.level_db })
    }

    fn is_valid(bus: &Bus) -> bool {
        !bus.name.trim().is_empty()
    }

    fn stays(&self) -> Option<String> {
        (self.id == Bus::MAIN).then(|| t!("outputs.main_stays"))
    }

    fn remove_label(name: &str) -> String {
        t!("outputs.remove", name = name)
    }

    fn fields(&self, _: usize, locked: bool, _: &mut Context<OutputsDialog>) -> Vec<AnyElement> {
        let name = text_input(&self.name, locked).aria_label(SharedString::from(t!("outputs.name")));
        vec![field(t!("outputs.name"), name).flex_1().min_w_0().into_any_element()]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WeakEntity, WindowHandle};
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;

    use super::*;
    use crate::model::{ShowModel, View};
    use crate::store::Store;

    fn main_bus() -> Bus {
        Bus { level_db: -3.0, ..Bus::new(Bus::MAIN, "Main") }
    }

    fn dialog(
        cx: &mut TestAppContext,
        busses: Vec<Bus>,
        show_mode: bool,
    ) -> (WindowHandle<OutputsDialog>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut view = View::default();
        view.show.busses = busses;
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

    /// Adds, renames and removes outputs and applies it all as one edit; the main bus can't be removed. A
    /// bus keeps its level, which is not shown.
    #[gpui_kit::test]
    fn edits_the_outputs_and_applies_them_together(cx: &mut TestAppContext) {
        let foyer = Bus::new("foyer", "Foyer");
        let (window, rx) = dialog(cx, vec![main_bus(), foyer], false);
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
        let [EditOp::SetBusses { busses }] = &ops[..] else {
            panic!("one edit: {ops:?}");
        };
        assert_eq!(busses.len(), 2);
        assert_eq!(busses[0], Bus { level_db: -3.0, ..Bus::new(Bus::MAIN, "Hall") });
        assert_eq!((busses[1].level_db, &busses[1].name), (0.0, &t!("outputs.name_numbered", number = 3)));
    }

    /// An output without a name can't be applied.
    #[gpui_kit::test]
    fn every_output_needs_a_name(cx: &mut TestAppContext) {
        let (window, rx) = dialog(cx, vec![main_bus()], false);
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
        let foyer = Bus::new("foyer", "Foyer");
        let (window, rx) = dialog(cx, vec![main_bus(), foyer], true);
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
