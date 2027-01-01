//! Running cues: everything that runs, playing cues, playlists between items, cues whose effects ring on, pre-waits, and
//! under each the cues its chain starts next ([`crate::running`]). The title row counts them; without any the panel
//! says nothing is active. The list sticks to its bottom while rows are added, until the user scrolls up.

mod rows;

use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, ScrollHandle, Stateful, TestSupportExt, Window, div, rgb};

use super::PanelId;
use super::frame::{PanelFrame, empty_note};
use crate::i18n::t;
use crate::running::{count_line, running_list};
use crate::store::Store;
use crate::theme::{StyleExt, color, text};
use crate::widgets::{HoverBar, StickToBottom, scroll_area};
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
        let rows = Rows { show: store.show.as_ref(), state, store: &self.store, operated: store.operated() };
        // Findable in tests by their keys (a no-op outside tests).
        let found = |row: Stateful<Div>| row.test_support().into_any_element();
        let mut content = Vec::new();
        for group in &list.active {
            content.push(found(rows.running(group.state)));
            content.extend(group.tail.map(|tail| found(rows.tail(tail, true))));
            content.extend(group.pre_waits.iter().map(|wait| found(rows.pre_wait(wait, true))));
            content.extend(group.following.iter().map(|follow| found(rows.follow(follow))));
        }
        for group in &list.gaps {
            content.push(found(rows.gap(group.state)));
            content.extend(group.tail.map(|tail| found(rows.tail(tail, true))));
            content.extend(group.pre_waits.iter().map(|wait| found(rows.pre_wait(wait, true))));
            content.extend(group.following.iter().map(|follow| found(rows.follow(follow))));
        }
        content.extend(list.tails.iter().map(|tail| found(rows.tail(tail, false))));
        let idle = list.idle().then(|| empty_note("idle", t!("active.idle")).test_support());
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
        let area = scroll_area(
            div().id("active-area").flex_1().child(self.stick.input(&self.scroll)),
            &self.scroll,
            &self.bar,
            |this: &mut Self| &mut this.bar,
            div().id("active-rows").flex().flex_col().children(content).children(idle).children(alone),
            cx,
        );
        PanelFrame::new(PanelId::Active.title()).panel(PanelId::Active).actions(count).child(area)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, ElementId, TestAppContext, WindowHandle};
    use jq_backend::backend::Request;

    use jq_core::Action;
    use jq_show::{Cue, CueId, CueKind, Show};

    use super::*;
    use crate::model::{Active, FadeOut, Following, ShowModel, Tail, View, Waiting};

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
        let (store, rx) = crate::testing::store_on(model, cx);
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

    /// A live cue until it is stopped has nowhere to jump to, also while it fades out.
    #[gpui_kit::test]
    fn an_endless_live_cue_has_no_jumps(cx: &mut TestAppContext) {
        let mut model = show(&["1"]);
        model.view.show.cues[0].kind = jq_show::CueKind::Live(jq_show::LiveCue::new("mic"));
        let id = model.cues()[0].id;
        let (window, store, _rx) = panel(cx, model);
        for remaining in [None, Some(2.0)] {
            store.update(cx, |store, cx| {
                let live = Some(jq_core::LiveState::default());
                store.state.active = vec![Active { cue: id, live, remaining, ..Active::default() }];
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let running = window.within(row("running", id));
                assert!(running.try_find("stop").is_some() && running.try_find("pause").is_some());
                assert!(running.try_find("remaining").is_some(), "the bar and −∞ stay");
                assert!(running.try_find("jump-back").is_none());
            })
            .unwrap();
        }
    }

    /// A cue that sends timecode shows its address. A timecode cue has no level, and nothing to jump to.
    #[gpui_kit::test]
    fn a_cue_shows_the_timecode_it_sends(cx: &mut TestAppContext) {
        let mut model = show(&["1"]);
        model.view.show.cues[0].kind = CueKind::Timecode(jq_show::TimecodeCue::default());
        let id = model.cues()[0].id;
        let (window, store, _rx) = panel(cx, model);
        for (sends, tip) in [(true, t!("timecode.sends")), (false, t!("timecode.waits"))] {
            let timecode = jq_core::TimecodeState { cue: Some(id), frame: 90_012.4, per_sec: 25.0, sends };
            store.update(cx, |store, cx| {
                let active = Active { cue: id, silent: true, timecode: Some(timecode), ..Active::default() };
                store.state.active = vec![active];
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let running = window.within(row("running", id));
                assert!(running.try_find("timecode").is_some(), "{tip}");
                assert!(running.try_find("stop").is_some() && running.try_find("remaining").is_some());
                assert!(running.try_find("jump-back").is_none() && running.try_find("pan").is_none());
            })
            .unwrap();
        }
    }

    /// The own cue of a trigger has no number; the icon in its place says whose trigger it is.
    #[gpui_kit::test]
    fn the_own_cue_of_a_trigger_says_whose_it_is(cx: &mut TestAppContext) {
        let mut model = show(&["12"]);
        let own =
            Cue { title: "Thunder".into(), ..Cue::new(CueKind::Wait(jq_show::WaitCue { duration: 1.0 })) };
        let id = own.id;
        let start = jq_show::CueStart::Own(Box::new(own));
        let marks = vec![jq_show::Mark::trigger(2.0, Some(start))];
        model.view.show.cues[0].kind =
            CueKind::Sound(jq_show::SoundCue { marks, ..jq_show::SoundCue::placeholder() });
        let (window, store, _rx) = panel(cx, model);
        store.update(cx, |store, cx| {
            store.state.active = vec![Active { cue: id, ..Active::default() }];
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let sign = window.within(row("running", id)).find("from-trigger").label().map(str::to_owned);
            assert_eq!(sign, Some(t!("triggers.of", cue = "12")));
        })
        .unwrap();
    }

    /// What rings on can be faded, paused and stopped by itself; while its cue runs again, or is about to, those buttons
    /// would be for both, so only the cue has them.
    #[gpui_kit::test]
    fn what_rings_on_has_a_row(cx: &mut TestAppContext) {
        let model = show(&["1", "2"]);
        let [one, two] = [0, 1].map(|i| model.cues()[i].id);
        let (window, store, rx) = panel(cx, model);
        let tail = |cue| Tail { cue, level_db: 0.0, paused: false, fading_out: None };
        let set = |tails: Vec<Tail>, active: Vec<Active>, cx: &mut TestAppContext| {
            store.update(cx, |store, cx| {
                (store.state.tails, store.state.active) = (tails, active);
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        };
        set(vec![tail(one), tail(two)], vec![Active { cue: two, ..Active::default() }], cx);
        cx.update_window(window.into(), |_, window, cx| {
            for id in ["fade", "pause", "stop"] {
                window.within(row("tail", one)).click(id, cx);
                assert!(window.within(row("tail", two)).try_find(id).is_none());
            }
        })
        .unwrap();
        assert_eq!(actions(&rx), [Action::FadeCue(one), Action::TogglePauseCue(one), Action::StopCue(one)]);
        set(vec![Tail { fading_out: Some(1.5), ..tail(one) }], Vec::new(), cx);
        cx.update_window(window.into(), |_, window, cx| window.within(row("tail", one)).click("fade", cx))
            .unwrap();
        assert_eq!(actions(&rx), [Action::KeepCue(one)]);
        set(Vec::new(), Vec::new(), cx);
        cx.update_window(window.into(), |_, window, _| assert!(window.try_find("idle").is_some())).unwrap();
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
                vec![Following { cue: three, after: one, root: one, paused: false, remaining: Some(4.0) }];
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
