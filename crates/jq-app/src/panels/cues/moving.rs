//! Dragging in the list as it happens: rows by their handles, within the list or onto the soundboard, and audio files
//! from outside. What a place in the list means for them is worked out in `drag.rs`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, CursorStyle, DispatchPhase, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Window, anchored, canvas, deferred, div, point, px,
};
use jq_backend::session::EditOp;
use jq_show::{CueId, CueKind};

use super::drag::{self, FileDrag, Spot, Target};
use super::grid::{CUE_ROW, HEADER};
use super::places::row_height;
use super::rows::{self, CueLook, Nesting, Phase, Rows, SceneLook};
use super::{CueList, DRAG_PRIORITY};
use crate::board;
use crate::commands::{self, Place};
use crate::i18n::t;
use crate::layout::Mode;
use crate::panels::frame::in_panel_window;

/// Rows being moved by a handle (see [`drag`]).
pub(super) struct RowDrag {
    /// The cue whose handle was pressed; its row is the gap.
    pub(super) pressed: CueId,
    /// The cues that move, in list order (none inside another that moves).
    moving: Vec<CueId>,
    /// The rows that go: the moving ones with the cues of their open groups, in order.
    pub(super) hidden: Vec<CueId>,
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
    pub(super) started: bool,
    /// Where among the rows that stay the moving ones go, and where they were.
    slot: usize,
    start: usize,
    /// Where the moving cues go, and where the pressed one was.
    pub(super) target: Target,
    from_target: Target,
}

impl RowDrag {
    /// The count of the rows dragged, shown where it is more than one.
    pub(super) fn label(&self) -> Option<String> {
        (self.moving.len() > 1).then(|| t!("status.cues", count = self.moving.len()))
    }

    /// The rows in the order shown: the rows that stay with the gap at its slot; the others moving hidden.
    pub(super) fn order(&self, rows: &Rows) -> Option<Vec<usize>> {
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

impl CueList {
    /// A press on the handle of `id`'s row: a drag once the pointer travels (edit mode).
    pub(super) fn press_handle(&mut self, id: CueId, at: Point<Pixels>, cx: &mut Context<Self>) {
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

    pub(super) fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        self.end_list_drag(cx);
        self.shifts.clear();
        cx.notify();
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
    pub(super) fn place_files(&mut self, now: Instant, cx: &App) {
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
    pub(super) fn files_dropped(&mut self, files: FileDrag, _: &mut Window, cx: &mut Context<Self>) {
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
    pub(super) fn drag_frame(&mut self, now: Instant, window: &mut Window, cx: &Context<Self>) {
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

    /// The copy of the pressed row following the pointer, and a cover with the grabbing cursor over the whole window
    /// (no hover beneath), over everything.
    pub(super) fn floating(&self, window: &mut Window, cx: &Context<Self>) -> Option<AnyElement> {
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
    pub(super) fn drag_listeners(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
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

    /// While audio files are over the window, the outline and the hint, the outline's bottom corners rounded (11 px)
    /// but in a panel window.
    pub(super) fn drop_zone(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        // Not under a dialog of the window (the group dialog takes the files there).
        let shown =
            self.files.drag.is_some() && (in_panel_window(window, cx) || !crate::widgets::dialog_open(cx));
        let bottom = (!in_panel_window(window, cx)).then_some(px(11.0));
        drag::drop_zone("cue-list", shown, self.files.over().is_some(), bottom, None, window, cx)
    }
}
