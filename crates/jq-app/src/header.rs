//! The header (`app/src/components/Header.svelte`). Foundation: the show's name and its unsaved mark, until the
//! region is ported.

use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, FontWeight, Window, div, px, rgb};

use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};

pub struct Header {
    store: Entity<Store>,
}

impl Header {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }
}

impl Render for Header {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show = self.store.read(cx).show.as_ref();
        let (name, dirty) =
            show.map_or((String::new(), false), |show| (show.view.name.clone(), show.view.dirty));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space(3.0))
            .h(px(56.0))
            .px(space(5.0))
            .border_b_1()
            .border_color(rgb(color::LINE))
            .child(div().text(text::LG).font_weight(FontWeight::SEMIBOLD).child(name))
            .when(dirty, |this| this.child(div().size(px(8.0)).rounded(radius::FULL).bg(rgb(color::FADE))))
    }
}
