//! Rows of the group dialog dragged to another place: a press on a row and a move past a few pixels picks them up (the
//! picked cues if the row is one of them, else its cue alone, each with the cues of its group). They stay where they
//! are, dimmed, while a line in `primary` shows where they would go, found as the cue list finds it
//! (`panels::cues::drag::slot_and_level` and `target_within`): between a group's cues into it, under an open group's
//! row in as its first, and below a group's last cue into it or, further down the gap, after it. Groups go no deeper
//! than [`jq_show::MAX_GROUP_DEPTH`]: where they would, the line stays where it was. Let go, they move there in one
//! edit; near the list's top or bottom edge it scrolls.

use std::collections::HashSet;

use gpui_kit::prelude::*;
use gpui_kit::{
    Context, DispatchPhase, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point, TestSupportExt, canvas,
    div, px, rgb,
};
use jq_backend::session::EditOp;
use jq_show::{CueId, CueKind, MAX_GROUP_DEPTH};

use super::{CARET, GroupDialog, INDENT, PADDING, holds};
use crate::panels::cues::drag::{self, Spot, Target};
use crate::theme::color;

/// How far the pointer travels before the rows move.
const TOLERANCE: f32 = 4.0;

pub(super) struct RowDrag {
    /// The cues that move, in the group's order (none inside another that moves).
    moving: Vec<CueId>,
    /// The rows that go with them: the moving ones and the cues of their open groups.
    pub hidden: HashSet<CueId>,
    /// How many groups inside the dialog's may be around them; `None`: they nest too deep anywhere.
    most: Option<usize>,
    from: Point<Pixels>,
    /// The pointer now (window).
    pub at: Point<Pixels>,
    /// Past the tolerance: the rows move.
    pub started: bool,
    /// Where they would go, and the height of the line showing it (window).
    pub target: Option<(Target, Pixels)>,
}

impl GroupDialog {
    /// A press on the row of `id`: a drag once the pointer travels (not in show mode).
    pub(super) fn press_row(&mut self, id: CueId, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.suppress_click = false;
        if self.locked(cx) {
            return;
        }
        let moving = if self.selection.contains(id) { self.picked_outer(cx) } else { vec![id] };
        let rows = self.rows(cx);
        let cues: Vec<_> =
            rows.iter().filter(|row| moving.contains(&row.cue.id)).map(|row| row.cue.clone()).collect();
        let hidden = rows.iter().map(|row| row.cue.id).filter(|&id| holds(&cues, id)).collect();
        let levels = cues.iter().map(|cue| cue.group_levels()).max().unwrap_or(0);
        let store = self.store.read(cx);
        let around = store.show.as_ref().map_or(0, |show| show.view.show.groups_around(self.group)) + 1;
        let most = MAX_GROUP_DEPTH.checked_sub(around + levels);
        self.drag = Some(RowDrag { moving, hidden, most, from: at, at, started: false, target: None });
    }

    /// The pointer moved with the rows pressed: past the tolerance they move, and the line follows the pointer.
    pub(super) fn pointer_moved(&mut self, at: Point<Pixels>, pressed: bool, cx: &mut Context<Self>) {
        if !pressed {
            // Let go outside the window.
            if self.drag.take().is_some_and(|drag| drag.started) {
                cx.notify();
            }
            return;
        }
        let target = self.drag_target(at, cx);
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        drag.at = at;
        let travelled = (f32::from(at.x - drag.from.x)).hypot(f32::from(at.y - drag.from.y));
        drag.started |= travelled > TOLERANCE;
        if drag.started {
            if target.is_some() {
                drag.target = target;
            }
            cx.notify();
        }
    }

    /// Let go: the rows move to the line in one edit; the release is no click on the row under it.
    pub(super) fn released(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if !drag.started {
            return;
        }
        self.suppress_click = true;
        cx.notify();
        let Some((target, _)) = drag.target else {
            return;
        };
        let group = target.group.unwrap_or(self.group);
        self.edit(EditOp::MoveInto { ids: drag.moving, group: Some(group), to: target.index }, cx);
    }

    /// Where the rows would go with the pointer at `at`, and the height of the line showing it (window); `None` over no
    /// row, or where they would nest too deep.
    fn drag_target(&self, at: Point<Pixels>, cx: &Context<Self>) -> Option<(Target, Pixels)> {
        let drag = self.drag.as_ref()?;
        let rows = self.rows(cx);
        let bounds = self.row_bounds.borrow().clone();
        if bounds.len() != rows.len() || rows.is_empty() {
            return None;
        }
        let top = bounds[0].top();
        let heights = bounds.iter().map(|row| f32::from(row.size.height));
        let (slot, mut level) = drag::slot_and_level(heights, 0.0, f32::from(at.y - top));
        // Below the last row's middle: from there one row's height down, the groups it ends are left one by one.
        if let Some(last) = bounds.last().filter(|_| slot == rows.len()) {
            level = (f32::from(at.y - last.center().y) / f32::from(last.size.height)).clamp(0.0, 1.0);
        }
        let stay: Vec<usize> = (0..rows.len()).filter(|&i| !drag.hidden.contains(&rows[i].cue.id)).collect();
        let spots: Vec<Spot> = stay
            .iter()
            .map(|&i| {
                let row = &rows[i];
                Spot {
                    id: row.cue.id,
                    depth: row.depth,
                    parent: (row.parent != self.group).then_some(row.parent),
                    open: matches!(row.cue.kind, CueKind::Group(_)) && self.open.contains(&row.cue.id),
                }
            })
            .collect();
        let at = stay.iter().filter(|&&i| i < slot).count();
        let target = drag::target_within(&spots, at, level, drag.most?)?;
        let line = match stay.get(at) {
            Some(&i) => bounds[i].top(),
            None => stay.last().map_or(top, |&i| bounds[i].bottom()),
        };
        Some((target, line))
    }

    /// Follows the pointer while a row is pressed, anywhere in the window (capture phase: the row's click would stop
    /// the release from bubbling).
    pub(super) fn drag_listeners(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moving = this.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let pressed = e.pressed_button == Some(MouseButton::Left);
                        let _ = moving.update(cx, |this, cx| this.pointer_moved(e.position, pressed, cx));
                    }
                });
                let releasing = this.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                        let _ = releasing.update(cx, |this, cx| this.released(cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// The line where the dragged rows would go, indented as they would be, inside the list (whose top is at
    /// `list_top`, window).
    pub(super) fn drag_line(&self, list_top: Pixels) -> Option<impl IntoElement + use<>> {
        let drag = self.drag.as_ref().filter(|drag| drag.started)?;
        let (target, at) = drag.target?;
        let left = PADDING + target.depth as f32 * INDENT + CARET / 2.0;
        Some(
            div()
                .id("group-drag-line")
                .absolute()
                .top(at - list_top - px(1.0))
                .left(px(left))
                .right(px(8.0))
                .h(px(2.0))
                .rounded(px(1.0))
                .bg(rgb(color::PRIMARY))
                .test_support(),
        )
    }
}
