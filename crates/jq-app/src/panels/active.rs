//! Running cues (`app/src/components/active/`). Foundation: number, title, time and progress of each running
//! cue, until the region is ported.

use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, FontWeight, Window, div, rgb};

use super::PanelId;
use super::frame::PanelFrame;
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{clock, progress};

pub struct ActiveCues {
    store: Entity<Store>,
}

impl ActiveCues {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }
}

impl Render for ActiveCues {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let show = store.show.as_ref();
        PanelFrame::new(PanelId::Active.title()).children(store.state.active.iter().map(|active| {
            let row = show.and_then(|show| show.cue(active.cue));
            let (number, title) =
                row.map_or((String::new(), String::new()), |row| (row.number.clone(), row.title.clone()));
            div()
                .flex()
                .flex_col()
                .gap(space(1.0))
                .px(space(3.0))
                .py(space(2.0))
                .border_b_1()
                .border_color(rgb(color::ROW_LINE))
                .child(
                    div()
                        .flex()
                        .gap(space(2.0))
                        .child(div().mono().font_weight(FontWeight::SEMIBOLD).child(number))
                        .child(div().flex_1().truncate().child(title))
                        .child(
                            div()
                                .mono()
                                .text(text::XS)
                                .text_color(rgb(color::FG_2))
                                .child(clock(active.elapsed)),
                        ),
                )
                .child(progress(active.progress, if active.paused { color::PAUSE } else { color::PROGRESS }))
        }))
    }
}
