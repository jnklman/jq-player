//! The tabs of the soundboard's pages, above the grid.

use gpui_kit::base::{Tab, Tabs};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, FontWeight, MouseButton, SharedString, canvas, div, px, rgb};

use super::cells::{inner_ring, scrolls};
use super::dragging::Dragged;
use super::{PAD, Soundboard, page_name};
use crate::assets::Icon;
use crate::board::{self, Pick};
use crate::i18n::t;
use crate::panels::cues::status::is_running;
use crate::theme::{StyleExt, alpha, color, radius, space, text};
use crate::widgets::{Tip, TipExt, parse_hex};

impl Soundboard {
    /// The pages' tabs, with "+" for another while editing. `None` while there is nothing to choose.
    pub(super) fn tab_row(&mut self, editing: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let store = self.store.read(cx);
        let show = store.show.as_ref()?;
        let pages = show.pages();
        if pages.is_empty() || (!editing && pages.len() < 2) {
            return None;
        }
        let open = store.open_page().map(|page| page.id);
        if self.scrolled_tab != open {
            self.scrolled_tab = open;
            if let Some(at) = pages.iter().position(|page| Some(page.id) == open) {
                self.tabs_scroll.scroll_to_item(at);
            }
        }
        let keyboard = crate::widgets::keyboard_input(cx);
        let count = pages.len();
        let tabs: Vec<_> = pages
            .iter()
            .enumerate()
            .map(|(i, page)| {
                let id = page.id;
                let name = page_name(page, i);
                let selected = Some(id) == open;
                let sounding = page
                    .buttons
                    .iter()
                    .filter(|button| button.own_cue().is_some_and(|cue| is_running(cue, &store.state)))
                    .count();
                let label = if sounding > 0 {
                    format!("{name}, {}", t!("active.count_active", count = sounding))
                } else {
                    name.clone()
                };
                let dot = page
                    .color
                    .as_deref()
                    .and_then(parse_hex)
                    .map(|colour| div().flex_none().size(space(2.0)).rounded(radius::FULL).bg(colour));
                let running = (sounding > 0).then(|| {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .min_w(px(18.0))
                        .h(px(18.0))
                        .px(px(4.0))
                        .rounded(radius::FULL)
                        .bg(rgb(color::GO_BG))
                        .mono()
                        .text(text::arbitrary(11.0))
                        .text_color(rgb(color::FG))
                        .child(sounding.to_string())
                });
                let key = page.hotkey.as_ref().map(|key| {
                    div()
                        .flex_none()
                        .mono()
                        .text(text::arbitrary(11.0))
                        .text_color(rgb(color::DIM))
                        .child(crate::keys::key_text(key))
                });
                let places = self.tabs.clone();
                let (choose, menu, dropped) = (self.store.clone(), self.store.clone(), self.store.clone());
                let pressed = self.store.clone();
                Tab::new(("board-tab", i))
                    .selected(selected)
                    .set_position(i + 1, count)
                    .accessibility_label(SharedString::from(label))
                    .on_click(move |_, _, cx| {
                        choose.update(cx, |store, cx| board::open_page(store, id, editing, cx))
                    })
                    // Also while other fingers hold buttons.
                    .when(!editing, |this| {
                        this.touch_press(scrolls(&self.tabs_scroll)).on_touch_press(move |_, _, cx| {
                            pressed.update(cx, |store, cx| board::open_page(store, id, false, cx))
                        })
                    })
                    .when(editing, |this| {
                        this.on_mouse_down(MouseButton::Right, move |_, _, cx| {
                            menu.update(cx, |store, cx| board::open_page(store, id, true, cx))
                        })
                        .drag_over::<Dragged>(|style, _, _, _| style.bg(alpha(color::PRIMARY, 0.25)))
                        .on_drop(move |drag: &Dragged, _, cx| {
                            let button = drag.0;
                            dropped.update(cx, |store, cx| board::move_to_page(store, button, id, cx));
                        })
                    })
                    .relative()
                    .flex_none()
                    .gap(space(1.5))
                    .h(space(8.0))
                    .px(space(3.0))
                    .rounded(radius::MD)
                    .text(text::arbitrary(13.0))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(selected, |this| this.bg(rgb(color::MODE)).font_weight(FontWeight::SEMIBOLD))
                    .when(!selected, |this| {
                        this.text_color(rgb(color::MUTED_FOREGROUND))
                            .hover(|style| style.bg(rgb(color::HOVER)).text_color(rgb(color::FG_2)))
                    })
                    .when(editing && store.board == Some(Pick::Page(id)), |this| {
                        this.shadow(vec![inner_ring(color::PRIMARY, 1.0)])
                    })
                    .when(keyboard, |this| {
                        this.focus(|style| style.shadow(vec![inner_ring(color::RING, 2.0)]))
                    })
                    .children(dot)
                    .child(name)
                    .children(key)
                    .children(running)
                    .child(
                        canvas(
                            move |bounds, _, _| _ = places.borrow_mut().insert(id, bounds),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
            })
            .collect();
        let bar = Tabs::new("board-tabs")
            .key_context(crate::widgets::ROW)
            .aria_label(t!("board.pages"))
            .flex()
            .min_w_0()
            .gap(space(0.5))
            .overflow_x_scroll()
            .track_scroll(&self.tabs_scroll)
            .children(tabs);
        let more = editing.then(|| {
            let store = self.store.clone();
            crate::widgets::icon_button("board-add-page", Icon::Plus, 14.0, true)
                .flex_none()
                .accessibility_label(t!("board.add_page"))
                .with_tip(Tip::new(t!("board.add_page")))
                .on_click(move |_, _, cx| store.update(cx, board::add_page))
        });
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space(1.0))
                .px(px(PAD))
                .pt(space(2.0))
                .child(bar)
                .children(more)
                .into_any_element(),
        )
    }
}
