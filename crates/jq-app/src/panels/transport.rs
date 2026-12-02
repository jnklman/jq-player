//! Transport (`app/src/components/Transport.svelte`): GO, the next cue and the global stops.
//! Foundation: GO and STOP ALL only, until the region is ported.

use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, FontWeight, Pixels, SharedString, Stateful, Window, div, px, rgb};
use jq_core::Action;

use super::PanelId;
use super::frame::PanelFrame;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{color, radius, space};

pub struct Transport {
    store: Entity<Store>,
}

impl Transport {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }

    fn act(&self, action: Action, cx: &Context<Self>) {
        self.store.read(cx).act(action);
    }
}

impl Render for Transport {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.store.read(cx).state;
        let armed = state.playhead_armed && state.playhead.is_some();
        PanelFrame::new(PanelId::Transport.title()).fit().child(
            div()
                .flex()
                .gap(space(3.0))
                .p(space(4.0))
                .child(
                    button("go", t!("action.go"), color::GO, color::GO_FG, px(160.0), armed)
                        .on_click(cx.listener(|this, _, _, cx| this.act(Action::Go, cx))),
                )
                .child(
                    button("stop", t!("action.stop_all"), color::STOP, color::STOP_FG, px(120.0), true)
                        .on_click(cx.listener(|this, _, _, cx| this.act(Action::StopAll, cx))),
                ),
        )
    }
}

fn button(
    id: &'static str,
    label: impl Into<SharedString>,
    background: u32,
    foreground: u32,
    width: Pixels,
    enabled: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(width)
        .h(px(56.0))
        .rounded(radius::LG)
        .bg(rgb(background))
        .text_color(rgb(foreground))
        .font_weight(FontWeight::BOLD)
        .when(!enabled, |this| this.opacity(0.4))
        .cursor_pointer()
        .child(label.into())
}
