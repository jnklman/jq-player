//! The messages of MIDI and OSC cues that the other computer may not have sent before this one took over: a list that unfolds
//! below the bar by a button in it and pushes the panels down, so that it covers no controls. Each is sent or dismissed by
//! hand, or all at once. As in the bar, no key presses anything in it.

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    ClickEvent, Context, Entity, FontWeight, Render, Role, ScrollHandle, Subscription, TestSupportExt,
    Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::redundancy::{Call, Unsent};

use super::texts::{clock, message_text};
use crate::assets::Icon;
use crate::cue::cue_name;
use crate::errors::detail_text;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{Button, by_key, ghost, native_scrollbar, outline, scroll_scope, smooth_wheel};

/// The height of one message, in px, and of the most that are shown at once; more of them scroll.
const ROW: f32 = 28.0;
const MOST: f32 = 152.0;
/// What bar, transport and the like need of the window's height, in px: in a low one there is a single message at a time.
const OTHERS: f32 = 560.0;

pub struct UnsentList {
    store: Entity<Store>,
    scroll: ScrollHandle,
    _observe: Subscription,
}

impl UnsentList {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, scroll: ScrollHandle::new(), _observe: observe }
    }

    /// `button` makes `call`. Not twice on a double click: the next message has moved up by then.
    fn calling(button: Button, call: Call, cx: &mut Context<Self>) -> Button {
        button.tab_stop(false).on_click(cx.listener(move |this, click: &ClickEvent, _, cx| {
            if !by_key(click) && click.click_count() < 2 {
                this.store.read(cx).send(|reply| Request::Redundancy(call.clone(), reply), cx);
            }
        }))
    }

    fn row(unsent: &Unsent, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = unsent.id;
        let name = cue_name(&unsent.name);
        let problem = unsent.problem.as_ref().map(detail_text);
        let send = outline(("unsent-send", id as usize), problem.is_none())
            .small(t!("redundancy.unsent.send"))
            .accessibility_label(format!("{}: {name}", t!("redundancy.unsent.send")));
        let dismiss = ghost(("unsent-dismiss", id as usize), true).with_icon(
            Icon::X,
            14.0,
            format!("{}: {name}", t!("redundancy.unsent.dismiss")),
        );
        let message = format!("{} · {}", clock(unsent.at), message_text(&unsent.message));
        // Side by side where there is room for both.
        let said = div()
            .flex()
            .flex_1()
            .flex_wrap()
            .items_center()
            .gap_x(space(3.0))
            .min_w_0()
            .child(div().max_w_full().truncate().font_weight(FontWeight::MEDIUM).child(name))
            .child(div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(message))
            .children(
                problem.map(|problem| div().text(text::XS).text_color(rgb(color::STOP_SOFT)).child(problem)),
            );
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space(2.0))
            .child(said)
            .child(Self::calling(send, Call::SendUnsent(Some(id)), cx))
            .child(Self::calling(dismiss, Call::DismissUnsent(Some(id)), cx))
    }
}

impl Render for UnsentList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unsent = self.store.read(cx).state.redundancy.unsent.clone();
        let sendable = unsent.iter().any(|unsent| unsent.problem.is_none());
        let title = t!("redundancy.unsent.title");
        let dismiss_all = outline("unsent-dismiss-all", true).small(t!("redundancy.unsent.dismiss_all"));
        let send_all = outline("unsent-send-all", true).small(t!("redundancy.unsent.send_all"));
        let heading = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(space(2.0))
            .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
            .child(Self::calling(dismiss_all, Call::DismissUnsent(None), cx))
            .child(Self::calling(send_all, Call::SendUnsent(None), cx).disabled(!sendable));
        let rows = unsent.iter().map(|unsent| Self::row(unsent, cx).into_any_element()).collect::<Vec<_>>();
        let height = (window.viewport_size().height - px(OTHERS)).clamp(px(ROW), px(MOST));
        let list = div()
            .id("unsent-scroll")
            .flex()
            .flex_col()
            .gap(space(1.5))
            // (Room for the scrollbar.)
            .pr(space(3.0))
            .max_h(height)
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .children(rows);
        div()
            .id("unsent")
            .role(Role::Region)
            .aria_label(title)
            .flex()
            .flex_none()
            .flex_col()
            .w_full()
            .gap(space(2.0))
            .px(space(5.0))
            .py(space(2.5))
            .text(text::SM)
            .bg(rgb(color::PANEL))
            .border_b_1()
            .border_color(rgb(color::LINE))
            .child(heading)
            .child(
                div()
                    .relative()
                    .child(smooth_wheel("unsent-wheel", &self.scroll))
                    .child(scroll_scope(&self.scroll, list))
                    .children(native_scrollbar(&self.scroll)),
            )
            .test_support()
    }
}
