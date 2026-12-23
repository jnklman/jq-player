//! The show's busses ([`RowsDialog`], `EditOp::SetBusses`). A row per bus with its name; its order is that of the mixer
//! and of the settings' matrix. The main bus can be moved but stays (its remove button is disabled, with a tooltip
//! saying so); "+ Bus" adds "Bus n", up to [`MAX_BUSSES`]. Every bus needs a name and keeps its level, which is not shown;
//! removing one still used by cues is refused by the backend (a notice) and the dialog stays. A button applies the
//! changes and leads on to the settings, where the busses get their channels.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window};
use jq_backend::session::EditOp;
use jq_show::{Bus, MAX_BUSSES, Show};

use super::DialogKind;
use super::rows::{DraftRow, Look, Onward, RowsDialog, follow_typing};
use super::settings::SettingsTab;
use crate::i18n::t;
use crate::widgets::{DIALOG_WIDTH, field, text_input};

pub type BussesDialog = RowsDialog<BusRow>;

/// A bus of the draft.
pub struct BusRow {
    id: String,
    level_db: f64,
    name: Entity<InputState>,
    _subscription: Subscription,
}

impl DraftRow for BusRow {
    type Item = Bus;

    fn look() -> Look {
        Look {
            dialog: "busses-dialog",
            width: DIALOG_WIDTH,
            title: t!("busses.title"),
            text: t!("busses.text"),
            empty: None,
            row: "bus-row",
            remove: "bus-remove",
            add: "bus-add",
            add_label: t!("busses.add"),
            invalid_tip: t!("busses.invalid_tip"),
        }
    }

    fn items(show: &Show) -> &[Bus] {
        &show.busses
    }

    fn edit(busses: Vec<Bus>) -> EditOp {
        EditOp::SetBusses { busses }
    }

    fn new(bus: Bus, window: &mut Window, cx: &mut Context<BussesDialog>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(bus.name));
        let subscription = follow_typing(&name, cx);
        Self { id: bus.id, level_db: bus.level_db, name, _subscription: subscription }
    }

    fn added(rows: &[Self], _: &App) -> Bus {
        Bus::new(jq_backend::random::random_hex(4), t!("busses.name_numbered", number = rows.len() + 1))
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
        (self.id == Bus::MAIN).then(|| t!("busses.main_stays"))
    }

    fn full(rows: &[Self]) -> Option<String> {
        (rows.len() >= MAX_BUSSES).then(|| t!("busses.full", max = MAX_BUSSES))
    }

    fn move_label(name: &str, up: bool) -> Option<String> {
        Some(if up { t!("busses.move_up", name = name) } else { t!("busses.move_down", name = name) })
    }

    fn onward() -> Option<Onward> {
        Some(Onward {
            id: "bus-routing",
            label: t!("busses.routing"),
            tip: t!("busses.routing_tip"),
            to: DialogKind::Settings(Some(SettingsTab::Routing)),
        })
    }

    fn remove_label(name: &str) -> String {
        t!("busses.remove", name = name)
    }

    fn fields(&self, _: usize, locked: bool, _: &mut Context<BussesDialog>) -> Vec<AnyElement> {
        let name = text_input(&self.name, locked).aria_label(SharedString::from(t!("busses.name")));
        vec![field(t!("busses.name"), name).flex_1().min_w_0().into_any_element()]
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
    use crate::store::{Store, StoreEvent};

    fn main_bus() -> Bus {
        Bus { level_db: -3.0, ..Bus::new(Bus::MAIN, "Main") }
    }

    fn dialog(
        cx: &mut TestAppContext,
        busses: Vec<Bus>,
        show_mode: bool,
    ) -> (WindowHandle<BussesDialog>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut view = View::default();
        view.show.busses = busses;
        view.settings.show_mode = show_mode;
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window =
            cx.add_window(|window, cx| BussesDialog::new(store, WeakEntity::new_invalid(), window, cx));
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

    /// Adds, renames and removes busses and applies it all as one edit; the main bus can't be removed. A
    /// bus keeps its level, which is not shown.
    #[gpui_kit::test]
    fn edits_the_busses_and_applies_them_together(cx: &mut TestAppContext) {
        let foyer = Bus::new("foyer", "Foyer");
        let (window, rx) = dialog(cx, vec![main_bus(), foyer], false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("bus-remove", 0usize), cx);
            window.click("bus-add", cx);
            window.render_frame(cx);
            assert!(window.try_find(("bus-row", 0usize)).is_some());
            assert!(window.try_find(("bus-row", 2usize)).is_some());
        })
        .unwrap();
        window
            .update(cx, |dialog, window, cx| {
                assert_eq!(
                    dialog.rows[2].name.read(cx).value().as_ref(),
                    t!("busses.name_numbered", number = 3)
                );
                dialog.rows[0].name.update(cx, |name, cx| name.set_value("Hall", window, cx));
                assert!(dialog.draft(cx).dirty);
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("bus-remove", 1usize), cx);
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
        assert_eq!((busses[1].level_db, &busses[1].name), (0.0, &t!("busses.name_numbered", number = 3)));
    }

    /// A bus without a name can't be applied.
    #[gpui_kit::test]
    fn every_bus_needs_a_name(cx: &mut TestAppContext) {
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
            window.click("bus-add", cx);
            window.click(("bus-remove", 1usize), cx);
            window.click("dialog-apply", cx);
            window.render_frame(cx);
            assert!(window.try_find(("bus-row", 1usize)).is_some());
            assert!(window.try_find(("bus-row", 2usize)).is_none());
        })
        .unwrap();
        assert!(edits(&rx).is_empty());
    }

    fn names(window: WindowHandle<BussesDialog>, cx: &mut TestAppContext) -> Vec<String> {
        window
            .update(cx, |dialog, _, cx| {
                dialog.rows.iter().map(|row| row.name.read(cx).value().to_string()).collect()
            })
            .unwrap()
    }

    /// Busses are moved with their level, the main one too; the focus goes along, and at the end to the button back.
    #[gpui_kit::test]
    fn puts_the_busses_in_another_order(cx: &mut TestAppContext) {
        let busses = vec![main_bus(), Bus::new("a", "A"), Bus::new("b", "B")];
        let (window, rx) = dialog(cx, busses, false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            // Nothing above the first, nothing below the last.
            window.click(("row-up", 0usize), cx);
            window.click(("row-down", 2usize), cx);
        })
        .unwrap();
        assert_eq!(names(window, cx), ["Main", "A", "B"]);
        for order in [["A", "Main", "B"], ["A", "B", "Main"]] {
            window
                .update(cx, |dialog, window, cx| {
                    window.focus(&dialog.moves["main"][1], cx);
                    dialog.shift("main", false, window, cx);
                })
                .unwrap();
            assert_eq!(names(window, cx), order);
        }
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        window
            .update(cx, |dialog, window, _| {
                assert!(dialog.moves["main"][0].is_focused(window), "the way back")
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.click(("row-up", 1usize), cx);
            window.render_frame(cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        let ops = edits(&rx);
        let [EditOp::SetBusses { busses }] = &ops[..] else {
            panic!("one edit: {ops:?}");
        };
        let order: Vec<_> = busses.iter().map(|bus| (bus.id.as_str(), bus.level_db)).collect();
        assert_eq!(order, [("b", 0.0), ("a", 0.0), ("main", -3.0)]);
    }

    /// At the most a show can have, "+ Bus" is disabled, until one is removed.
    #[gpui_kit::test]
    fn no_more_busses_than_a_show_can_have(cx: &mut TestAppContext) {
        let others = (1..MAX_BUSSES).map(|i| Bus::new(format!("bus-{i}"), format!("Bus {i}")));
        let (window, _rx) = dialog(cx, std::iter::once(main_bus()).chain(others).collect(), false);
        window
            .update(cx, |dialog, window, cx| {
                assert!(BusRow::full(&dialog.rows).unwrap().contains(&MAX_BUSSES.to_string()));
                dialog.add(window, cx);
                assert_eq!(dialog.rows.len(), MAX_BUSSES);
                dialog.remove("bus-5", cx);
                dialog.add(window, cx);
                assert_eq!(dialog.rows.len(), MAX_BUSSES);
                // The button is below the rows.
                dialog.rows.truncate(2);
                assert!(BusRow::full(&dialog.rows).is_none());
            })
            .unwrap();
    }

    /// The button to the channels closes the dialog and opens the settings there. Changes are applied first; the settings
    /// wait for the show to have them, and nothing happens while a bus has no name or when the edit is refused.
    #[gpui_kit::test]
    fn leads_on_to_the_channels(cx: &mut TestAppContext) {
        use std::cell::RefCell;
        use std::rc::Rc;

        use jq_backend::error::{AppError, Error};

        #[derive(Debug, PartialEq)]
        enum Seen {
            Closed,
            Opened,
        }

        let (window, rx) = dialog(cx, vec![main_bus()], false);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let (store, view) = window.update(cx, |dialog, _, cx| (dialog.store.clone(), cx.entity())).unwrap();
        let (opened, closed) = (seen.clone(), seen.clone());
        let _subscriptions = cx.update(|cx| {
            (
                cx.subscribe(&store, move |_, event: &StoreEvent, _| {
                    if let StoreEvent::OpenDialog(kind) = event {
                        assert_eq!(*kind, DialogKind::Settings(Some(SettingsTab::Routing)));
                        opened.borrow_mut().push(Seen::Opened);
                    }
                }),
                cx.subscribe(&view, move |_, _: &gpui_kit::DismissEvent, _| {
                    closed.borrow_mut().push(Seen::Closed);
                }),
            )
        });
        // Clicks the button and answers the edit it sends, if any: the busses sent.
        let go_on = |cx: &mut TestAppContext, answer: Result<u64, Error>| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click("bus-routing", cx);
            })
            .unwrap();
            let sent = rx.try_iter().find_map(|request| match request {
                Request::Edit(op, reply) => {
                    let EditOp::SetBusses { busses } = *op else { panic!("another edit") };
                    let _ = reply.send(answer.clone());
                    Some(busses.len())
                }
                _ => None,
            });
            cx.run_until_parked();
            sent
        };
        let name = |cx: &mut TestAppContext, name: &'static str| {
            window
                .update(cx, |dialog, window, cx| {
                    dialog.rows[1].name.update(cx, |field, cx| field.set_value(name, window, cx));
                })
                .unwrap();
        };
        // Nothing changed.
        assert_eq!(go_on(cx, Ok(0)), None);
        assert_eq!(seen.take(), [Seen::Closed, Seen::Opened]);
        // No name.
        window.update(cx, |dialog, window, cx| dialog.add(window, cx)).unwrap();
        name(cx, " ");
        assert_eq!(go_on(cx, Ok(0)), None);
        assert_eq!(seen.take(), []);
        // Refused.
        name(cx, "Foyer");
        assert_eq!(go_on(cx, Err(Error::from(AppError::NoShow))), Some(2));
        assert_eq!(seen.take(), []);
        // Applied, but the show with it is still on its way.
        assert_eq!(go_on(cx, Ok(1)), Some(2));
        assert_eq!(seen.take(), [Seen::Closed]);
        store.update(cx, |store, cx| {
            let mut show = ShowModel::new(store.show.as_ref().unwrap().view.clone());
            show.revision = 1;
            store.set_show(Some(show), cx);
        });
        assert_eq!(seen.take(), [Seen::Opened]);
    }
}
