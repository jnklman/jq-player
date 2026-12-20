//! The notices' layer: a column at the bottom right, above everything (also above a dialog, which an error often comes
//! from), the newest at the bottom. A notice that fades shows the time it has left as a bar on its bottom edge (cut by
//! its rounded corners), which shrinks towards the left and stands still while the pointer is over the notice. The bar is a moving fill: the window
//! moves its edge before each frame it presents, so the layer is drawn again only when a clock starts or stops.
//!
//! Differences: the text cannot be selected (GPUI's text has no selection; gpui-component's selectable `TextView`
//! reads markdown, which would change what a path or an error says).

use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, FontWeight, Render, Role, TestSupportExt, Window, deferred, div, px, rgb};

use super::{Clock, Level, Link, Shown, WARNING_TIME};
use crate::assets::Icon;
use crate::dialogs::DialogKind;
use crate::i18n::{t, translate};
use crate::model::Progress;
use crate::store::Store;
use crate::theme::text;
use crate::theme::{color, space};
use crate::widgets::{bottom_edge_fill, button, icon, link};

/// Above tooltips (200), menus and dialogs.
const PRIORITY: usize = 300;
/// The notices' width, at most the window less 40 px.
const WIDTH: f32 = 420.0;
/// The distance from the window's right edge, and from its bottom (over the footer).
const RIGHT: f32 = 20.0;
const BOTTOM: f32 = 56.0;
/// The card's corner radius, which also cuts the time bar's ends.
const RADIUS: f32 = 10.0;
/// The time bar's thickness, from the card's bottom border inwards.
const BAR: f32 = 3.0;

/// The time bar's fill: the share of the time left at `now`, shrinking as long as the clock runs.
fn bar_progress(clock: Clock, now: Instant) -> Progress {
    match clock {
        Clock::Running(_) => Progress {
            fraction: clock.fraction(now).into(),
            per_sec: -1.0 / WARNING_TIME.as_secs_f64(),
            at: Some(now),
        },
        Clock::Paused(_) => Progress::standing(clock.fraction(now).into()),
    }
}

pub struct Notices {
    store: Entity<Store>,
}

impl Notices {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }

    /// The time a notice has left, a bar over its bottom border from the left as far as the time is still there, cut
    /// by the card's rounded corners. It lies over the card's whole box, border included (an absolute child is placed
    /// within the border).
    fn time_bar(id: u64, progress: Progress, color: u32) -> impl IntoElement {
        div()
            .id(("notice-time", id))
            .absolute()
            .top(px(-1.0))
            .bottom(px(-1.0))
            .left(px(-1.0))
            .right(px(-1.0))
            .child(bottom_edge_fill(progress, rgb(color).into(), px(RADIUS), px(BAR)).size_full())
            .test_support()
    }

    /// `now`: where the time bar starts from; `None` draws none (reduced motion).
    fn card(store: &Entity<Store>, notice: &Shown, now: Option<Instant>) -> impl IntoElement {
        let (foreground, border) = match notice.level {
            Level::Info => (color::FG, color::BORDER),
            Level::Warning => (color::FADE_SOFT, color::FADE_LINE),
            Level::Error => (color::STOP_SOFT, color::STOP_LINE),
        };
        let id = notice.id;
        let store = store.clone();
        let message = notice.text();
        let dismiss = t!("notices.dismiss");
        let bar =
            notice.clock.zip(now).map(|(clock, now)| Self::time_bar(id, bar_progress(clock, now), border));
        // Follows the link and takes the notice away: what it says is dealt with there.
        let follow = notice.link.map(|(label, to)| {
            let store = store.clone();
            link(format!("notice-link-{id}"), translate(label, &[]), text::arbitrary(13.0), true).on_click(
                move |_, _, cx| {
                    store.update(cx, |store, cx| {
                        store.dismiss(id, cx);
                        match to {
                            Link::About => store.open_dialog(DialogKind::About, cx),
                            Link::Settings(tab) => store.open_dialog(DialogKind::Settings(Some(tab)), cx),
                        }
                    })
                },
            )
        });
        div()
            .id(("notice", id))
            .role(Role::Alert)
            .aria_value(message.clone())
            .occlude()
            .on_hover({
                let store = store.clone();
                move |hovered, _, cx| store.update(cx, |store, cx| store.hover_notice(id, *hovered, cx))
            })
            .relative()
            .flex()
            .items_start()
            .gap(space(2.5))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(rgb(border))
            .bg(rgb(color::PANEL_2))
            .px(space(3.0))
            .py(space(2.5))
            .text_size(px(13.0))
            .line_height(px(13.0 * 20.0 / 14.0))
            .text_color(rgb(foreground))
            .child(
                div()
                    .min_w_0()
                    .flex_grow(1.0)
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(space(1.0))
                    .child(message)
                    .children(follow),
            )
            .child(
                button(("dismiss", id), foreground, Some(color::ACCENT))
                    .size(space(6.0))
                    .flex_none()
                    .rounded(crate::theme::radius::MD)
                    .accessibility_label(dismiss)
                    .child(div().flex().child(icon(Icon::X, px(16.8))))
                    .on_click(move |_, _, cx| store.update(cx, |store, cx| store.dismiss(id, cx))),
            )
            .children(bar)
            .test_support()
    }
}

impl Render for Notices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.store.read(cx).notices.shown().to_vec();
        let width = px(WIDTH).min(window.viewport_size().width - px(2.0 * RIGHT));
        // With reduced motion there is no time bar.
        let now = (!cx.reduce_motion()).then(|| cx.background_executor().now());
        let cards: Vec<_> = shown.iter().map(|notice| Self::card(&self.store, notice, now)).collect();
        deferred(
            div()
                .id("notices")
                .absolute()
                .right(px(RIGHT))
                .bottom(px(BOTTOM))
                .w(width)
                .flex()
                .flex_col()
                .gap(space(2.0))
                .font_weight(FontWeight::NORMAL)
                .children(cards),
        )
        .with_priority(PRIORITY)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, ElementId, TestAppContext, WindowHandle};
    use jq_backend::backend::Request;
    use jq_backend::channel::Backend;
    use jq_backend::error::{AppError, Error};
    use jq_core::Notice;

    use super::*;

    /// The layer in a window-sized parent, as the main window holds it.
    struct Host(Entity<Notices>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    fn layer(
        cx: &mut TestAppContext,
    ) -> (WindowHandle<Host>, Entity<Store>, std::sync::mpsc::Receiver<Request>) {
        crate::theme::init_test(cx);
        let (tx, rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), None));
        cx.update(|cx| Store::watch_failures(&store, cx));
        let window = cx.add_window({
            let store = store.clone();
            |_, cx| Host(cx.new(|cx| Notices::new(store, cx)))
        });
        (window, store, rx)
    }

    fn shown(cx: &mut TestAppContext, window: WindowHandle<Host>, id: u64) -> bool {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.try_find(ElementId::from(("notice", id))).is_some()
        })
        .unwrap()
    }

    #[gpui_kit::test]
    fn a_warning_goes_by_itself_an_error_stays_until_dismissed(cx: &mut TestAppContext) {
        let (window, store, _rx) = layer(cx);
        let (warning, error) = store.update(cx, |store, cx| {
            store.notify(Notice::FileMissing { file: "a.wav".into() }, cx);
            store.notify(Notice::TooManyVoices, cx);
            let ids: Vec<u64> = store.notices.shown().iter().map(|notice| notice.id).collect();
            (ids[0], ids[1])
        });
        assert!(shown(cx, window, warning) && shown(cx, window, error));
        cx.executor().advance_clock(WARNING_TIME + Duration::from_millis(100));
        cx.run_until_parked();
        assert!(!shown(cx, window, warning), "the warning is gone after its time");
        assert!(shown(cx, window, error));
        cx.update_window(window.into(), |_, window, cx| {
            window.click(ElementId::from(("dismiss", error)), cx);
        })
        .unwrap();
        assert!(!shown(cx, window, error), "the close button dismisses");
    }

    /// The pointer over a warning stops its time and its bar; it goes once its time has run out after the pointer left.
    #[gpui_kit::test]
    fn hovering_a_notice_holds_it(cx: &mut TestAppContext) {
        let (window, store, _rx) = layer(cx);
        store.update(cx, |store, cx| store.notify(Notice::FileMissing { file: "a.wav".into() }, cx));
        let id = store.read_with(cx, |store, _| store.notices.shown()[0].id);
        assert!(shown(cx, window, id));
        let has_bar = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find(ElementId::from(("notice-time", id))).is_some()
            })
            .unwrap()
        };
        let clock = |cx: &mut TestAppContext| store.read_with(cx, |store, _| store.notices.shown()[0].clock);
        assert!(has_bar(cx), "a warning shows its time");
        let (card, bar) = cx
            .update_window(window.into(), |_, window, _| {
                let bounds = |name: &'static str| window.find(ElementId::from((name, id))).bounds();
                (bounds("notice"), bounds("notice-time"))
            })
            .unwrap();
        assert_eq!(bar, card, "the bar lies over the whole card, so the card's corners cut it");
        assert!(matches!(clock(cx), Some(Clock::Running(_))));
        cx.executor().advance_clock(WARNING_TIME / 4);
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.hover(ElementId::from(("notice", id)), cx))
            .unwrap();
        assert!(matches!(clock(cx), Some(Clock::Paused(_))), "the pointer stops the clock");
        cx.executor().advance_clock(WARNING_TIME * 3);
        cx.run_until_parked();
        assert!(shown(cx, window, id), "it stays while the pointer is over it");
        assert!(has_bar(cx));
        cx.update_window(window.into(), |_, window, cx| {
            window.simulate_mouse_move(gpui_kit::point(px(1.0), px(1.0)), cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.executor().advance_clock(WARNING_TIME / 2);
        cx.run_until_parked();
        assert!(shown(cx, window, id), "its time runs on from where it stood");
        cx.executor().advance_clock(WARNING_TIME / 4 + std::time::Duration::from_millis(100));
        cx.run_until_parked();
        assert!(!shown(cx, window, id), "then it goes");
    }

    /// The bar starts at the time left and shrinks to nothing in the time a warning has; paused, it stands.
    #[test]
    fn the_bar_follows_the_clock() {
        let now = Instant::now();
        let running = bar_progress(Clock::Running(now + WARNING_TIME / 2), now);
        assert_eq!(running.fraction, 0.5);
        assert_eq!(running.at, Some(now));
        assert_eq!(running.fraction + running.per_sec * (WARNING_TIME / 2).as_secs_f64(), 0.0);
        let paused = bar_progress(Clock::Paused(WARNING_TIME / 4), now);
        assert_eq!((paused.fraction, paused.at), (0.25, None));
    }

    /// An info notice (the update found at start) stays past a warning's time; its link opens the About dialog and
    /// takes the notice away.
    #[gpui_kit::test]
    fn an_info_notice_stays_and_its_link_leads_on(cx: &mut TestAppContext) {
        let (window, store, _rx) = layer(cx);
        let opened = std::rc::Rc::new(std::cell::Cell::new(false));
        let _watch = cx.update({
            let opened = opened.clone();
            |cx| {
                cx.subscribe(&store, move |_, event: &crate::store::StoreEvent, _| {
                    if matches!(event, crate::store::StoreEvent::OpenDialog(DialogKind::About)) {
                        opened.set(true);
                    }
                })
            }
        });
        store.update(cx, |store, cx| {
            store.inform(
                "update.notice",
                vec![("version", "9.9.9".into())],
                Some(("update.notice_action", Link::About)),
                cx,
            )
        });
        let notice = store.read_with(cx, |store, _| store.notices.shown()[0].clone());
        assert_eq!(notice.level, Level::Info);
        assert_eq!(notice.text(), t!("update.notice", version = "9.9.9"));
        cx.executor().advance_clock(WARNING_TIME + Duration::from_millis(100));
        cx.run_until_parked();
        assert!(shown(cx, window, notice.id), "an info notice stays");
        cx.update_window(window.into(), |_, window, cx| {
            window.click(ElementId::Name(format!("notice-link-{}", notice.id).into()), cx);
        })
        .unwrap();
        assert!(opened.get(), "the link opens the About dialog");
        assert!(!shown(cx, window, notice.id), "following the link dismisses");
    }

    /// A refused request is shown as an error notice, however it was sent.
    #[gpui_kit::test]
    fn a_refused_request_becomes_an_error_notice(cx: &mut TestAppContext) {
        let (window, store, rx) = layer(cx);
        store.update(cx, |store, cx| store.send(Request::RescanMedia, cx));
        let Ok(Request::RescanMedia(reply)) = rx.recv() else {
            panic!("the request was not sent");
        };
        reply.send(Err(Error::from(AppError::NoShow))).unwrap();
        cx.executor().allow_parking();
        for _ in 0..50 {
            cx.run_until_parked();
            if !store.read_with(cx, |store, _| store.notices.shown().is_empty()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let id = store.read_with(cx, |store, _| store.notices.shown().first().map(|notice| notice.id));
        let id = id.expect("an error notice");
        assert!(shown(cx, window, id));
        let text = store.read_with(cx, |store, _| store.notices.shown()[0].text());
        assert_eq!(text, t!("error.no_show"));
    }
}
