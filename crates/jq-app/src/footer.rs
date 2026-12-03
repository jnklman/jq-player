//! The footer (`app/src/components/Footer.svelte`). Foundation: the number of cues, until the region is ported.

use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Window, div, px, rgb};

use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};

pub struct Footer {
    store: Entity<Store>,
}

impl Footer {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }
}

impl Render for Footer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cues = self.store.read(cx).show.as_ref().map_or(0, |show| show.cues().len());
        div()
            .flex()
            .flex_none()
            .gap(space(4.0))
            .h(px(28.0))
            .px(space(5.0))
            .items_center()
            .text(text::XS)
            .text_color(rgb(color::MUTED_FOREGROUND))
            .border_t_1()
            .border_color(rgb(color::LINE))
            .child(t!("status.cues", count = cues))
    }
}
