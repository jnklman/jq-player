//! The cue list: the main list's cues under the header of column titles, then the end row; a group is one row until its
//! caret shows its cues under it ([`rows`]), where they are edited like the others; virtualised, so only the rows in
//! view are built. The toolbar sits in the panel's title row ([`toolbar`]); the rows
//! are [`rows`], their columns [`grid`].
//!
//! - A click selects (Ctrl and Shift add), a double click moves the playhead; a click beside the rows
//!   clears the selection unless it is linked to the playhead.
//! - The list follows the playhead when it moves to a row that is not in view with the three rows after it, and
//!   shows the row the selection reaches (keys, "Go to", what was added or pasted), clear of the scene marker stuck
//!   over the top.
//! - The scene marker above the first row in view sticks to the top until the next one pushes it out (a copy drawn over
//!   the list).
//! - The mouse wheel scrolls, or moves the selection or the playhead one cue per notch (`settings.wheel`);
//!   Ctrl + wheel always scrolls.
//!
//! - A right click or the Menu key opens the context menu ([`menu`]): in edit mode for the selection, in show mode a
//!   shorter one for the cue under the pointer, which leaves the selection and the playhead alone.
//! - Ctrl+F opens a field that finds a cue by its text ([`find`]).
//! - Built again (moved into a panel window or back, hidden and shown), the list comes back where it was left.
//! - In edit mode rows are moved by their handle, also into an open group and out of it, and audio files dropped onto
//!   the list become sound cues where they are dropped ([`drag`]).
//!
//! The header stays above the scrolling rows instead of sticking inside them. Narrower than the rows' least width
//! (a panel window), header and rows scroll sideways together, under a scrollbar of their own.

pub mod drag;
pub mod entries;
pub mod find;
pub mod grid;
pub mod menu;
pub mod rows;
pub mod status;
pub mod toolbar;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, ElementId, Entity, Global, HitboxBehavior,
    MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollEvent, ScrollHandle, Size,
    Subscription, TestSupportExt, Window, anchored, canvas, deferred, div, point, px, size,
};
use jq_backend::session::EditOp;
use jq_core::{Action, SelectionMode, WheelMode};
use jq_show::{Cue, CueId, CueKind};

use self::drag::{FileDrag, FileDrop, FilesLook, Spot, Target};
use self::find::FindBar;
use self::grid::{BOTTOM, CUE_ROW, HEADER, MIN_WIDTH, SCENE_ROW};
use self::rows::{CueLook, Hooks, Nesting, Phase, Rows, SceneLook};
use self::toolbar::Toolbar;
use super::PanelId;
use super::frame::{PanelFrame, in_panel_window};
use crate::board;
use crate::commands;
use crate::commands::Place;
use crate::i18n::t;
use crate::layout::Mode;
use crate::selection::Move;
use crate::store::{Scroll, Store, StoreEvent};
use crate::widgets::{Glider, HoverBar, NOTCH, WHEEL_GLIDE, context_menu, duration_for, pan};

/// The dragged row and the cover over the window: above menus, tooltips and notices.
const DRAG_PRIORITY: usize = 400;
/// How many rows after the playhead's the list keeps in view.
const FOLLOW_ROWS: usize = 3;
/// Wheel travel per step in the wheel's selection and playhead modes.
const WHEEL_STEP: f32 = 40.0;
/// What the list keeps free under a row it shows for the selection, and above it.
const REVEAL_BELOW: f32 = 12.0;
const REVEAL_AIR: f32 = 4.0;

/// A row's height.
fn row_height(cue: &Cue) -> f32 {
    if cue.is_scene() { SCENE_ROW } else { CUE_ROW }
}

/// In [`Places::order`], the row that is no cue of the list: where audio files dragged over the list would go.
const FILES: usize = usize::MAX;

/// The rows' places, from the rows alone; built again with each new view or group opened or closed, and while rows are
/// shown in another order (a drag, a drop waiting for the show's answer). Rows are counted as shown (`order`), the end
/// row last.
struct Places {
    revision: (u64, u64),
    /// Shown in another order than the rows'.
    reordered: bool,
    /// The row of each place shown, in order.
    order: Vec<usize>,
    /// Where each row is shown (`None`: hidden, a dragged group's other cues).
    shown: Vec<Option<usize>>,
    /// The rows shown.
    count: usize,
    sizes: Rc<Vec<Size<Pixels>>>,
    /// Where each place starts, the end row's included.
    tops: Vec<f32>,
    /// The places of scene markers.
    scenes: Vec<usize>,
    /// Where each place is among open groups, as shown (a row being dragged or moved as where it goes).
    nesting: Vec<Nesting>,
    rows: Rc<Rows>,
}

impl Places {
    /// `depths`: rows shown at another depth than their own (where they go); `files`: the depth of the row standing for
    /// files.
    fn of(
        rows: &Rc<Rows>,
        order: Option<Vec<usize>>,
        depths: &HashMap<CueId, usize>,
        files: usize,
        revision: (u64, u64),
    ) -> Self {
        let list = &rows.cues;
        let reordered = order.is_some();
        let order = order.unwrap_or_else(|| (0..list.len()).collect());
        let mut shown = vec![None; list.len()];
        for (at, &i) in order.iter().enumerate().filter(|&(_, &i)| i != FILES) {
            shown[i] = Some(at);
        }
        let height = |i: usize| if i == FILES { CUE_ROW } else { row_height(&list[i]) };
        let heights: Vec<f32> =
            order.iter().map(|&i| height(i)).chain(std::iter::once(CUE_ROW + BOTTOM)).collect();
        let mut tops = Vec::with_capacity(heights.len());
        let mut top = 0.0;
        for height in &heights {
            tops.push(top);
            top += height;
        }
        let depth: Vec<usize> = order
            .iter()
            .map(|&i| match i {
                FILES => files,
                i => depths.get(&list[i].id).copied().unwrap_or(rows.depth[i]),
            })
            .collect();
        let nesting = order
            .iter()
            .enumerate()
            .map(|(at, &i)| {
                let below = depth.get(at + 1).copied().unwrap_or(0);
                let open = i != FILES && rows.open[i];
                Nesting {
                    depth: depth[at],
                    group: (i != FILES && matches!(list[i].kind, CueKind::Group(_))).then_some(open),
                    opens: open && below > depth[at],
                    ends: depth[at].saturating_sub(below),
                }
            })
            .collect();
        Self {
            revision,
            reordered,
            count: order.len(),
            sizes: Rc::new(heights.iter().map(|&height| size(px(0.0), px(height))).collect()),
            tops,
            scenes: order
                .iter()
                .enumerate()
                .filter(|&(_, &i)| i != FILES && list[i].is_scene())
                .map(|(at, _)| at)
                .collect(),
            shown,
            order,
            nesting,
            rows: rows.clone(),
        }
    }

    /// The place the cue `id` is shown at.
    fn place_of(&self, id: CueId) -> Option<usize> {
        self.shown.get(self.rows.position(id)?).copied().flatten()
    }

    fn height(&self, i: usize) -> f32 {
        self.sizes.get(i).map_or(0.0, |size| f32::from(size.height))
    }

    fn total(&self) -> f32 {
        self.tops.last().map_or(0.0, |top| top + self.height(self.tops.len() - 1))
    }

    /// The row of the nearest cue above (`down` false) or below place `at` in its list as shown, past scene markers and
    /// the cues of open groups; none past the row standing for files or out of the list.
    fn neighbour(&self, at: usize, down: bool) -> Option<usize> {
        let depth = self.nesting.get(at)?.depth;
        // Some(found or none): the walk ends; None: past it.
        let step = |place: usize| {
            let i = self.order[place];
            match self.nesting[place].depth {
                deeper if deeper > depth => None,
                shallower if shallower < depth => Some(None),
                _ if i == FILES => Some(None),
                _ if self.rows.cues[i].is_scene() => None,
                _ => Some(Some(i)),
            }
        };
        if down { (at + 1..self.count).find_map(step) } else { (0..at).rev().find_map(step) }?
    }

    /// Whether a chain runs past the scene marker at place `at` as shown, and whether its next cue waits.
    fn through(&self, at: usize, now: &rows::Context) -> Option<bool> {
        now.chain_past(self.neighbour(at, false), self.neighbour(at, true))
    }

    /// Whether place `at` shows a scene marker.
    fn is_scene_at(&self, at: usize) -> bool {
        self.order.get(at).is_some_and(|&i| i != FILES && self.rows.cues[i].is_scene())
    }

    /// What covers the top of the list where row `i` ends up there: the nearest scene marker above a cue's row, stuck.
    fn cover(&self, i: usize) -> f32 {
        let above = self.scenes.partition_point(|&scene| scene < i);
        if self.scenes.contains(&i) || above == 0 { 0.0 } else { SCENE_ROW }
    }

    /// The scene marker stuck over the top at `scrolled` (how far the list is scrolled down): its row, where it is
    /// drawn and how far its chain line is drawn back.
    fn stuck(&self, scrolled: f32) -> Option<(usize, f32, f32)> {
        let above = self.scenes.partition_point(|&scene| self.tops[scene] < scrolled);
        let scene = *self.scenes.get(above.checked_sub(1)?)?;
        let natural = self.tops[scene] - scrolled;
        let next = self.scenes.get(above).map_or(f32::INFINITY, |&next| self.tops[next] - scrolled);
        let at = (next - SCENE_ROW).min(0.0);
        (at > -SCENE_ROW).then(|| {
            let cut =
                ((at - natural).max(0.0) * rows::THROUGH_LINE / rows::INCOMING_TIP).min(rows::THROUGH_LINE);
            (scene, at, cut)
        })
    }
}

/// How far to scroll so a row at `top` (in the viewport) of `height` is wholly in view: 0 if it is, negative upwards.
/// `cover` is hidden at the top, `below` kept free under the row where the list is tall enough, `air` above it.
pub fn scroll_delta(top: f32, height: f32, viewport: f32, cover: f32, below: f32, air: f32) -> f32 {
    let free = if viewport > cover + air + height + below { below } else { 0.0 };
    let (first, last) = (cover + air, viewport - free);
    if top < first {
        top - first
    } else if top + height > last {
        top + height - last
    } else {
        0.0
    }
}

/// Rows being moved by a handle (see [`drag`]).
struct RowDrag {
    /// The cue whose handle was pressed; its row is the gap.
    pressed: CueId,
    /// The cues that move, in list order (none inside another that moves).
    moving: Vec<CueId>,
    /// The rows that go: the moving ones with the cues of their open groups, in order.
    hidden: Vec<CueId>,
    /// Scene markers move: they stay in the main list.
    main_only: bool,
    /// How many groups at most may be around the moving cues: groups nest no deeper than
    /// [`jq_show::MAX_GROUP_DEPTH`].
    most_around: usize,
    /// The pointer at the press and now (window).
    from: Point<Pixels>,
    at: Point<Pixels>,
    /// The pressed row's top left at the press (window), and its width.
    origin: Point<Pixels>,
    width: Pixels,
    /// Past the tolerance: the rows move.
    started: bool,
    /// Where among the rows that stay the moving ones go, and where they were.
    slot: usize,
    start: usize,
    /// Where the moving cues go, and where the pressed one was.
    target: Target,
    from_target: Target,
}

impl RowDrag {
    /// The count of the rows dragged, shown where it is more than one.
    fn label(&self) -> Option<String> {
        (self.moving.len() > 1).then(|| t!("status.cues", count = self.moving.len()))
    }

    /// The rows in the order shown: the rows that stay with the gap at its slot; the others moving hidden.
    fn order(&self, rows: &Rows) -> Option<Vec<usize>> {
        let pressed = rows.position(self.pressed)?;
        let mut order: Vec<usize> =
            (0..rows.len()).filter(|&i| !self.hidden.contains(&rows.cues[i].id)).collect();
        order.insert(self.slot.min(order.len()), pressed);
        Some(order)
    }
}

/// Row `i` of `rows` as [`drag::target`] sees it.
fn spot(rows: &Rows, i: usize) -> Spot {
    Spot { id: rows.cues[i].id, depth: rows.depth[i], parent: rows.parent[i], open: rows.open[i] }
}

/// The cues `selected` (in row order) without those inside another of them, and the rows that go with them: each
/// with the cues of its open group under it.
fn moving_rows(rows: &Rows, selected: &[CueId]) -> (Vec<CueId>, Vec<CueId>) {
    let (mut moving, mut hidden) = (Vec::new(), Vec::new());
    let mut inside: Option<usize> = None;
    for i in 0..rows.len() {
        let id = rows.cues[i].id;
        if inside.is_some_and(|depth| rows.depth[i] > depth) {
            hidden.push(id);
            continue;
        }
        inside = None;
        if selected.contains(&id) {
            moving.push(id);
            hidden.push(id);
            inside = Some(rows.depth[i]);
        }
    }
    (moving, hidden)
}

/// The depths the rows of `hidden` are shown at once they went to `target`: each moving one at the target's, the cues
/// of its group as far below it as before.
fn moved_depths(rows: &Rows, moving: &[CueId], hidden: &[CueId], target: Target) -> HashMap<CueId, usize> {
    let mut depths = HashMap::new();
    let mut shift = 0isize;
    for &id in hidden {
        let Some(i) = rows.position(id) else {
            continue;
        };
        if moving.contains(&id) {
            shift = target.depth as isize - rows.depth[i] as isize;
        }
        depths.insert(id, rows.depth[i].saturating_add_signed(shift));
    }
    depths
}

/// How far right of the rows' left edge the Menu key's context menu opens: past the colour stripe and the handle.
const MENU_INSET: Pixels = px(32.0);

/// Where the list was scrolled to, up and down and sideways: a new list starts there.
#[derive(Clone, Copy, Default)]
struct Scrolled {
    rows: Point<Pixels>,
    sideways: Point<Pixels>,
}

impl Global for Scrolled {}

pub struct CueList {
    store: Entity<Store>,
    toolbar: Entity<Toolbar>,
    list: VirtualListScrollHandle,
    /// The rows as of the show's revision and the store's open groups (`Store::open_revision`).
    rows: Option<((u64, u64), Rc<Rows>)>,
    places: Option<Places>,
    /// The playhead the list last followed.
    followed: Option<CueId>,
    /// A row to show once the list has been laid out, and how.
    reveal: Option<(CueId, Scroll)>,
    /// The smooth scroll in progress; shared with the wheel's handler.
    glider: Rc<RefCell<Glider>>,
    /// Wheel travel not yet a step.
    wheel: Rc<Cell<f32>>,
    /// When the scrollbars show.
    bar: HoverBar,
    /// Header and rows, sideways.
    sideways: ScrollHandle,
    /// Rows being moved.
    drag: Option<RowDrag>,
    /// The rows being moved as the soundboard sees them, which can take them.
    list_drag: Entity<board::ListDrag>,
    /// The order shown after a move until the show's answer arrives (its revision then), and the depths of the rows
    /// that moved.
    moved: Option<(u64, Vec<CueId>, HashMap<CueId, usize>)>,
    /// Rows sliding to their new places.
    shifts: drag::Shifts,
    /// The last frame a row drag scrolled the list.
    scrolled_at: Option<Instant>,
    /// Audio files dragged over the window (edit mode).
    files: FileDrop,
    /// Where the row standing for the files over the list is: its slot among the rows (as a row drag's gap's), and
    /// where they go.
    files_at: Option<(usize, Target)>,
    /// Files let go over the list: where they go and what their row shows, until their cues are shown (or nothing is
    /// added), and which drop it was.
    dropped: Option<(usize, Target, FilesLook, u64)>,
    drops: u64,
    /// Where the rows were drawn (window).
    rows_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The field that finds a cue, while it is open.
    find: Option<Entity<FindBar>>,
    /// The Menu key was pressed: the context menu opens at the selected cue with the next frame.
    menu_key: bool,
    hooks: Hooks,
    _subscriptions: Vec<Subscription>,
}

impl CueList {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let toolbar = cx.new(|cx| Toolbar::new(store.clone(), window, cx));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&store, |this, store, event, cx| match event {
                StoreEvent::Reveal(id, how) => {
                    this.reveal = Some((*id, *how));
                    cx.notify();
                }
                StoreEvent::CloseFind => {
                    this.find = None;
                    cx.notify();
                }
                // The selected cue's row is shown first, so the menu opens beside it.
                StoreEvent::CueMenu if store.read(cx).board.is_none() => {
                    let selected = store.read(cx).selection.selected;
                    if let Some(id) = selected {
                        this.reveal = Some((id, Scroll::Instant));
                    }
                    this.hooks.menu_cue.set(selected);
                    this.menu_key = true;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&store, window, |this, store, event, window, cx| {
                if *event == StoreEvent::Find {
                    let find = this.find.get_or_insert_with(|| {
                        let find = cx.new(|cx| FindBar::new(store.clone(), window, cx));
                        // The match is marked in its row.
                        cx.observe(&find, |_, _, cx| cx.notify()).detach();
                        find
                    });
                    find.clone().update(cx, |find, cx| find.focus(window, cx));
                    cx.notify();
                }
            }),
            // The window lost the focus (Alt+Tab): no release comes, so the drag ends here, moving nothing.
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() && this.drag.is_some() {
                    this.cancel_drag(cx);
                }
            }),
        ];
        let this = cx.entity().downgrade();
        let grab: rows::Grab = Rc::new(move |id, at, _, cx| {
            let _ = this.update(cx, |this, cx| this.press_handle(id, at, cx));
        });
        let scrolled = cx.try_global::<Scrolled>().copied().unwrap_or_default();
        let list = VirtualListScrollHandle::new();
        list.set_offset(scrolled.rows);
        let sideways = ScrollHandle::new();
        sideways.set_offset(scrolled.sideways);
        Self {
            store: store.clone(),
            toolbar,
            list,
            rows: None,
            places: None,
            followed: None,
            reveal: None,
            glider: Rc::default(),
            wheel: Rc::default(),
            bar: HoverBar::default(),
            sideways,
            drag: None,
            list_drag: board::list_drag(cx),
            moved: None,
            shifts: drag::Shifts::default(),
            scrolled_at: None,
            files: FileDrop::default(),
            files_at: None,
            dropped: None,
            drops: 0,
            rows_bounds: Rc::default(),
            find: None,
            menu_key: false,
            hooks: Hooks { store, grab, suppress_click: Rc::default(), menu_cue: Rc::default() },
            _subscriptions: subscriptions,
        }
    }

    /// The rows as of now: built again with a new view or a group opened or closed.
    fn current_rows(&mut self, cx: &App) -> Option<Rc<Rows>> {
        let store = self.store.read(cx);
        let show = store.show.as_ref()?;
        let key = (show.revision, store.open_revision);
        match &self.rows {
            Some((built, rows)) if *built == key => Some(rows.clone()),
            _ => {
                let rows = Rc::new(Rows::of(show, &store.open_groups));
                self.rows = Some((key, rows.clone()));
                Some(rows)
            }
        }
    }

    fn update_places(&mut self, cx: &Context<Self>) {
        self.place_files(Instant::now(), cx);
        let rows = self.current_rows(cx);
        let store = self.store.read(cx);
        let (Some(show), Some(rows)) = (store.show.as_ref(), rows) else {
            self.places = None;
            self.rows = None;
            self.drag = None;
            self.moved = None;
            self.files.drag = None;
            self.dropped = None;
            self.files_at = None;
            return;
        };
        let revision = (show.revision, store.open_revision);
        // Any new view replaces the order shown after a move.
        if self.moved.as_ref().is_some_and(|(revision, _, _)| *revision != show.revision) {
            self.moved = None;
        }
        // Show mode, or a moving cue gone: the drag ends.
        let editing = show.mode() == Mode::Edit;
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| !editing || drag.hidden.iter().any(|&id| rows.position(id).is_none()))
        {
            self.drag = None;
            self.shifts.clear();
        }
        if !editing {
            self.files.drag = None;
        }
        let mut depths = HashMap::new();
        let order = match (&self.drag, &self.moved) {
            (Some(drag), _) if drag.started => {
                depths.insert(drag.pressed, drag.target.depth);
                drag.order(&rows)
            }
            (_, Some((_, ids, moved))) => {
                depths.clone_from(moved);
                ids.iter().map(|&id| rows.position(id)).collect()
            }
            _ => None,
        };
        let files = self.files_at.map_or(0, |(_, target)| target.depth);
        let order = match self.files_at {
            Some((slot, _)) => {
                let mut order = order.unwrap_or_else(|| (0..rows.len()).collect());
                order.insert(slot.min(order.len()), FILES);
                Some(order)
            }
            None => order,
        };
        if order.is_some()
            || self.places.as_ref().is_none_or(|places| places.reordered || places.revision != revision)
        {
            self.places = Some(Places::of(&rows, order, &depths, files, revision));
        }
    }

    /// How far the list is scrolled down.
    fn scrolled(&self) -> f32 {
        -f32::from(self.list.offset().y)
    }

    /// Scrolls to `to` (clamped), ending a glide.
    fn scroll_to(&mut self, to: f32) {
        let most = self.places.as_ref().map_or(0.0, |places| places.total())
            - f32::from(self.rows_bounds.get().size.height);
        self.glider.borrow_mut().cancel();
        self.list.set_offset(point(self.list.offset().x, px(-to.clamp(0.0, most.max(0.0)))));
    }

    /// Where the Menu key opens the context menu: under the selected cue's row, past its colour stripe and handle;
    /// without one shown, at the top of the list.
    fn menu_point(&self, cx: &Context<Self>) -> Point<Pixels> {
        let rows = self.rows_bounds.get();
        // The rows' start, or the area's when they are scrolled sideways past it.
        let x = rows.origin.x.max(self.sideways.bounds().origin.x) + MENU_INSET;
        let store = self.store.read(cx);
        let row = self.places.as_ref().and_then(|places| {
            let shown = places.place_of(store.selection.selected?)?;
            Some(places.tops[shown] + places.height(shown) - self.scrolled())
        });
        let y = row.map_or(Pixels::ZERO, |bottom| px(bottom).clamp(Pixels::ZERO, rows.size.height));
        point(x, rows.origin.y + y)
    }

    /// A press on the handle of `id`'s row: a drag once the pointer travels (edit mode).
    fn press_handle(&mut self, id: CueId, at: Point<Pixels>, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let (Some(show), Some(places)) = (store.show.as_ref(), self.places.as_ref()) else {
            return;
        };
        let rows = places.rows.clone();
        let Some(i) = rows.position(id).filter(|_| show.mode() == Mode::Edit) else {
            return;
        };
        let Some(shown) = places.shown[i] else {
            return;
        };
        let selected = drag::dragged(&rows.cues, &store.selection, id);
        let (moving, hidden) = moving_rows(&rows, &selected);
        let moving_cues = || moving.iter().filter_map(|&each| rows.position(each)).map(|at| &rows.cues[at]);
        let main_only = moving_cues().any(|cue| matches!(cue.kind, CueKind::Scene(_)));
        let levels = moving_cues().map(|cue| cue.group_levels()).max().unwrap_or(0);
        let most_around = jq_show::MAX_GROUP_DEPTH.saturating_sub(levels);
        let bounds = self.rows_bounds.get();
        let scrolled = self.scrolled();
        // The scene marker stuck over the top is drawn there, not in its place.
        let top = match places.stuck(scrolled) {
            Some((stuck, at, _)) if stuck == shown => at,
            _ => places.tops[shown] - scrolled,
        };
        let stays = |each: &usize| !hidden.contains(&rows.cues[*each].id);
        let slot = (0..i).filter(stays).count();
        let from_target = Target {
            group: rows.parent[i],
            index: (0..i).filter(stays).filter(|&each| rows.parent[each] == rows.parent[i]).count(),
            depth: rows.depth[i],
        };
        self.drag = Some(RowDrag {
            pressed: id,
            moving,
            hidden,
            main_only,
            most_around,
            from: at,
            at,
            origin: point(bounds.origin.x, bounds.origin.y + px(top)),
            width: bounds.size.width,
            started: false,
            slot,
            start: slot,
            target: from_target,
            from_target,
        });
        cx.notify();
    }

    /// The pointer moved while a handle is pressed (`pressed`: the left button still is; `copy`: Ctrl is held).
    fn pointer_moved(
        &mut self,
        at: Point<Pixels>,
        pressed: bool,
        copy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        // Let go where the window did not hear it: nothing moves.
        if !pressed {
            self.cancel_drag(cx);
            return;
        }
        if !drag.started {
            if ((at - drag.from).magnitude() as f32) < drag::TOLERANCE {
                return;
            }
            drag.started = true;
            self.hooks.suppress_click.set(true);
            crate::widgets::hide_tips(window, cx);
        }
        drag.at = at;
        let cues = self.board_cues(cx);
        let window = window.window_handle().window_id();
        self.list_drag.update(cx, |shared, cx| {
            let target = shared.over.as_ref().and_then(|over| over.target);
            shared.over = Some(board::CuesDragged { cues, at, window, copy, target });
            cx.notify();
        });
        self.place_gap(Instant::now(), cx);
        cx.notify();
    }

    /// The dragged cues buttons can start: those in no group.
    fn board_cues(&self, cx: &App) -> Vec<CueId> {
        let show = self.store.read(cx).show.as_ref();
        let moving = self.drag.as_ref().map(|drag| drag.moving.clone()).unwrap_or_default();
        moving.into_iter().filter(|&id| show.is_some_and(|show| show.position(id).is_some())).collect()
    }

    /// The cell of the soundboard the dragged rows are over.
    fn over_board(&self, cx: &App) -> Option<board::BoardCell> {
        self.list_drag.read(cx).over.as_ref().and_then(|over| over.target)
    }

    /// The rows are no longer dragged: the soundboard forgets them.
    fn end_list_drag(&self, cx: &mut App) {
        self.list_drag.update(cx, |shared, cx| {
            if shared.over.take().is_some() {
                cx.notify();
            }
        });
    }

    /// Moves the gap to where the pointer is, the rows between sliding, and works out where the cues would go.
    fn place_gap(&mut self, now: Instant, cx: &App) {
        let over_board = self.list_drag.read(cx).over.as_ref().is_some_and(|over| over.target.is_some());
        let (Some(places), Some(drag)) = (self.places.as_ref(), self.drag.as_mut()) else {
            return;
        };
        let rows = places.rows.clone();
        let Some(pressed) = rows.position(drag.pressed) else {
            return;
        };
        let bounds = self.rows_bounds.get();
        let y = f32::from(drag.at.y - bounds.origin.y) - f32::from(self.list.offset().y);
        let stay_rows: Vec<usize> =
            (0..rows.len()).filter(|&i| !drag.hidden.contains(&rows.cues[i].id)).collect();
        let stay: Vec<Spot> = stay_rows.iter().map(|&i| spot(&rows, i)).collect();
        let gap = row_height(&rows.cues[pressed]);
        // Over the soundboard the rows stay where they were.
        let (slot, target) = if over_board {
            (drag.start, drag.from_target)
        } else if drag.main_only {
            let units = drag::units(&stay, |at| row_height(&rows.cues[stay_rows[at]]));
            let unit = drag::slot_at(units.iter().map(|&(_, height)| height), gap, y);
            let slot = units.get(unit).map_or(stay.len(), |&(at, _)| at);
            (slot, Target { group: None, index: unit, depth: 0 })
        } else {
            let heights = stay_rows.iter().map(|&i| row_height(&rows.cues[i]));
            let (slot, level) = drag::slot_and_level(heights, gap, y);
            // Inside a list too deep for the moving groups the gap stays where it was.
            match drag::target_within(&stay, slot, level, drag.most_around) {
                Some(target) => (slot, target),
                None => (drag.slot, drag.target),
            }
        };
        drag.target = target;
        if slot == drag.slot {
            return;
        }
        if !cx.reduce_motion() {
            let tops = |drag: &RowDrag| -> HashMap<CueId, f32> {
                let mut top = 0.0;
                let mut tops = HashMap::new();
                for i in drag.order(&rows).unwrap_or_default() {
                    tops.insert(rows.cues[i].id, top);
                    top += row_height(&rows.cues[i]);
                }
                tops
            };
            let before = tops(drag);
            drag.slot = slot;
            self.shifts.start(&before, &tops(drag), now);
        }
        drag.slot = slot;
    }

    /// The handle let go: the cues go to the gap (a single cue only if it moved, a group always) as one move, into an
    /// open group or out of it as the gap shows, shown in their new order until the show's answer arrives. Over a cell
    /// of the soundboard those in no group become buttons there instead, with copies of their own if `copy` (Ctrl held).
    fn released(&mut self, copy: bool, cx: &mut Context<Self>) {
        let board_cues = self.board_cues(cx);
        let Some(drag) = self.drag.take() else {
            return;
        };
        self.shifts.clear();
        let target = self.over_board(cx);
        self.end_list_drag(cx);
        cx.notify();
        if let Some(target) = target.filter(|_| drag.started) {
            if !board_cues.is_empty() {
                self.store.update(cx, |store, cx| board::add_cues(store, target, board_cues, copy, cx));
            }
            return;
        }
        let stays = drag.slot == drag.start && drag.target == drag.from_target;
        if !drag.started || (drag.moving.len() == 1 && stays) {
            return;
        }
        let Some(places) = self.places.as_ref() else {
            return;
        };
        let rows = places.rows.clone();
        let ids: Vec<CueId> = rows.cues.iter().map(|cue| cue.id).collect();
        let revision = self.store.read(cx).show.as_ref().map_or(0, |show| show.revision);
        let depths = moved_depths(&rows, &drag.moving, &drag.hidden, drag.target);
        self.moved = Some((revision, drag::moved_order(&ids, &drag.hidden, drag.slot), depths));
        let this = cx.entity().downgrade();
        let op = EditOp::MoveInto { ids: drag.moving, group: drag.target.group, to: drag.target.index };
        self.store.update(cx, |store, cx| {
            store.edit_or(
                op,
                |_, _| {},
                move |_, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.moved = None;
                        cx.notify();
                    });
                },
                cx,
            )
        });
    }

    fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        self.end_list_drag(cx);
        self.shifts.clear();
        cx.notify();
    }

    /// The rows in the order shown without a drag: the rows', or after a move until the show's answer.
    fn base_order(&self, rows: &Rows) -> Vec<usize> {
        self.moved
            .as_ref()
            .and_then(|(_, ids, _)| ids.iter().map(|&id| rows.position(id)).collect())
            .unwrap_or_else(|| (0..rows.len()).collect())
    }

    /// Where files over the list go: their slot among the rows shown (as a row drag's gap's is,
    /// [`drag::slot_and_level`], so the row standing for them stays put while the pointer is over it), and the list and
    /// index they get there.
    fn files_slot(&self, cx: &App) -> Option<(usize, Target)> {
        if let Some((slot, target, _, _)) = &self.dropped {
            return Some((*slot, *target));
        }
        if self.drag.is_some() {
            return None;
        }
        let at = self.files.over()?;
        self.store.read(cx).show.as_ref()?;
        let (_, rows) = self.rows.as_ref()?;
        let order = self.base_order(rows);
        let y = f32::from(at.y - self.rows_bounds.get().origin.y) + self.scrolled();
        let (slot, level) =
            drag::slot_and_level(order.iter().map(|&i| row_height(&rows.cues[i])), CUE_ROW, y);
        let stay: Vec<Spot> = order.iter().map(|&i| spot(rows, i)).collect();
        Some((slot, drag::target(&stay, slot, level)))
    }

    /// Moves the row standing for the files to where the pointer is (or takes it away), the rows between sliding.
    fn place_files(&mut self, now: Instant, cx: &App) {
        let slot = self.files_slot(cx);
        if slot == self.files_at {
            return;
        }
        let moves = slot.map(|(at, _)| at) != self.files_at.map(|(at, _)| at);
        if moves
            && !cx.reduce_motion()
            && let Some((_, rows)) = self.rows.as_ref()
        {
            let order = self.base_order(rows);
            let tops = |files: Option<usize>| -> HashMap<CueId, f32> {
                let mut top = 0.0;
                let mut tops = HashMap::new();
                for (at, &i) in order.iter().enumerate() {
                    if files == Some(at) {
                        top += CUE_ROW;
                    }
                    tops.insert(rows.cues[i].id, top);
                    top += row_height(&rows.cues[i]);
                }
                tops
            };
            let (before, after) = (tops(self.files_at.map(|(at, _)| at)), tops(slot.map(|(at, _)| at)));
            self.shifts.start(&before, &after, now);
        }
        self.files_at = slot;
    }

    /// Files let go over the list become sound cues where they are, the first selected and shown; the row standing
    /// for them stays until they are shown (in the same update, so both never show), or goes when nothing is added.
    fn files_dropped(&mut self, files: FileDrag, _: &mut Window, cx: &mut Context<Self>) {
        self.files.drag = Some(files);
        let slot = self.files_slot(cx);
        let (Some((slot, target)), Some(files)) = (slot, self.files.drag.take()) else {
            return;
        };
        self.drops += 1;
        let drop = self.drops;
        self.dropped = Some((slot, target, files.look(), drop));
        let this = cx.entity().downgrade();
        let shown = {
            let this = this.clone();
            move |cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.files_landed(drop, cx));
            }
        };
        let place = match target.group {
            Some(group) => Place::in_group(group, target.index),
            None => Place::at(target.index),
        };
        let added = commands::add_dropped_audio(&self.store, files.paths, place, shown, cx);
        cx.spawn(async move |_, cx| {
            added.await;
            let _ = this.update(cx, |this, cx| this.files_landed(drop, cx));
        })
        .detach();
    }

    /// The cues of drop `drop` are shown, or nothing was added: its row goes (the rows below stay where they are).
    fn files_landed(&mut self, drop: u64, cx: &mut Context<Self>) {
        if self.dropped.as_ref().is_some_and(|(_, _, _, each)| *each == drop) {
            self.dropped = None;
            self.files_at = None;
            self.shifts.clear();
            cx.notify();
        }
    }

    /// Scrolls while a drag is near the list's top or bottom edge (rows: evenly; files: faster
    /// closer to the edge), every frame, also while the pointer holds still; rows sliding ask for frames too.
    fn drag_frame(&mut self, now: Instant, window: &mut Window, cx: &Context<Self>) {
        if self.shifts.settle(now) {
            window.request_animation_frame();
        }
        let Some(places) = self.places.as_ref() else {
            return;
        };
        let rows = self.rows_bounds.get();
        let (top, bottom) = (f32::from(rows.top()) - HEADER, f32::from(rows.bottom()));
        let scrolled = self.scrolled();
        let most = (places.total() - f32::from(rows.size.height)).max(0.0);
        let step = match (&self.drag, self.files.over()) {
            (Some(drag), _) if drag.started => {
                let beside =
                    drag.at.x >= rows.left() && drag.at.x <= rows.right() && self.over_board(cx).is_none();
                let direction = if beside {
                    drag::auto_scroll(top, bottom, f32::from(drag.at.y), scrolled, most)
                } else {
                    0.0
                };
                if direction == 0.0 {
                    self.scrolled_at = None;
                    0.0
                } else {
                    let elapsed =
                        self.scrolled_at.map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
                    self.scrolled_at = Some(now);
                    window.request_animation_frame();
                    drag::auto_step(direction, elapsed)
                }
            }
            (_, Some(at)) => {
                let speed = drag::edge_speed(top, bottom, f32::from(at.y), HEADER);
                if speed != 0.0 {
                    window.request_animation_frame();
                }
                speed
            }
            _ => 0.0,
        };
        let to = (scrolled + step).clamp(0.0, most);
        if to != scrolled {
            self.scroll_to(to);
            if self.drag.as_ref().is_some_and(|drag| drag.started) {
                self.place_gap(now, cx);
            }
            self.update_places(cx);
        }
    }

    /// Follows the playhead and shows the row asked for, once the list knows its height; moves a glide in progress.
    fn scroll(&mut self, window: &mut Window, cx: &Context<Self>) {
        let now = Instant::now();
        let mut current = -f32::from(self.list.offset().y);
        let moved = self.glider.borrow_mut().frame(current, now);
        if let Some(position) = moved {
            let x = self.list.offset().x;
            self.list.set_offset(point(x, px(-position)));
            // A new glide starts from here: from where the list was, the glider would take this frame's move for
            // the user's and end it.
            current = position;
        }
        if self.glider.borrow().active() {
            window.request_animation_frame();
        }
        let store = self.store.read(cx);
        let Some(places) = self.places.as_ref().filter(|_| store.show.is_some()) else {
            return;
        };
        let playhead = store.state.playhead;
        if playhead.is_none() {
            self.followed = None;
        }
        let shown = |id: CueId| places.place_of(id);
        let follow = playhead.filter(|&id| Some(id) != self.followed).and_then(|id| Some((id, shown(id)?)));
        let reveal = self.reveal.and_then(|(id, how)| Some((shown(id)?, how)));
        if follow.is_none() && reveal.is_none() {
            self.reveal = None;
            return;
        }
        let viewport = f32::from(self.list.bounds().size.height);
        if viewport <= 0.0 {
            // Not laid out yet: next frame. A panel without height shows it once it has some.
            if self.list.bounds() == Bounds::default() {
                window.request_animation_frame();
            }
            return;
        }
        let most = (places.total() - viewport).max(0.0);
        // Relative to where the list is heading, so a new target adds to a glide in progress.
        let heading = self.glider.borrow().target().unwrap_or(current);
        let mut target = heading;
        let mut smooth = false;
        let mut apply = |i: usize, below: f32, air: f32| {
            let top = places.tops[i] - target;
            let delta = scroll_delta(top, places.height(i), viewport, places.cover(i), below, air);
            target = (target + delta).clamp(0.0, most);
            delta
        };
        if let Some((id, at)) = follow {
            self.followed = Some(id);
            let below =
                (at + 1..=(at + FOLLOW_ROWS).min(places.count)).map(|row| places.height(row)).sum::<f32>();
            // The end row counts as one, without the room under it.
            let below = if at + FOLLOW_ROWS >= places.count { below - BOTTOM } else { below };
            // A move of no more than a row is instant. Positions are rounded, coarser the further down, so one row can
            // come out a little longer.
            smooth |= apply(at, below, 0.0).abs() > CUE_ROW + 1.0;
        }
        if let Some((at, how)) = reveal {
            apply(at, REVEAL_BELOW, REVEAL_AIR);
            smooth |= how == Scroll::Smooth;
        }
        self.reveal = None;
        if target == heading {
            return;
        }
        if smooth {
            self.glider.borrow_mut().glide_to(current, target, now, duration_for(target - current));
            window.request_animation_frame();
        } else {
            self.glider.borrow_mut().cancel();
            self.list.set_offset(point(self.list.offset().x, px(-target)));
        }
    }

    /// How the row of `id` is drawn while rows are dragged.
    fn phase(&self, id: CueId) -> Phase {
        match &self.drag {
            Some(drag) if drag.started && drag.pressed == id => Phase::Gap(drag.label()),
            _ => Phase::Normal,
        }
    }

    /// What the rows share now.
    fn context<'a>(
        &self,
        store: &'a Store,
        places: &'a Places,
        editing: bool,
        cx: &App,
    ) -> Option<rows::Context<'a>> {
        let show = store.show.as_ref()?;
        let rows = &places.rows;
        Some(rows::Context {
            show,
            state: &store.state,
            editing,
            head: store.state.playhead.and_then(|id| rows.position(id)).unwrap_or(rows.len()),
            selection: &store.selection,
            found: self.find.as_ref().and_then(|find| find.read(cx).found()),
            rows,
        })
    }

    /// The row shown at `at`.
    fn row(&self, at: usize, now: Instant, window: &mut Window, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let Some(places) = self.places.as_ref() else {
            return div().into_any_element();
        };
        let editing = store.editing();
        let Some(context) = self.context(store, places, editing, cx) else {
            return div().into_any_element();
        };
        let list = &places.rows.cues;
        let Some(&i) = places.order.get(at) else {
            return div()
                .w_full()
                .pb(px(BOTTOM))
                .child(rows::end_row(context.head >= list.len()))
                .into_any_element();
        };
        let above = at.checked_sub(1).and_then(|at| places.order.get(at).copied()).filter(|&i| i != FILES);
        let nesting = places.nesting[at];
        // The arrow from above comes only from a row of the same list, as shown.
        let same_list = at.checked_sub(1).is_some_and(|before| places.nesting[before].depth == nesting.depth);
        if i == FILES {
            let mut look = match (&self.dropped, &self.files.drag) {
                (Some((_, _, look, _)), _) => look.clone(),
                (None, Some(files)) => files.look(),
                (None, None) => FilesLook::default(),
            };
            let target = self.files_at.map(|(_, target)| target).unwrap_or_default();
            if look.count.is_none() {
                look.number = commands::new_number(context.show, target.group, target.index);
            }
            let incoming = above.filter(|_| same_list).and_then(|above| {
                Some((rows::arrow_below(above, &context)?, self.shifts.offset(list[above].id, now)))
            });
            return rows::files_row(&look, incoming, nesting).into_any_element();
        }
        let id = ElementId::named_usize("cue", i);
        let phase = self.phase(list[i].id);
        let shown_above = at.checked_sub(1).map(|before| places.nesting[before]);
        let row = if list[i].is_scene() {
            let mut look = SceneLook::of(i, &context);
            // Out of a portal only right under the cues of the open group, as shown.
            if places.reordered {
                // The chain past it is the one between the cues shown around it.
                look.through = places.through(at, &context);
                look.portal_in = look.through.is_some();
            }
            look.portal_in &= shown_above.is_some_and(|above| above.depth > nesting.depth);
            rows::scene_row(id, &look, editing, 0.0, &phase, &self.hooks, window).into_any_element()
        } else {
            let mut look = CueLook::of(i, &context);
            look.nesting = nesting;
            // A group shown without its cues under it (they are being dragged) needs no portal, and the rows that
            // were around them none either.
            if !nesting.opens {
                look.as_closed(i, &context);
            }
            if !shown_above.is_some_and(|above| above.opens) {
                look.portal_entry = None;
            }
            if !shown_above.is_some_and(|above| above.depth > nesting.depth) {
                look.portal_in = None;
            }
            // The arrow from above goes with the row it starts from: in the order shown, the one of the row shown
            // above now (to its next cue, past the cues of a group dragged with it and markers dragged away), faded
            // and sliding as that row is.
            if places.reordered {
                look.incoming = above
                    .filter(|_| same_list && !shown_above.is_some_and(|above| above.opens))
                    .and_then(|above| rows::arrow_shown(above, &context));
                look.incoming_content = above.map_or(1.0, |above| self.phase(list[above].id).content());
                // The chains past scene markers as shown: into this row through the marker shown above it, and
                // from it to the marker shown below.
                look.through = at
                    .checked_sub(1)
                    .filter(|&above| places.is_scene_at(above))
                    .and_then(|above| places.through(above, &context));
                look.outgoing_to_scene = (places.is_scene_at(at + 1)
                    && places.nesting.get(at + 1).is_some_and(|below| below.depth == nesting.depth))
                .then(|| context.chain_to(i, places.neighbour(at, true)))
                .flatten();
                // Out of the portal of the open group whose cues are shown right above it (a marker that was
                // between them dragged away).
                look.portal_in = places
                    .neighbour(at, false)
                    .filter(|_| shown_above.is_some_and(|above| above.depth > nesting.depth))
                    .filter(|&group| places.shown[group].is_some_and(|place| places.nesting[place].opens))
                    .and_then(|group| rows::arrow_shown(group, &context))
                    .map(|arrow| arrow.waiting);
            }
            look.incoming_shift = above.map_or(0.0, |above| {
                self.shifts.offset(list[above].id, now) - self.shifts.offset(list[i].id, now)
            });
            rows::cue_row(id, &look, editing, &phase, &self.hooks).into_any_element()
        };
        // Sliding to its place.
        let offset = self.shifts.offset(list[i].id, now);
        if offset == 0.0 {
            return row;
        }
        div().w_full().child(div().relative().top(px(offset)).w_full().child(row)).into_any_element()
    }

    /// The scene marker stuck over the top, if one is.
    fn stuck_scene(&self, window: &mut Window, cx: &Context<Self>) -> Option<AnyElement> {
        let store = self.store.read(cx);
        let places = self.places.as_ref()?;
        let (shown, at, cut) = places.stuck(self.scrolled())?;
        let scene = places.order[shown];
        let editing = store.show.as_ref()?.mode() == Mode::Edit;
        let now = self.context(store, places, editing, cx)?;
        let mut look = SceneLook::of(scene, &now);
        if places.reordered {
            look.through = places.through(shown, &now);
        }
        let phase = self.phase(look.id);
        let row = rows::scene_row("stuck-scene".into(), &look, now.editing, cut, &phase, &self.hooks, window);
        Some(div().absolute().left_0().right_0().top(px(at)).child(row).into_any_element())
    }

    /// The copy of the pressed row following the pointer, and a cover with the grabbing cursor over the whole window
    /// (no hover beneath), over everything.
    fn floating(&self, window: &mut Window, cx: &Context<Self>) -> Option<AnyElement> {
        let drag = self.drag.as_ref().filter(|drag| drag.started)?;
        let store = self.store.read(cx);
        let places = self.places.as_ref()?;
        let i = places.rows.position(drag.pressed)?;
        let list = &places.rows.cues;
        let now = self.context(store, places, true, cx)?;
        let phase = Phase::Float(drag.label());
        let (row, chains) = if list[i].is_scene() {
            let look = SceneLook::of(i, &now);
            let row = rows::scene_row("floating".into(), &look, true, 0.0, &phase, &self.hooks, window);
            (row.into_any_element(), None)
        } else {
            // The copy stands alone: not indented, without rails.
            let mut look = CueLook::of(i, &now);
            look.nesting = Nesting { group: look.nesting.group, ..Nesting::default() };
            look.as_closed(i, &now);
            let chains = rows::floating_chains(i, &look, &phase, &now);
            (
                rows::cue_row("floating".into(), &look, true, &phase, &self.hooks).into_any_element(),
                Some(chains),
            )
        };
        let at = drag.origin + (drag.at - drag.from);
        let viewport = window.viewport_size();
        let layer = div()
            .id("drag-cover")
            .w(viewport.width)
            .h(viewport.height)
            .occlude()
            .child(
                div()
                    .absolute()
                    .left(at.x)
                    .top(at.y)
                    .w(drag.width)
                    .h(px(row_height(&list[i])))
                    .opacity(0.8)
                    .child(row)
                    .children(chains),
            )
            // Over the copy, whose handle stays under the pointer and would show its open hand.
            .child(div().id("drag-cursor").absolute().inset_0().occlude().cursor(CursorStyle::ClosedHand));
        Some(
            deferred(anchored().position(point(px(0.0), px(0.0))).child(layer))
                .with_priority(DRAG_PRIORITY)
                .into_any_element(),
        )
    }

    /// Follows the pointer while a handle is pressed, anywhere in the window (capture phase: a row's click stops its
    /// release from bubbling).
    fn drag_listeners(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moving = this.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let pressed = e.pressed_button == Some(MouseButton::Left);
                        let copy = e.modifiers.secondary(cx);
                        let _ = moving
                            .update(cx, |this, cx| this.pointer_moved(e.position, pressed, copy, window, cx));
                    }
                });
                let releasing = this.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                        let copy = e.modifiers.secondary(cx);
                        let _ = releasing.update(cx, |this, cx| this.released(copy, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// The mouse wheel, taken before the list scrolls (capture phase) where it would scroll the list: in the selection
    /// and playhead modes a step per notch; scrolling, a notch glides (`NOTCH` px), a touchpad's or a finger's pixels
    /// move the list at once, in both directions, and end a glide.
    fn wheel_modes(&self) -> impl IntoElement {
        let store = self.store.clone();
        let pending = self.wheel.clone();
        let glider = self.glider.clone();
        let total = self.places.as_ref().map_or(0.0, Places::total);
        let list = self.list.clone();
        let sideways = self.sideways.clone();
        canvas(
            // Its own hitbox, so the wheel is left alone where a dialog or popover covers the list.
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                let store = store.clone();
                let pending = pending.clone();
                let glider = glider.clone();
                let list = list.clone();
                let sideways = sideways.clone();
                let view = window.current_view();
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                        return;
                    }
                    let wheel = store
                        .read(cx)
                        .show
                        .as_ref()
                        .map_or(WheelMode::Scroll, |show| show.view.settings.wheel);
                    let scrolls = wheel == WheelMode::Scroll || e.modifiers.control;
                    let rows_most = (total - f32::from(list.bounds().size.height)).max(0.0);
                    if let (true, ScrollDelta::Pixels(delta)) = (scrolls, e.delta) {
                        glider.borrow_mut().cancel();
                        // Both here: the rows and what scrolls sideways are areas of their own, each of which would
                        // leave a diagonal scroll to one direction at a time.
                        let (rows, side) = (list.offset(), sideways.offset());
                        let y = pan(rows.y, delta.y, px(rows_most));
                        let x = pan(side.x, delta.x, sideways.max_offset().x);
                        if let Some(y) = y {
                            list.set_offset(point(rows.x, y));
                        }
                        if let Some(x) = x {
                            sideways.set_offset(point(x, side.y));
                        }
                        if x.is_some() || y.is_some() {
                            cx.stop_propagation();
                            cx.notify(view);
                        }
                        return;
                    }
                    // Sideways (a notch with nothing up or down, a touchpad's mostly so) is left to the area that
                    // scrolls sideways; `signum` of 0 is 1.
                    let delta = match e.delta {
                        ScrollDelta::Pixels(delta) if delta.y.abs() < delta.x.abs() => 0.0,
                        ScrollDelta::Pixels(delta) => -f32::from(delta.y),
                        ScrollDelta::Lines(delta) if delta.y == 0.0 => 0.0,
                        ScrollDelta::Lines(delta) => -delta.y.signum() * WHEEL_STEP,
                    };
                    if delta == 0.0 {
                        return;
                    }
                    if scrolls {
                        cx.stop_propagation();
                        let current = -f32::from(list.offset().y);
                        let mut glider = glider.borrow_mut();
                        let heading = glider.target().unwrap_or(current);
                        // One notch is one step, however many lines the platform reports for it (X11: three).
                        let target = (heading + delta.signum() * NOTCH).clamp(0.0, rows_most);
                        glider.glide_to(current, target, Instant::now(), WHEEL_GLIDE);
                        cx.notify(view);
                        return;
                    }
                    cx.stop_propagation();
                    let travel = pending.get() + delta;
                    if travel.abs() < WHEEL_STEP {
                        pending.set(travel);
                        return;
                    }
                    pending.set(0.0);
                    let step = travel.signum() as i32;
                    store.update(cx, |store, cx| {
                        if wheel == WheelMode::Playhead {
                            store.act(if step > 0 { Action::PlayheadNext } else { Action::PlayheadPrev });
                        } else {
                            store.move_selection(Move::By(step), false, cx);
                        }
                    });
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// While audio files are over the window, the outline and the hint, the outline's bottom corners rounded (11 px)
    /// but in a panel window.
    fn drop_zone(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        // Not under a dialog of the window (the group dialog takes the files there).
        let shown =
            self.files.drag.is_some() && (in_panel_window(window, cx) || !crate::widgets::dialog_open(cx));
        let bottom = (!in_panel_window(window, cx)).then_some(px(11.0));
        drag::drop_zone("cue-list", shown, self.files.over().is_some(), bottom, None, window, cx)
    }
}

impl CueList {
    /// Keeps where the list is scrolled to for the next list built ([`Scrolled`]).
    fn remember_scroll(&self, cx: &mut App) {
        let now = Scrolled { rows: self.list.offset(), sideways: self.sideways.offset() };
        let kept = cx.try_global::<Scrolled>().copied().unwrap_or_default();
        if (now.rows, now.sideways) != (kept.rows, kept.sideways) {
            cx.set_global(now);
        }
    }
}

impl Render for CueList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.update_places(cx);
        self.scroll(window, cx);
        self.remember_scroll(cx);
        let now = Instant::now();
        self.drag_frame(now, window, cx);
        let store = self.store.read(cx);
        let editing = store.editing();
        let linked = store.selection_mode() == SelectionMode::Linked;
        let empty = store.show.as_ref().is_none_or(|show| show.cues().is_empty());
        let frame = PanelFrame::new(PanelId::Cues.title()).panel(PanelId::Cues).actions(self.toolbar.clone());
        let header = rows::header(window);
        // The context menu over the header, the rows and the empty list; in show mode, where the list has no menu of its
        // own, only over the rows. Each mode's has an id of its own, so one open
        // when the mode changes closes.
        let menu_store = self.store.clone();
        let open_at = std::mem::take(&mut self.menu_key).then(|| self.menu_point(cx));
        let menu_cue = self.hooks.menu_cue.clone();
        let (rows_bounds, list) = (self.rows_bounds.clone(), self.list.clone());
        // Where the last cue ends, without the end row.
        let cues_end = self.places.as_ref().map_or(0.0, |places| places.tops[places.count]);
        let menu_id = if editing { "cue-menu" } else { "cue-menu-show" };
        let area = context_menu(menu_id, move |menu, _, cx| {
            if editing && menu_cue.get().is_some() {
                menu::cue_menu(menu, &menu_store, cx)
            } else if editing {
                menu::list_menu(menu, &menu_store, cx)
            } else {
                menu::show_menu(menu, &menu_store, menu_cue.get(), cx)
            }
        })
        .enabled(editing || !empty)
        .open_at(open_at)
        .except(move |at| {
            let y = at.y - rows_bounds.get().top();
            !editing && (y < Pixels::ZERO || y - list.offset().y >= px(cues_end))
        })
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0();
        // What files are dropped onto: the header and the rows (or the empty list). The pointer over it shows the
        // scrollbars; a new press is a click again after a drag whose release was no click (in the capture phase: the
        // rows and the scrollbars take their own presses).
        let suppress = self.hooks.suppress_click.clone();
        let menu_cue = self.hooks.menu_cue.clone();
        let drop_area = div()
            .id("cue-drop")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.bar.hover(*hovered, cx)))
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                suppress.set(false);
                // The row pressed sets it after.
                menu_cue.set(None);
                this.bar.press(true, cx);
            }))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.bar.press(false, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.bar.press(false, cx)));
        let drop_area = if editing {
            FileDrop::watch(drop_area, |this: &mut Self| &mut this.files, cx)
        } else {
            drop_area
        };
        let file_listeners =
            editing.then(|| self.files.listeners(|this: &mut Self| &mut this.files, Self::files_dropped, cx));
        let zone = self.drop_zone(window, cx);
        let (body, vertical) = if empty {
            (rows::empty(editing).into_any_element(), Vec::new())
        } else {
            (self.rows(now, linked, window, cx).into_any_element(), self.bar.scrollbar(&self.list, now))
        };
        // Only sideways: the rows scroll up and down in their own list.
        let sideways = div()
            .id("cue-sideways")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.sideways)
            .child(div().flex().flex_col().flex_1().min_h_0().min_w(px(MIN_WIDTH)).child(header).child(body));
        // Over the area, not in what scrolls sideways: the rows' scrollbar at the right edge in view.
        let bars = div()
            .absolute()
            .top(px(HEADER))
            .left_0()
            .right_0()
            .bottom_0()
            .children(vertical)
            .children(self.bar.sideways_scrollbar(&self.sideways, now));
        frame
            .child(area.child(drop_area.child(sideways).child(bars).children(file_listeners).children(zone)))
            .children(self.find.clone())
            .into_any_element()
    }
}

impl CueList {
    /// The rows in their virtual list, with what is drawn over them.
    fn rows(
        &mut self,
        now: Instant,
        linked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sizes = self.places.as_ref().map(|places| places.sizes.clone()).unwrap_or_default();
        let list = v_virtual_list(cx.entity(), "cues", sizes, move |this, range, window, cx| {
            range.map(|at| this.row(at, now, window, cx)).collect::<Vec<_>>()
        })
        .track_scroll(&self.list)
        .size_full();
        let stuck = self.stuck_scene(window, cx);
        let floating = self.floating(window, cx);
        let listeners = self.drag.is_some().then(|| self.drag_listeners(cx));
        let measured = self.rows_bounds.clone();
        let store = self.store.clone();
        let (menu_store, menu_cue) = (self.store.clone(), self.hooks.menu_cue.clone());
        div()
            .id("cue-rows")
            .test_support()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(list)
            .children(stuck)
            .child(self.wheel_modes())
            .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {}).absolute().inset_0())
            .children(listeners)
            .children(floating)
            // So does a right click beside them in edit mode, for the list's own menu: what it adds or pastes goes to
            // the end. A row pressed has named its cue by now (`rows::aim_menu`).
            .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                if menu_cue.get().is_none() && !linked && menu_store.read(cx).editing() {
                    menu_store.update(cx, |store, cx| store.select(None, cx));
                }
            })
            // Beside the rows (they stop their clicks): the selection is cleared.
            .on_click(move |_, _, cx| {
                if !linked {
                    store.update(cx, |store, cx| store.select(None, cx));
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui_kit::test::{TestEventExt, TestWindowExt};
    use gpui_kit::{AppContext, TestAppContext};
    use gpui_kit::{ExternalPaths, FileDropEvent};
    use jq_backend::channel::Backend;
    use jq_show::{Cue, CueKind, GroupCue, SceneCue, Show, WaitCue};

    use super::grid::Col;
    use super::*;
    use crate::model::{Active, ShowModel, View};

    fn cue(number: &str, title: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Wait(WaitCue { duration: 5.0 }));
        cue.number = number.to_owned();
        cue.title = title.to_owned();
        cue
    }

    fn scene(title: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Scene(SceneCue::default()));
        cue.title = title.to_owned();
        cue
    }

    #[test]
    fn rows_scroll_into_view_clear_of_the_stuck_marker() {
        // In view: nothing to do.
        assert_eq!(scroll_delta(100.0, 48.0, 400.0, 0.0, 0.0, 0.0), 0.0);
        // Under the stuck scene marker: up by what it covers, and the air.
        assert_eq!(scroll_delta(10.0, 48.0, 400.0, 32.0, 12.0, 4.0), -26.0);
        // Below: down, with the room under it.
        assert_eq!(scroll_delta(380.0, 48.0, 400.0, 0.0, 12.0, 0.0), 40.0);
        // Too low a list for the room: the row alone.
        assert_eq!(scroll_delta(380.0, 48.0, 50.0, 0.0, 12.0, 0.0), 378.0);
    }

    #[test]
    fn the_scene_marker_above_sticks_until_the_next_pushes_it_out() {
        let list = vec![scene("A"), cue("1", "One"), cue("2", "Two"), scene("B"), cue("3", "Three")];
        let places = Places::of(&rows_of(list, &[]), None, &HashMap::new(), 0, (0, 0));
        assert_eq!(places.tops, [0.0, 32.0, 80.0, 128.0, 160.0, 208.0]);
        // At the top: in its place.
        assert_eq!(places.stuck(0.0), None);
        // Scrolled a bit: A stays at the top, its chain line drawn back.
        assert_eq!(places.stuck(10.0).map(|(scene, at, _)| (scene, at)), Some((0, 0.0)));
        // B comes up and pushes A out.
        assert_eq!(places.stuck(110.0).map(|(scene, at, _)| (scene, at)), Some((0, -14.0)));
        // B itself sticks then.
        assert_eq!(places.stuck(130.0).map(|(scene, at, _)| (scene, at)), Some((3, 0.0)));
        // A cue row is covered by the marker above it, a marker by nothing.
        assert_eq!((places.cover(1), places.cover(0), places.cover(3)), (SCENE_ROW, 0.0, 0.0));
    }

    /// The rows of a show of `cues`, the groups `open` shown open.
    fn rows_of(cues: Vec<Cue>, open: &[CueId]) -> Rc<Rows> {
        let show = ShowModel::new(View { show: Show { cues, ..Show::default() }, ..View::default() });
        Rc::new(Rows::of(&show, &open.iter().copied().collect()))
    }

    fn store_with(cues: Vec<Cue>, cx: &mut TestAppContext) -> Entity<Store> {
        let show = Show { cues, ..Show::default() };
        let view = View { name: "Show".into(), show, ..View::default() };
        let (tx, rx) = std::sync::mpsc::channel();
        // The show thread's end of the channel stays open for the test.
        std::mem::forget(rx);
        cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))))
    }

    struct Narrow(Entity<CueList>);

    impl gpui_kit::Render for Narrow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(400.0)).h(px(300.0)).flex().flex_col().child(self.0.clone())
        }
    }

    /// Narrower than the rows: a sideways notch moves header and rows together; one up or down moves neither
    /// sideways (and is not taken for a sideways one).
    #[gpui_kit::test]
    fn a_narrow_list_scrolls_sideways_with_its_header(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let store = store_with(vec![cue("1", "One"), cue("2", "Two")], cx);
        let (view, window) =
            cx.add_window_view(|window, cx| Narrow(cx.new(|cx| CueList::new(store, window, cx))));
        let lefts = |window: &mut gpui_kit::VisualTestContext| {
            window.update(|window, cx| {
                window.render_frame(cx);
                let row = window.find(("cue", 0usize)).bounds().origin.x;
                (row, window.within("header").find(("col", 0usize)).bounds().origin.x)
            })
        };
        let wheel = |window: &mut gpui_kit::VisualTestContext, at, lines| {
            window.simulate_event(ScrollEvent {
                position: at,
                delta: ScrollDelta::Lines(lines),
                ..Default::default()
            });
        };
        let (row, col) = lefts(window);
        let at = window.update(|window, _| window.find(("cue", 0usize)).bounds().center());
        window.simulate_mouse_move(at, None, gpui_kit::Modifiers::default());

        wheel(window, at, point(0.0, -1.0));
        window.run_until_parked();
        assert_eq!(lefts(window), (row, col), "up and down is not sideways");

        wheel(window, at, point(-3.0, 0.0));
        let (row_after, col_after) = lefts(window);
        assert!(row_after < row, "the rows moved left: {row:?} → {row_after:?}");
        assert_eq!(row - row_after, col - col_after, "the header with them");
        let most = window.read_entity(&view, |view, cx| view.0.read(cx).sideways.max_offset().x);
        assert_eq!(
            most,
            px(MIN_WIDTH)
                - window.read_entity(&view, |view, cx| view.0.read(cx).sideways.bounds().size.width)
        );
    }

    /// A touchpad or a finger scrolls a narrow list both ways at once.
    #[gpui_kit::test]
    fn a_narrow_list_scrolls_diagonally(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let cues = (1..=30).map(|n| cue(&n.to_string(), "Cue")).collect();
        let store = store_with(cues, cx);
        let (view, window) =
            cx.add_window_view(|window, cx| Narrow(cx.new(|cx| CueList::new(store, window, cx))));
        window.update(|window, cx| window.render_frame(cx));
        let at = window.update(|window, _| window.find(("cue", 0usize)).bounds().center());
        window.simulate_mouse_move(at, None, gpui_kit::Modifiers::default());
        for n in [1.0, 2.0] {
            window.simulate_event(ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(-10.0), px(-25.0))),
                ..Default::default()
            });
            window.update(|window, cx| window.render_frame(cx));
            let offsets = window.read_entity(&view, |view, cx| {
                let list = view.0.read(cx);
                (list.sideways.offset().x, list.list.offset().y)
            });
            assert_eq!(offsets, (px(-10.0 * n), px(-25.0 * n)));
        }
    }

    /// The wheel scrolls also where nothing was followed or revealed yet, and as far as the list goes at its size now.
    #[gpui_kit::test]
    fn the_wheel_scrolls_to_the_end(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let cues = (1..=30).map(|n| cue(&n.to_string(), "Cue")).collect();
        let store = store_with(cues, cx);
        let (view, window) =
            cx.add_window_view(|window, cx| Narrow(cx.new(|cx| CueList::new(store, window, cx))));
        window.update(|window, cx| window.render_frame(cx));
        let at = window.update(|window, _| window.find(("cue", 0usize)).bounds().center());
        window.simulate_mouse_move(at, None, gpui_kit::Modifiers::default());
        let mut notch = || {
            window.simulate_event(ScrollEvent {
                position: at,
                delta: ScrollDelta::Lines(point(0.0, -1.0)),
                ..Default::default()
            });
            window.read_entity(&view, |view, cx| view.0.read(cx).glider.borrow().target())
        };
        assert_eq!(notch(), Some(NOTCH));
        let last = (0..20).filter_map(|_| notch()).last().unwrap();
        let most = window.read_entity(&view, |view, cx| {
            let list = view.0.read(cx);
            list.places.as_ref().unwrap().total() - f32::from(list.list.bounds().size.height)
        });
        assert_eq!(last, most);
    }

    /// A playhead to follow in a list without height (a panel made that low) asks for no frames.
    #[gpui_kit::test]
    fn a_list_without_height_asks_for_no_frames(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let cues = vec![cue("1", "One"), cue("2", "Two")];
        let second = cues[1].id;
        let store = store_with(cues, cx);
        let first = store.clone();
        let (_view, window) =
            cx.add_window_view(|window, cx| Low(cx.new(|cx| CueList::new(first, window, cx))));
        let frame = |window: &mut gpui_kit::VisualTestContext| {
            window.update(|window, cx| {
                window.render_frame(cx);
                window.simulate_next_frame(cx)
            })
        };
        frame(window);
        store.update(window, |store, cx| {
            store.state.playhead = Some(second);
            cx.notify();
        });
        assert!((0..10).any(|_| frame(window) == 0), "it settles");
    }

    /// The playhead going down a row at a time never glides, wherever in a long list, also where the display's
    /// scale gives the list a height no float holds exactly.
    #[gpui_kit::test]
    fn following_the_playhead_by_a_row_is_instant(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let cues: Vec<_> = (1..=60).map(|n| cue(&n.to_string(), "Cue")).collect();
        let ids: Vec<_> = cues.iter().map(|cue| cue.id).collect();
        let store = store_with(cues, cx);
        for (scale, height) in
            [1.25, 1.5, 1.75].into_iter().flat_map(|scale| [410.0, 520.0, 630.0].map(|h| (scale, h)))
        {
            let shown = store.clone();
            cx.update(|cx| cx.set_global(Scrolled::default()));
            store.update(cx, |store, _| store.state.playhead = None);
            let (view, window) =
                cx.add_window_view(|window, cx| Tall(cx.new(|cx| CueList::new(shown, window, cx)), height));
            window.simulate_scale_factor_change(scale);
            window.update(|window, cx| window.render_frame(cx));
            for &id in &ids {
                store.update(window, |store, cx| {
                    store.state.playhead = Some(id);
                    cx.notify();
                });
                window.update(|window, cx| window.render_frame(cx));
                let gliding = window.read_entity(&view, |view, cx| view.0.read(cx).glider.borrow().active());
                assert!(!gliding, "cue {:?} at {height}, {scale}", ids.iter().position(|&i| i == id));
            }
        }
    }

    struct Tall(Entity<CueList>, f32);

    impl gpui_kit::Render for Tall {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(900.0)).h(px(self.1)).flex().flex_col().child(self.0.clone())
        }
    }

    struct Low(Entity<CueList>);

    impl gpui_kit::Render for Low {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(900.0)).h(px(40.0)).flex().flex_col().child(self.0.clone())
        }
    }

    /// Moved into a panel window (a new list there), the list comes back where it was scrolled to.
    #[gpui_kit::test]
    fn a_list_built_again_keeps_its_scroll(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let cues = (1..=30).map(|n| cue(&n.to_string(), "Cue")).collect();
        let store = store_with(cues, cx);
        let first = store.clone();
        let (view, window) =
            cx.add_window_view(|window, cx| Narrow(cx.new(|cx| CueList::new(first, window, cx))));
        window.update(|window, cx| window.render_frame(cx));
        let list = window.read_entity(&view, |view, _| view.0.clone());
        window.update(|window, cx| {
            list.update(cx, |list, cx| {
                list.list.set_offset(point(px(0.0), px(-200.0)));
                list.sideways.set_offset(point(px(-50.0), px(0.0)));
                cx.notify();
            });
            window.render_frame(cx);
        });
        let (again, window) =
            cx.add_window_view(|window, cx| Narrow(cx.new(|cx| CueList::new(store, window, cx))));
        window.update(|window, cx| window.render_frame(cx));
        let offsets = window.read_entity(&again, |view, cx| {
            let list = view.0.read(cx);
            (list.list.offset(), list.sideways.offset())
        });
        assert_eq!(offsets, (point(px(0.0), px(-200.0)), point(px(-50.0), px(0.0))));
    }

    /// Every column starts and ends where the header's does, also in the playhead's row, a running cue's, a group's
    /// and a scene marker's (whose heading spans five). Text has no width in the headless test platform, so this
    /// checks the structure (columns, widths, gaps), not how long content would push columns (that is what
    /// `flex_none`/`min_w_0` in `cell` are for). A group is one row: the list shows the main list only.
    #[gpui_kit::test]
    fn the_columns_line_up_with_the_header(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let group =
            Cue::new(CueKind::Group(GroupCue { cues: vec![cue("9", "Inner")], ..GroupCue::default() }));
        let cues = vec![
            cue("1", "Short"),
            cue("6.6.3", &"A very long title that has to be cut off ".repeat(8)),
            cue("12", "Running"),
            group,
            scene("Act two"),
        ];
        let (playhead, running) = (cues[1].id, cues[2].id);
        let store = store_with(cues, cx);
        store.update(cx, |store, _| {
            store.state.playhead = Some(playhead);
            store.state.active = vec![Active {
                cue: running,
                elapsed: 12.3,
                remaining: Some(4.5),
                progress: 0.7,
                ..Active::default()
            }];
        });
        let window = cx.add_window(|window, cx| CueList::new(store, window, cx));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let header: Vec<_> = Col::ALL
                .iter()
                .map(|col| window.within("header").find(("col", col.index())).bounds())
                .collect();
            assert!(
                header[Col::Title.index()].size.width > px(100.0),
                "the title takes the room left: {header:?}"
            );
            for i in 0..4usize {
                for col in Col::ALL {
                    let bounds = window.within(("cue", i)).find(("col", col.index())).bounds();
                    let expected = header[col.index()];
                    assert_eq!(
                        (bounds.left(), bounds.right()),
                        (expected.left(), expected.right()),
                        "row {i}, {col:?}"
                    );
                }
            }
            assert!(window.try_find(("cue", 5usize)).is_none(), "the group's cue is no row of its own");
            let mark = window.within(("cue", 4usize)).find(("col", Col::Mark.index())).bounds();
            assert_eq!(mark.left(), header[Col::Mark.index()].left(), "the scene marker's icon");
            assert!(window.try_find("end").is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn clicks_select_and_a_double_click_moves_the_playhead(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let show = Show { cues, ..Show::default() };
        let mut view = View { name: "Show".into(), show, ..View::default() };
        view.settings.show_mode = false;
        let (tx, rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            |window, cx| CueList::new(store, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("cue", 0usize), cx);
            window.click_with_modifiers(("cue", 2usize), gpui_kit::Modifiers::shift(), cx);
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.selected()), ids);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click_with_modifiers(("cue", 1usize), gpui_kit::Modifiers::control(), cx);
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[0], ids[2]]);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.double_click(("cue", 1usize), cx);
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[1]]);
        let actions: Vec<_> = rx
            .try_iter()
            .filter_map(|request| match request {
                jq_backend::backend::Request::Action(action) => Some(action),
                _ => None,
            })
            .collect();
        assert_eq!(actions, [Action::SetPlayhead(ids[1])]);
    }

    /// A list in edit mode (`show_mode` off) with the requests it sends.
    fn editing(
        cues: Vec<Cue>,
        cx: &mut TestAppContext,
    ) -> (
        Entity<Store>,
        gpui_kit::WindowHandle<CueList>,
        std::sync::mpsc::Receiver<jq_backend::backend::Request>,
    ) {
        crate::theme::init_test(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        let show = Show { cues, ..Show::default() };
        let mut view = View { name: "Show".into(), show, ..View::default() };
        view.settings.show_mode = false;
        let (tx, rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            |window, cx| CueList::new(store, window, cx)
        });
        (store, window, rx)
    }

    /// A right click on a cue outside the selection selects it and opens the menu at the pointer's right; on one
    /// inside the selection it keeps the selection. A choice runs its command and closes the menu.
    #[gpui_kit::test]
    fn a_right_click_opens_the_cue_menu_for_the_cue_under_the_pointer(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let (store, window, rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("cue", 0usize), cx);
            window.click_with_modifiers(("cue", 1usize), gpui_kit::Modifiers::shift(), cx);
            window.render_frame(cx);
            window.right_click(("cue", 1usize), cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[0], ids[1]], "kept");
        cx.update_window(window.into(), |_, window, cx| {
            window.right_click(("cue", 2usize), cx);
            window.render_frame(cx);
            window.render_frame(cx);
            let row = window.find(("cue", 2usize)).bounds();
            let menu = window.find("menu").bounds();
            assert_eq!(menu.left(), row.center().x + px(2.0), "at the pointer's right: {menu:?}");
            assert_eq!(menu.top(), row.center().y, "level with the pointer: {menu:?}");
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[2]], "the cue under the pointer");
        // Copy, the first of the row of buttons.
        cx.update_window(window.into(), |_, window, cx| {
            window.click(("menu-button", 0usize), cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("menu").is_none(), "closed by the choice");
        })
        .unwrap();
        let picked = ids[2];
        let copied = rx.try_iter().any(|request| match request {
            jq_backend::backend::Request::Edit(op, _) => {
                matches!(*op, jq_backend::session::EditOp::Copy { ref ids } if ids == &[picked])
            }
            _ => false,
        });
        assert!(copied, "Copy copies the cue right-clicked");
    }

    /// The Menu key opens the menu under the selected cue's row, past its stripe and handle, with the focus in it.
    #[gpui_kit::test]
    fn the_menu_key_opens_the_cue_menu_at_the_selected_cue(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
        let (store, window, _rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("cue", 1usize), cx);
            window.render_frame(cx);
        })
        .unwrap();
        store.update(cx, |_, cx| cx.emit(StoreEvent::CueMenu));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let row = window.find(("cue", 1usize)).bounds();
            let menu = window.find("menu").bounds();
            assert_eq!(menu.left(), row.left() + MENU_INSET + px(2.0), "{menu:?}");
            assert_eq!(menu.top(), row.bottom(), "under the row: {menu:?}");
        })
        .unwrap();
    }

    /// Switches the list of [`editing`] to show mode, the selection linked to the playhead.
    fn to_show_mode(store: &Entity<Store>, cx: &mut TestAppContext) {
        store.update(cx, |store, cx| {
            if let Some(show) = store.show.as_mut() {
                show.view.settings.show_mode = true;
                show.view.settings.selection_mode = SelectionMode::Linked;
            }
            cx.notify();
        });
    }

    /// The labels of the open menu's entries.
    fn menu_labels(window: &mut Window) -> Vec<String> {
        (0usize..40)
            .filter_map(|i| {
                window.try_find(("menu-item", i)).map(|item| item.label().unwrap_or_default().to_owned())
            })
            .collect()
    }

    /// In show mode the menu has only what changes nothing that plays, for the cue under the pointer; neither the
    /// selection nor the playhead moves. A press beside the rows and the Menu key open it for the selected cue.
    #[gpui_kit::test]
    fn the_show_mode_menu_leaves_the_selection_and_the_playhead(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two")];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let (store, window, rx) = editing(cues, cx);
        store.update(cx, |store, cx| store.select(Some(ids[0]), cx));
        to_show_mode(&store, cx);
        let copy = |window: &mut Window, cx: &mut gpui_kit::App| {
            let labels = menu_labels(window);
            let (load, copy) = (t!("cuemenu.load_at"), t!("cuemenu.copy_id"));
            assert_eq!(labels, [load, copy, t!("cuemenu.flag"), t!("cuemenu.flag_note")]);
            // After the cue's name and "Load at a time".
            window.click(("menu-item", 2usize), cx);
            window.render_frame(cx);
        };
        rx.try_iter().for_each(drop);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("cue", 1usize), cx);
            window.render_frame(cx);
            copy(window, cx);
        })
        .unwrap();
        let copied = |cx: &mut TestAppContext| cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied(cx), Some(ids[1].0.to_string()), "the cue under the pointer");
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[0]]);
        assert_eq!(rx.try_iter().count(), 0, "nothing sent, the playhead stays");
        store.update(cx, |_, cx| cx.emit(StoreEvent::CueMenu));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            copy(window, cx);
        })
        .unwrap();
        assert_eq!(copied(cx), Some(ids[0].0.to_string()), "the Menu key: the selected cue");
    }

    /// Show mode: Ctrl and Shift add to the selection without moving the playhead, also where they are linked; the menu
    /// of a cue among several selected ones flags them all, that of another one only it.
    #[gpui_kit::test]
    fn several_cues_are_selected_in_show_mode_too(cx: &mut TestAppContext) {
        let cues: Vec<Cue> = ["1", "2", "3", "4"].map(|number| cue(number, "Cue")).into();
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let (store, window, rx) = editing(cues, cx);
        store.update(cx, |store, cx| store.select(Some(ids[0]), cx));
        to_show_mode(&store, cx);
        rx.try_iter().for_each(drop);
        let click = |row: usize, modifiers, cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click_with_modifiers(("cue", row), modifiers, cx);
            })
            .unwrap();
            store.read_with(cx, |store, _| store.selected())
        };
        assert_eq!(click(2, gpui_kit::Modifiers::shift(), cx), ids[..3]);
        assert_eq!(click(1, gpui_kit::Modifiers::control(), cx), [ids[0], ids[2]]);
        assert_eq!(rx.try_iter().count(), 0, "the playhead stays");
        for (row, flagged) in [(2usize, vec![ids[0], ids[2]]), (3, vec![ids[3]])] {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.right_click(("cue", row), cx);
                window.render_frame(cx);
                let is_flag = |i: &usize| {
                    let item = window.try_find(("menu-item", *i));
                    item.is_some_and(|item| item.label().is_some_and(|label| *label == *t!("cuemenu.flag")))
                };
                let flag = (0usize..40).find(is_flag).unwrap();
                window.click(("menu-item", flag), cx);
                window.render_frame(cx);
            })
            .unwrap();
            let sent = rx.try_iter().find_map(|request| match request {
                jq_backend::backend::Request::Edit(op, _)
                | jq_backend::backend::Request::EditInRun(op, ..) => Some(*op),
                _ => None,
            });
            let Some(jq_backend::session::EditOp::SetFlags { flags }) = sent else { panic!("flags") };
            assert_eq!(flags.into_iter().map(|(id, _)| id).collect::<Vec<_>>(), flagged);
        }
    }

    /// A right click on the scene marker stuck over the top is for the scene, not for the row beneath it.
    #[gpui_kit::test]
    fn the_menu_of_the_stuck_marker_is_the_scenes(cx: &mut TestAppContext) {
        let mut cues = vec![Cue::new(CueKind::Scene(SceneCue::default()))];
        cues.extend((1..=60).map(|n| cue(&n.to_string(), "Cue")));
        let scene = cues[0].id;
        let (store, window, _rx) = editing(cues, cx);
        let right_click = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.right_click("stuck-scene", cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        window
            .update(cx, |list, _, cx| {
                list.list.set_offset(point(px(0.0), px(-200.0)));
                cx.notify();
            })
            .unwrap();
        right_click(cx);
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [scene], "edit mode selects it");
        to_show_mode(&store, cx);
        right_click(cx);
        let aimed = window.read_with(cx, |list, _| list.hooks.menu_cue.get()).unwrap();
        assert_eq!(aimed, Some(scene));
    }

    /// In show mode a right click beside the cues (the header, the room below them) opens nothing, and closes the menu
    /// open on a cue.
    #[gpui_kit::test]
    fn only_the_cues_have_a_menu_in_show_mode(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two")];
        let first = cues[0].id;
        let (store, window, _rx) = editing(cues, cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        store.update(cx, |store, cx| store.select(Some(first), cx));
        to_show_mode(&store, cx);
        // At a height from the rows' top.
        let shown_after = |y: f32, cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let rows = window.find("cue-rows").bounds();
                let at = point(rows.left() + px(300.0), rows.top() + px(y));
                window.pointer_down(at, MouseButton::Right, cx);
                window.pointer_up(at, MouseButton::Right, cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find("menu").is_some()
            })
            .unwrap()
        };
        let end = CUE_ROW * 2.0;
        for beside in [-HEADER / 2.0, end + 1.0, end + CUE_ROW * 2.0] {
            assert!(!shown_after(beside, cx), "nothing opens at {beside}");
            assert!(shown_after(end - 2.0, cx), "the last cue's menu");
            assert!(!shown_after(beside, cx), "closed at {beside}");
        }
    }

    /// The edit menu open when show mode starts closes: its entries would change the show.
    #[gpui_kit::test]
    fn the_edit_menu_closes_with_show_mode(cx: &mut TestAppContext) {
        let (store, window, _rx) = editing(vec![cue("1", "One")], cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("cue", 0usize), cx);
            window.render_frame(cx);
            assert!(window.try_find("menu").is_some());
        })
        .unwrap();
        to_show_mode(&store, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("menu").is_none());
        })
        .unwrap();
    }

    /// A group of the list has no entry of its own in the menu: its caret shows its cues.
    #[gpui_kit::test]
    fn a_groups_menu_has_no_entry_to_open_it(cx: &mut TestAppContext) {
        let group =
            Cue::new(CueKind::Group(GroupCue { cues: vec![cue("9", "Inner")], ..GroupCue::default() }));
        let (_store, window, _rx) = editing(vec![group], cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("cue", 0usize), cx);
            window.render_frame(cx);
            let labels = menu_labels(window);
            assert!(!labels.is_empty());
            for label in [t!("cuemenu.open_group"), t!("cuemenu.edit_group")] {
                assert!(!labels.contains(&label), "{labels:?}");
            }
        })
        .unwrap();
    }

    /// A group with the cues `inner` (numbered 1.1, …) after the cue "1".
    fn with_group(inner: &[&str]) -> (Vec<Cue>, CueId, Vec<CueId>) {
        let cues: Vec<Cue> =
            inner.iter().enumerate().map(|(n, title)| cue(&format!("2.{}", n + 1), title)).collect();
        let ids = cues.iter().map(|cue| cue.id).collect();
        let mut group = Cue::new(CueKind::Group(GroupCue { cues, ..GroupCue::default() }));
        group.number = "2".into();
        let id = group.id;
        (vec![cue("1", "One"), group, cue("3", "Three")], id, ids)
    }

    /// The chain of an open group whose cues a scene marker follows comes out of a portal on the marker's top edge and
    /// runs on past it.
    #[gpui_kit::test]
    fn a_portal_opens_onto_a_scene_marker(cx: &mut TestAppContext) {
        let (mut cues, _, _) = with_group(&["Rain"]);
        cues[1].advance.start_next = true;
        cues.insert(2, scene("Act"));
        let (_store, window, _rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let portal =
                |window: &mut Window, i: usize| window.within(("cue", i)).try_find("chain-portal").is_some();
            assert!(!portal(window, 2), "closed: the chain runs through the marker");
            window.within(("cue", 1usize)).click("group-caret", cx);
            window.render_frame(cx);
            assert!(portal(window, 2), "into the portal on the group's first cue");
            assert!(portal(window, 3), "out of it on the marker after the group's cues");
        })
        .unwrap();
    }

    /// A scene marker after an open group's cues dragged away: the group's chain comes out of the portal on the cue
    /// shown after its cues now.
    #[gpui_kit::test]
    fn a_portal_moves_to_the_cue_a_dragged_marker_leaves(cx: &mut TestAppContext) {
        let (mut cues, _, _) = with_group(&["Rain"]);
        cues[1].advance.start_next = true;
        cues.insert(2, scene("Act"));
        let (_store, window, _rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.within(("cue", 1usize)).click("group-caret", cx);
            window.render_frame(cx);
            let portal =
                |window: &mut Window, i: usize| window.within(("cue", i)).try_find("chain-portal").is_some();
            // 1, the group, Rain, Act, 3.
            assert!(portal(window, 3) && !portal(window, 4), "out of the portal on the marker");
            // Down past the middle of the row below: shown 1, the group, Rain, 3, Act.
            let from = handle_of(window, 3);
            let to = from + point(px(0.0), px(CUE_ROW * 0.75));
            window.pointer_down(from, MouseButton::Left, cx);
            window.pointer_move(to, Some(MouseButton::Left), cx);
            window.render_frame(cx);
            let at = |window: &mut Window, i: usize| window.find(("cue", i)).bounds().top();
            assert!(at(window, 4) < at(window, 3), "the gap moved down");
            assert!(portal(window, 4), "out of the portal on 3");
            assert!(!portal(window, 3), "none on the marker");
            window.pointer_up(to, MouseButton::Left, cx);
        })
        .unwrap();
    }

    /// An open group dragged goes without its cues under it, and so does its chain: no portals, the arrow from the gap
    /// into the row after its cues and on the floating copy, as for a closed group.
    #[gpui_kit::test]
    fn a_dragged_open_groups_chain_is_drawn_as_closed(cx: &mut TestAppContext) {
        let (mut cues, _, _) = with_group(&["Rain"]);
        cues[1].advance.start_next = true;
        let (_store, window, _rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.within(("cue", 1usize)).click("group-caret", cx);
            window.render_frame(cx);
            let portal =
                |window: &mut Window, i: usize| window.within(("cue", i)).try_find("chain-portal").is_some();
            assert!(portal(window, 2) && portal(window, 3), "open: the chain goes through a portal");
            assert!(window.try_find("chain-label").is_none());
            let from = handle_of(window, 1);
            window.pointer_down(from, MouseButton::Left, cx);
            window.pointer_move(from + point(px(0.0), px(10.0)), Some(MouseButton::Left), cx);
            window.render_frame(cx);
            assert!(!portal(window, 3), "no portal while dragged");
            let label = window.find("chain-label").bounds().center().y;
            let below = window.find(("cue", 3usize)).bounds().top();
            assert!((label - below).abs() <= px(2.0), "into the row after its cues: {label:?} {below:?}");
            let copy = window.find("floating").bounds();
            let copied = window.find("floating-chain-label").bounds().center().y;
            assert!((copied - copy.bottom()).abs() <= px(2.0), "on the copy: {copied:?} {copy:?}");
            window.pointer_up(from + point(px(0.0), px(10.0)), MouseButton::Left, cx);
        })
        .unwrap();
    }

    /// A group's caret shows its cues under it, indented, the rows after them moving down; again, it hides them. Its
    /// click does not select the group.
    #[gpui_kit::test]
    fn a_groups_caret_shows_its_cues_under_it(cx: &mut TestAppContext) {
        let (cues, group, _) = with_group(&["Rain", "Wind"]);
        let (store, window, _rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find(("cue", 2usize)).label(), Some("3 Three"), "closed: one row");
            window.within(("cue", 1usize)).click("group-caret", cx);
            window.render_frame(cx);
            assert_eq!(window.find(("cue", 2usize)).label(), Some("2.1 Rain"));
            assert_eq!(window.find(("cue", 3usize)).label(), Some("2.2 Wind"));
            assert_eq!(window.find(("cue", 4usize)).label(), Some("3 Three"));
            // The columns stay where they were.
            let title = |window: &mut Window, i: usize| {
                window.within(("cue", i)).find(("col", Col::Title.index())).bounds().left()
            };
            assert_eq!(title(window, 2), title(window, 4));
        })
        .unwrap();
        assert!(store.read_with(cx, |store, _| store.is_open(group) && store.selected().is_empty()));
        cx.update_window(window.into(), |_, window, cx| {
            window.within(("cue", 1usize)).click("group-caret", cx);
            window.render_frame(cx);
            assert_eq!(window.find(("cue", 2usize)).label(), Some("3 Three"));
        })
        .unwrap();
    }

    /// A cue dragged between the cues of an open group goes into it; one of its cues dragged to the lower half of the
    /// place under its last one goes out, after the group.
    #[gpui_kit::test]
    fn rows_are_dragged_into_an_open_group_and_out(cx: &mut TestAppContext) {
        let (cues, group, inner) = with_group(&["Rain", "Wind"]);
        let three = cues[2].id;
        // Rows: One, the group, Rain, Wind, Three. The row pressed, and where it is let go by Wind's place.
        type Height = fn(Bounds<Pixels>) -> Pixels;
        let cases: [(usize, Height); 2] = [(4, |wind| wind.center().y), (2, |wind| wind.bottom() - px(7.0))];
        let mut sent = Vec::new();
        for (from, to) in cases {
            let (store, window, rx) = editing(cues.clone(), cx);
            store.update(cx, |store, cx| store.set_open(group, true, cx));
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let from = handle_of(window, from);
                window.pointer_down(from, MouseButton::Left, cx);
                window.pointer_move(from - point(px(0.0), px(10.0)), Some(MouseButton::Left), cx);
                window.render_frame(cx);
                let at = point(from.x, to(window.find(("cue", 3usize)).bounds()));
                window.pointer_move(at, Some(MouseButton::Left), cx);
                window.render_frame(cx);
                window.pointer_up(at, MouseButton::Left, cx);
            })
            .unwrap();
            sent.push(edits(&rx));
        }
        assert!(
            matches!(&sent[0][..], [EditOp::MoveInto { ids, group: Some(g), to: 1 }] if ids == &[three] && *g == group),
            "between Rain and Wind: {:?}",
            sent[0]
        );
        assert!(
            matches!(&sent[1][..], [EditOp::MoveInto { ids, group: None, to: 2 }] if ids == &inner[..1]),
            "after the group: {:?}",
            sent[1]
        );
    }

    /// A group closed with one of its cues selected leaves the group selected.
    #[gpui_kit::test]
    fn closing_a_group_selects_it_for_its_cues(cx: &mut TestAppContext) {
        let (cues, group, inner) = with_group(&["Rain"]);
        let one = cues[0].id;
        let (store, _window, _rx) = editing(cues, cx);
        store.update(cx, |store, cx| {
            store.set_open(group, true, cx);
            store.select(Some(inner[0]), cx);
            store.toggle_selected(one, cx);
            store.set_open(group, false, cx);
        });
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [one, group]);
    }

    /// With selection and playhead linked, Down and Up walk through an open group's cues without the playhead,
    /// which takes the selection along again once it is back in the main list.
    #[gpui_kit::test]
    fn the_selection_walks_through_an_open_group_without_the_playhead(cx: &mut TestAppContext) {
        let (cues, group, inner) = with_group(&["Rain", "Wind"]);
        let (one, three) = (cues[0].id, cues[2].id);
        let (store, _window, rx) = editing(cues, cx);
        let playheads = |rx: &std::sync::mpsc::Receiver<jq_backend::backend::Request>| -> Vec<CueId> {
            rx.try_iter()
                .filter_map(|request| match request {
                    jq_backend::backend::Request::Action(jq_core::Action::SetPlayhead(id)) => Some(id),
                    _ => None,
                })
                .collect()
        };
        let walk = |by: i32, store: &Entity<Store>, cx: &mut TestAppContext| {
            store.update(cx, |store, cx| {
                store.move_selection(Move::By(by), false, cx);
                // The backend moves the playhead as asked.
                if let Some(&id) = playheads(&rx).last() {
                    store.state.playhead = Some(id);
                }
                store.selection.selected
            })
        };
        store.update(cx, |store, cx| {
            store.show.as_mut().unwrap().view.settings.selection_mode = SelectionMode::Linked;
            store.state.playhead = Some(group);
            store.select(Some(group), cx);
            store.set_open(group, true, cx);
        });
        assert_eq!(walk(1, &store, cx), Some(inner[0]));
        assert_eq!(walk(1, &store, cx), Some(inner[1]));
        assert_eq!(store.read_with(cx, |store, _| store.state.playhead), Some(group), "the playhead stays");
        assert_eq!(walk(1, &store, cx), Some(three));
        assert_eq!(store.read_with(cx, |store, _| store.state.playhead), Some(three), "and follows again");
        assert_eq!(walk(-1, &store, cx), Some(inner[1]), "into the group from below");
        assert_eq!(walk(-1, &store, cx), Some(inner[0]));
        assert_eq!(walk(-1, &store, cx), Some(group));
        assert_eq!(store.read_with(cx, |store, _| store.state.playhead), Some(group));
        assert_eq!(walk(-1, &store, cx), Some(one));
        // Closed, the keys go through the main list again.
        store.update(cx, |store, cx| store.set_open(group, false, cx));
        store.update(cx, |store, cx| store.move_selection(Move::By(1), false, cx));
        assert_eq!(playheads(&rx), [group]);
    }

    /// "Go to" moves the playhead in every selection mode; the selection goes along only where it follows the playhead,
    /// also when the playhead was there already.
    #[gpui_kit::test]
    fn go_to_always_moves_the_playhead(cx: &mut TestAppContext) {
        use SelectionMode::{Linked, PlayheadFollows, SelectionFollows, Separate};
        let (mut cues, group, _) = with_group(&["Rain"]);
        cues.insert(2, cue("2.5", "Off"));
        cues[2].disarmed = true;
        let (one, off, three) = (cues[0].id, cues[2].id, cues[3].id);
        let (store, _window, rx) = editing(cues, cx);
        for (mode, follows) in
            [(Separate, false), (PlayheadFollows, false), (SelectionFollows, true), (Linked, true)]
        {
            // The number, where the playhead is sent, and where it then stands.
            for (number, sent, stands) in
                [("3", three, three), ("2.1", group, group), ("2.5", off, three), ("1", one, one)]
            {
                let start = if stands == three { one } else { three };
                store.update(cx, |store, cx| {
                    store.show.as_mut().unwrap().view.settings.selection_mode = mode;
                    store.state.playhead = Some(stands);
                    store.selection.select_all(&[start]);
                    assert!(store.goto_cue(number, cx));
                    let selected = if follows { stands } else { start };
                    assert_eq!(store.selection.selected, Some(selected), "{mode:?}, {number}");
                });
                let playheads: Vec<CueId> = rx
                    .try_iter()
                    .filter_map(|request| match request {
                        jq_backend::backend::Request::Action(Action::SetPlayhead(id)) => Some(id),
                        _ => None,
                    })
                    .collect();
                assert_eq!(playheads, [sent], "{mode:?}, {number}");
            }
        }
        assert!(!store.update(cx, |store, cx| store.goto_cue("9", cx)));
    }

    /// Picks the entry `label` of the open menu.
    fn pick(label: &str, window: &mut Window, cx: &mut gpui_kit::App) {
        let is_picked = |i: &usize| {
            let item = window.try_find(("menu-item", *i));
            item.is_some_and(|item| item.label().is_some_and(|each| *each == *label))
        };
        let picked = (0usize..40).find(is_picked).unwrap();
        window.click(("menu-item", picked), cx);
    }

    /// The menu of one cue has neither grouping nor linking, which wait in the toolbar; that of several has both, but
    /// only "Unlink" for cues linked to each other already.
    #[gpui_kit::test]
    fn the_cue_menu_has_only_what_the_cues_can_use(cx: &mut TestAppContext) {
        let (store, window, _rx) = editing(vec![cue("1", "One"), cue("2", "Two")], cx);
        let triggers = |window: &mut Window| -> Vec<String> {
            (0usize..40)
                .filter_map(|i| Some(window.try_find(("menu-sub-trigger", i))?.label()?.to_owned()))
                .collect()
        };
        let marks = [t!("cuemenu.duplicate_linked"), t!("cuemenu.disarm"), t!("cuemenu.flag")];
        let (above, below) = (t!("cuemenu.add_above"), t!("cuemenu.add_below"));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("cue", 0usize), cx);
            window.render_frame(cx);
            let buttons: Vec<String> = (0usize..9)
                .filter_map(|i| Some(window.try_find(("menu-button", i))?.label()?.to_owned()))
                .collect();
            let edits = [t!("cuemenu.copy"), t!("cuemenu.cut"), t!("cuemenu.paste")];
            assert_eq!(buttons, [&edits[..], &[t!("group.duplicate"), t!("common.delete")]].concat());
            let mut expected = marks.to_vec();
            expected.extend([t!("cuemenu.load_at"), t!("cuemenu.to_board")]);
            expected.extend([t!("cuemenu.save_preset"), t!("cuemenu.copy_id")]);
            assert_eq!(menu_labels(window), expected);
            assert_eq!(triggers(window), [above.clone(), below.clone()]);
            window.press("escape", cx);
            window.render_frame(cx);
            window.click_with_modifiers(("cue", 1usize), gpui_kit::Modifiers::shift(), cx);
            window.render_frame(cx);
            window.right_click(("cue", 1usize), cx);
            window.render_frame(cx);
            let source = store.read(cx).selection.selected.unwrap();
            let source = crate::cue::cue_label(store.read(cx).show.as_ref().unwrap().cue(source).unwrap());
            let mut expected = vec![t!("cuemenu.group"), t!("cuemenu.link_selection", cue = source)];
            expected.extend(marks.clone());
            expected.push(t!("cuemenu.to_board"));
            assert_eq!(menu_labels(window), expected);
            assert_eq!(triggers(window), [above, below]);
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .unwrap();
        store.update(cx, |store, cx| {
            let link = Some(jq_show::LinkId::default());
            let mut view = store.show.as_ref().unwrap().view.clone();
            view.show.cues.iter_mut().for_each(|cue| cue.link = link);
            store.show = Some(ShowModel::new(view));
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("cue", 1usize), cx);
            window.render_frame(cx);
            let mut expected = vec![t!("cuemenu.group"), t!("cuemenu.unlink")];
            expected.extend(marks);
            expected.push(t!("cuemenu.to_board"));
            assert_eq!(menu_labels(window), expected);
        })
        .unwrap();
    }

    /// A right click beside the rows clears the selection and opens the list's own menu, also right after one on a cue.
    #[gpui_kit::test]
    fn a_right_click_beside_the_cues_opens_the_lists_menu(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two")];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let (store, window, _rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("cue", 0usize), cx);
            window.render_frame(cx);
            window.press("escape", cx);
            window.render_frame(cx);
            // The middle of the rows' area is below both cues.
            window.right_click("cue-rows", cx);
            window.render_frame(cx);
            let labels = menu_labels(window);
            assert_eq!(labels, [t!("cuemenu.paste"), t!("cuemenu.select_all"), t!("cuemenu.renumber")]);
        })
        .unwrap();
        assert!(store.read_with(cx, |store, _| store.selected()).is_empty());
        cx.update_window(window.into(), |_, window, cx| {
            // Add, paste, a separator.
            window.click(("menu-item", 3usize), cx);
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.selected()), ids, "Select all");
    }

    /// "Save as preset …" opens its dialog for the one cue right-clicked (a wait cue can become a preset).
    #[gpui_kit::test]
    fn the_cue_menu_saves_a_cue_as_a_preset(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two")];
        let id = cues[1].id;
        let (store, window, _rx) = editing(cues, cx);
        let opened = Rc::new(Cell::new(None));
        let _watch = cx.update(|cx| {
            let opened = opened.clone();
            cx.subscribe(&store, move |_, event, _| {
                if let StoreEvent::OpenDialog(kind) = event {
                    opened.set(Some(*kind));
                }
            })
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("cue", 1usize), cx);
            window.render_frame(cx);
            pick(&t!("cuemenu.save_preset"), window, cx);
        })
        .unwrap();
        assert_eq!(opened.take(), Some(crate::dialogs::DialogKind::SavePreset(id)));
    }

    /// "Copy OSC ID" puts the id of the cue right-clicked on the clipboard.
    #[gpui_kit::test]
    fn the_cue_menu_copies_a_cues_id(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two")];
        let id = cues[1].id;
        let (_store, window, _rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("cue", 1usize), cx);
            window.render_frame(cx);
            pick(&t!("cuemenu.copy_id"), window, cx);
        })
        .unwrap();
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied, Some(id.0.to_string()));
    }

    /// The edits sent.
    fn edits(rx: &std::sync::mpsc::Receiver<jq_backend::backend::Request>) -> Vec<EditOp> {
        rx.try_iter()
            .filter_map(|request| match request {
                jq_backend::backend::Request::Edit(op, _) => Some(*op),
                _ => None,
            })
            .collect()
    }

    /// The middle of row `i`'s handle.
    fn handle_of(window: &mut Window, i: usize) -> Point<Pixels> {
        window.within(("cue", i)).find(("col", Col::Handle.index())).bounds().center()
    }

    /// A finger drags a row by its handle; beside it, it scrolls the list.
    #[gpui_kit::test]
    fn only_the_handle_takes_a_finger(cx: &mut TestAppContext) {
        let (_store, window, _rx) = editing(vec![cue("1", "One"), cue("2", "Two")], cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let handle = handle_of(window, 1);
            assert!(window.takes_touch_drag(handle));
            let row = window.find(("cue", 1usize)).bounds();
            assert!(!window.takes_touch_drag(row.center()));
        })
        .unwrap();
    }

    /// A row dragged by its handle: the gap moves among the others and a copy follows the pointer; let go, the cue
    /// moves there and the list shows the new order until the show's answer. The release is no click.
    #[gpui_kit::test]
    fn a_row_dragged_by_its_handle_moves_where_the_gap_is(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let (store, window, rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let from = handle_of(window, 0);
            let top = window.find(("cue", 0usize)).bounds().top();
            window.pointer_down(from, MouseButton::Left, cx);
            // Within the tolerance: no drag yet.
            window.pointer_move(from + point(px(0.0), px(2.0)), Some(MouseButton::Left), cx);
            window.render_frame(cx);
            assert!(window.try_find("floating").is_none());
            // Past the middle of the second row.
            let to = from + point(px(0.0), px(60.0));
            window.pointer_move(to, Some(MouseButton::Left), cx);
            window.render_frame(cx);
            assert_eq!(window.find(("cue", 0usize)).bounds().top(), top + px(CUE_ROW), "the gap is second");
            assert_eq!(window.find(("cue", 1usize)).bounds().top(), top, "the second row made room");
            let floating = window.find("floating").bounds();
            assert_eq!(floating.top(), top + px(60.0), "the copy follows the pointer");
            window.pointer_up(to, MouseButton::Left, cx);
            window.render_frame(cx);
            assert!(window.try_find("floating").is_none());
            // Shown in the new order until the show answers.
            assert_eq!(window.find(("cue", 1usize)).bounds().top(), top);
        })
        .unwrap();
        assert!(
            matches!(&edits(&rx)[..], [EditOp::MoveInto { ids: moved, group: None, to: 1 }] if moved == &ids[..1])
        );
        assert!(store.read_with(cx, |store, _| store.selected()).is_empty(), "no click");
    }

    /// The cue list with the soundboard under it, in one window.
    struct Beside {
        list: Entity<CueList>,
        board: Entity<crate::panels::board::Soundboard>,
    }

    impl Render for Beside {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(div().h(px(400.0)).w_full().child(self.list.clone()))
                .child(div().flex_1().w_full().child(self.board.clone()))
        }
    }

    /// Rows dragged by their handles onto a cell of the soundboard become buttons there, which start them, or with
    /// Ctrl copies of their own; the list keeps its order, and its rows stay put while the pointer is over the board.
    #[gpui_kit::test]
    fn rows_dragged_onto_the_soundboard_become_buttons(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        for copy in [false, true] {
            let (store, _, rx) = editing(cues.clone(), cx);
            let page = jq_show::BoardPage::new("Stings".into());
            let page_id = page.id;
            store.update(cx, |store, _| store.show.as_mut().unwrap().view.show.soundboard.push(page));
            let window = cx.add_window({
                let store = store.clone();
                |window, cx| Beside {
                    list: cx.new(|cx| CueList::new(store.clone(), window, cx)),
                    board: cx.new(|cx| crate::panels::board::Soundboard::new(store, window, cx)),
                }
            });
            // Each event an update of its own, as in the program: the board hears of the drag when one ends.
            let mut step = |act: &dyn Fn(&mut Window, &mut App)| {
                cx.update_window(window.into(), |_, window, cx| {
                    window.render_frame(cx);
                    act(window, cx);
                    window.render_frame(cx);
                })
                .unwrap();
            };
            let found =
                std::rc::Rc::new(std::cell::Cell::new((Pixels::ZERO, Point::default(), Point::default())));
            let place = found.clone();
            step(&move |window, _| {
                let top = window.find(("cue", 0usize)).bounds().top();
                let cell = window.find(("board-cell", 6usize)).bounds().center();
                place.set((top, handle_of(window, 1), cell));
            });
            let (top, from, cell) = found.get();
            step(&|window, cx| window.pointer_down(from, MouseButton::Left, cx));
            step(&|window, cx| {
                window.pointer_move(from + point(px(0.0), px(20.0)), Some(MouseButton::Left), cx)
            });
            if copy {
                step(&|window, cx| window.change_modifiers(gpui_kit::Modifiers::secondary_key(cx), cx));
            }
            step(&|window, cx| window.pointer_move(cell, Some(MouseButton::Left), cx));
            step(&|window, cx| {
                window.pointer_move(cell + point(px(1.0), px(0.0)), Some(MouseButton::Left), cx)
            });
            step(&|window, _| {
                assert_eq!(window.find(("cue", 1usize)).bounds().top(), top + px(CUE_ROW), "the rows stay");
            });
            step(&|window, cx| window.pointer_up(cell, MouseButton::Left, cx));
            use jq_backend::session::BoardOp;
            let (to, onto) = (Some(page_id), jq_show::Cell::new(1, 1));
            let edits = edits(&rx);
            let added = match &edits[..] {
                [EditOp::Board(BoardOp::AddCopies { page, cell, cues })] if copy => {
                    (*page, *cell, cues.clone())
                }
                [EditOp::Board(BoardOp::AddLinks { page, cell, cues })] if !copy => {
                    (*page, *cell, cues.clone())
                }
                other => panic!("copy {copy}: {other:?}"),
            };
            assert_eq!(added, (to, onto, vec![ids[1]]));
        }
    }

    /// A chain arrow goes with the row it starts from: dragged by its start, it points into the row shown below the
    /// gap; dragged by its end, it stays and points into the row now below its start.
    #[gpui_kit::test]
    fn a_chain_arrow_goes_with_the_row_it_starts_from(cx: &mut TestAppContext) {
        let mut cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
        cues[0].advance.start_next = true;
        // Also with a label of two lines.
        cues[0].advance.at = jq_show::AdvanceAt::AfterEnd { secs: 2.0 };
        // The row pressed, and the row whose top the arrow's label is on while it is dragged one row down.
        for (pressed, below) in [(0usize, 2usize), (1, 2)] {
            let (_store, window, _rx) = editing(cues.clone(), cx);
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let label = |window: &mut Window| window.find("chain-label").bounds().center().y;
                let at = |window: &mut Window, i: usize| window.find(("cue", i)).bounds().top();
                assert!((label(window) - at(window, 1)).abs() <= px(2.0), "on the line between 1 and 2");
                // Past the middle of the next row: the pressed row's gap moves one down.
                let from = handle_of(window, pressed);
                window.pointer_down(from, MouseButton::Left, cx);
                window.pointer_move(from + point(px(0.0), px(60.0)), Some(MouseButton::Left), cx);
                window.render_frame(cx);
                let line = at(window, below);
                assert!(
                    (label(window) - line).abs() <= px(2.0),
                    "pressed {pressed}: {:?} {line:?}",
                    label(window)
                );
                // The copy of the arrow's start has it too, its label on the copy's bottom line.
                let copy = window.find("floating").bounds();
                let copied = window.try_find("floating-chain-label").map(|label| label.bounds().center().y);
                if pressed == 0 {
                    assert!(
                        copied.is_some_and(|y| (y - copy.bottom()).abs() <= px(2.0)),
                        "{copied:?} {copy:?}"
                    );
                } else {
                    assert_eq!(copied, None);
                }
                window.pointer_up(from + point(px(0.0), px(60.0)), MouseButton::Left, cx);
            })
            .unwrap();
        }
    }

    /// A scene marker dragged between two chained cues carries their chain across its gap as it would in its place,
    /// and the cues it left are joined by a whole arrow again.
    #[gpui_kit::test]
    fn a_dragged_scene_marker_carries_the_chain_where_it_is_shown(cx: &mut TestAppContext) {
        let mut cues = vec![cue("1", "One"), scene("Act"), cue("2", "Two"), cue("3", "Three")];
        cues[0].advance.start_next = true;
        cues[2].advance.start_next = true;
        let (_store, window, _rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let has = |window: &mut Window, i: usize, id: &'static str| {
                window.within(("cue", i)).try_find(id).is_some()
            };
            assert!(has(window, 1, "chain-through") && has(window, 0, "chain-to-scene"));
            assert!(has(window, 3, "chain-label"), "2 into 3");
            // Down past the middle of the row below: shown 1, 2, Act, 3.
            let from = handle_of(window, 1);
            let to = from + point(px(0.0), px(CUE_ROW * 0.75));
            window.pointer_down(from, MouseButton::Left, cx);
            window.pointer_move(to, Some(MouseButton::Left), cx);
            window.render_frame(cx);
            let at = |window: &mut Window, i: usize| window.find(("cue", i)).bounds().top();
            assert!(at(window, 2) < at(window, 1) && at(window, 1) < at(window, 3), "the gap moved down");
            assert!(has(window, 1, "chain-through"), "2's chain across the gap");
            assert!(has(window, 2, "chain-to-scene") && !has(window, 0, "chain-to-scene"));
            assert!(has(window, 2, "chain-label"), "1 into 2, a whole arrow");
            assert!(!has(window, 3, "chain-label"), "2's chain goes into the marker");
            window.pointer_up(to, MouseButton::Left, cx);
        })
        .unwrap();
    }

    /// The selected cues move together, the others hidden while they do, the gap showing their count; a group is
    /// moved even where it was.
    #[gpui_kit::test]
    fn the_selected_cues_move_together(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let (_store, window, rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("cue", 0usize), cx);
            window.click_with_modifiers(("cue", 2usize), gpui_kit::Modifiers::control(), cx);
            window.render_frame(cx);
            let from = handle_of(window, 2);
            window.pointer_down(from, MouseButton::Left, cx);
            let to = point(from.x, window.find(("cue", 0usize)).bounds().top() + px(4.0));
            window.pointer_move(to, Some(MouseButton::Left), cx);
            window.render_frame(cx);
            assert!(window.try_find(("cue", 0usize)).is_none(), "the other selected cue is hidden");
            window.pointer_up(to, MouseButton::Left, cx);
        })
        .unwrap();
        let moved = [ids[0], ids[2]];
        assert!(matches!(&edits(&rx)[..], [EditOp::MoveInto { ids, group: None, to: 0 }] if ids == &moved));
    }

    /// A press on the handle without a move is a click on the row; a drag let go where the window did not hear it
    /// moves nothing.
    #[gpui_kit::test]
    fn a_handle_without_a_drag_is_a_click(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two")];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let (store, window, rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let at = handle_of(window, 1);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
            let from = handle_of(window, 0);
            window.pointer_down(from, MouseButton::Left, cx);
            window.pointer_move(from + point(px(0.0), px(60.0)), Some(MouseButton::Left), cx);
            // The button came up outside the window.
            window.pointer_move(from + point(px(0.0), px(70.0)), None, cx);
            window.render_frame(cx);
            assert!(window.try_find("floating").is_none());
        })
        .unwrap();
        assert!(edits(&rx).is_empty());
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[1]]);
    }

    /// Audio files over the window show the hint; over the list a row stands where they would go, with the number the
    /// cue gets, the rows below making room, and stays put while the pointer is over it; let go there, it stays until
    /// the cue is shown, and the other files are left out with a warning. Without audio files nothing shows.
    #[gpui_kit::test]
    fn audio_files_dragged_over_the_list_show_where_they_go(cx: &mut TestAppContext) {
        use gpui_kit::PlatformInput;
        let cues = vec![cue("1", "One"), cue("2", "Two")];
        let (store, window, _rx) = editing(cues, cx);
        let paths = |names: &[&str]| ExternalPaths(names.iter().map(PathBuf::from).collect());
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let row = window.find(("cue", 1usize)).bounds();
            let at = point(row.center().x, row.top() + px(4.0));
            let enter = |paths| PlatformInput::FileDrop(FileDropEvent::Entered { position: at, paths });
            window.dispatch_event(enter(paths(&["notes.txt"])), cx);
            window.render_frame(cx);
            assert!(window.try_find("drop-zone").is_none(), "no audio file");
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Exited), cx);
            let entered = window.dispatch_event(enter(paths(&["/elsewhere/Thunder.wav", "notes.txt"])), cx);
            assert!(entered.default_prevented, "welcome over the list: the platform's cursor shows a copy");
            window.render_frame(cx);
            assert!(window.try_find("drop-zone").is_some());
            // Over the panel's title row: not welcome there.
            let title = PlatformInput::FileDrop(FileDropEvent::Pending { position: point(px(5.0), px(5.0)) });
            assert!(!window.dispatch_event(title, cx).default_prevented);
            window.render_frame(cx);
            assert!(window.try_find("files-row").is_none());
            for _ in 0..2 {
                window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Pending { position: at }), cx);
                window.render_frame(cx);
                assert_eq!(window.find("files-row").bounds().top(), row.top(), "between the two rows");
                assert_eq!(window.find(("cue", 1usize)).bounds().top(), row.top() + px(CUE_ROW), "made room");
            }
            // The number the new cue gets, and its title.
            assert_eq!(window.find("files-row").label(), Some("1.5 Thunder"));
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position: at }), cx);
            window.render_frame(cx);
            assert!(window.try_find("drop-zone").is_none(), "gone once dropped");
            // The row stays until the cue is shown: here the file waits for the copy question.
            assert_eq!(window.find("files-row").bounds().top(), row.top());
        })
        .unwrap();
        let notices = store.read_with(cx, |store, _| store.notices.shown().len());
        assert_eq!(notices, 1, "the text file is left out");
    }

    #[test]
    fn the_count_leaves_out_scene_markers() {
        let list = vec![scene("A"), cue("1", "One"), cue("2", "Two")];
        assert_eq!(
            toolbar::count_text(&list),
            format!(
                "{} {}",
                crate::i18n::t!("status.cues", count = 2),
                crate::i18n::t!("toolbar.in_scenes", count = 1)
            )
        );
        assert_eq!(toolbar::count_text(&list[1..]), crate::i18n::t!("status.cues", count = 2));
    }
}
