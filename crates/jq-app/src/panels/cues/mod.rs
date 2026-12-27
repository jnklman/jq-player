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

pub mod chains;
pub mod drag;
pub mod entries;
pub mod find;
pub mod grid;
mod look;
pub mod menu;
mod moving;
mod places;
pub mod rows;
pub mod status;
pub mod toolbar;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::base::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, DispatchPhase, ElementId, Entity, Global, HitboxBehavior, MouseButton,
    Pixels, Point, ScrollDelta, ScrollEvent, ScrollHandle, Subscription, TestSupportExt, Window, canvas, div,
    point, px,
};
use jq_core::{Action, SelectionMode, WheelMode};
use jq_show::CueId;

use self::drag::{FileDrop, FilesLook, Target};
use self::find::FindBar;
use self::grid::{BOTTOM, CUE_ROW, HEADER, MIN_WIDTH};
use self::look::{CueLook, Rows, SceneLook};
use self::moving::RowDrag;
use self::places::{FILES, Places, scroll_delta};
use self::rows::{Hooks, Phase};
use self::toolbar::Toolbar;
use super::PanelId;
use super::frame::{PanelFrame, in_panel_window};
use crate::layout::Mode;
use crate::panel_windows::CHROME;
use crate::selection::Move;
use crate::store::{Scroll, Store, StoreEvent};
use crate::widgets::{Glider, HoverBar, NOTCH, WHEEL_GLIDE, context_menu, duration_for, measured_width, pan};
use crate::{board, commands};

/// The dragged row and the cover over the window: above menus, tooltips and notices.
const DRAG_PRIORITY: usize = 400;
/// How many rows after the playhead's the list keeps in view.
const FOLLOW_ROWS: usize = 3;
/// Wheel travel per step in the wheel's selection and playhead modes.
const WHEEL_STEP: f32 = 40.0;
/// What the list keeps free under a row it shows for the selection, and above it.
const REVEAL_BELOW: f32 = 12.0;
const REVEAL_AIR: f32 = 4.0;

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
    /// The panel's width as last drawn.
    width: Option<Pixels>,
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
            width: None,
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

    /// The rows in the order shown without a drag: the rows', or after a move until the show's answer.
    fn base_order(&self, rows: &Rows) -> Vec<usize> {
        self.moved
            .as_ref()
            .and_then(|(_, ids, _)| ids.iter().map(|&id| rows.position(id)).collect())
            .unwrap_or_else(|| (0..rows.len()).collect())
    }

    /// Follows the playhead and shows the row asked for, once the list knows its height; moves a glide in progress.
    fn scroll(&mut self, window: &mut Window, cx: &Context<Self>) {
        let now = Instant::now();
        let mut current = self.scrolled();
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
    ) -> Option<look::Context<'a>> {
        let show = store.show.as_ref()?;
        let rows = &places.rows;
        Some(look::Context {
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
                Some((look::arrow_below(above, &context)?, self.shifts.offset(list[above].id, now)))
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
                    .and_then(|above| look::arrow_shown(above, &context));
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
                    .and_then(|group| look::arrow_shown(group, &context))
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
                    // (The playhead is not to be moved where another computer is in control.)
                    let wheel = store
                        .read(cx)
                        .show
                        .as_ref()
                        .map(|show| show.view.settings.wheel)
                        .filter(|wheel| *wheel != WheelMode::Playhead || store.read(cx).operated())
                        .unwrap_or(WheelMode::Scroll);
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
        if let Some(width) = self.width {
            let chrome = if in_panel_window(window, cx) { CHROME } else { 0.0 };
            self.toolbar.update(cx, |toolbar, cx| toolbar.set_width(f32::from(width) - chrome, cx));
        }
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
            .child(div().relative().child(measured_width(|this: &mut Self| &mut this.width, cx)))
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
mod tests;
