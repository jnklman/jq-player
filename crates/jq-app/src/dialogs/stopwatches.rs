//! The show's stopwatches ([`RowsDialog`], `set_stopwatches`). A row per stopwatch: its name, whether it counts up or
//! down, and a countdown's start (typed as minutes, `m:ss` or `h:mm:ss`; anything unreadable, 0 or longer than 100 h
//! puts the old one back); "+ Stopwatch" adds one named "Show", "Break", "Act" or "Stopwatch n". Every stopwatch needs a
//! name.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window, div};
use jq_backend::session::EditOp;
use jq_show::{Show, Stopwatch};

use super::rows::{DraftRow, Look, RowsDialog, follow_typing};
use crate::format::watch_time;
use crate::i18n::t;
use crate::stopwatches::{DEFAULT_COUNTDOWN, new_name, typed_countdown};
use crate::theme::{StyleExt, space};
use crate::widgets::{Choice, DIALOG_WIDTH, field, select, text_input, time_only};

/// Whether a stopwatch counts up or down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Up,
    Down,
}

pub type StopwatchesDialog = RowsDialog<WatchRow>;

/// A stopwatch of the draft.
pub struct WatchRow {
    id: String,
    name: Entity<InputState>,
    countdown: Option<f64>,
    /// A countdown's start as typed.
    from: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

impl WatchRow {
    /// A countdown's start as its field has it: what was typed, where that is readable and not the old one as shown.
    fn countdown(&self, cx: &App) -> Option<f64> {
        let old = self.countdown?;
        let typed = self.from.read(cx).value();
        if typed.as_ref() == watch_time(old) { Some(old) } else { typed_countdown(&typed).or(Some(old)) }
    }
}

impl StopwatchesDialog {
    fn set_kind(&mut self, id: &str, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.iter_mut().find(|row| row.id == id) else {
            return;
        };
        match kind {
            Kind::Up => row.countdown = None,
            Kind::Down => {
                let secs = *row.countdown.get_or_insert(DEFAULT_COUNTDOWN);
                row.from.update(cx, |from, cx| from.set_value(watch_time(secs), window, cx));
            }
        }
        cx.notify();
    }

    /// Sets a countdown's start as typed, or puts the old one back.
    fn set_countdown(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.iter_mut().find(|row| row.id == id) else {
            return;
        };
        let Some(secs) = row.countdown(cx) else {
            return;
        };
        row.countdown = Some(secs);
        let shown = watch_time(secs);
        if row.from.read(cx).value().as_ref() != shown {
            row.from.update(cx, |from, cx| from.set_value(shown, window, cx));
        }
        cx.notify();
    }
}

impl DraftRow for WatchRow {
    type Item = Stopwatch;

    fn look() -> Look {
        Look {
            dialog: "stopwatches-dialog",
            width: DIALOG_WIDTH,
            title: t!("stopwatches.title"),
            text: t!("stopwatches.text"),
            empty: Some(("watches-empty", t!("stopwatches.empty"))),
            row: "watch-row",
            remove: "watch-remove",
            add: "watch-add",
            add_label: t!("stopwatches.add"),
            invalid_tip: t!("stopwatches.invalid_tip"),
        }
    }

    fn items(show: &Show) -> &[Stopwatch] {
        &show.stopwatches
    }

    fn edit(stopwatches: Vec<Stopwatch>) -> EditOp {
        EditOp::SetStopwatches { stopwatches }
    }

    fn new(watch: Stopwatch, window: &mut Window, cx: &mut Context<StopwatchesDialog>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(watch.name));
        let shown = watch_time(watch.countdown.unwrap_or(DEFAULT_COUNTDOWN));
        let from = cx.new(|cx| time_only(InputState::new(window, cx).default_value(shown)));
        let id = watch.id.clone();
        let subscriptions = [
            follow_typing(&name, cx),
            cx.subscribe_in(&from, window, move |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::Blur | InputEvent::PressEnter { .. } => this.set_countdown(&id, window, cx),
                _ => {}
            }),
        ];
        Self { id: watch.id, name, countdown: watch.countdown, from, _subscriptions: subscriptions }
    }

    fn added(rows: &[Self], cx: &App) -> Stopwatch {
        let names: Vec<_> = rows.iter().map(|row| row.name.read(cx).value()).collect();
        let taken: Vec<&str> = names.iter().map(|name| name.as_ref()).collect();
        Stopwatch { id: jq_backend::random::random_hex(4), name: new_name(&taken), countdown: None }
    }

    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &Entity<InputState> {
        &self.name
    }

    fn item(&self, cx: &App) -> Option<Stopwatch> {
        Some(Stopwatch {
            id: self.id.clone(),
            name: self.name.read(cx).value().to_string(),
            countdown: self.countdown(cx),
        })
    }

    fn is_valid(watch: &Stopwatch) -> bool {
        !watch.name.trim().is_empty()
    }

    fn remove_label(name: &str) -> String {
        t!("devices.remove", name = name)
    }

    fn fields(&self, i: usize, locked: bool, cx: &mut Context<StopwatchesDialog>) -> Vec<AnyElement> {
        let name = self.name.read(cx).value().to_string();
        let kind = if self.countdown.is_some() { Kind::Down } else { Kind::Up };
        let choices = vec![
            Choice::new(Kind::Up, t!("stopwatches.kind_up")),
            Choice::new(Kind::Down, t!("stopwatches.kind_down")),
        ];
        let this = cx.entity().downgrade();
        let id = self.id.clone();
        let kind_select = select(
            ("watch-kind", i),
            choices,
            &kind,
            locked,
            t!("stopwatches.kind_of", name = name.as_str()),
            move |kind, window, cx| {
                let _ = this.update(cx, |this, cx| this.set_kind(&id, kind, window, cx));
            },
        );
        let from = self.countdown.is_some().then(|| {
            field(
                t!("stopwatches.from"),
                text_input(&self.from, locked)
                    .mono()
                    .aria_label(SharedString::from(t!("stopwatches.countdown_from", name = name.as_str()))),
            )
        });
        let name_input = text_input(&self.name, locked).aria_label(SharedString::from(t!("devices.name")));
        vec![
            field(t!("devices.name"), name_input).flex_1().min_w_0().into_any_element(),
            field(t!("stopwatches.kind"), kind_select).w(space(32.0)).flex_none().into_any_element(),
            div().w(space(24.0)).flex_none().children(from).into_any_element(),
        ]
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

    fn dialog(
        cx: &mut TestAppContext,
        stopwatches: Vec<Stopwatch>,
        show_mode: bool,
    ) -> (WindowHandle<StopwatchesDialog>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut view = View::default();
        view.show.stopwatches = stopwatches;
        view.settings.show_mode = show_mode;
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window =
            cx.add_window(|window, cx| StopwatchesDialog::new(store, WeakEntity::new_invalid(), window, cx));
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

    /// Adds, renames, turns into a countdown (an unreadable start puts the old one back), back into a stopwatch,
    /// removes, and applies it all as one edit.
    #[gpui_kit::test]
    fn edits_the_stopwatches_and_applies_them_together(cx: &mut TestAppContext) {
        let show = Stopwatch { id: "sw".into(), name: "Show".into(), countdown: None };
        let (window, rx) = dialog(cx, vec![show], false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("watches-empty").is_none());
            window.click("watch-add", cx);
            window.render_frame(cx);
            assert!(window.try_find(("watch-row", 1usize)).is_some());
        })
        .unwrap();
        window
            .update(cx, |dialog, window, cx| {
                assert_eq!(dialog.rows[1].name.read(cx).value().as_ref(), t!("stopwatches.name_break"));
                assert!(dialog.draft(cx).dirty);
                let id = dialog.rows[0].id.clone();
                dialog.rows[0].name.update(cx, |name, cx| name.set_value("Act 1", window, cx));
                dialog.set_kind(&id, Kind::Down, window, cx);
                assert_eq!(dialog.rows[0].from.read(cx).value().as_ref(), "15:00");
                dialog.rows[0].from.update(cx, |from, cx| from.set_value("2:30", window, cx));
                dialog.set_countdown(&id, window, cx);
                dialog.rows[0].from.update(cx, |from, cx| from.set_value("2:", window, cx));
                dialog.set_countdown(&id, window, cx);
                assert_eq!(dialog.rows[0].countdown, Some(150.0));
                assert_eq!(dialog.rows[0].from.read(cx).value().as_ref(), "2:30");
                dialog.set_kind(&id, Kind::Up, window, cx);
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("watch-remove", 1usize), cx);
            window.render_frame(cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        let ops = edits(&rx);
        cx.run_until_parked();
        let [EditOp::SetStopwatches { stopwatches }] = &ops[..] else {
            panic!("one edit: {ops:?}");
        };
        assert_eq!(stopwatches, &[Stopwatch { id: "sw".into(), name: "Act 1".into(), countdown: None }]);
    }

    /// A stopwatch without a name can't be applied; an empty list says so.
    #[gpui_kit::test]
    fn every_stopwatch_needs_a_name(cx: &mut TestAppContext) {
        let (window, rx) = dialog(cx, Vec::new(), false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("watches-empty").is_some());
            window.click("watch-add", cx);
        })
        .unwrap();
        window
            .update(cx, |dialog, window, cx| {
                dialog.rows[0].name.update(cx, |name, cx| name.set_value("  ", window, cx));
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
        let show = Stopwatch { id: "sw".into(), name: "Show".into(), countdown: None };
        let (window, rx) = dialog(cx, vec![show], true);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("watch-add", cx);
            window.click(("watch-remove", 0usize), cx);
            window.click("dialog-apply", cx);
            window.render_frame(cx);
            assert!(window.try_find(("watch-row", 0usize)).is_some());
            assert!(window.try_find(("watch-row", 1usize)).is_none());
        })
        .unwrap();
        assert!(edits(&rx).is_empty());
    }

    /// A countdown's start still being typed is applied with the rest.
    #[gpui_kit::test]
    fn applies_a_start_still_being_typed(cx: &mut TestAppContext) {
        let show = Stopwatch { id: "sw".into(), name: "Show".into(), countdown: Some(900.0) };
        let (window, rx) = dialog(cx, vec![show], false);
        let field = t!("stopwatches.countdown_from", name = "Show");
        crate::dialogs::test_support::type_into_field(window, &field, "2:30", cx);
        cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
        let ops = edits(&rx);
        cx.run_until_parked();
        assert!(
            matches!(&ops[..], [EditOp::SetStopwatches { stopwatches }] if stopwatches[0].countdown == Some(150.0)),
            "{ops:?}"
        );
    }
}
