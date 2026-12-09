//! The stopwatches panel (`app/src/components/StopwatchesPanel.svelte`): the show's stopwatches and countdowns
//! large, e.g. as an overlay on the second screen (the header shows them small). Per watch its name (" · overtime" in
//! red when a countdown ran out), its time and Start/Stop, Restart and Reset; they run in the backend, the buttons are
//! fire and forget. Without stopwatches it says so and links to the stopwatches dialog. A row wraps the buttons
//! under the time where both don't fit; the name never widens the row (it is cut off with "…").

use crate::widgets::scroll_scope;
use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Entity, FontWeight, MouseButton, ScrollHandle, SharedString, TestSupportExt, Window, div, px,
    relative, rgb,
};
use jq_show::StopwatchAction;

use super::PanelId;
use super::frame::PanelFrame;
use crate::assets::Icon;
use crate::dialogs::DialogKind;
use crate::i18n::t;
use crate::stopwatches::{Watch, act, watches};
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{HoverBar, button, ghost, icon, outline, outline_content, smooth_wheel};

/// `text-4xl leading-tight`: 36 px on 45 px.
const TIME: text::Size = text::Size { size: px(36.0), line: px(45.0) };

pub struct StopwatchesPanel {
    store: Entity<Store>,
    scroll: ScrollHandle,
    bar: HoverBar,
}

impl StopwatchesPanel {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store, scroll: ScrollHandle::new(), bar: HoverBar::default() }
    }

    fn watch(&self, i: usize, watch: Watch, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = rgb(color::MUTED_FOREGROUND);
        let time_color = if watch.overtime {
            color::STOP_SOFT
        } else if watch.running {
            color::FG
        } else {
            color::MUTED_FOREGROUND
        };
        // `w-0 min-w-full`: as wide as the column, which the time sets, never wider.
        let name = div()
            .flex()
            .w(px(0.0))
            .min_w(relative(1.0))
            .text(text::arbitrary(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .when(!watch.running, |this| this.text_color(muted))
            .child(div().min_w_0().truncate().child(watch.name.clone()))
            .when(watch.overtime, |this| {
                this.child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(rgb(color::STOP_SOFT))
                        .child(format!("\u{a0}· {}", t!("stopwatches.overtime"))),
                )
            });
        let time = div()
            .id(("watch-time", i))
            .mono()
            .text(TIME)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(time_color))
            .child(watch.time.clone())
            .test_support();
        let (action, glyph, label) = if watch.running {
            (StopwatchAction::Stop, Icon::PauseFill, t!("stopwatch_action.stop"))
        } else {
            (StopwatchAction::Start, Icon::PlayFill, t!("stopwatch_action.start"))
        };
        let send = |action: StopwatchAction, id: String| {
            move |this: &mut Self, _: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                act(this.store.read(cx), &id, action);
            }
        };
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(space(1.5))
            .child(
                outline(("watch-toggle", i), true)
                    .accessibility_label(label.clone())
                    .on_click(cx.listener(send(action, watch.id.clone())))
                    .child(outline_content().child(icon(glyph, px(14.0))).child(label)),
            )
            .child(
                outline(("watch-restart", i), true)
                    .accessibility_label(t!("stopwatches.restart"))
                    .on_click(cx.listener(send(StopwatchAction::Restart, watch.id.clone())))
                    .child(outline_content().child(t!("stopwatches.restart"))),
            )
            .child(
                ghost(("watch-reset", i), true)
                    .accessibility_label(t!("common.reset"))
                    .min_h(space(8.0))
                    .px(space(3.0))
                    .on_click(cx.listener(send(StopwatchAction::Reset, watch.id.clone())))
                    .child(
                        outline_content()
                            .child(icon(Icon::ArrowCounterClockwise, px(14.0)))
                            .child(t!("common.reset")),
                    ),
            );
        div()
            .id(("watch-row", i))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(space(4.0))
            .gap_y(space(2.0))
            .child(div().flex().flex_col().flex_1().child(name).child(time))
            .child(buttons)
    }

    /// "The show has no stopwatches." with the link that opens the dialog (`variant="link"`, `text-[13px]`).
    fn empty(&self) -> impl IntoElement {
        let group: SharedString = "create-watches".into();
        let label = t!("stopwatches.create");
        let store = self.store.clone();
        div()
            .id("watches-none")
            .flex()
            .flex_wrap()
            .items_baseline()
            .gap_x(px(4.0))
            .p(space(4.0))
            .text(text::arbitrary(13.0))
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(t!("stopwatches.none"))
            .child(
                button("create-watches", color::PRIMARY, None)
                    .group(group.clone())
                    .rounded(radius::XS)
                    .accessibility_label(label.clone())
                    .on_click(move |_, _, cx| {
                        store.update(cx, |store, cx| store.open_dialog(DialogKind::Stopwatches, cx))
                    })
                    .child(
                        div()
                            .id("create-watches-label")
                            .text(text::arbitrary(13.0))
                            .group_hover(group, |style| style.underline())
                            .child(label),
                    ),
            )
            .test_support()
    }
}

impl Render for StopwatchesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let shown = store.show.as_ref().map(|show| watches(&show.view, &store.state)).unwrap_or_default();
        let content = if shown.is_empty() {
            self.empty().into_any_element()
        } else {
            let rows: Vec<_> = shown
                .into_iter()
                .enumerate()
                .map(|(i, watch)| self.watch(i, watch, cx).into_any_element())
                .collect();
            div()
                .flex()
                .flex_col()
                .gap(space(3.0))
                .px(space(4.0))
                .py(space(3.0))
                .children(rows)
                .into_any_element()
        };
        let scroller = scroll_scope(
            &self.scroll,
            div()
                .id("watches-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(content),
        );
        let area = div()
            .id("watches-area")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(smooth_wheel("watches-wheel", &self.scroll))
            .child(scroller)
            .children(self.bar.scrollbar(&self.scroll, Instant::now()))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.bar.hover(*hovered, cx)))
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| this.bar.press(true, cx)))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.bar.press(false, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.bar.press(false, cx)));
        PanelFrame::new(PanelId::Stopwatches.title()).panel(PanelId::Stopwatches).child(area)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext, WindowHandle};
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;
    use jq_show::Stopwatch;

    use super::*;
    use crate::model::{ShowModel, View, WatchState};
    use crate::store::StoreEvent;

    fn panel(
        cx: &mut TestAppContext,
        stopwatches: Vec<Stopwatch>,
    ) -> (WindowHandle<StopwatchesPanel>, Entity<Store>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut view = View::default();
        view.show.stopwatches = stopwatches;
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            |_, cx| StopwatchesPanel::new(store, cx)
        });
        (window, store, rx)
    }

    /// Each watch's buttons send its actions; a running one offers Stop.
    #[gpui_kit::test]
    fn the_buttons_act_on_their_watch(cx: &mut TestAppContext) {
        let watches = vec![
            Stopwatch { id: "show".into(), name: "Show".into(), countdown: None },
            Stopwatch { id: "break".into(), name: "Break".into(), countdown: Some(60.0) },
        ];
        let (window, store, rx) = panel(cx, watches);
        store.update(cx, |store, cx| {
            store.state.stopwatches =
                vec![WatchState { id: "show".into(), elapsed: 5.0, remaining: None, running: true }];
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("watches-none").is_none());
            window.click(("watch-toggle", 0usize), cx);
            window.click(("watch-toggle", 1usize), cx);
            window.click(("watch-restart", 1usize), cx);
            window.click(("watch-reset", 0usize), cx);
        })
        .unwrap();
        let sent: Vec<_> = rx
            .try_iter()
            .map(|request| match request {
                Request::Stopwatch(id, action) => format!("{id} {action:?}"),
                _ => "another request".to_owned(),
            })
            .collect();
        assert_eq!(sent, ["show Stop", "break Start", "break Restart", "show Reset"]);
    }

    /// Without stopwatches the panel says so; its link asks for the dialog.
    #[gpui_kit::test]
    fn the_link_opens_the_dialog(cx: &mut TestAppContext) {
        let (window, store, _rx) = panel(cx, Vec::new());
        let opened = std::rc::Rc::new(std::cell::Cell::new(false));
        let _subscription = cx.update(|cx| {
            let opened = opened.clone();
            cx.subscribe(&store, move |_, event: &StoreEvent, _| {
                opened.set(*event == StoreEvent::OpenDialog(DialogKind::Stopwatches));
            })
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("watches-none").is_some());
            window.click("create-watches", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(opened.get());
    }
}
