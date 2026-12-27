//! The messages of MIDI and OSC cues that the other computer may not have sent before this one took over: a list behind a
//! button of the bar, so that it never covers the controls by itself. Each is sent or dismissed by hand, or all at once.

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Render,
    ScrollHandle, Subscription, TestSupportExt, Window, div, rgb,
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
use crate::widgets::{ghost, outline, scrolling_panel};

pub struct UnsentList {
    store: Entity<Store>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _observe: Subscription,
}

impl EventEmitter<DismissEvent> for UnsentList {}

impl Focusable for UnsentList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl UnsentList {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, store, cx| {
            let state = &store.read(cx).state.redundancy;
            if state.unsent.is_empty() || !state.phase.leads() {
                cx.emit(DismissEvent);
            }
            cx.notify();
        });
        Self { store, focus: cx.focus_handle(), scroll: ScrollHandle::new(), _observe: observe }
    }

    fn call(&self, call: Call, cx: &mut Context<Self>) {
        self.store.read(cx).send(|reply| Request::Redundancy(call, reply), cx);
    }

    fn row(&self, unsent: &Unsent, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = unsent.id;
        let name = cue_name(&unsent.name);
        let problem = unsent.problem.as_ref().map(detail_text);
        let send = outline(("unsent-send", id as usize), problem.is_none())
            .small(t!("redundancy.unsent.send"))
            .accessibility_label(format!("{}: {name}", t!("redundancy.unsent.send")))
            .on_click(cx.listener(move |this, _, _, cx| this.call(Call::SendUnsent(Some(id)), cx)));
        let dismiss = ghost(("unsent-dismiss", id as usize), true)
            .with_icon(Icon::X, 14.0, format!("{}: {name}", t!("redundancy.unsent.dismiss")))
            .on_click(cx.listener(move |this, _, _, cx| this.call(Call::DismissUnsent(Some(id)), cx)));
        let said = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
            .child(div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(format!(
                "{} · {}",
                clock(unsent.at),
                message_text(&unsent.message)
            )))
            .children(
                problem.map(|problem| div().text(text::XS).text_color(rgb(color::STOP_SOFT)).child(problem)),
            );
        div().flex().items_center().gap(space(2.0)).child(said).child(send).child(dismiss)
    }
}

impl Render for UnsentList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unsent = self.store.read(cx).state.redundancy.unsent.clone();
        let sendable = unsent.iter().any(|unsent| unsent.problem.is_none());
        let title = t!("redundancy.unsent.title");
        let heading = div().font_weight(FontWeight::SEMIBOLD).child(title.clone()).into_any_element();
        let rows = unsent.iter().map(|unsent| self.row(unsent, cx).into_any_element()).collect::<Vec<_>>();
        let all = div()
            .flex()
            .justify_end()
            .gap(space(2.0))
            .border_t_1()
            .border_color(rgb(color::LINE))
            .pt(space(3.0))
            .child(
                outline("unsent-dismiss-all", true)
                    .small(t!("redundancy.unsent.dismiss_all"))
                    .on_click(cx.listener(|this, _, _, cx| this.call(Call::DismissUnsent(None), cx))),
            )
            .child(
                outline("unsent-send-all", true)
                    .small(t!("redundancy.unsent.send_all"))
                    .disabled(!sendable)
                    .on_click(cx.listener(|this, _, _, cx| this.call(Call::SendUnsent(None), cx))),
            )
            .into_any_element();
        let content = [heading].into_iter().chain(rows).chain([all]);
        scrolling_panel("unsent", title, &self.focus, &self.scroll, content, cx)
            .w(space(105.0))
            .test_support()
    }
}
