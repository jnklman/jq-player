//! The soundboard: the show's buttons on a grid, on pages. The tabs of the pages are above the grid, "Fade board" in the
//! title row, in edit mode after a toolbar of its own (add, clipboard).
//!
//! - Show mode: a press starts the button's cue or does its action at once, not on release (the GO lockout does not apply); a cue with a
//!   release trigger is released when the press ends, wherever the pointer is then. A finger presses like the mouse;
//!   where the grid scrolls, it presses when it has rested for a moment or lifts, and scrolls when it moves before.
//!   Several fingers press and hold several buttons, each by itself, and reach the tabs and the title row's buttons
//!   meanwhile. Enter and Space hold the focused button in the same way. The tabs open their page.
//! - Edit mode: a press selects a button or an empty cell, a tab its page, and the inspector shows it; the selected
//!   button has a play button. A button is dragged by its grip to another cell (swapping with what is there) or onto a
//!   tab (the first free cell of that page): a copy of it follows the pointer, and the grid shows it faded where it
//!   would go. Audio files dropped on a cell fill it and the next free ones. A right click, or the Menu key, opens
//!   what can be done with the selection ([`menu`]).
//!
//! The cells grow with the panel and keep their places at every size; below [`look::LEAST`] the grid scrolls. How a
//! button looks is [`look`].

mod cells;
mod dragging;
mod look;
pub mod menu;
mod presses;
mod tabs;

use std::cell::{Cell as Shared, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, Context, Entity, FontWeight, Pixels, Point, ScrollHandle, Subscription,
    Window, WindowId, div, point, px,
};
use jq_core::Action;
use jq_show::{BoardPage, ButtonId, Cell, PageId};

use self::dragging::{Dragging, cell_size};
use self::look::ButtonLook;
use self::presses::{Pressed, Presser};
use super::PanelId;
use super::cues::drag::{self, FileDrop};
use super::cues::entries::{Clipboard, clipboard_buttons};
use super::cues::status::is_running;
use super::frame::{PanelFrame, in_panel_window, inner_corner};
use crate::assets::Icon;
use crate::board::{self, BoardCell, Pick};
use crate::i18n::t;
use crate::panel_windows::CHROME;
use crate::store::{Store, StoreEvent};
use crate::theme::{color, space};
use crate::widgets::{
    HoverBar, HoverBarExt, MenuExt, Tip, TipExt, clear_outline, clear_outline_content, context_menu,
    measured_width, outline_icon, scroll_scope, smooth_wheel,
};

/// Widths (px) from which the title row has its buttons in one row with their full names, in edit and in show mode; below,
/// "Fade board" and "Stop board" are only "Fade" and "Stop".
pub const EDIT_ROW: f32 = 590.0;
pub const SHOW_ROW: f32 = 390.0;
/// The width (px) of the title row in edit mode with the short names.
pub const BRIEF_ROW: f32 = 480.0;
/// Between the cells, and around the grid.
const GAP: f32 = 12.0;
const PAD: f32 = 12.0;

/// A page's name, or its number where it has none.
pub fn page_name(page: &BoardPage, index: usize) -> String {
    if page.name.trim().is_empty() { t!("board.page_number", number = index + 1) } else { page.name.clone() }
}

pub struct Soundboard {
    store: Entity<Store>,
    scroll: ScrollHandle,
    tabs_scroll: ScrollHandle,
    /// The page whose tab was last scrolled into view.
    scrolled_tab: Option<PageId>,
    bar: HoverBar,
    /// The panel's width as last drawn.
    width: Option<Pixels>,
    /// One per finger and key.
    pressed: Vec<Pressed>,
    /// A button being dragged (edit mode).
    dragging: Option<Dragging>,
    /// The dragged button is over the grid, for its copy.
    over_grid: Rc<Shared<bool>>,
    /// A button let go in a cell of a page, shown there until the show's answer: the show's revision before.
    moved: Option<(u64, ButtonId, PageId, Cell)>,
    /// Audio files dragged over the window (edit mode).
    files: FileDrop,
    /// The cell cues dragged from the list would go to.
    from_list: Option<BoardCell>,
    /// The window the panel was last drawn in.
    window: WindowId,
    /// Where the grid was drawn (window).
    grid: Rc<Shared<Bounds<Pixels>>>,
    /// Where the tabs were drawn, for the Menu key.
    tabs: Rc<RefCell<HashMap<PageId, Bounds<Pixels>>>>,
    /// The Menu key was pressed: the context menu opens at the selection with the next frame.
    menu_key: bool,
    _subscriptions: Vec<Subscription>,
}

impl Soundboard {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let list_drag = board::list_drag(cx);
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&store, |this, store, event, cx| match *event {
                StoreEvent::CueMenu if store.read(cx).board.is_some() => {
                    this.menu_key = true;
                    cx.notify();
                }
                StoreEvent::ClickKeyUp(key) => this.let_go(Presser::Key(key), cx),
                _ => {}
            }),
            // The window lost the focus: nothing may tell when the press ends.
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.let_all_go(cx);
                }
            }),
            // Nor once the panel is gone (hidden, moved to another window).
            cx.on_release(|this, cx| {
                this.release_all(cx);
            }),
            cx.observe(&list_drag, |this, shared, cx| this.cues_dragged(&shared, cx)),
        ];
        Self {
            store,
            width: None,
            scroll: ScrollHandle::new(),
            tabs_scroll: ScrollHandle::new(),
            scrolled_tab: None,
            bar: HoverBar::default(),
            pressed: Vec::new(),
            dragging: None,
            over_grid: Rc::default(),
            moved: None,
            files: FileDrop::default(),
            from_list: None,
            window: window.window_handle().window_id(),
            grid: Rc::default(),
            tabs: Rc::default(),
            menu_key: false,
            _subscriptions: subscriptions,
        }
    }

    fn editing(&self, cx: &App) -> bool {
        self.store.read(cx).editing()
    }

    /// Where the Menu key opens the menu: at the selected cell, or under the selected page's tab.
    fn menu_point(&self, cx: &App) -> Point<Pixels> {
        let store = self.store.read(cx);
        let grid = self.grid.get();
        match (store.board, store.open_page()) {
            (Some(Pick::Page(page)), _) => {
                self.tabs.borrow().get(&page).map_or(grid.origin, |tab| tab.bottom_left())
            }
            (_, Some(page)) => {
                let cell = store.picked_cell().map_or(Cell::new(0, 0), |at| at.cell);
                let (width, height) = cell_size(grid, page.columns, page.rows);
                let along = |index: u8, size: f32| px(f32::from(index) * (size + GAP) + size / 2.0);
                grid.origin + point(along(cell.column, width), along(cell.row, height))
            }
            _ => grid.origin,
        }
    }

    /// The edit mode's buttons, all of the soundboard only: the add menu and the clipboard, for the selected button or
    /// cell, else the first free one.
    fn edit_buttons(&self, cx: &App) -> Vec<AnyElement> {
        let store = self.store.clone();
        let add = outline_icon("board-add", Icon::Plus, true)
            .accessibility_label(t!("board.add"))
            .with_tip(Tip::new(t!("board.add")))
            .menu(Anchor::TopRight, move |menu, _, cx| {
                let at = board::target_cell(store.read(cx));
                menu::add_entries(menu.accessibility_label(t!("board.add")), &store, at, cx)
            });
        let button = self.store.read(cx).picked_button().map(|(_, button)| button);
        let own = button.is_some_and(|button| button.own_cue().is_some());
        let clipboard = clipboard_buttons(
            &self.store,
            Clipboard {
                ids: [
                    "board-copy",
                    "board-cut",
                    "board-paste",
                    "board-paste-more",
                    "board-duplicate",
                    "board-delete",
                ],
                copy: (button.is_some_and(|button| button.cue_id().is_some()), board::copy),
                cut: (own, |store, cx| board::remove(store, true, cx)),
                paste: |store, cx| board::paste(store, false, cx),
                paste_linked: |store, cx| board::paste(store, true, cx),
                can_replace: board::can_cut,
                replace: |store, cx| board::paste_over(store, false, cx),
                swap: |store, cx| board::paste_over(store, true, cx),
                duplicate: (button.is_some(), |store, cx| board::duplicate(store, false, cx)),
                delete: (button.is_some(), |store, cx| board::remove(store, false, cx)),
            },
            cx,
        );
        vec![add.into_any_element(), clipboard.into_any_element()]
    }

    /// "Fade board" and "Stop board", in edit mode after its own buttons.
    fn actions(&self, window: &Window, cx: &App) -> impl IntoElement {
        let chrome = if in_panel_window(window, cx) { CHROME } else { 0.0 };
        let full = chrome + if self.editing(cx) { EDIT_ROW } else { SHOW_ROW };
        let short = self.width.is_some_and(|width| f32::from(width) < full);
        // The full name is the accessible one either way.
        let shown = |name: &String, brief: String| if short { brief } else { name.clone() };
        let now = self.store.read(cx);
        let sounding = now
            .show
            .as_ref()
            .is_some_and(|show| show.view.show.board_cues().any(|cue| is_running(cue, &now.state)));
        // As the buttons of the running cues.
        let all = |id: &'static str,
                   tint: u32,
                   line: u32,
                   name: String,
                   brief: String,
                   tip: String,
                   action: Action| {
            let (store, pressed) = (self.store.clone(), self.store.clone());
            clear_outline(id, tint, line, sounding)
                // Also while other fingers hold buttons, then as the finger comes down.
                .when(sounding, |this| {
                    this.touch_press(false).on_touch_press(move |_, _, cx| pressed.read(cx).act(action))
                })
                .px(space(3.0))
                .font_weight(FontWeight::SEMIBOLD)
                .accessibility_label(name.clone())
                .with_tip(Tip::new(tip))
                .on_click(move |_, _, cx| store.read(cx).act(action))
                .child(clear_outline_content().child(shown(&name, brief)))
        };
        let fade = all(
            "board-fade",
            color::FADE,
            color::FADE_LINE,
            t!("board.fade"),
            t!("type.fade"),
            t!("board.fade_tip"),
            Action::FadeBoard,
        );
        let stop = all(
            "board-stop",
            color::STOP_SOFT,
            color::STOP_LINE,
            t!("board.stop"),
            t!("type.stop"),
            t!("board.stop_tip"),
            Action::StopBoard,
        );
        let edit_buttons = if self.editing(cx) { self.edit_buttons(cx) } else { Vec::new() };
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(space(1.5))
            // Only where the window has no room for the panel's least width; in show mode the height is the grid's.
            .when(!edit_buttons.is_empty(), |this| this.flex_wrap())
            .children(edit_buttons)
            .child(fade)
            .child(stop)
    }
}

impl Render for Soundboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window = window.window_handle().window_id();
        let editing = self.editing(cx);
        if !editing {
            self.files.drag = None;
        }
        // Let go elsewhere, or show mode.
        if !editing || !cx.has_active_drag() {
            self.dragging = None;
        }
        let revision = self.store.read(cx).show.as_ref().map(|show| show.revision);
        if self.moved.is_some_and(|(before, ..)| Some(before) != revision) {
            self.moved = None;
        }
        let shown = {
            let now = self.store.read(cx);
            now.show.as_ref().zip(now.open_page()).map(|(show, page)| {
                let page = self.shown_page(show, page);
                let looks: HashMap<ButtonId, ButtonLook> = page
                    .buttons
                    .iter()
                    .map(|button| (button.id, ButtonLook::of(button, show, &now.state)))
                    .collect();
                (page, looks)
            })
        };
        let tabs = self.tab_row(editing, cx);
        let content = match &shown {
            Some((page, looks)) => self.grid(page, looks, editing, window, cx),
            None => self.no_pages(editing),
        };
        let scroller = scroll_scope(
            &self.scroll,
            div().id("board-scroll").size_full().overflow_scroll().track_scroll(&self.scroll).child(content),
        );
        let now = Instant::now();
        let area = div()
            .id("board-area")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(smooth_wheel("board-wheel", &self.scroll).both_ways())
            .child(scroller)
            .children(self.bar.scrollbar(&self.scroll, now))
            .children(self.bar.sideways_scrollbar(&self.scroll, now))
            .hover_bar(|this: &mut Self| &mut this.bar, cx);
        let area = if editing { FileDrop::watch(area, |this: &mut Self| &mut this.files, cx) } else { area };
        let listeners =
            editing.then(|| self.files.listeners(|this: &mut Self| &mut this.files, Self::files_dropped, cx));
        let files = self.files.drag.is_some();
        let bottom = inner_corner(window, cx);
        let zone = drag::drop_zone("board", files, self.files.over().is_some(), bottom, None, window, cx);
        let open_at = std::mem::take(&mut self.menu_key).then(|| self.menu_point(cx));
        let menu_store = self.store.clone();
        // In edit mode only, over the tabs and the grid.
        let body = context_menu("board-menu", move |menu, _, cx| menu::board_menu(menu, &menu_store, cx))
            .enabled(editing)
            .open_at(open_at)
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(measured_width(|this: &mut Self| &mut this.width, cx))
            .children(tabs)
            .child(area.children(listeners).children(zone))
            .child(self.release_listener(cx));
        PanelFrame::new(PanelId::Soundboard.title())
            .panel(PanelId::Soundboard)
            .actions(self.actions(window, cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests;
