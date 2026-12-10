//! Running cues: everything that runs, playing cues, playlists between items, pre-waits, and under each the cues its
//! chain starts next ([`crate::running`]). The title row counts them; without any the panel says nothing is active. The
//! list sticks to its bottom while rows are added, until the user scrolls up.

mod rows;

use crate::widgets::scroll_scope;
use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, MouseButton, ScrollHandle, Stateful, TestSupportExt, Window, div, rgb};

use super::PanelId;
use super::frame::PanelFrame;
use crate::i18n::t;
use crate::running::{count_line, running_list};
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{HoverBar, StickToBottom, smooth_wheel};
use rows::Rows;

pub struct ActiveCues {
    store: Entity<Store>,
    scroll: ScrollHandle,
    /// When the scrollbar shows.
    bar: HoverBar,
    stick: StickToBottom,
}

impl ActiveCues {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store, scroll: ScrollHandle::new(), bar: HoverBar::default(), stick: StickToBottom::default() }
    }
}

impl Render for ActiveCues {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.stick.render(&self.scroll);
        let store = self.store.read(cx);
        let state = &store.state;
        let list = running_list(state);
        let rows = Rows { show: store.show.as_ref(), state, store: &self.store };
        // Findable in tests by their keys (a no-op outside tests).
        let found = |row: Stateful<Div>| row.test_support().into_any_element();
        let mut content = Vec::new();
        for group in &list.active {
            content.push(found(rows.running(group.state)));
            content.extend(group.pre_waits.iter().map(|wait| found(rows.pre_wait(wait, true))));
            content.extend(group.following.iter().map(|follow| found(rows.follow(follow))));
        }
        for group in &list.gaps {
            content.push(found(rows.gap(group.state)));
            content.extend(group.pre_waits.iter().map(|wait| found(rows.pre_wait(wait, true))));
            content.extend(group.following.iter().map(|follow| found(rows.follow(follow))));
        }
        let idle = list.idle().then(|| {
            div()
                .id("idle")
                .test_support()
                .p(space(4.0))
                .text(text::arbitrary(13.0))
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(t!("active.idle"))
        });
        let alone = list
            .pre_waits
            .iter()
            .map(|wait| found(rows.pre_wait(wait, false)))
            .chain(list.following.iter().map(|follow| found(rows.follow(follow))));
        let count = div()
            .id("active-count")
            .test_support()
            .text(text::XS)
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(count_line(state));
        let scroller = scroll_scope(
            &self.scroll,
            div()
                .id("active-rows")
                .size_full()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&self.scroll)
                .children(content)
                .children(idle)
                .children(alone),
        );
        let area = div()
            .id("active-area")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(self.stick.input(&self.scroll))
            .child(smooth_wheel("active-wheel", &self.scroll))
            .child(scroller)
            .children(self.bar.scrollbar(&self.scroll, Instant::now()))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.bar.hover(*hovered, cx)))
            // In the capture phase: the buttons and the scrollbar take their own presses.
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| this.bar.press(true, cx)))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.bar.press(false, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.bar.press(false, cx)));
        PanelFrame::new(PanelId::Active.title()).panel(PanelId::Active).actions(count).child(area)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, ElementId, TestAppContext, WindowHandle};
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;
    use jq_core::Action;
    use jq_show::{Cue, CueId, CueKind, Show};

    use super::*;
    use crate::model::{Active, FadeOut, Follow, ShowModel, View, Waiting};

    fn show(numbers: &[&str]) -> ShowModel {
        let cues = numbers
            .iter()
            .map(|number| {
                let mut cue = Cue::new(CueKind::Scene(Default::default()));
                cue.number = (*number).to_owned();
                cue
            })
            .collect();
        ShowModel::new(View { show: Show { cues, ..Show::default() }, ..View::default() })
    }

    fn panel(
        cx: &mut TestAppContext,
        model: ShowModel,
    ) -> (WindowHandle<ActiveCues>, Entity<Store>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(model)));
        let window = cx.add_window({
            let store = store.clone();
            |_, cx| ActiveCues::new(store, cx)
        });
        (window, store, rx)
    }

    fn actions(rx: &Receiver<Request>) -> Vec<Action> {
        rx.try_iter()
            .filter_map(|request| match request {
                Request::Action(action) => Some(action),
                _ => None,
            })
            .collect()
    }

    fn row(kind: &'static str, cue: CueId) -> ElementId {
        ElementId::NamedChild(ElementId::Uuid(cue.0).into(), kind.into())
    }

    /// While a cue fades out to a stop, its fade button keeps it; a playlist fading to its next item is faded out by it.
    /// The second press of a double click does not take the fade back.
    #[gpui_kit::test]
    fn the_fade_button_of_a_fading_cue_keeps_it(cx: &mut TestAppContext) {
        let model = show(&["1"]);
        let one = model.cues()[0].id;
        let (window, store, rx) = panel(cx, model);
        for (fading_out, action, name) in [
            (FadeOut::Stop, Action::KeepCue(one), t!("active.keep_cue", number = "1")),
            (FadeOut::NextItem, Action::FadeCue(one), t!("active.fade_cue", number = "1")),
        ] {
            store.update(cx, |store, cx| {
                store.state.active =
                    vec![Active { cue: one, fading_out: Some(fading_out), ..Active::default() }];
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let mut row = window.within(row("running", one));
                assert_eq!(row.find("fade").label().map(str::to_owned), Some(name));
                row.click("fade", cx);
            })
            .unwrap();
            assert_eq!(actions(&rx), [action]);
        }
    }

    /// Without anything running the panel says so; a running cue's buttons send their actions, the next item
    /// button stays disabled while no item follows.
    #[gpui_kit::test]
    fn buttons_send_their_actions(cx: &mut TestAppContext) {
        let model = show(&["1", "2", "3"]);
        let [one, two, three] = [0, 1, 2].map(|i| model.cues()[i].id);
        let (window, store, rx) = panel(cx, model);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("idle").is_some());
        })
        .unwrap();
        store.update(cx, |store, cx| {
            store.state.active = vec![Active {
                cue: one,
                item: Some(jq_core::ItemState { index: 0, file: 0, count: 2 }),
                has_next: false,
                ..Active::default()
            }];
            store.state.waiting = vec![Waiting { cue: two, remaining: 2.0, paused: false, root: one }];
            store.state.following =
                vec![Follow { cue: three, after: one, root: one, paused: false, remaining: Some(4.0) }];
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("idle").is_none());
            let running = row("running", one);
            assert_eq!(window.within(running.clone()).find("next-item").disabled(), Some(true));
            for id in ["jump-back", "jump-forward", "jump-end", "fade", "pause", "stop", "next-item"] {
                window.within(running.clone()).click(id, cx);
            }
            window.within(row("pre-wait", two)).click("stop", cx);
            window.within(row("follow", three)).click("halt", cx);
            let pause = window.within(running).find("pause").label().map(str::to_owned);
            assert_eq!(pause, Some(t!("active.pause_cue", number = "1")));
        })
        .unwrap();
        assert_eq!(
            actions(&rx),
            [
                Action::JumpBack(one),
                Action::JumpForward(one),
                Action::JumpEnd(one),
                Action::FadeCue(one),
                Action::TogglePauseCue(one),
                Action::StopCue(one),
                Action::StopCue(two),
                Action::CancelFollow(one),
            ]
        );
    }
}
