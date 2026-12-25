//! The pointer and the keys on the timeline: what is pressed and dragged, and what a release makes of it.

use std::time::Instant;

use gpui_kit::{
    App, Context, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, PinchEvent, Pixels, Point,
    ScrollDelta, ScrollEvent, Window, point, px,
};

use super::lanes::LINE_MARGIN;
use super::{FILE_LANE, LANE, NOTCH, Timeline, TimelineEvent};
use crate::input::round_ms;
use crate::waveform::parts::{
    self as part_edit, FadeWindow, dragged_db, fade_window, move_slot, passes, section_targets,
    shifted_before, snap, snap_targets, trimmed,
};
use crate::waveform::selection::Selection;
use crate::waveform::{Edge, Handle, Times, drag_handle, handle_time, settle_times, toggle_mark};
use crate::widgets::WHEEL_GLIDE;

/// How near (px) an edge snaps to a mark or another part's edge, and how far the pointer moves before it drags.
const SNAP_PX: f64 = 8.0;
const DRAG_PX: f32 = 4.0;
/// How near (px) a side of the view the pointer dragging something along the time line scrolls the view, and how fast
/// (px a second for each px it is in that strip or past it, at most `DRAG_SCROLL_MAX`).
const DRAG_SCROLL_ZONE: f32 = 24.0;
const DRAG_SCROLL_SPEED: f32 = 12.0;
const DRAG_SCROLL_MAX: f32 = 3000.0;

/// What is pressed and moving.
#[derive(Clone, Debug)]
pub(super) enum Press {
    /// The cursor follows the pointer.
    Scrub,
    /// A handle, with the edited copy.
    Handle(Handle, Times),
    /// The scrollbar's thumb, from where it was pressed (window x) and the offset then.
    Thumb(Pixels, f32),
    /// A stretch of the file picked on the file lane, from where it was pressed (window x until it moved far enough to
    /// be a drag, and file seconds).
    Pick { from: Option<Pixels>, at: f64 },
    /// A section of the waveform: its fixed end, and where it was pressed (window x) until it moved far enough to be a
    /// drag; let go before, it was a click, which sets the cursor.
    Section { anchor: f64, from: Option<Pixels> },
    /// An edge of a part.
    Trim(Trim),
    /// A part by its block, from where it was pressed (window x), and where it would go (index and cue time).
    Move { part: usize, from: Pixels, slot: Option<(usize, f64)> },
    /// A part's level line, with the times when it was pressed and the edited copy.
    Level { part: usize, base: Times, times: Times },
    /// The bar of the fade into a part: from where it was pressed (window x), how much of the fade lay before the
    /// split then and how long it is; the times then and the edited copy.
    Fade { part: usize, from: Pixels, was: f64, len: f64, base: Times, times: Times },
    /// An edge of the fade into a part, which changes its length: from where it was pressed (window x), the fade then
    /// and how far from the split the edge may go; the times then and the edited copy.
    FadeEdge {
        part: usize,
        edge: Edge,
        from: Pixels,
        window: FadeWindow,
        most: f64,
        base: Times,
        times: Times,
    },
}

/// A part's edge being dragged.
#[derive(Clone, Debug)]
pub(super) struct Trim {
    part: usize,
    edge: Edge,
    /// The cue time the edge was at.
    at: f64,
    /// The times when it was pressed, and the length of the time line then.
    base: Times,
    pub(super) span: f64,
    /// The edited copy, and the length of its time line.
    pub(super) times: Times,
    pub(super) length: f64,
    /// The scale when pressed (px a second), which the view keeps meanwhile, and whether the whole cue was in view.
    pub(super) pps: f64,
    fitted: bool,
    /// Where the view is scrolled to in the time line as it was pressed (px; before its start or past its end once
    /// the view scrolls there). The edge stays under the pointer: when a start moves, the time line before it moves
    /// along, and the view is scrolled by as much in the edited one.
    scroll: f32,
}

impl Trim {
    /// How far the time line before the edge moves to the left (s): as much as the first pass grows when its start
    /// moves, nothing when its end moves.
    fn shift(&self, file: f64) -> f64 {
        if self.edge == Edge::End {
            return 0.0;
        }
        let len = |times: &Times| {
            passes(&times.parts, file)
                .into_iter()
                .find(|span| span.part == self.part)
                .map_or(0.0, |span| span.len)
        };
        len(&self.times) - len(&self.base)
    }

    /// Where the edge is in the view (px from its left).
    pub(super) fn edge_x(&self, file: f64) -> Option<f32> {
        let first = passes(&self.times.parts, file).into_iter().find(|span| span.part == self.part)?;
        let at = if self.edge == Edge::Start { first.at - self.shift(file) } else { first.end() };
        Some((at * self.pps) as f32 - self.scroll)
    }
}

/// The pressed pointer while it moves: where it is (window), whether Alt is held, and when the view last scrolled by
/// itself under it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Held {
    position: Point<Pixels>,
    alt: bool,
    tick: Option<Instant>,
}

impl Timeline {
    /// A press on the lanes beside everything in them.
    pub(super) fn press_area(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.duration(cx) <= 0.0 {
            return;
        }
        let y = f32::from(e.position.y - self.view.get().origin.y);
        let (wave_top, wave_bottom) = (self.wave_top(), self.wave_top() + self.wave_height());
        let in_wave = (wave_top..wave_bottom).contains(&y);
        let in_marks = (wave_bottom + LANE..wave_bottom + self.lanes_below()).contains(&y);
        if y < self.ruler_top() {
            if y < FILE_LANE {
                let at = self.file_time_at(e.position.x, cx);
                self.press = Some(Press::Pick { from: Some(e.position.x), at });
            }
        } else if y < self.cue_top() {
            self.cursor = Some(self.time_at(e.position.x, cx));
            self.press = Some(Press::Scrub);
        } else if e.click_count == 2 && (in_wave || in_marks) {
            self.toggle_mark(e.position.x, cx);
        } else if in_wave {
            let anchor = self.time_at(e.position.x, cx);
            self.press = Some(Press::Section { anchor, from: Some(e.position.x) });
        }
        cx.notify();
    }

    /// A mark under the pointer, or the one within 8 px of it removed.
    fn toggle_mark(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let pps = self.px_per_sec(cx);
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.locked && shown.marks && pps > 0.0)
        else {
            return;
        };
        let mut times = shown.times.clone();
        let at = self.time_at(x, cx);
        times.marks = toggle_mark(&times.marks, at, 8.0 / pps);
        // A new one is selected, one taken away leaves the cursor there.
        let new = times.marks.iter().position(|&mark| mark == at);
        self.put(&times, cx);
        self.selection = new.map_or(Selection::Cursor, Selection::Mark);
        cx.emit(TimelineEvent::Commit(Box::new(times)));
    }

    /// Presses `handle`: selects what it belongs to, and drags it.
    pub(super) fn grab(&mut self, handle: Handle, cx: &mut Context<Self>) {
        self.selection = match handle {
            Handle::Start | Handle::End | Handle::FadeIn | Handle::FadeOut => Selection::Cue,
            Handle::VampStart(i) | Handle::VampEnd(i) => Selection::Vamp(i),
            Handle::Mark(i) => Selection::Mark(i),
        };
        cx.notify();
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.locked) else {
            return;
        };
        self.press = Some(Press::Handle(handle, shown.times.clone()));
    }

    /// Keeps the handle at cue time `secs`, just pressed at window x `x`, as far from the pointer as it is.
    pub(super) fn keep_grip(&mut self, secs: f64, x: Pixels, cx: &App) {
        if self.press.is_some() {
            let at = (secs * self.px_per_sec(cx)) as f32 - self.scroll_left;
            self.grip = f32::from(x - self.view.get().origin.x) - at;
        }
    }

    /// Presses an edge of the selected section; the other one stays.
    pub(super) fn grab_section(&mut self, edge: Edge, cx: &mut Context<Self>) {
        if let Selection::Section { from, to } = self.selection {
            let anchor = if edge == Edge::Start { to } else { from };
            self.press = Some(Press::Section { anchor, from: None });
            cx.notify();
        }
    }

    /// Presses an edge of part `part`: the first pass's start or end.
    pub(super) fn grab_edge(&mut self, part: usize, edge: Edge, cx: &mut Context<Self>) {
        let file = self.file_duration(cx);
        let span = self.duration(cx);
        let pps = self.px_per_sec(cx);
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.locked) else {
            return;
        };
        let Some(first) = passes(&shown.times.parts, file).into_iter().find(|span| span.part == part) else {
            return;
        };
        let at = if edge == Edge::Start { first.at } else { first.end() };
        let base = shown.times.clone();
        self.glider.cancel();
        self.press = Some(Press::Trim(Trim {
            part,
            edge,
            at,
            times: base.clone(),
            base,
            span,
            length: span,
            pps,
            fitted: self.zoom <= 1.0,
            scroll: self.scroll_left,
        }));
        cx.notify();
    }

    /// Trims the dragged part to where the pointer is; its edge stays under the pointer (also before the cue's start
    /// or past its end).
    fn retrim(&mut self, cx: &App) {
        let file = self.file_duration(cx);
        let origin = self.view.get().origin.x;
        let Some(held) = self.held else {
            return;
        };
        let Some(Press::Trim(trim)) = self.press.as_mut() else {
            return;
        };
        let Some(part) = trim.base.parts.get(trim.part) else {
            return;
        };
        if trim.pps <= 0.0 {
            return;
        }
        let at = f64::from(f32::from(held.position.x - origin) + trim.scroll) / trim.pps;
        // Alt: no snapping.
        let (targets, near) = if held.alt {
            (Vec::new(), 0.0)
        } else {
            (snap_targets(&trim.base, trim.part, file), SNAP_PX / trim.pps)
        };
        let (from, to) = trimmed(part, trim.edge, round_ms(at) - trim.at, file, &targets, near);
        let index = trim.part;
        trim.times = part_edit::edit(&trim.base, |sound| sound.trim_part(index, from, to, file)).0;
        trim.length = part_edit::length(&trim.times, file);
        self.scroll_left = trim.scroll + (trim.shift(file) * trim.pps) as f32;
    }

    /// While the pointer dragging something along the time line (a handle, a part's edge or block, a section, the cursor)
    /// is near a side of the view or past it, the view scrolls that way (the farther out, the faster) and what is dragged
    /// goes along. It stops at the end of the time line, and when what is dragged stays behind the pointer (it ends at
    /// the file, the shortest length or another handle). Whether it goes on (on the next frame).
    pub(super) fn scroll_drag(&mut self, now: Instant, cx: &mut Context<Self>) -> bool {
        let file = self.file_duration(cx);
        let duration = self.duration(cx);
        let pps = self.px_per_sec(cx);
        let view = self.view.get();
        let width = f32::from(view.size.width);
        let Some(held) = self.held else {
            return false;
        };
        let x = f32::from(held.position.x - view.origin.x);
        let out = if x < DRAG_SCROLL_ZONE {
            x - DRAG_SCROLL_ZONE
        } else if x > width - DRAG_SCROLL_ZONE {
            x - (width - DRAG_SCROLL_ZONE)
        } else {
            0.0
        };
        // It stays under the pointer (or snapped near it) until it ends somewhere: a part's edge also past the time
        // line's ends, a handle at the time under the pointer, which stays on the time line.
        let behind = |at: f32, x: f32| (at - x).abs() > SNAP_PX as f32 + 1.0;
        let left_behind = match &self.press {
            Some(Press::Trim(trim)) => trim.edge_x(file).is_some_and(|edge| behind(edge, x)),
            Some(Press::Handle(handle, times)) => {
                let at = |secs: f64| (secs * pps) as f32 - self.scroll_left;
                let under = self.time_at(held.position.x, cx);
                behind(at(handle_time(times, *handle, duration)), at(under))
            }
            Some(Press::Scrub | Press::Section { from: None, .. } | Press::Move { slot: Some(_), .. }) => {
                false
            }
            _ => return false,
        };
        if out == 0.0 || width <= 0.0 || left_behind {
            self.held = Some(Held { tick: None, ..held });
            return false;
        }
        let secs = held.tick.map_or(0.0, |tick| now.saturating_duration_since(tick).as_secs_f32().min(0.05));
        self.held = Some(Held { tick: Some(now), ..held });
        let by = (out * DRAG_SCROLL_SPEED).clamp(-DRAG_SCROLL_MAX, DRAG_SCROLL_MAX) * secs;
        if let Some(Press::Trim(trim)) = self.press.as_mut() {
            // A part's edge may take the view past the time line's ends.
            trim.scroll += by;
        } else {
            let before = self.scroll_left;
            self.set_scroll(before + by, cx);
            if secs > 0.0 && self.scroll_left == before {
                self.held = Some(Held { tick: None, ..held });
                return false;
            }
        }
        self.drag_to(cx);
        cx.notify();
        // A part's edge that ended within this step: the view scrolls back so the edge is at the side (or the pointer
        // inside it), not past it with a gap.
        if let Some(Press::Trim(trim)) = self.press.as_mut()
            && let Some(edge) = trim.edge_x(file).filter(|&edge| behind(edge, x))
        {
            trim.scroll += edge - x.clamp(0.0, width);
            self.held = Some(Held { tick: None, ..held });
            self.retrim(cx);
            return false;
        }
        true
    }

    /// Presses the level line of part `part`.
    pub(super) fn grab_level(&mut self, part: usize, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.locked) else {
            return;
        };
        let base = shown.times.clone();
        self.press = Some(Press::Level { part, times: base.clone(), base });
        cx.notify();
    }

    /// Presses the bar of the fade into part `part` at window x `x`.
    pub(super) fn grab_fade(&mut self, part: usize, x: Pixels, cx: &mut Context<Self>) {
        let file = self.file_duration(cx);
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.locked) else {
            return;
        };
        let Some(window) = fade_window(&shown.times, part, file) else {
            return;
        };
        let base = shown.times.clone();
        let (was, len) = (window.before, window.len());
        self.press = Some(Press::Fade { part, from: x, was, len, times: base.clone(), base });
        cx.notify();
    }

    /// Presses an edge of the fade into part `part` at window x `x`. It goes no further than the part on its side
    /// reaches (unless it is there already).
    pub(super) fn grab_fade_edge(&mut self, part: usize, edge: Edge, x: Pixels, cx: &mut Context<Self>) {
        let file = self.file_duration(cx);
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.locked) else {
            return;
        };
        let Some(window) = fade_window(&shown.times, part, file) else {
            return;
        };
        let base = shown.times.clone();
        let spans = passes(&base.parts, file);
        let reach = |own: f64, len: Option<f64>| len.unwrap_or(0.0).max(own);
        let most = match edge {
            Edge::Start => {
                let before = spans.iter().rfind(|span| span.part < part && span.len > 0.0);
                reach(window.before, before.map(|span| span.len))
            }
            Edge::End => {
                reach(window.after, spans.iter().find(|span| span.part == part).map(|span| span.len))
            }
        };
        self.press = Some(Press::FadeEdge { part, edge, from: x, window, most, times: base.clone(), base });
        cx.notify();
    }

    /// The share of the waveform's height (0 at the top of the level lines' room, 1 at its bottom) at window y `y`.
    fn line_share(&self, y: Pixels) -> f64 {
        let view = self.view.get();
        let top = f32::from(view.origin.y) + self.wave_top() + LINE_MARGIN;
        let height = self.wave_height() - 2.0 * LINE_MARGIN;
        if height <= 0.0 { 0.0 } else { f64::from((f32::from(y) - top) / height) }
    }

    /// Presses the block of part `part`: selects it, and drags it once the pointer moves.
    pub(super) fn grab_part(&mut self, part: usize, x: Pixels, cx: &mut Context<Self>) {
        self.selection = Selection::Part(part);
        if self.shown.as_ref().is_some_and(|shown| !shown.locked) {
            self.press = Some(Press::Move { part, from: x, slot: None });
        }
        cx.notify();
    }

    pub(super) fn grab_thumb(&mut self, e: &MouseDownEvent, on_thumb: bool, cx: &mut Context<Self>) {
        // A press beside the thumb moves its middle there first.
        if !on_thumb {
            let travel = self.view_width() - self.thumb_width();
            if travel > 0.0 {
                let track = f32::from(e.position.x - self.view.get().origin.x);
                let middle = (track - self.thumb_width() / 2.0).clamp(0.0, travel);
                self.set_scroll(middle / travel * self.scroll_range(), cx);
            }
        }
        self.glider.cancel();
        self.press = Some(Press::Thumb(e.position.x, self.scroll_left));
        cx.notify();
    }

    pub(super) fn pointer_moved(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.pressed_button != Some(MouseButton::Left) {
            self.release(window, cx);
            return;
        }
        let tick = self.held.and_then(|held| held.tick);
        let position = point(e.position.x - px(self.grip), e.position.y);
        self.held = Some(Held { position, alt: e.modifiers.alt, tick });
        self.drag_to(cx);
    }

    /// What is pressed follows the pointer to where it is held.
    fn drag_to(&mut self, cx: &mut Context<Self>) {
        let Some(Held { position, alt, .. }) = self.held else {
            return;
        };
        let at = self.time_at(position.x, cx);
        let duration = self.duration(cx);
        let file = self.file_duration(cx);
        let pps = self.px_per_sec(cx);
        let file_at = self.file_time_at(position.x, cx);
        let parts = self.shown.as_ref().map(|shown| shown.times.parts.clone()).unwrap_or_default();
        let near = if alt || pps <= 0.0 { 0.0 } else { SNAP_PX / pps };
        match self.press.as_mut() {
            Some(Press::Scrub) => self.cursor = Some(at),
            Some(Press::Handle(handle, times)) => {
                // A vamp's edge snaps to all but itself.
                let at = match *handle {
                    Handle::VampStart(i) | Handle::VampEnd(i) if near > 0.0 && i < times.vamps.len() => {
                        let mut others = times.clone();
                        others.vamps.remove(i);
                        round_ms(snap(at, &section_targets(&others, duration, file), near))
                    }
                    _ => at,
                };
                drag_handle(times, *handle, at, duration);
            }
            Some(Press::Pick { from, at }) => {
                if from.is_some_and(|x| f32::from(position.x - x).abs() <= DRAG_PX) {
                    return;
                }
                *from = None;
                let (from, to) = (at.min(file_at), at.max(file_at));
                if to - from >= part_edit::MIN_PART {
                    self.selection = Selection::Stretch { from, to };
                }
            }
            Some(Press::Section { anchor, from }) => {
                if from.is_some_and(|x| f32::from(position.x - x).abs() <= DRAG_PX) {
                    return;
                }
                let targets = match &self.shown {
                    Some(shown) if near > 0.0 => section_targets(&shown.times, duration, file),
                    _ => Vec::new(),
                };
                if from.take().is_some() {
                    *anchor = round_ms(snap(*anchor, &targets, near));
                    self.selection = Selection::Cursor;
                }
                if let Some(section) = Selection::section(*anchor, round_ms(snap(at, &targets, near))) {
                    self.selection = section;
                }
            }
            Some(Press::Trim(_)) => self.retrim(cx),
            Some(Press::Move { part, from, slot }) => {
                if slot.is_some() || f32::from(position.x - *from).abs() > DRAG_PX {
                    *slot = Some(move_slot(&parts, *part, at, file));
                }
            }
            Some(Press::Level { .. }) => {
                let share = self.line_share(position.y);
                if let Some(Press::Level { part, base, times }) = self.press.as_mut() {
                    *times = part_edit::with_gain(base, *part, dragged_db(share, alt));
                }
            }
            Some(Press::Fade { part, from, was, len, base, times }) => {
                if pps > 0.0 {
                    let delta = f64::from(f32::from(position.x - *from)) / pps;
                    let before = shifted_before(*was, *len, delta, near);
                    let fade = base.parts.get(*part).and_then(|part| part.fade);
                    *times = part_edit::with_fade(base, *part, fade, Some(before));
                }
            }
            Some(Press::FadeEdge { part, edge, from, window, most, base, times }) => {
                if pps > 0.0 {
                    let was = match edge {
                        Edge::Start => window.at - window.before,
                        Edge::End => window.at + window.after,
                    };
                    let at = was + f64::from(f32::from(position.x - *from)) / pps;
                    let targets = section_targets(base, duration, file);
                    let (fade, before) = part_edit::resized_fade(window, *edge, at, *most, &targets, near);
                    *times = part_edit::with_fade(base, *part, Some(fade), Some(before));
                }
            }
            Some(Press::Thumb(from, left)) => {
                let (from, left) = (*from, *left);
                let travel = self.view_width() - self.thumb_width();
                if travel > 0.0 {
                    let moved = f32::from(position.x - from) / travel * self.scroll_range();
                    self.set_scroll(left + moved, cx);
                }
            }
            None => return,
        }
        cx.notify();
    }

    pub(super) fn release(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.held = None;
        self.grip = 0.0;
        let Some(press) = self.press.take() else {
            return;
        };
        cx.notify();
        match press {
            Press::Scrub => {
                if let Some(cursor) = self.cursor {
                    cx.emit(TimelineEvent::Scrub(cursor));
                }
            }
            Press::Handle(handle, mut times) => {
                // Settling sorts vamps and marks: the dragged one stays selected.
                let vamp = match handle {
                    Handle::VampStart(i) | Handle::VampEnd(i) => times.vamps.get(i).copied(),
                    _ => None,
                };
                let mark = if let Handle::Mark(i) = handle { times.marks.get(i).copied() } else { None };
                settle_times(&mut times, self.duration(cx), 0.0005);
                // A click on a handle moves nothing: no commit, no undo step.
                if self.shown.as_ref().is_some_and(|shown| shown.times != times) {
                    self.put(&times, cx);
                    if let Some(i) = vamp.and_then(|vamp| times.vamps.iter().position(|v| *v == vamp)) {
                        self.selection = Selection::Vamp(i);
                    } else if let Some(i) = mark.and_then(|mark| times.marks.iter().position(|m| *m == mark))
                    {
                        self.selection = Selection::Mark(i);
                    }
                    cx.emit(TimelineEvent::Commit(Box::new(times)));
                }
            }
            Press::Trim(trim) => {
                // The view keeps its scale and place (a view with the whole cue fits it again).
                let width = f64::from(self.view_width());
                let changed = self.shown.as_ref().is_some_and(|shown| shown.times != trim.times);
                if changed && !trim.fitted && width > 0.0 && trim.length > 0.0 {
                    self.zoom = (trim.length * trim.pps / width).max(1.0);
                }
                self.scroll_left = self.scroll_left.clamp(0.0, self.scroll_range());
                if changed && let Some(shown) = self.shown.as_mut() {
                    shown.times = trim.times.clone();
                    cx.emit(TimelineEvent::Commit(Box::new(trim.times)));
                }
            }
            Press::Level { times, .. } | Press::Fade { times, .. } | Press::FadeEdge { times, .. } => {
                if self.shown.as_ref().is_some_and(|shown| shown.times != times) {
                    cx.emit(TimelineEvent::Commit(Box::new(times)));
                }
            }
            Press::Section { anchor, from: Some(_) } => {
                self.cursor = Some(anchor);
                self.selection = Selection::Cursor;
                cx.emit(TimelineEvent::Scrub(anchor));
            }
            Press::Pick { from: Some(_), at } => {
                // A click on the file lane: the cursor to where that place of the file plays first.
                if let Some(sound) = self.sound()
                    && let Some(&cursor) = sound.cue_times(at, self.file_duration(cx)).first()
                {
                    self.cursor = Some(round_ms(cursor));
                    self.selection = Selection::Cursor;
                    cx.emit(TimelineEvent::Scrub(round_ms(cursor)));
                }
            }
            Press::Move { part, slot: Some((to, _)), .. } if to != part => {
                let file = self.file_duration(cx);
                if let Some(shown) = self.shown.as_ref() {
                    let (times, _) = part_edit::edit(&shown.times, |sound| sound.move_part(part, to, file));
                    self.put(&times, cx);
                    self.selection = Selection::Part(to);
                    cx.emit(TimelineEvent::Commit(Box::new(times)));
                }
            }
            Press::Section { .. } | Press::Pick { .. } | Press::Move { .. } | Press::Thumb(..) => {}
        }
    }

    /// Ctrl+wheel zooms around the pointer; zoomed in, the wheel scrolls sideways (a notch glides).
    pub(super) fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (dx, dy, notch) = match e.delta {
            ScrollDelta::Lines(lines) => (-lines.x * NOTCH, -lines.y * NOTCH, true),
            ScrollDelta::Pixels(pixels) => (-f32::from(pixels.x), -f32::from(pixels.y), false),
        };
        if e.modifiers.control || e.modifiers.platform {
            cx.stop_propagation();
            self.set_zoom(self.zoom * (-f64::from(dy) * 0.002).exp(), Some(e.position.x), cx);
            return;
        }
        let along = if self.zoom > 1.0 && dy.abs() > dx.abs() { dy } else { dx };
        if along == 0.0 || self.scroll_range() <= 0.0 {
            return;
        }
        cx.stop_propagation();
        if notch {
            let from = self.glider.target().unwrap_or(self.scroll_left);
            // One notch is one step, however many lines the platform reports for it.
            let to = (from + along.signum() * NOTCH).clamp(0.0, self.scroll_range());
            self.glider.glide_to(self.scroll_left, to, Instant::now(), WHEEL_GLIDE);
            // The next render moves the glide and asks for the frames after it: only a render may do that
            // (`request_animation_frame` panics in an event listener, which takes the whole app down).
            cx.notify();
        } else {
            self.glider.cancel();
            self.set_scroll(self.scroll_left + along, cx);
        }
    }

    /// Two fingers pinched on a touchpad or touchscreen zoom around the gesture's position.
    pub(super) fn pinch(&mut self, e: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if e.delta != 0.0 {
            let factor = (1.0 + f64::from(e.delta)).max(0.1);
            self.set_zoom(self.zoom * factor, Some(e.position.x), cx);
        }
    }

    pub(super) fn scrollbar_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let width = self.view_width();
        let step = if e.keystroke.modifiers.shift { width } else { 40.0 };
        let to = match e.keystroke.key.as_str() {
            "left" => self.scroll_left - step,
            "right" => self.scroll_left + step,
            "pageup" => self.scroll_left - width,
            "pagedown" => self.scroll_left + width,
            "home" => 0.0,
            "end" => self.scroll_range(),
            _ => return,
        };
        window.prevent_default();
        cx.stop_propagation();
        self.glider.cancel();
        self.set_scroll(to, cx);
    }
}
