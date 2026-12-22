//! The soundboard: the show's buttons on a grid, on pages. The tabs of the pages are above the grid, "Fade board" in the
//! title row.
//!
//! - Show mode: a press starts the button's cue or does its action at once, not on release (the GO lockout does not apply); a cue with a
//!   release trigger is released when the press ends, wherever the pointer is then. A finger presses like the mouse;
//!   where the grid scrolls, it presses when it has rested for a moment or lifts, and scrolls when it moves before.
//!   Several fingers press and hold several buttons, each by itself, and reach the tabs and the title row's buttons
//!   meanwhile. The tabs open their page.
//! - Edit mode: a press selects a button or an empty cell, a tab its page, and the inspector shows it; the selected
//!   button has a play button. A button is dragged by its grip to another cell (swapping with what is there) or onto a
//!   tab (the first free cell of that page): a copy of it follows the pointer, and the grid shows it faded where it
//!   would go. Audio files dropped on a cell fill it and the next free ones. A right click, or the Menu key, opens
//!   what can be done with the selection ([`menu`]).
//!
//! The cells grow with the panel and keep their places at every size; below [`look::LEAST`] the grid scrolls. How a
//! button looks is [`look`].

mod look;
pub mod menu;

use std::cell::{Cell as Shared, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::base::{Button as BaseButton, Tab, Tabs};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, BoxShadow, ClickEvent, Context, CursorStyle, DispatchPhase,
    DragMoveEvent, ElementId, Entity, FontWeight, MouseButton, MouseUpEvent, Pixels, Point, ScrollHandle,
    SharedString, Subscription, TestSupportExt, TouchId, TouchPhase, TouchPressEvent, Window, WindowId,
    canvas, div, point, px, rgb,
};
use jq_core::Action;
use jq_core::press_of;
use jq_show::{BoardButton, BoardPage, ButtonId, Cell, CueId, PageId};

use self::look::{ButtonLook, Face, LEAST, Scale};
use super::PanelId;
use super::cues::drag::{self, FileDrag, FileDrop};
use super::cues::status::is_running;
use super::frame::{PanelFrame, in_panel_window};
use crate::assets::Icon;
use crate::board::{self, BoardCell, Pick};
use crate::commands::{self, Place};
use crate::i18n::t;
use crate::model::ShowModel;
use crate::store::{Store, StoreEvent};
use crate::theme::{StyleExt, alpha, color, radius, shadow, space, text};
use crate::widgets::{
    HoverBar, HoverBarExt, LEDGE, MenuExt, Tip, TipExt, clear_outline, clear_outline_content, context_menu,
    focus_handle, focus_outline, focus_visible, icon, ledge, outline, outline_content, outline_icon,
    parse_hex, scroll_scope, smooth_wheel, sunk,
};

/// Between the cells, and around the grid.
const GAP: f32 = 12.0;
const PAD: f32 = 12.0;

/// A page's name, or its number where it has none.
pub fn page_name(page: &BoardPage, index: usize) -> String {
    if page.name.trim().is_empty() { t!("board.page_number", number = index + 1) } else { page.name.clone() }
}

/// The cell of a `columns` × `rows` grid filling `bounds` that is at `at`, or the nearest one.
fn cell_at(bounds: Bounds<Pixels>, columns: u8, rows: u8, at: Point<Pixels>) -> Cell {
    let along = |at: Pixels, start: Pixels, size: Pixels, count: u8| {
        let step = (f32::from(size) + GAP) / f32::from(count.max(1));
        let index = (f32::from(at - start) + GAP / 2.0) / step;
        (index.max(0.0) as u8).min(count.saturating_sub(1))
    };
    Cell::new(
        along(at.x, bounds.origin.x, bounds.size.width, columns),
        along(at.y, bounds.origin.y, bounds.size.height, rows),
    )
}

/// The size of a cell of such a grid.
fn cell_size(bounds: Bounds<Pixels>, columns: u8, rows: u8) -> (f32, f32) {
    let along = |size: Pixels, count: u8| {
        let count = f32::from(count.max(1));
        (f32::from(size) - (count - 1.0) * GAP) / count
    };
    (along(bounds.size.width, columns), along(bounds.size.height, rows))
}

/// A button being dragged.
struct Dragged(ButtonId);

/// Where the button being dragged would go.
#[derive(Clone, Copy)]
struct Dragging {
    button: ButtonId,
    /// The cell under the pointer; `None` beside the grid, where the button stays in its own.
    over: Option<Cell>,
}

/// The page as it is with `button` (which may be from another page) in the cell `to`: what is there goes to the cell it
/// came from.
fn with_moved(page: &mut BoardPage, button: &BoardButton, to: Cell) {
    let from = page.buttons.iter().find(|each| each.id == button.id).map(|each| each.cell);
    let moved = BoardButton { cell: to, ..button.clone() };
    page.buttons.retain_mut(|each| {
        if each.id != button.id && each.cell == to {
            // To the other page where it came from there.
            let Some(from) = from else { return false };
            each.cell = from;
        }
        each.id != button.id
    });
    page.buttons.push(moved);
}

/// The copy of a dragged button that follows the pointer, held where it was pressed: the button in its size, lifted by
/// a shadow. Beside the grid it is see-through, so the tab it would be dropped on can be read under it.
struct Ghost {
    /// The window it is dragged in: GPUI draws what is dragged in every window, where the pointer last was there.
    window: WindowId,
    store: Entity<Store>,
    button: ButtonId,
    /// Its cell's.
    size: (f32, f32),
    over_grid: Rc<Shared<bool>>,
    _changes: Subscription,
}

impl Ghost {
    fn new(
        window: WindowId,
        store: Entity<Store>,
        button: ButtonId,
        size: (f32, f32),
        over_grid: Rc<Shared<bool>>,
        cx: &mut Context<Self>,
    ) -> Self {
        // The time left counts on.
        let changes = cx.observe(&store, |_, _, cx| cx.notify());
        Self { window, store, button, size, over_grid, _changes: changes }
    }
}

impl Render for Ghost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.window_handle().window_id() != self.window {
            return div();
        }
        let now = self.store.read(cx);
        let look = now.show.as_ref().and_then(|show| {
            let button = show.view.show.button(self.button)?;
            Some(ButtonLook::of(button, show, &now.state))
        });
        let (width, height) = self.size;
        let over_grid = self.over_grid.get();
        let scale = Scale::of(width, height);
        let button = look.map(|look| {
            let face = Face::of(&look);
            let mut shadows = shadow::xxl();
            shadows.push(ledge(face.ledge, px(0.0)));
            face_box(div(), &face, scale)
                .id("board-ghost")
                // The shadows lie under all of it, and would add up to less see-through.
                .map(|this| if over_grid { this.shadow(shadows) } else { this.opacity(0.4) })
                .children(look::content(&look, &face, scale, false, true))
                .child(look::grip(scale))
                .test_support()
        });
        // Drawn from where the grip is, at the button's right.
        let left = look::grip_size(scale) - px(width);
        div().child(div().absolute().top_0().left(left).w(px(width)).h(px(height)).children(button))
    }
}

/// The box of a button, on its face.
fn face_box<E: Styled>(element: E, face: &Face, scale: Scale) -> E {
    element
        .size_full()
        .relative()
        .flex()
        .flex_col()
        .items_start()
        .justify_between()
        .overflow_hidden()
        .rounded(radius::LG)
        .bg(face.fill)
        .p(scale.pad)
}

/// A button pressed in show mode.
#[derive(Clone, Copy)]
struct Pressed {
    /// The finger that presses it; `None`: the mouse, which the first finger is too.
    finger: Option<TouchId>,
    button: ButtonId,
    /// The cue to release when the press ends.
    release: Option<CueId>,
}

pub struct Soundboard {
    store: Entity<Store>,
    scroll: ScrollHandle,
    tabs_scroll: ScrollHandle,
    /// The page whose tab was last scrolled into view.
    scrolled_tab: Option<PageId>,
    bar: HoverBar,
    /// One per finger.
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
            cx.subscribe(&store, |this, store, event, cx| {
                if *event == StoreEvent::CueMenu && store.read(cx).board.is_some() {
                    this.menu_key = true;
                    cx.notify();
                }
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

    /// Show mode: a press starts the button's cue or does its action. One whose cue was deleted does too: the runner
    /// says that it is gone, as for a key. `release`: the cue to release when the press ends.
    fn press(
        &mut self,
        finger: Option<TouchId>,
        button: ButtonId,
        does: Action,
        release: Option<CueId>,
        cx: &mut Context<Self>,
    ) {
        self.let_go(finger, cx);
        self.store.read(cx).act(does);
        self.pressed.push(Pressed { finger, button, release });
        cx.notify();
    }

    /// The press of `finger` ended. A cue that another finger still holds goes on.
    fn let_go(&mut self, finger: Option<TouchId>, cx: &mut Context<Self>) {
        let Some(at) = self.pressed.iter().position(|pressed| pressed.finger == finger) else {
            return;
        };
        let ended = self.pressed.remove(at);
        let held = self.pressed.iter().any(|pressed| pressed.release == ended.release);
        if let Some(cue) = ended.release.filter(|_| !held) {
            self.store.read(cx).act(Action::ReleaseCue(cue));
        }
        cx.notify();
    }

    /// Every press ended.
    fn let_all_go(&mut self, cx: &mut Context<Self>) {
        if self.release_all(cx) {
            cx.notify();
        }
    }

    /// Releases every cue that is held; whether anything was pressed.
    fn release_all(&mut self, cx: &App) -> bool {
        let pressed = std::mem::take(&mut self.pressed);
        let mut released = Vec::new();
        for cue in pressed.iter().filter_map(|pressed| pressed.release) {
            if !released.contains(&cue) {
                released.push(cue);
                self.store.read(cx).act(Action::ReleaseCue(cue));
            }
        }
        !pressed.is_empty()
    }

    /// The cell of the open page that shows at `at` (window), or the nearest one of the grid there.
    fn cell_under(&self, at: Point<Pixels>, cx: &App) -> Option<Cell> {
        let page = self.store.read(cx).open_page()?;
        let grid = self.grid.get();
        (grid.contains(&at) && self.scroll.bounds().contains(&at))
            .then(|| cell_at(grid, page.columns, page.rows, at))
    }

    /// Cues of the list dragged by their handles moved: the cell under the pointer is where they would go, in edit
    /// mode and in this window. It is told to the list, which adds them there when they are let go.
    fn cues_dragged(&mut self, shared: &Entity<board::ListDrag>, cx: &mut Context<Self>) {
        let here = self.window;
        let target = shared.read(cx).over.as_ref().filter(|over| over.window == here).and_then(|over| {
            let page = self.store.read(cx).open_page()?.id;
            let cell = self.cell_under(over.at, cx).filter(|_| self.editing(cx))?;
            Some(BoardCell { page: Some(page), cell })
        });
        let before = shared.read(cx).over.as_ref().and_then(|over| over.target);
        if before != target {
            // Without telling the observers: only this one draws it.
            shared.update(cx, |shared, _| {
                if let Some(over) = shared.over.as_mut() {
                    over.target = target;
                }
            });
        }
        // Drawn again once they leave as well.
        if before != target || self.from_list != target {
            self.from_list = target;
            cx.notify();
        }
    }

    /// The pointer moved with a button: it shows in the cell there.
    fn drag_moved(&mut self, e: &DragMoveEvent<Dragged>, window: &mut Window, cx: &mut Context<Self>) {
        if cx.active_drag_cursor_style() != Some(CursorStyle::ClosedHand) {
            cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
        }
        let over = self.cell_under(e.event.position, cx);
        self.over_grid.set(over.is_some());
        if let Some(dragging) = self.dragging.as_mut().filter(|dragging| dragging.over != over) {
            dragging.over = over;
            cx.notify();
        }
    }

    /// A button let go in a cell: it goes there, and shows there until the show's answer.
    fn dropped(&mut self, button: ButtonId, page: PageId, cell: Cell, cx: &mut Context<Self>) {
        self.dragging = None;
        cx.notify();
        let now = self.store.read(cx);
        let Some(show) = now.show.as_ref() else { return };
        let stays = |on: &BoardPage| on.at(cell).is_some_and(|there| there.id == button);
        if show.view.show.page(page).is_none_or(stays) {
            return;
        }
        self.moved = Some((show.revision, button, page, cell));
        let this = cx.entity().downgrade();
        self.store.update(cx, |store, cx| {
            board::move_button_or(store, button, page, cell, cx, move |cx| {
                let _ = this.update(cx, |this, cx| {
                    this.moved = None;
                    cx.notify();
                });
            })
        });
    }

    /// The open page as it is shown: with a dragged button where it would go, or one let go where it went.
    fn shown_page(&self, show: &ShowModel, page: &BoardPage) -> BoardPage {
        let mut page = page.clone();
        let to = match (self.dragging, self.moved) {
            (Some(Dragging { button, over }), _) => over.map(|cell| (button, cell)),
            (None, Some((_, button, on, cell))) => (on == page.id).then_some((button, cell)),
            (None, None) => None,
        };
        if let Some((button, cell)) = to.and_then(|(id, cell)| Some((show.view.show.button(id)?, cell))) {
            with_moved(&mut page, button, cell);
        }
        page
    }

    /// Where dropped files go: the cell under the pointer (or the first) and the free ones after it.
    fn files_cell(&self, cx: &App) -> Option<BoardCell> {
        let at = self.files.over()?;
        Some(match self.store.read(cx).open_page() {
            Some(page) => {
                BoardCell { page: Some(page.id), cell: cell_at(self.grid.get(), page.columns, page.rows, at) }
            }
            None => BoardCell { page: None, cell: Cell::new(0, 0) },
        })
    }

    fn files_dropped(&mut self, files: FileDrag, _: &mut Window, cx: &mut Context<Self>) {
        self.files.drag = Some(files);
        let cell = self.files_cell(cx);
        if let (Some(cell), Some(files)) = (cell, self.files.drag.take()) {
            commands::add_dropped_audio(&self.store, files.paths, Place::on_board(cell), |_| {}, cx).detach();
        }
    }

    /// The cells the files over the panel, or the cues dragged from the list, would fill.
    fn files_cells(&self, page: &BoardPage, cx: &App) -> Vec<Cell> {
        let files = self.files_cell(cx).zip(self.files.drag.as_ref()).map(|(to, files)| {
            (to.cell, files.paths.iter().filter(|path| crate::media::is_audio_file(path)).count())
        });
        let listed = self.from_list.filter(|to| to.page == Some(page.id)).and_then(|to| {
            let store = self.store.read(cx);
            let shared = board::list_drag_read(cx)?;
            Some((to.cell, board::buttons_for(store.show.as_ref()?, &shared)))
        });
        let Some((from, count)) = files.or(listed) else {
            return Vec::new();
        };
        page.free_from(from).into_iter().take(count).collect()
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

    /// "Fade board" and "Stop board", and in edit mode the add menu for the selected cell, else the first free one.
    fn actions(&self, cx: &App) -> impl IntoElement {
        let now = self.store.read(cx);
        let sounding = now
            .show
            .as_ref()
            .is_some_and(|show| show.view.show.board_cues().any(|cue| is_running(cue, &now.state)));
        // As the buttons of the running cues.
        let all = |id: &'static str, tint: u32, line: u32, name: String, tip: String, action: Action| {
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
                .child(clear_outline_content().child(name))
        };
        let fade = all(
            "board-fade",
            color::FADE,
            color::FADE_LINE,
            t!("board.fade"),
            t!("board.fade_tip"),
            Action::FadeBoard,
        );
        let stop = all(
            "board-stop",
            color::STOP_SOFT,
            color::STOP_LINE,
            t!("board.stop"),
            t!("board.stop_tip"),
            Action::StopBoard,
        );
        let add = self.editing(cx).then(|| {
            let store = self.store.clone();
            outline_icon("board-add", Icon::Plus, true)
                .accessibility_label(t!("board.add"))
                .with_tip(Tip::new(t!("board.add")))
                .menu(Anchor::TopRight, move |menu, _, cx| {
                    let at = add_cell(store.read(cx));
                    menu::add_entries(menu.accessibility_label(t!("board.add")), &store, at, cx)
                })
        });
        div().flex().items_center().gap(space(1.5)).children(add).child(fade).child(stop)
    }

    /// The pages' tabs, with "+" for another while editing. `None` while there is nothing to choose.
    fn tab_row(&mut self, editing: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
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

    /// An empty cell: while editing it can be selected and filled, else it is only outlined.
    fn empty_cell(&self, page: PageId, cell: Cell, index: usize, editing: bool, cx: &App) -> AnyElement {
        let id = ElementId::from(("board-cell", index));
        let place = div().id(id).size_full().rounded(radius::LG).border_1();
        if !editing {
            return place.border_color(rgb(color::ROW_LINE)).into_any_element();
        }
        let selected = self.store.read(cx).board == Some(Pick::Cell(page, cell));
        let select = |store: Entity<Store>| {
            move |_: &gpui_kit::MouseDownEvent, _: &mut Window, cx: &mut App| {
                store.update(cx, |store, cx| store.pick(Pick::Cell(page, cell), cx))
            }
        };
        place
            .role(gpui_kit::Role::Button)
            .aria_label(t!("board.empty_cell", column = cell.column + 1, row = cell.row + 1))
            .flex()
            .items_center()
            .justify_center()
            .border_dashed()
            .border_color(rgb(if selected { color::PRIMARY } else { color::LINE_STRONG }))
            .text_color(rgb(if selected { color::PRIMARY } else { color::DIM }))
            .hover(|style| style.bg(rgb(color::HOVER)))
            .on_mouse_down(MouseButton::Left, select(self.store.clone()))
            .on_mouse_down(MouseButton::Right, select(self.store.clone()))
            .child(icon(Icon::Plus, px(14.0)))
            .test_support()
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn button(
        &self,
        button: &BoardButton,
        look: &ButtonLook,
        grid_of: (u8, u8),
        index: usize,
        scale: Scale,
        editing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id, cue, does) = (button.id, look.cue, press_of(button));
        // Where it would go, as a dragged row of the cue list: tinted, what is in it faded.
        let dragged = self.dragging.is_some_and(|dragging| dragging.button == id);
        let selected = editing && !dragged && self.store.read(cx).board == Some(Pick::Button(id));
        let down = self.pressed.iter().any(|pressed| pressed.button == id);
        let face = Face::of(look);
        let focus = focus_handle(format!("board-button-{}-focus", id.0), window, cx);
        let ring = focus_visible(&focus, window, cx);
        // As the transport buttons do.
        let sunk = sunk(format!("board-button-{}", id.0), down, window, cx);
        let release = cue.filter(|_| look.releases);
        let element = face_box(BaseButton::new(("board-button", index)), &face, scale)
            .accessibility_label(look.label())
            .track_focus(&focus)
            .hover(|style| style.bg(face.hover))
            .when(dragged, |this| this.opacity(0.3))
            .cursor_pointer()
            .top(sunk)
            .shadow(vec![ledge(face.ledge, sunk)])
            .children(look::content(look, &face, scale, selected, editing));
        // Beside the button, which clips what is in it.
        let focused = ring.then(|| focus_outline(radius::LG, 1.0));
        // What its warning sign stands for.
        let wrap = div()
            .id(("board-cell", index))
            .relative()
            .size_full()
            .when(dragged, |this| this.rounded(radius::LG).bg(alpha(color::PRIMARY, 0.1)))
            .when(!look.warnings.is_empty(), |this| this.with_tip(Tip::new(look.warnings.join("\n"))));
        if !editing {
            let store = self.store.clone();
            let element = element
                // A finger presses it as it comes down; where the grid scrolls, once it has rested for a moment or
                // lifts, as one that moves at once scrolls.
                .touch_press(scrolls(&self.scroll))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        // No focus from a press: the keys stay the window's.
                        window.prevent_default();
                        this.press(None, id, does, release, cx);
                    }),
                )
                .on_touch_press(cx.listener(move |this, e: &TouchPressEvent, _, cx| {
                    this.press(Some(e.id), id, does, release, cx);
                }))
                // The pointer's press already started it.
                .on_click(move |e, _, cx| {
                    if let ClickEvent::Keyboard(_) = e {
                        store.read(cx).act(does);
                    }
                });
            return wrap.child(element).children(focused).into_any_element();
        }
        let select = |store: Entity<Store>| {
            move |_: &gpui_kit::MouseDownEvent, window: &mut Window, cx: &mut App| {
                window.prevent_default();
                store.update(cx, |store, cx| store.pick(Pick::Button(id), cx))
            }
        };
        let clicked = self.store.clone();
        let play = cue.filter(|_| selected).map(|cue| {
            let running = look.doing != look::Doing::Nothing;
            let (glyph, name, action) = if running {
                (Icon::StopFill, t!("type.stop"), Action::StopCue(cue))
            } else {
                (Icon::PlayFill, t!("board.play"), Action::StartCue(cue))
            };
            let store = self.store.clone();
            // Where the key is otherwise, centred on the bottom line.
            div().absolute().right(scale.pad).bottom(scale.pad - px(2.0)).child(
                crate::widgets::icon_button("board-play", glyph, 14.0, true)
                    .size(scale.small.line + px(4.0))
                    .bg(alpha(0x000000, 0.4))
                    .accessibility_label(name)
                    .on_click(move |_, _, cx| store.read(cx).act(action)),
            )
        });
        let (this, store, grid) = (cx.entity().downgrade(), self.store.clone(), self.grid.clone());
        let over_grid = self.over_grid.clone();
        let (columns, rows) = grid_of;
        let grip = look::grip(scale).on_drag(Dragged(id), move |_, _, window, cx| {
            let _ = this.update(cx, |this, cx| {
                this.dragging = Some(Dragging { button: id, over: None });
                cx.notify();
            });
            let size = cell_size(grid.get(), columns, rows);
            over_grid.set(true);
            let window = window.window_handle().window_id();
            cx.new(|cx| Ghost::new(window, store.clone(), id, size, over_grid.clone(), cx))
        });
        wrap.child(
            element
                .child(grip.test_support())
                .on_mouse_down(MouseButton::Left, select(self.store.clone()))
                .on_mouse_down(MouseButton::Right, select(self.store.clone()))
                .on_click(move |e, _, cx| {
                    if matches!(e, ClickEvent::Keyboard(_)) {
                        clicked.update(cx, |store, cx| store.pick(Pick::Button(id), cx));
                    }
                }),
        )
        .children(play)
        .children(selected.then(selection_ring))
        .children(focused)
        .into_any_element()
    }

    /// The grid of the open page.
    fn grid(
        &self,
        page: &BoardPage,
        looks: &HashMap<ButtonId, ButtonLook>,
        editing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (width, height) = cell_size(self.grid.get(), page.columns, page.rows);
        let scale = Scale::of(width, height);
        let filling = self.files_cells(page, cx);
        let rows: Vec<_> = (0..page.rows)
            .map(|row| {
                let cells = (0..page.columns).map(|column| {
                    let cell = Cell::new(column, row);
                    let index = usize::from(row) * usize::from(page.columns) + usize::from(column);
                    let content =
                        match page.at(cell).and_then(|button| Some((button, looks.get(&button.id)?))) {
                            Some((button, look)) => self.button(
                                button,
                                look,
                                (page.columns, page.rows),
                                index,
                                scale,
                                editing,
                                window,
                                cx,
                            ),
                            None => self.empty_cell(page.id, cell, index, editing, cx),
                        };
                    let fills = filling.contains(&cell).then(|| {
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(radius::LG)
                            .border_2()
                            .border_color(rgb(color::PRIMARY))
                            .bg(alpha(color::PRIMARY, 0.2))
                    });
                    div().relative().flex_1().w(px(0.0)).h_full().child(content).children(fills)
                });
                div().flex().flex_1().h(px(0.0)).gap(px(GAP)).children(cells.collect::<Vec<_>>())
            })
            .collect();
        let least = |count: u8, size: f32| px(f32::from(count) * (size + GAP) - GAP);
        let measured = self.grid.clone();
        let areas = [&self.scroll, &self.tabs_scroll].map(|handle| (handle.clone(), scrolls(handle)));
        let this = cx.entity().downgrade();
        let (columns, count, on) = (page.columns, page.rows, page.id);
        let grid = div()
            .id("board-grid")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let before = measured.replace(bounds);
                        let scale = |bounds| {
                            let (width, height) = cell_size(bounds, columns, count);
                            Scale::of(width, height)
                        };
                        // Drawn again where the texts get another size, or a finger on a button or a tab does
                        // something else.
                        let changed = areas.iter().any(|(handle, before)| scrolls(handle) != *before);
                        if scale(before) != scale(bounds) || changed {
                            let this = this.clone();
                            window.defer(cx, move |_, cx| {
                                let _ = this.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(rows)
            .when(editing, |this| {
                this.on_drag_move(cx.listener(Self::drag_moved)).on_drop(cx.listener(
                    move |this, drag: &Dragged, window, cx| {
                        if let Some(cell) = this.cell_under(window.mouse_position(), cx) {
                            this.dropped(drag.0, on, cell, cx);
                        }
                    },
                ))
            })
            .test_support();
        // Room at the bottom for the ledge.
        div()
            .size_full()
            .min_w(least(page.columns, LEAST.0) + px(2.0 * PAD))
            .min_h(least(page.rows, LEAST.1) + px(2.0 * PAD + LEDGE))
            .p(px(PAD))
            .pb(px(PAD + LEDGE))
            .child(grid)
            .into_any_element()
    }

    /// Without a page: what the panel is for, and in edit mode the button that makes the first one.
    fn no_pages(&self, editing: bool) -> AnyElement {
        let store = self.store.clone();
        let text_ = if editing { t!("board.none_edit") } else { t!("board.none") };
        div()
            .id("board-none")
            .flex()
            .flex_col()
            .items_start()
            .gap(space(3.0))
            .p(space(4.0))
            .text(text::arbitrary(13.0))
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(text_)
            .when(editing, |this| {
                this.child(
                    outline("board-first-page", true)
                        .accessibility_label(t!("board.add_page"))
                        .on_click(move |_, _, cx| store.update(cx, board::add_page))
                        .child(
                            outline_content().child(icon(Icon::Plus, px(14.0))).child(t!("board.add_page")),
                        ),
                )
            })
            .test_support()
            .into_any_element()
    }

    /// Ends the presses, wherever the pointer or the finger is then. Always there: a press and its end may come before
    /// the next drawing.
    fn release_listener(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        let fingers = this.clone();
        let listener = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                        let _ = this.update(cx, |this, cx| this.let_go(None, cx));
                    }
                });
                window.on_mouse_event(move |e: &TouchPressEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled)
                    {
                        let _ = fingers.update(cx, |this, cx| this.let_go(Some(e.id), cx));
                    }
                });
            },
        );
        listener.absolute().size_0()
    }
}

/// Whether the grid is larger than its area, as it was last laid out.
fn scrolls(handle: &ScrollHandle) -> bool {
    let most = handle.max_offset();
    most.x >= px(1.0) || most.y >= px(1.0)
}

/// Where the add menu puts a button: the selected cell, else the first free one of the open page.
fn add_cell(store: &Store) -> BoardCell {
    store
        .picked_cell()
        .unwrap_or_else(|| BoardCell { page: store.open_page().map(|page| page.id), cell: Cell::new(0, 0) })
}

/// The ring around the selected button and its ledge: 2 px, with a gap of 2 px. A border, not a shadow: that keeps the
/// button's corners however far it spreads, so the gap would grow in them.
fn selection_ring() -> impl IntoElement {
    let reach = px(4.0);
    div()
        .absolute()
        .top(-reach)
        .left(-reach)
        .right(-reach)
        .bottom(-(reach + px(LEDGE)))
        .rounded(radius::LG + reach)
        .border_2()
        .border_color(rgb(color::PRIMARY))
}

fn inner_ring(colour: u32, width: f32) -> BoxShadow {
    BoxShadow {
        color: rgb(colour).into(),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(width),
        inset: true,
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
        let bottom = (!in_panel_window(window, cx)).then_some(radius::XL - px(1.0));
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
            .children(tabs)
            .child(area.children(listeners).children(zone))
            .child(self.release_listener(cx));
        PanelFrame::new(PanelId::Soundboard.title())
            .panel(PanelId::Soundboard)
            .actions(self.actions(cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc::Receiver;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        ExternalPaths, FileDropEvent, PlatformInput, ScrollDelta, ScrollEvent, TestAppContext, TouchClaim,
        WindowHandle, size,
    };
    use jq_backend::backend::Request;
    use jq_show::Show;

    use super::*;
    use crate::board::tests::{board, edits, store as store_of};

    fn panel(
        cx: &mut TestAppContext,
        show: Show,
        show_mode: bool,
    ) -> (WindowHandle<Soundboard>, Entity<Store>, Receiver<Request>) {
        crate::theme::init_test(cx);
        let (store, requests) = store_of(cx, show);
        store.update(cx, |store, _| {
            store.show.as_mut().unwrap().view.settings.show_mode = show_mode;
        });
        let window = cx.add_window({
            let store = store.clone();
            |window, cx| Soundboard::new(store, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.activate_window();
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        (window, store, requests)
    }

    fn actions(requests: &Receiver<Request>) -> Vec<Action> {
        requests
            .try_iter()
            .filter_map(|request| match request {
                Request::Action(action) => Some(action),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_point_is_in_the_nearest_cell() {
        // Four columns of 100 and three rows of 50, with the gaps between them.
        let bounds =
            Bounds::new(point(px(10.0), px(20.0)), size(px(400.0 + 3.0 * GAP), px(150.0 + 2.0 * GAP)));
        let at = |x: f32, y: f32| {
            let cell = cell_at(bounds, 4, 3, point(px(x), px(y)));
            (cell.column, cell.row)
        };
        assert_eq!(cell_size(bounds, 4, 3), (100.0, 50.0));
        assert_eq!(at(11.0, 21.0), (0, 0));
        assert_eq!(at(120.0, 80.0), (1, 1));
        assert_eq!(at(409.0 + 3.0 * GAP, 169.0 + 2.0 * GAP), (3, 2));
        assert_eq!((at(0.0, 0.0), at(900.0, 900.0)), ((0, 0), (3, 2)), "outside");
    }

    /// Every page draws in both modes with an accessibility client connected (a touch connects one on Windows), where two
    /// elements with equal ids are a duplicate node, which ends a debug build.
    #[gpui_kit::test]
    fn the_pages_have_ids_of_their_own(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let show = board();
        let pages: Vec<_> = show.soundboard.iter().map(|page| page.id).collect();
        let (store, _requests) = store_of(cx, show);
        let (_view, vcx) = cx.add_window_view({
            let store = store.clone();
            |window, cx| Soundboard::new(store, window, cx)
        });
        vcx.simulate_accessibility_activation();
        for show_mode in [false, true] {
            for page in &pages {
                store.update(vcx, |store, cx| {
                    store.show.as_mut().unwrap().view.settings.show_mode = show_mode;
                    board::open_page(store, *page, !show_mode, cx);
                });
                vcx.update(|window, _| window.refresh());
                vcx.run_until_parked();
                assert!(vcx.update(|window, _| window.is_a11y_active()));
            }
        }
    }

    /// The menu of an empty cell has what it can hold in two submenus; a button that does an action has no entries for
    /// arming, flagging and presets, which are a cue's.
    #[gpui_kit::test]
    fn the_menus_have_only_what_the_cell_can_use(cx: &mut TestAppContext) {
        let mut show = board();
        show.soundboard[0].buttons.truncate(1);
        let first = show.soundboard[0].buttons[0].cell;
        let columns = usize::from(show.soundboard[0].columns);
        let button = usize::from(first.row) * columns + usize::from(first.column);
        show.soundboard[0].buttons[0].content =
            jq_show::ButtonContent::Action(jq_show::ButtonAction::new(jq_show::BoardAction::StopAll));
        let (window, _store, _requests) = panel(cx, show, false);
        let labels = |id: &'static str, window: &mut Window| -> Vec<String> {
            (0usize..40).filter_map(|i| Some(window.try_find((id, i))?.label()?.to_owned())).collect()
        };
        cx.update_window(window.into(), |_, window, cx| {
            window.right_click(("board-cell", button + 1), cx);
            window.render_frame(cx);
            assert_eq!(labels("menu-item", window), [t!("cuemenu.paste")]);
            assert_eq!(labels("menu-sub-trigger", window), [t!("cuemenu.add"), t!("board.action")]);
            window.press("escape", cx);
            window.render_frame(cx);
            window.right_click(("board-button", button), cx);
            window.render_frame(cx);
            let edits = [t!("cuemenu.copy"), t!("cuemenu.cut"), t!("cuemenu.paste"), t!("group.duplicate")];
            let expected: Vec<String> = edits.into_iter().chain([t!("common.delete")]).collect();
            assert_eq!(labels("menu-button", window), expected);
            assert!(labels("menu-item", window).is_empty(), "nothing of a cue's");
            assert_eq!(labels("menu-sub-trigger", window), [t!("board.move_to_page")]);
        })
        .unwrap();
    }

    /// "Duplicate linked" links the copy of a button's own cue; a link has no cue of its own to link.
    #[gpui_kit::test]
    fn a_buttons_own_cue_is_duplicated_linked(cx: &mut TestAppContext) {
        let show = board();
        let buttons: Vec<_> = show.soundboard[0].buttons.iter().map(|button| button.id).collect();
        let (store, requests) = store_of(cx, show);
        for (button, sent) in [(buttons[0], 1), (buttons[1], 0)] {
            store.update(cx, |store, cx| {
                store.board = Some(board::Pick::Button(button));
                crate::commands::duplicate(store, true, cx);
            });
            let edits = edits(&requests);
            assert_eq!(edits.len(), sent, "{edits:?}");
            assert!(edits.iter().all(|op| op.contains("linked: true")), "{edits:?}");
        }
    }

    /// Show mode: the cue starts with the press, once, and a cue that sounds while held ends with it.
    #[gpui_kit::test]
    fn a_press_starts_the_cue_at_once(cx: &mut TestAppContext) {
        let mut show = board();
        let own = own_cue(&mut show);
        own.release_trigger = true;
        let id = own.id;
        let (window, store, requests) = panel(cx, show, true);
        cx.update_window(window.into(), |_, window, cx| {
            let at = window.find(("board-button", 0usize)).bounds().center();
            let press = |at| {
                PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    click_count: 1,
                    ..Default::default()
                })
            };
            window.dispatch_event(press(at), cx);
            assert_eq!(actions(&requests), [Action::StartCue(id)]);
            window.render_frame(cx);
            // Let go elsewhere.
            let up = MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(1.0), px(1.0)),
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::MouseUp(up), cx);
            assert_eq!(actions(&requests), [Action::ReleaseCue(id)]);
            window.render_frame(cx);
            window.click(("board-button", 0usize), cx);
        })
        .unwrap();
        assert_eq!(actions(&requests), [Action::StartCue(id), Action::ReleaseCue(id)], "one start a click");
        assert!(store.read_with(cx, |store, _| store.board.is_none()), "nothing is selected");
    }

    /// Show mode: fingers besides the first, which is the mouse, press and hold buttons by themselves, stop the board
    /// and open pages, also right after a key press.
    #[gpui_kit::test]
    fn several_fingers_press_several_buttons(cx: &mut TestAppContext) {
        let mut show = board();
        own_cue(&mut show).release_trigger = true;
        let first = show.soundboard[0].buttons[0].clone();
        // Another held sound, under the second button.
        let mut other = first.own_cue().unwrap().clone();
        other.id = CueId::new();
        let cell = show.soundboard[0].buttons[1].cell;
        show.soundboard[0].buttons[1] = BoardButton::own(cell, other.clone());
        let index = |cell: Cell| {
            usize::from(cell.row) * usize::from(show.soundboard[0].columns) + usize::from(cell.column)
        };
        let (held, other_at) = (index(first.cell), index(cell));
        let (cue, other) = (first.cue_id().unwrap(), other.id);
        let (window, store, requests) = panel(cx, show.clone(), true);
        store.update(cx, |store, cx| {
            store.state.active = vec![crate::model::Active { cue, ..Default::default() }];
            cx.notify();
        });
        cx.run_until_parked();
        let finger = |id: u64, phase: TouchPhase, position: Point<Pixels>| {
            PlatformInput::TouchPress(TouchPressEvent { id: TouchId(id), phase, position })
        };
        let send = |cx: &mut TestAppContext, event: PlatformInput| {
            cx.update_window(window.into(), |_, window, cx| window.dispatch_event(event, cx)).unwrap();
            actions(&requests)
        };
        let (a, b, stop, tab) = cx
            .update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                (
                    window.find(("board-button", held)).bounds().center(),
                    window.find(("board-button", other_at)).bounds().center(),
                    window.find("board-stop").bounds().center(),
                    window.find(("board-tab", 1usize)).bounds().center(),
                )
            })
            .unwrap();
        let key = gpui_kit::KeyDownEvent {
            keystroke: gpui_kit::Keystroke::parse("f9").unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        let down = gpui_kit::MouseDownEvent { button: MouseButton::Left, position: a, ..Default::default() };
        assert_eq!(send(cx, PlatformInput::MouseDown(down)), [Action::StartCue(cue)]);
        send(cx, PlatformInput::KeyDown(key));
        assert_eq!(send(cx, finger(1, TouchPhase::Started, b)), [Action::StartCue(other)]);
        // A third on the first one's button starts it over; it goes on until both are gone.
        assert_eq!(send(cx, finger(2, TouchPhase::Started, a)), [Action::StartCue(cue)]);
        let up = MouseUpEvent { button: MouseButton::Left, position: a, ..Default::default() };
        assert_eq!(send(cx, PlatformInput::MouseUp(up)), []);
        assert_eq!(send(cx, finger(2, TouchPhase::Ended, b)), [Action::ReleaseCue(cue)]);
        // The title row and the tabs, while the other is still held.
        assert_eq!(send(cx, finger(3, TouchPhase::Started, stop)), [Action::StopBoard]);
        assert_eq!(send(cx, finger(3, TouchPhase::Ended, stop)), [], "once");
        let page = show.soundboard[1].id;
        assert_eq!(send(cx, finger(4, TouchPhase::Started, tab)), [Action::OpenPage(page)]);
        assert_eq!(send(cx, finger(1, TouchPhase::Cancelled, tab)), [Action::ReleaseCue(other)]);
        assert!(window.read_with(cx, |board, _| board.pressed.is_empty()).unwrap());
        // Everything is let go with the panel.
        send(cx, finger(5, TouchPhase::Started, a));
        send(cx, finger(6, TouchPhase::Started, b));
        window.update(cx, |board, _, cx| board.let_all_go(cx)).unwrap();
        assert_eq!(actions(&requests), [Action::ReleaseCue(cue), Action::ReleaseCue(other)]);
    }

    /// Show mode: a button whose cue was deleted goes down and up again like any other; the show thread says
    /// that its cue is gone.
    #[gpui_kit::test]
    fn a_button_without_its_cue_still_goes_down(cx: &mut TestAppContext) {
        let mut show = board();
        show.cues.clear();
        let link = show.soundboard[0].buttons[1].clone();
        let gone = link.cue_id().unwrap();
        let index = usize::from(link.cell.row) * usize::from(show.soundboard[0].columns)
            + usize::from(link.cell.column);
        let (window, _store, requests) = panel(cx, show, true);
        let pressed = |cx: &mut TestAppContext| {
            window.read_with(cx, |board, _| board.pressed.first().map(|pressed| pressed.button)).unwrap()
        };
        let at = cx
            .update_window(window.into(), |_, window, cx| {
                let at = window.find(("board-button", index)).bounds().center();
                let press = gpui_kit::MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    click_count: 1,
                    ..Default::default()
                };
                window.dispatch_event(PlatformInput::MouseDown(press), cx);
                window.render_frame(cx);
                at
            })
            .unwrap();
        assert_eq!(pressed(cx), Some(link.id));
        cx.update_window(window.into(), |_, window, cx| {
            let up = MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::MouseUp(up), cx);
        })
        .unwrap();
        assert_eq!((pressed(cx), actions(&requests)), (None, vec![Action::StartCue(gone)]));
    }

    /// "Fade board" and "Stop board" work while the board sounds.
    #[gpui_kit::test]
    fn the_board_is_faded_and_stopped_while_it_sounds(cx: &mut TestAppContext) {
        let show = board();
        let cue = show.soundboard[0].buttons[0].cue_id().unwrap();
        let (window, store, requests) = panel(cx, show, true);
        let click_both = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click("board-fade", cx);
                window.click("board-stop", cx);
            })
            .unwrap();
        };
        click_both(cx);
        assert_eq!(actions(&requests), [], "silent");
        store.update(cx, |store, cx| {
            store.state.active = vec![crate::model::Active { cue, ..Default::default() }];
            cx.notify();
        });
        click_both(cx);
        assert_eq!(actions(&requests), [Action::FadeBoard, Action::StopBoard]);
    }

    fn own_cue(show: &mut Show) -> &mut jq_show::Cue {
        match &mut show.soundboard[0].buttons[0].content {
            jq_show::ButtonContent::Cue(cue) => cue,
            _ => unreachable!(),
        }
    }

    /// Edit mode: a click selects and plays nothing; the selected button's play button does.
    #[gpui_kit::test]
    fn a_click_selects_while_editing(cx: &mut TestAppContext) {
        let show = board();
        let page = show.soundboard[0].id;
        let button = show.soundboard[0].buttons[0].clone();
        let (window, store, requests) = panel(cx, show, false);
        let picked = |cx: &mut TestAppContext| store.read_with(cx, |store, _| store.board);
        cx.update_window(window.into(), |_, window, cx| {
            window.click(("board-button", 0usize), cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(picked(cx), Some(Pick::Button(button.id)));
        assert_eq!(actions(&requests), []);
        cx.update_window(window.into(), |_, window, cx| {
            window.click("board-play", cx);
            window.click(("board-cell", 7usize), cx);
        })
        .unwrap();
        assert_eq!(actions(&requests), [Action::StartCue(button.cue_id().unwrap())]);
        assert_eq!(picked(cx), Some(Pick::Cell(page, Cell::new(2, 1))));
    }

    /// The tabs open their page, and select it while editing.
    #[gpui_kit::test]
    fn tabs_open_pages(cx: &mut TestAppContext) {
        let show = board();
        let beds = show.soundboard[1].id;
        let (window, store, requests) = panel(cx, show, false);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("board-tab", 1usize), cx);
        })
        .unwrap();
        assert_eq!(actions(&requests), [Action::OpenPage(beds)]);
        assert_eq!(store.read_with(cx, |store, _| store.board), Some(Pick::Page(beds)));
    }

    #[test]
    fn a_moved_button_swaps_with_what_is_there() {
        let show = board();
        let page = &show.soundboard[0];
        let (first, second) = (&page.buttons[0], &page.buttons[1]);
        let at = |page: &BoardPage, cell| page.at(cell).map(|button| button.id);
        let mut swapped = page.clone();
        with_moved(&mut swapped, first, second.cell);
        assert_eq!((at(&swapped, second.cell), at(&swapped, first.cell)), (Some(first.id), Some(second.id)));
        let mut moved = page.clone();
        with_moved(&mut moved, first, Cell::new(4, 1));
        assert_eq!((at(&moved, Cell::new(4, 1)), at(&moved, first.cell)), (Some(first.id), None));
        let mut same = page.clone();
        with_moved(&mut same, first, first.cell);
        assert_eq!((at(&same, first.cell), same.buttons.len()), (Some(first.id), page.buttons.len()));
        // From another page: what is there leaves this one.
        let mut other = show.soundboard[1].clone();
        let count = other.buttons.len();
        with_moved(&mut other, first, Cell::new(0, 0));
        assert_eq!(at(&other, Cell::new(0, 0)), Some(first.id));
        assert_eq!(
            other.buttons.len(),
            count + usize::from(show.soundboard[1].at(Cell::new(0, 0)).is_none())
        );
    }

    /// A button dragged by its grip shows in the cell under the pointer, and stays there once let go until the answer.
    #[gpui_kit::test]
    fn a_dragged_button_shows_where_it_goes(cx: &mut TestAppContext) {
        let (window, store, requests) = panel(cx, board(), false);
        let other = cx.add_window(|window, cx| Soundboard::new(store, window, cx));
        let mouse = |cx: &mut TestAppContext, event: PlatformInput| {
            cx.update_window(window.into(), |_, window, cx| {
                window.dispatch_event(event, cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        let go = |position| {
            PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            })
        };
        let shown = |cx: &mut TestAppContext, index: usize| {
            cx.update_window(window.into(), |_, window, _| window.try_find(("board-button", index)).is_some())
                .unwrap()
        };
        let centre = |cx: &mut TestAppContext, id: (&'static str, usize)| {
            cx.update_window(window.into(), |_, window, _| window.find(id).bounds().center()).unwrap()
        };
        let (middle, to) = (centre(cx, ("board-button", 0)), centre(cx, ("board-cell", 9)));
        let from = cx
            .update_window(window.into(), |_, window, _| {
                window.within(("board-cell", 0usize)).find("board-grip").bounds().center()
            })
            .unwrap();
        let press = |position| {
            PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: MouseButton::Left,
                position,
                click_count: 1,
                ..Default::default()
            })
        };
        let up = |position| {
            let up =
                MouseUpEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() };
            PlatformInput::MouseUp(up)
        };
        // Beside its grip it stays.
        mouse(cx, press(middle));
        mouse(cx, go(middle + point(px(6.0), px(0.0))));
        mouse(cx, go(to));
        assert!(shown(cx, 0) && !shown(cx, 9));
        mouse(cx, up(to));
        assert_eq!(edits(&requests).len(), 0);
        mouse(cx, press(from));
        mouse(cx, go(from + point(px(6.0), px(0.0))));
        assert!(shown(cx, 0) && !shown(cx, 9), "still in its cell");
        mouse(cx, go(to));
        assert!(!shown(cx, 0) && shown(cx, 9), "where it would go");
        let ghost = cx
            .update_window(window.into(), |_, window, _| window.find("board-ghost").bounds().center())
            .unwrap();
        let held = to + (middle - from);
        assert!((ghost - held).magnitude() < 10.0, "held by its grip: {ghost:?}, {held:?}");
        let elsewhere = cx
            .update_window(other.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find("board-ghost").is_some()
            })
            .unwrap();
        assert!(!elsewhere, "only in its window");
        // Beside the grid it is back.
        mouse(cx, go(point(px(1.0), px(1.0))));
        assert!(shown(cx, 0) && !shown(cx, 9));
        mouse(cx, go(to));
        mouse(cx, up(to));
        assert!(!shown(cx, 0) && shown(cx, 9), "until the answer");
        let sent = edits(&requests);
        assert!(
            matches!(&sent[..], [one] if one.contains("MoveButton") && one.contains("column: 4, row: 1")),
            "{sent:?}"
        );
        // The request is gone with its reply: refused.
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        assert!(window.read_with(cx, |board, _| board.dragging.is_none()).unwrap());
    }

    /// Show mode: a finger that moves on a button scrolls the grid where it is larger than the panel, also once the
    /// panel got smaller or larger.
    #[gpui_kit::test]
    fn a_finger_scrolls_a_grid_that_does_not_fit(cx: &mut TestAppContext) {
        let (window, ..) = panel(cx, board(), true);
        for (height, claim) in
            [(1000.0, TouchClaim::Press), (150.0, TouchClaim::PressOrPan), (1000.0, TouchClaim::Press)]
        {
            cx.simulate_window_resize(window.into(), size(px(1200.0), px(height)));
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let button = window.find(("board-button", 0usize)).bounds();
                assert_eq!(window.touch_claim(button.center()), Some(claim), "{height}");
            })
            .unwrap();
        }
    }

    /// A touchpad or a finger scrolls a grid larger than the panel both ways at once.
    #[gpui_kit::test]
    fn the_grid_scrolls_diagonally(cx: &mut TestAppContext) {
        let (window, ..) = panel(cx, board(), true);
        cx.simulate_window_resize(window.into(), size(px(200.0), px(150.0)));
        cx.run_until_parked();
        let mut scroll = |x: f32, y: f32| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let position = point(px(100.0), px(100.0));
                let delta = ScrollDelta::Pixels(point(px(x), px(y)));
                let moved = gpui_kit::MouseMoveEvent { position, ..Default::default() };
                window.dispatch_event(PlatformInput::MouseMove(moved), cx);
                let wheel = ScrollEvent { position, delta, ..Default::default() };
                window.dispatch_event(PlatformInput::Scroll(wheel), cx);
                window.render_frame(cx);
            })
            .unwrap();
            window.read_with(cx, |board, _| board.scroll.offset()).unwrap()
        };
        assert_eq!(scroll(-20.0, -10.0), point(px(-20.0), px(-10.0)));
        assert_eq!(scroll(-5.0, -15.0), point(px(-25.0), px(-25.0)));
        assert_eq!(scroll(100.0, 10.0), point(px(0.0), px(-15.0)), "as far as it goes");
        assert_eq!(scroll(-7.0, 0.0), point(px(-7.0), px(-15.0)));
    }

    /// Edit mode: a finger drags a button by its grip and scrolls the grid elsewhere; in show mode, where the grid
    /// fits, it presses it.
    #[gpui_kit::test]
    fn a_finger_drags_by_the_grip(cx: &mut TestAppContext) {
        for show_mode in [false, true] {
            let (window, ..) = panel(cx, board(), show_mode);
            cx.update_window(window.into(), |_, window, _| {
                let cell = window.find(("board-button", 0usize)).bounds();
                assert_eq!(window.touch_claim(cell.center()), show_mode.then_some(TouchClaim::Press));
                assert_eq!(
                    window.within(("board-cell", 0usize)).try_find("board-grip").is_some(),
                    !show_mode
                );
                let corner = point(cell.right() - px(10.0), cell.top() + px(10.0));
                assert_eq!(window.takes_touch_drag(corner), !show_mode);
            })
            .unwrap();
        }
    }

    /// Audio files dropped on a cell fill it and the next free ones.
    #[gpui_kit::test]
    fn files_fill_the_cells(cx: &mut TestAppContext) {
        let (window, store, requests) = panel(cx, board(), false);
        // Files that are in the show's folder already, so nothing is asked.
        let dir = std::env::temp_dir().join(format!("jq-board-drop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths: Vec<PathBuf> = ["a.wav", "b.mp3"].iter().map(|name| dir.join(name)).collect();
        paths.iter().for_each(|path| std::fs::write(path, "").unwrap());
        store.update(cx, |store, _| {
            store.show.as_mut().unwrap().view.media_dir = dir.to_string_lossy().into_owned().into();
        });
        cx.update_window(window.into(), |_, window, cx| {
            let at = window.find(("board-cell", 6usize)).bounds().center();
            let enter = FileDropEvent::Entered { position: at, paths: ExternalPaths(paths.into()) };
            window.dispatch_event(PlatformInput::FileDrop(enter), cx);
            window.render_frame(cx);
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Pending { position: at }), cx);
            window.render_frame(cx);
            assert!(window.try_find("drop-zone").is_some());
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position: at }), cx);
        })
        .unwrap();
        // Stands in for the show thread, which the edit waits for.
        let backend = std::thread::spawn(move || {
            requests.iter().find_map(|request| match request {
                Request::Edit(op, _) => Some(format!("{op:?}")),
                _ => None,
            })
        });
        cx.run_until_parked();
        let sent = backend.join().unwrap().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(sent.contains("Fill") && sent.contains("column: 1, row: 1"), "{sent}");
        assert!(sent.contains("a.wav") && sent.contains("b.mp3"), "{sent}");
    }

    /// Without a page the panel says what it is for; in edit mode a button makes the first one.
    #[gpui_kit::test]
    fn a_show_without_a_page_offers_one(cx: &mut TestAppContext) {
        let (window, _, requests) = panel(cx, Show::default(), false);
        cx.update_window(window.into(), |_, window, cx| window.click("board-first-page", cx)).unwrap();
        assert_eq!(edits(&requests).len(), 1);
        let (window, _, _requests) = panel(cx, Show::default(), true);
        cx.update_window(window.into(), |_, window, _| {
            assert!(window.try_find("board-none").is_some() && window.try_find("board-first-page").is_none());
        })
        .unwrap();
    }
}
