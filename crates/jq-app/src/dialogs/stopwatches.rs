//! The show's stopwatches: edited as a whole in a draft and applied as one undo step (`set_stopwatches`). A row per
//! stopwatch: its name, whether it counts up or down, a countdown's start (typed as minutes, `m:ss` or `h:mm:ss`;
//! anything unreadable, 0 or longer than 100 h puts the old one back) and its remove button; "+ Stopwatch" adds one
//! named "Show", "Break", "Act" or "Stopwatch n". Every stopwatch needs a name. In show mode everything is disabled.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Render, ScrollHandle, SharedString,
    Subscription, TestSupportExt, WeakEntity, Window, div, px,
};
use jq_backend::session::EditOp;
use jq_show::Stopwatch;

use super::edit::{Draft, edit_footer, leave, send_edit};
use crate::assets::Icon;
use crate::format::watch_time;
use crate::i18n::t;
use crate::layout::Mode;
use crate::stopwatches::{DEFAULT_COUNTDOWN, new_name, typed_countdown};
use crate::store::Store;
use crate::theme::{StyleExt, space};
use crate::widgets::{
    Choice, DIALOG_WIDTH, DialogHost, DialogView, HoverBar, close_button, dialog_body, dialog_box,
    dialog_header, field, ghost, hint, icon, outline, outline_content, select, text_input, time_only,
};

/// Whether a stopwatch counts up or down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Up,
    Down,
}

/// A stopwatch of the draft.
struct Row {
    id: String,
    name: Entity<InputState>,
    countdown: Option<f64>,
    /// A countdown's start as typed.
    from: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

pub struct StopwatchesDialog {
    store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    /// The stopwatches it was opened with.
    initial: Vec<Stopwatch>,
    rows: Vec<Row>,
    close: FocusHandle,
    saving: bool,
    scroll: ScrollHandle,
    bar: HoverBar,
    _observe: Subscription,
}

impl EventEmitter<DismissEvent> for StopwatchesDialog {}

impl StopwatchesDialog {
    pub fn new(
        store: Entity<Store>,
        host: WeakEntity<DialogHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial =
            store.read(cx).show.as_ref().map(|show| show.view.show.stopwatches.clone()).unwrap_or_default();
        let rows = initial.iter().map(|watch| Self::row(watch.clone(), window, cx)).collect();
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

    fn row(watch: Stopwatch, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(watch.name));
        let shown = watch_time(watch.countdown.unwrap_or(DEFAULT_COUNTDOWN));
        let from = cx.new(|cx| time_only(InputState::new(window, cx).default_value(shown)));
        let id = watch.id.clone();
        let subscriptions = [
            cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&from, window, move |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::Blur | InputEvent::PressEnter { .. } => this.set_countdown(&id, window, cx),
                _ => {}
            }),
        ];
        Row { id: watch.id, name, countdown: watch.countdown, from, _subscriptions: subscriptions }
    }

    /// A countdown's start as its field has it: what was typed, where that is readable and not the old one as shown.
    fn countdown(row: &Row, cx: &App) -> Option<f64> {
        let old = row.countdown?;
        let typed = row.from.read(cx).value();
        if typed.as_ref() == watch_time(old) { Some(old) } else { typed_countdown(&typed).or(Some(old)) }
    }

    /// The draft as the show keeps it.
    fn draft_watches(&self, cx: &App) -> Vec<Stopwatch> {
        self.rows
            .iter()
            .map(|row| Stopwatch {
                id: row.id.clone(),
                name: row.name.read(cx).value().to_string(),
                countdown: Self::countdown(row, cx),
            })
            .collect()
    }

    fn draft(&self, cx: &App) -> Draft {
        let watches = self.draft_watches(cx);
        Draft {
            dirty: watches != self.initial,
            valid: watches.iter().all(|watch| !watch.name.trim().is_empty()),
            locked: self.locked(cx),
            saving: self.saving,
            stays: false,
        }
    }

    fn locked(&self, cx: &App) -> bool {
        self.store.read(cx).show.as_ref().is_some_and(|show| show.mode() == Mode::Show)
    }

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
        let Some(secs) = Self::countdown(row, cx) else {
            return;
        };
        row.countdown = Some(secs);
        let shown = watch_time(secs);
        if row.from.read(cx).value().as_ref() != shown {
            row.from.update(cx, |from, cx| from.set_value(shown, window, cx));
        }
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let watches = self.draft_watches(cx);
        let taken: Vec<&str> = watches.iter().map(|watch| watch.name.as_str()).collect();
        let watch = Stopwatch {
            id: jq_backend::remote::clients::random_hex(4),
            name: new_name(&taken),
            countdown: None,
        };
        let row = Self::row(watch, window, cx);
        self.rows.push(row);
        cx.notify();
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        self.rows.retain(|row| row.id != id);
        cx.notify();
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
        let op = EditOp::SetStopwatches { stopwatches: self.draft_watches(cx) };
        send_edit(&self.store, op, |this: &mut Self| this.saving = false, cx);
    }

    fn row_view(&self, i: usize, row: &Row, locked: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let name = row.name.read(cx).value().to_string();
        let kind = if row.countdown.is_some() { Kind::Down } else { Kind::Up };
        let choices = vec![
            Choice::new(Kind::Up, t!("stopwatches.kind_up")),
            Choice::new(Kind::Down, t!("stopwatches.kind_down")),
        ];
        let this = cx.entity().downgrade();
        let id = row.id.clone();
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
        let from = row.countdown.is_some().then(|| {
            field(
                t!("stopwatches.from"),
                text_input(&row.from, locked)
                    .mono()
                    .aria_label(SharedString::from(t!("stopwatches.countdown_from", name = name.as_str()))),
            )
        });
        let id = row.id.clone();
        div()
            .id(("watch-row", i))
            .flex()
            .items_end()
            .gap(space(2.0))
            .child(
                field(
                    t!("devices.name"),
                    text_input(&row.name, locked).aria_label(SharedString::from(t!("devices.name"))),
                )
                .flex_1()
                .min_w_0(),
            )
            .child(field(t!("stopwatches.kind"), kind_select).w(space(32.0)).flex_none())
            .child(div().w(space(24.0)).flex_none().children(from))
            .child(
                ghost(("watch-remove", i), !locked)
                    .size(space(7.0))
                    .flex_none()
                    .rounded(crate::theme::radius::MD)
                    .accessibility_label(t!("devices.remove", name = name.as_str()))
                    .on_click(cx.listener(move |this, _, _, cx| this.remove(&id, cx)))
                    .child(div().flex().child(icon(Icon::X, px(19.2)))),
            )
            .test_support()
    }
}

impl DialogView for StopwatchesDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("stopwatches.title").into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        leave(Self::draft, &self.host, Self::apply, window, cx);
    }
}

impl Render for StopwatchesDialog {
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
            .child(hint(t!("stopwatches.text")))
            .when(rows.is_empty(), |this| {
                this.child(hint(t!("stopwatches.empty")).id("watches-empty").test_support())
            })
            .children(rows)
            .child(
                div().flex().child(
                    outline("watch-add", !locked)
                        .accessibility_label(t!("stopwatches.add"))
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx)))
                        .child(outline_content().child(t!("stopwatches.add"))),
                ),
            );
        let body = dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx);
        dialog_box("stopwatches-dialog", DIALOG_WIDTH, window)
            .child(
                dialog_header(t!("stopwatches.title")).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(body)
            .child(edit_footer(draft, t!("stopwatches.invalid_tip"), Self::cancel, Self::apply, cx))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowHandle};
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;

    use super::*;
    use crate::model::{ShowModel, View};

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
