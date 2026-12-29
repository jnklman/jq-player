//! The messages of MIDI and OSC cues that the other computer may not have sent before this one took over, in the
//! redundancy popover. Each is sent or dismissed by hand, or all at once. No key presses anything in it.

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    ClickEvent, Context, Entity, FontWeight, Render, Role, Subscription, TestSupportExt, Window, div, rgb,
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
use crate::widgets::{Button, by_key, ghost, outline};

pub struct UnsentList {
    store: Entity<Store>,
    _observe: Subscription,
}

impl UnsentList {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, _observe: observe }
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
        let said = div()
            .flex()
            .flex_1()
            .flex_col()
            .min_w_0()
            .child(div().truncate().text(text::XS).font_weight(FontWeight::MEDIUM).child(name))
            .child(div().truncate().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(message))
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unsent = self.store.read(cx).state.redundancy.unsent.clone();
        let sendable = unsent.iter().any(|unsent| unsent.problem.is_none());
        let title = t!("redundancy.unsent.count", count = unsent.len());
        let dismiss_all = outline("unsent-dismiss-all", true).small(t!("redundancy.unsent.dismiss_all"));
        let send_all = outline("unsent-send-all", true).small(t!("redundancy.unsent.send_all"));
        let heading = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(2.0))
            .child(
                div()
                    .flex_1()
                    .text(text::XS)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(color::FADE_SOFT))
                    .child(title.clone()),
            )
            // Together in one row, under the title where that leaves no room.
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(space(2.0))
                    .child(Self::calling(dismiss_all, Call::DismissUnsent(None), cx))
                    .child(Self::calling(send_all, Call::SendUnsent(None), cx).disabled(!sendable)),
            );
        let rows = unsent.iter().map(|unsent| Self::row(unsent, cx).into_any_element()).collect::<Vec<_>>();
        div()
            .id("unsent")
            .role(Role::Region)
            .aria_label(title)
            .flex()
            .flex_col()
            .gap(space(2.0))
            .pt(space(3.0))
            .border_t_1()
            .border_color(rgb(color::LINE))
            .child(heading)
            .children(rows)
            .test_support()
    }
}
