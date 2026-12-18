//! Loads or starts a cue at a time: the cue and all it would have started play on as if its GO had been that long ago,
//! from where they would be now. "Load" holds them paused there (the next GO on the cue plays them on), "Start" plays
//! them at once, "Put on the soundboard" adds a button that loads it so (a start point for rehearsals). Enter loads.
//! The time is seconds, `m:ss` or `h:mm:ss`.

use gpui_kit::component::Disableable;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render, SharedString,
    Subscription, TestSupportExt, Window, div, px,
};
use jq_core::Control;
use jq_show::CueId;

use crate::cue::cue_label;
use crate::i18n::t;
use crate::input::parse_time;
use crate::layout::Mode;
use crate::store::Store;
use crate::theme::space;
use crate::widgets::{
    DialogView, close_button, dialog_box, dialog_footer, dialog_header, field, hint, outline,
    outline_content, primary, show_placeholder, text_input,
};

/// The dialog's width.
const WIDTH: f32 = 380.0;

pub struct LoadAtDialog {
    store: Entity<Store>,
    cue: CueId,
    time: Entity<InputState>,
    close: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for LoadAtDialog {}

impl LoadAtDialog {
    pub fn new(store: Entity<Store>, cue: CueId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let time = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&time, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.send(false, window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            // Gone from the show (undone, deleted, another show): nothing left to load.
            cx.observe(&store, |this, store, cx| {
                if store.read(cx).show.as_ref().and_then(|show| show.cue(this.cue)).is_none() {
                    cx.emit(DismissEvent);
                }
            }),
        ];
        Self { store, cue, time, close: cx.focus_handle(), _subscriptions: subscriptions }
    }

    /// The time typed, in seconds.
    fn secs(&self, cx: &App) -> Option<f64> {
        parse_time(&self.time.read(cx).value())
    }

    /// Loads (`start`: starts) the cue at the time typed and closes.
    fn send(&mut self, start: bool, _: &mut Window, cx: &mut Context<Self>) {
        let Some(secs) = self.secs(cx) else {
            return;
        };
        let cue = Some(self.cue);
        let control = if start { Control::StartAt { cue, secs } } else { Control::LoadAt { cue, secs } };
        self.store.read(cx).control(control);
        cx.emit(DismissEvent);
    }

    /// Adds a button that loads the cue at the time typed to the open page of the soundboard, and closes.
    fn put_on_board(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(secs) = self.secs(cx) else {
            return;
        };
        let cue = self.cue;
        self.store.update(cx, |store, cx| crate::board::add_load_point(store, cue, secs, cx));
        cx.emit(DismissEvent);
    }
}

impl DialogView for LoadAtDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("load_at.title").into()
    }

    fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.time.focus_handle(cx)
    }

    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }
}

impl Render for LoadAtDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        show_placeholder(&self.time, "1:30", window, cx);
        let name = self.store.read(cx).show.as_ref().and_then(|show| show.cue(self.cue)).map(cue_label);
        let valid = self.secs(cx).is_some();
        // Buttons load cues of the list only.
        let listed = self.store.read(cx).show.as_ref().is_some_and(|show| {
            crate::board::loadable(show, self.cue).is_some() && show.mode() == Mode::Edit
        });
        let content = div()
            .flex()
            .flex_col()
            .gap(space(2.0))
            .p(space(4.0))
            .child(field(t!("load_at.time"), text_input(&self.time, false).aria_label(t!("load_at.time"))))
            .child(hint(t!("load_at.hint", cue = name.unwrap_or_default())));
        let (cancel, start, load) = (t!("common.cancel"), t!("load_at.start"), t!("load_at.load"));
        let to_board = t!("load_at.to_board");
        let footer = dialog_footer()
            .child(
                outline("load-at-to-board", valid && listed)
                    .accessibility_label(to_board.clone())
                    .on_click(cx.listener(|this, _, window, cx| this.put_on_board(window, cx)))
                    .child(outline_content().child(to_board)),
            )
            .child(
                outline("load-at-cancel", true)
                    .accessibility_label(cancel.clone())
                    .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx)))
                    .child(outline_content().child(cancel)),
            )
            .child(
                outline("load-at-start", valid)
                    .accessibility_label(start.clone())
                    .on_click(cx.listener(|this, _, window, cx| this.send(true, window, cx)))
                    .child(outline_content().child(start)),
            )
            .child(
                primary("load-at-load")
                    .min_h(space(8.0))
                    .px(space(3.0))
                    .accessibility_label(load.clone())
                    .disabled(!valid)
                    .on_click(cx.listener(|this, _, window, cx| this.send(false, window, cx)))
                    .child(outline_content().child(load)),
            );
        dialog_box("load-at-dialog", px(WIDTH), window)
            .child(
                dialog_header(t!("load_at.title")).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(content)
            .child(footer)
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
    use jq_show::{Cue, CueKind, Show};

    use super::*;
    use crate::model::{ShowModel, View};

    fn dialog(cx: &mut TestAppContext) -> (WindowHandle<LoadAtDialog>, CueId, Receiver<Request>) {
        dialog_on(cx, Cue::new(CueKind::Scene(Default::default())))
    }

    fn dialog_on(
        cx: &mut TestAppContext,
        cue: Cue,
    ) -> (WindowHandle<LoadAtDialog>, CueId, Receiver<Request>) {
        crate::theme::init_test(cx);
        let id = cue.id;
        let model =
            ShowModel::new(View { show: Show { cues: vec![cue], ..Show::default() }, ..View::default() });
        let (tx, rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(model)));
        let window = cx.add_window(|window, cx| LoadAtDialog::new(store, id, window, cx));
        (window, id, rx)
    }

    fn controls(rx: &Receiver<Request>) -> Vec<Control> {
        rx.try_iter()
            .filter_map(|request| match request {
                Request::Control(control) => Some(control),
                _ => None,
            })
            .collect()
    }

    fn type_time(window: WindowHandle<LoadAtDialog>, text: &str, cx: &mut TestAppContext) {
        window
            .update(cx, |dialog, window, cx| {
                dialog.time.update(cx, |time, cx| time.set_value(text, window, cx))
            })
            .unwrap();
    }

    /// Nothing to send without a time; "1:30" starts the cue 90 s in, and a bare number is seconds to load at.
    #[gpui_kit::test]
    fn sends_the_time_typed(cx: &mut TestAppContext) {
        let (window, id, rx) = dialog(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("load-at-load", cx);
        })
        .unwrap();
        assert!(controls(&rx).is_empty(), "no time");
        type_time(window, "1:30", cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("load-at-start", cx);
        })
        .unwrap();
        assert_eq!(controls(&rx), vec![Control::StartAt { cue: Some(id), secs: 90.0 }]);

        let (window, id, rx) = dialog(cx);
        type_time(window, "12,5", cx);
        window.update(cx, |dialog, window, cx| dialog.send(false, window, cx)).unwrap();
        assert_eq!(controls(&rx), vec![Control::LoadAt { cue: Some(id), secs: 12.5 }]);
    }

    /// "Put on the soundboard" adds a button that loads the cue at the time typed.
    #[gpui_kit::test]
    fn puts_a_start_point_on_the_soundboard(cx: &mut TestAppContext) {
        let (window, id, rx) = dialog_on(cx, Cue::new(CueKind::Wait(jq_show::WaitCue { duration: 120.0 })));
        type_time(window, "1:30", cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("load-at-to-board", cx);
        })
        .unwrap();
        let added: Vec<_> = rx
            .try_iter()
            .filter_map(|request| match request {
                Request::Edit(op, _) => Some(*op),
                _ => None,
            })
            .collect();
        let action = jq_show::BoardAction::load_at(id, 90.0, false);
        assert!(
            matches!(&added[..], [jq_backend::session::EditOp::Board(jq_backend::session::BoardOp::AddAction {
                action: added, ..
            })] if *added == action),
            "{added:?}"
        );
    }
}
