//! What is dragged over the soundboard's grid in edit mode, and where it would go: a button by its grip (a copy of it
//! follows the pointer, the grid shows it in its new place), cues from the list and audio files.

use std::cell::Cell as Shared;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, CursorStyle, DragMoveEvent, Entity, Pixels, Point, Subscription, TestSupportExt,
    Window, WindowId, div, px,
};
use jq_show::{BoardButton, BoardPage, ButtonId, Cell, PageId};

use super::cells::face_box;
use super::look::{self, ButtonLook, Face, Scale};
use super::{GAP, Soundboard};
use crate::board::{self, BoardCell};
use crate::commands::{self, Place};
use crate::model::ShowModel;
use crate::panels::cues::drag::FileDrag;
use crate::store::Store;
use crate::theme::shadow;
use crate::widgets::ledge;

/// A button being dragged.
pub(super) struct Dragged(pub(super) ButtonId);

/// Where the button being dragged would go.
#[derive(Clone, Copy)]
pub(super) struct Dragging {
    pub(super) button: ButtonId,
    /// The cell under the pointer; `None` beside the grid, where the button stays in its own.
    pub(super) over: Option<Cell>,
}

/// The page as it is with `button` (which may be from another page) in the cell `to`: what is there goes to the cell it
/// came from.
pub(super) fn with_moved(page: &mut BoardPage, button: &BoardButton, to: Cell) {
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
pub(super) struct Ghost {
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
    pub(super) fn new(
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

impl Soundboard {
    /// The cell of the open page that shows at `at` (window), or the nearest one of the grid there.
    pub(super) fn cell_under(&self, at: Point<Pixels>, cx: &App) -> Option<Cell> {
        let page = self.store.read(cx).open_page()?;
        let grid = self.grid.get();
        (grid.contains(&at) && self.scroll.bounds().contains(&at))
            .then(|| cell_at(grid, page.columns, page.rows, at))
    }

    /// Cues of the list dragged by their handles moved: the cell under the pointer is where they would go, in edit
    /// mode and in this window. It is told to the list, which adds them there when they are let go.
    pub(super) fn cues_dragged(&mut self, shared: &Entity<board::ListDrag>, cx: &mut Context<Self>) {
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
    pub(super) fn drag_moved(
        &mut self,
        e: &DragMoveEvent<Dragged>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
    pub(super) fn dropped(&mut self, button: ButtonId, page: PageId, cell: Cell, cx: &mut Context<Self>) {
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
    pub(super) fn shown_page(&self, show: &ShowModel, page: &BoardPage) -> BoardPage {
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

    pub(super) fn files_dropped(&mut self, files: FileDrag, _: &mut Window, cx: &mut Context<Self>) {
        self.files.drag = Some(files);
        let cell = self.files_cell(cx);
        if let (Some(cell), Some(files)) = (cell, self.files.drag.take()) {
            commands::add_dropped_audio(&self.store, files.paths, Place::on_board(cell), |_| {}, cx).detach();
        }
    }

    /// The cells the files over the panel, or the cues dragged from the list, would fill.
    pub(super) fn files_cells(&self, page: &BoardPage, cx: &App) -> Vec<Cell> {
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
}

/// The cell of a `columns` × `rows` grid filling `bounds` that is at `at`, or the nearest one.
pub(super) fn cell_at(bounds: Bounds<Pixels>, columns: u8, rows: u8, at: Point<Pixels>) -> Cell {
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
pub(super) fn cell_size(bounds: Bounds<Pixels>, columns: u8, rows: u8) -> (f32, f32) {
    let along = |size: Pixels, count: u8| {
        let count = f32::from(count.max(1));
        (f32::from(size) - (count - 1.0) * GAP) / count
    };
    (along(bounds.size.width, columns), along(bounds.size.height, rows))
}
