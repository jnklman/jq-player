//! Drag and drop in the cue list: rows moved by their handle and audio files dropped onto the list from the file
//! manager. What goes where is worked out here, from row heights alone, so it can be tested without drawing; the list
//! ([`super::CueList`]) follows the pointer and draws.
//!
//! Moving rows:
//! - A press on a row's handle becomes a drag once the pointer has travelled 3 px; a shorter one is a click on the row.
//! - The rows that move are the selected ones of the list, in list order, when the pressed row is one of them,
//!   otherwise the pressed row alone ([`dragged`]). The others of a group are hidden while it is dragged.
//! - The pressed row stays in the list as the gap, which moves to where the cues would go ([`slot_at`]); a copy of it
//!   follows the pointer. The rows that make room slide there in 150 ms ([`Shifts`]).
//! - Near the list's top or bottom edge it scrolls (within 30 px of the edge, 10 px every 24 ms; [`auto_scroll`]), the
//!   gap following the pointer.
//! - Where open groups show their cues, the gap goes into a group between its cues and, where a group's last cue meets
//!   the row below, into the group in the upper half of the gap's place and after it in the lower half; it is indented
//!   as the cues would be ([`target`]). Groups and scene markers stay in the main list: they pass an open group with its
//!   cues as one ([`units`]). An open group's cues go with it, hidden while it is dragged.
//! - Let go, the cues go to the gap as one move (a single cue only if it moved, a group always), and the list shows
//!   the new order until the show's answer arrives ([`moved_order`]). The window losing the focus or a release the
//!   window did not hear drops nothing.
//! - Over a cell of the soundboard in the same window (edit mode) the rows stay where they were and the cells the cues
//!   would fill are marked there; let go, they become buttons that start them, with Ctrl ones with copies of their
//!   own ([`crate::board::ListDrag`]).
//!
//! Dropping files: [`FileDrop`] follows them for a list that takes them (the cue list, a group dialog's list), which
//! shows where they go by a row standing for them: the gap's look with the cue they become ([`FileDrag::look`]), placed
//! among the rows by [`slot_at`] as the gap is (into an open group as the gap goes, [`target`]), the rows making room; [`drop_zone`] shows the hint, [`edge_speed`]
//! scrolls near the edges.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::{Easing, Presence, transition};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DispatchPhase, DragMoveEvent, ExternalPaths, FileDropEvent, FontWeight, Hitbox,
    HitboxBehavior, MouseButton, MouseUpEvent, Pixels, Point, Stateful, TestSupportExt, WeakEntity, Window,
    canvas, div, px, rgb,
};
use jq_show::{Cue, CueId};

use crate::commands::file_stem;
use crate::i18n::t;
use crate::media::is_audio_file;
use crate::selection::Selection;
use crate::theme::{StyleExt, alpha, color, radius, shadow, space, text};
use crate::widgets::eased;

/// How far the pointer travels before a press on a handle is a drag.
pub const TOLERANCE: f32 = 3.0;
/// How long rows take to slide to their new places.
pub const SHIFT: Duration = Duration::from_millis(150);
/// The auto-scroll: how close to an edge (either side of it) and how fast (px per ms: 10 px every 24 ms).
const AUTO_EDGE: f32 = 30.0;
const AUTO_SPEED: f32 = 10.0 / 24.0;

/// The cues a drag of `id` moves: the selected ones of the list, in list order, if `id` is one of them
/// and there are more; otherwise just `id`.
pub fn dragged(list: &[Cue], selection: &Selection, id: CueId) -> Vec<CueId> {
    if !selection.contains(id) {
        return vec![id];
    }
    let group: Vec<CueId> = list.iter().map(|cue| cue.id).filter(|&each| selection.contains(each)).collect();
    if group.len() > 1 { group } else { vec![id] }
}

/// Where among the rows that stay (their heights, in order) the moving cues go for a pointer at `y` (from the top of
/// the rows), the gap being `gap` high: after each row the pointer is past the middle of the row and the gap
/// together. Where both are as high, the gap goes where the pointer is: it swaps with the row the pointer
/// enters. For rows of other heights (scene markers are lower) the middle keeps it from swapping back and forth.
pub fn slot_at(stay: impl IntoIterator<Item = f32>, gap: f32, y: f32) -> usize {
    let (mut top, mut slot) = (0.0, 0);
    for height in stay {
        if y <= top + (gap + height) / 2.0 {
            break;
        }
        top += height;
        slot += 1;
    }
    slot
}

/// [`slot_at`], with how far into the slot's stretch of `y` the pointer is (0 at its top, 1 at its bottom): the stretch
/// is where the gap is shown, so the upper half of the gap is 0 to 0.5. Below the last row the stretch is as high as the
/// gap.
pub fn slot_and_level(stay: impl IntoIterator<Item = f32>, gap: f32, y: f32) -> (usize, f32) {
    let (mut top, mut slot) = (0.0, 0);
    let mut from = f32::NEG_INFINITY;
    let mut to = f32::INFINITY;
    for height in stay {
        let edge = top + (gap + height) / 2.0;
        if y <= edge {
            to = edge;
            break;
        }
        from = edge;
        top += height;
        slot += 1;
    }
    let level = match (from.is_finite(), to.is_finite()) {
        (true, true) => (y - from) / (to - from),
        (true, false) => (y - from) / gap,
        _ => 0.5,
    };
    (slot, level.clamp(0.0, 1.0))
}

/// A row that stays while others move, as [`target`] sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub id: CueId,
    /// How deep in open groups it is (0: the main list).
    pub depth: usize,
    pub parent: Option<CueId>,
    /// A group shown open.
    pub open: bool,
}

/// Where moving cues (or dropped files) go: into the main list (`group` `None`) or a group, at `index` among the cues
/// that stay there; `depth` is how far the gap is indented.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub group: Option<CueId>,
    pub index: usize,
    pub depth: usize,
}

/// Where cues go put at `slot` among the rows that stay (`stay`, in order), `level` into the slot ([`slot_and_level`]).
/// Between a group's cues they go into it; below an open group's row, in as its first; where the rows above end
/// groups, the upper part of the slot keeps them in the innermost group, each lower part one group further out.
pub fn target(stay: &[Spot], slot: usize, level: f32) -> Target {
    target_within(stay, slot, level, usize::MAX).unwrap_or_default()
}

/// [`target`] for cues that may go no deeper than `most` groups (groups that nest no deeper than
/// [`jq_show::MAX_GROUP_DEPTH`]): `None` where the slot lies inside a list deeper than that.
pub fn target_within(stay: &[Spot], slot: usize, level: f32, most: usize) -> Option<Target> {
    let slot = slot.min(stay.len());
    let above = slot.checked_sub(1).map(|at| stay[at]);
    let below = stay.get(slot);
    let deepest = match above {
        None => 0,
        Some(above) if above.open => above.depth + 1,
        Some(above) => above.depth,
    }
    .min(most);
    if below.is_some_and(|below| below.depth > deepest) {
        return None;
    }
    let shallowest = below.map_or(0, |below| below.depth).min(deepest);
    let choices = (deepest - shallowest + 1) as f32;
    let step = ((level * choices) as usize).min(deepest - shallowest);
    let depth = deepest - step;
    // The group at `depth - 1` that holds them: the nearest row above at that depth.
    let group = depth
        .checked_sub(1)
        .and_then(|outer| stay[..slot].iter().rev().find(|spot| spot.depth == outer))
        .map(|spot| spot.id);
    let index = stay[..slot].iter().filter(|spot| spot.parent == group && spot.depth == depth).count();
    Some(Target { group, index, depth })
}

/// The units a drag of groups or scene markers passes, which stay in the main list: each row of the main list with the
/// open group's cues under it, as (the rows of `stay` it starts at, its height).
pub fn units(stay: &[Spot], height: impl Fn(usize) -> f32) -> Vec<(usize, f32)> {
    let mut units: Vec<(usize, f32)> = Vec::new();
    for (at, spot) in stay.iter().enumerate() {
        match units.last_mut() {
            Some((_, total)) if spot.depth > 0 => *total += height(at),
            _ => units.push((at, height(at))),
        }
    }
    units
}

/// The list's ids in the order shown once `moving` go to `slot` among the others (the `move` edit's `to`: the index
/// among the cues that stay).
pub fn moved_order(list: &[CueId], moving: &[CueId], slot: usize) -> Vec<CueId> {
    let mut order: Vec<CueId> = list.iter().copied().filter(|id| !moving.contains(id)).collect();
    let at = slot.min(order.len());
    order.splice(at..at, list.iter().copied().filter(|id| moving.contains(id)));
    order
}

/// Which way a row drag at height `y` scrolls a list whose scroll area spans `top` to `bottom` (within 30 px of an
/// edge, either side of it): -1 up, 1 down, 0 not. `scrolled` and `most` say whether there is room that way.
pub fn auto_scroll(top: f32, bottom: f32, y: f32, scrolled: f32, most: f32) -> f32 {
    if (bottom - y).abs() <= AUTO_EDGE && scrolled < most {
        1.0
    } else if (top - y).abs() <= AUTO_EDGE && scrolled > 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// How far a row drag scrolls in `elapsed` going `direction`.
pub fn auto_step(direction: f32, elapsed: Duration) -> f32 {
    direction * AUTO_SPEED * elapsed.as_secs_f32() * 1000.0
}

/// How close to an edge (px) a file drag starts scrolling, and the fastest and slowest it goes (px per frame).
const EDGE: f32 = 32.0;
const MAX_SPEED: f32 = 16.0;
const MIN_SPEED: f32 = 1.0;

/// How fast a file drag at `y` over a list spanning `top` to `bottom` scrolls it (px per frame): negative up, positive
/// down, faster closer to the edge (with the square of the depth); 0 in the middle or outside. The upper zone starts
/// below the header of `inset`; over the header itself it scrolls fastest.
pub fn edge_speed(top: f32, bottom: f32, y: f32, inset: f32) -> f32 {
    if y < top || y > bottom {
        return 0.0;
    }
    let speed = |depth: f32| (MIN_SPEED + (MAX_SPEED - MIN_SPEED) * (depth / EDGE).min(1.0).powi(2)).round();
    let from_top = top + inset + EDGE - y;
    if from_top > 0.0 {
        return -speed(from_top);
    }
    let from_bottom = y - (bottom - EDGE);
    if from_bottom > 0.0 { speed(from_bottom) } else { 0.0 }
}

/// Audio files dragged over the window from outside.
pub struct FileDrag {
    pub paths: Vec<PathBuf>,
    /// The pointer (window).
    pub at: Point<Pixels>,
    /// Over the list taking them (not covered by something else).
    pub over: bool,
}

/// What the row standing for dragged files shows: the cue a single audio file becomes, titled as the backend titles
/// it (its name without the extension), or the count of the cues several become.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilesLook {
    pub title: String,
    pub count: Option<String>,
    /// The number the cue gets, for a single file (filled in by the list, which knows where it goes).
    pub number: Option<String>,
}

impl FilesLook {
    /// The row's accessible name: the count, or the number and the title.
    pub fn label(&self) -> String {
        match (&self.count, &self.number) {
            (Some(count), _) => count.clone(),
            (None, Some(number)) => format!("{number} {}", self.title),
            (None, None) => self.title.clone(),
        }
    }
}

impl FileDrag {
    /// What the row standing for the files shows; only the audio files count (the others are left out when dropped).
    pub fn look(&self) -> FilesLook {
        let audio: Vec<&PathBuf> = self.paths.iter().filter(|path| is_audio_file(path)).collect();
        match audio[..] {
            [one] => FilesLook { title: file_stem(&one.to_string_lossy()), ..FilesLook::default() },
            _ => FilesLook { count: Some(t!("status.cues", count = audio.len())), ..FilesLook::default() },
        }
    }
}

/// What a list that takes dropped audio files keeps: the files dragged over the window, and where the list is.
///
/// GPUI turns a platform's file drag into a drag of [`ExternalPaths`] with mouse moves and a release. The list takes
/// the moves ([`FileDrop::watch`] on its element) and the release ([`FileDrop::listeners`]); where it would take the
/// files it prevents the move's or release's default, which tells the platform the drop is welcome there (the cursor
/// shows a copy; elsewhere it says no; our patched backends on Windows and Linux do that, `vendor/README.md`).
#[derive(Default)]
pub struct FileDrop {
    pub drag: Option<FileDrag>,
    area: Rc<RefCell<Option<Hitbox>>>,
}

impl FileDrop {
    fn hovered(&self, window: &Window) -> bool {
        self.area.borrow().as_ref().is_some_and(|area| area.is_hovered(window))
    }

    /// Files dragged over the window at `at`; without an audio file they are no drag for the list.
    pub fn moved(&mut self, paths: &[PathBuf], at: Point<Pixels>, window: &mut Window) {
        let audio = paths.iter().any(|path| is_audio_file(path));
        let over = audio && self.hovered(window);
        if over {
            window.prevent_default();
        }
        self.drag = audio.then(|| FileDrag { paths: paths.to_vec(), at, over });
    }

    /// The files' drag left the window or ended; whether one was followed.
    pub fn left(&mut self) -> bool {
        self.drag.take().is_some()
    }

    /// The files let go at `at`: they and where, if over the list (the drag ends either way).
    pub fn dropped(&mut self, at: Point<Pixels>, window: &mut Window) -> Option<FileDrag> {
        let mut drag = self.drag.take()?;
        drag.at = at;
        drag.over = self.hovered(window);
        if drag.over {
            window.prevent_default();
        }
        drag.over.then_some(drag)
    }

    /// The pointer of a drag over the list.
    pub fn over(&self) -> Option<Point<Pixels>> {
        self.drag.as_ref().filter(|drag| drag.over).map(|drag| drag.at)
    }

    /// Follows files dragged anywhere over the window: `element` is the list's area.
    pub fn watch<V: 'static>(
        element: Stateful<gpui_kit::Div>,
        of: fn(&mut V) -> &mut FileDrop,
        cx: &mut Context<V>,
    ) -> Stateful<gpui_kit::Div> {
        element.on_drag_move::<ExternalPaths>(cx.listener(
            move |this, e: &DragMoveEvent<ExternalPaths>, window, cx| {
                let paths = e.drag(cx).paths().to_vec();
                of(this).moved(&paths, e.event.position, window);
                cx.notify();
            },
        ))
    }

    /// Fills the list's area (put it in last): marks where the list is, and ends the drag when the files leave the
    /// window or are let go, `dropped` getting them when let go over the list.
    pub fn listeners<V: 'static>(
        &self,
        of: fn(&mut V) -> &mut FileDrop,
        dropped: fn(&mut V, FileDrag, &mut Window, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> impl IntoElement + use<V> {
        let this: WeakEntity<V> = cx.entity().downgrade();
        let area = self.area.clone();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                *area.borrow_mut() = Some(hitbox);
                let leaving = this.clone();
                window.on_mouse_event(move |e: &FileDropEvent, _, _, cx| {
                    if matches!(e, FileDropEvent::Exited | FileDropEvent::Ended) {
                        let _ = leaving.update(cx, |this, cx| {
                            if of(this).left() {
                                cx.notify();
                            }
                        });
                    }
                });
                let dropping = this.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                        return;
                    }
                    let _ = dropping.update(cx, |this, cx| {
                        if of(this).drag.is_none() {
                            return;
                        }
                        cx.notify();
                        if let Some(drag) = of(this).dropped(e.position, window) {
                            dropped(this, drag, window, cx);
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

/// While audio files are over the window (`shown`), a list that takes them is outlined with the hint (the cursor alone
/// cannot show where a drop is welcome on every platform), the hint dimmed while over the list (`over`): a 2 px ring
/// inside in `primary` at 70 %, rounded at the bottom by `bottom` or all round by `all`; the hint a pill of semibold
/// `text::XS` on `primary` with a shadow, 16 px above the bottom, sliding up 8 px and fading in, the other way out, the
/// ring fading with it. `id` keeps the animation's state per list; `None` once the hint is gone.
pub fn drop_zone(
    id: &'static str,
    shown: bool,
    over: bool,
    bottom: Option<Pixels>,
    all: Option<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let presence = Presence::new((id, "drop-hint-shown"), shown)
        .transition(eased(Duration::from_millis(200)))
        .sample(window, cx);
    if !presence.should_render() {
        return None;
    }
    let dim = transition(
        (id, "drop-hint"),
        if over { 0.6 } else { 1.0 },
        eased(Duration::from_millis(150)),
        window,
        cx,
    );
    let p = presence.progress;
    let ring = div()
        .absolute()
        .inset_0()
        .when_some(bottom, |this, radius| this.rounded_b(radius))
        .when_some(all, |this, radius| this.rounded(radius))
        .border_2()
        .border_color(alpha(color::PRIMARY, 0.7))
        .opacity(p);
    let zone =
        div().absolute().inset_0().flex().items_end().justify_center().pb(space(4.0)).child(ring).child(
            div()
                .relative()
                .top(px((1.0 - p) * 8.0))
                .rounded(radius::FULL)
                .bg(rgb(color::PRIMARY))
                .px(space(3.0))
                .py(space(1.0))
                .text(text::XS)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color::PRIMARY_FOREGROUND))
                .shadow(shadow::lg())
                .opacity(dim * p)
                .child(t!("cuelist.drop_hint")),
        );
    // Found by tests while the files are over the window, not while the hint goes.
    Some(if shown { zone.id("drop-zone").test_support().into_any_element() } else { zone.into_any_element() })
}

/// The rows sliding to new places: each row's offset from its place, easing to 0 over [`SHIFT`].
#[derive(Debug, Default)]
pub struct Shifts(HashMap<CueId, (f32, Instant)>);

impl Shifts {
    /// How far row `id` is drawn from its place at `now`.
    pub fn offset(&self, id: CueId, now: Instant) -> f32 {
        self.0.get(&id).map_or(0.0, |&(from, start)| {
            let progress = now.saturating_duration_since(start).as_secs_f32() / SHIFT.as_secs_f32();
            if progress >= 1.0 { 0.0 } else { from * (1.0 - Easing::Ease.sample(progress)) }
        })
    }

    /// Rows moved from their `before` places to their `after` ones (tops, by id) slide there from where they are
    /// drawn now.
    pub fn start(&mut self, before: &HashMap<CueId, f32>, after: &HashMap<CueId, f32>, now: Instant) {
        self.settle(now);
        for (id, &to) in after {
            let Some(&from) = before.get(id) else {
                continue;
            };
            let offset = from + self.offset(*id, now) - to;
            if offset.abs() > 0.5 {
                self.0.insert(*id, (offset, now));
            }
        }
    }

    /// Forgets the rows that have arrived; whether any still slides.
    pub fn settle(&mut self, now: Instant) -> bool {
        self.0.retain(|_, &mut (_, start)| now.saturating_duration_since(start) < SHIFT);
        !self.0.is_empty()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gap_goes_where_the_pointer_is() {
        let rows = [48.0, 48.0, 48.0];
        // Over the first row: before it.
        assert_eq!(slot_at(rows, 48.0, 10.0), 0);
        assert_eq!(slot_at(rows, 48.0, 48.0), 0);
        // Past it: after it.
        assert_eq!(slot_at(rows, 48.0, 49.0), 1);
        assert_eq!(slot_at(rows, 48.0, 140.0), 2);
        // Below the last: at the end; above the list: at the start.
        assert_eq!(slot_at(rows, 48.0, 500.0), 3);
        assert_eq!(slot_at(rows, 48.0, -20.0), 0);
        // A cue row over a scene marker: past the middle of both.
        assert_eq!(slot_at([32.0, 48.0], 48.0, 39.0), 0);
        assert_eq!(slot_at([32.0, 48.0], 48.0, 41.0), 1);
    }

    #[test]
    fn the_level_says_how_far_into_the_gap_the_pointer_is() {
        let rows = [48.0, 48.0];
        assert_eq!(slot_and_level(rows, 48.0, 50.0), (1, 2.0 / 48.0));
        assert_eq!(slot_and_level(rows, 48.0, 90.0), (1, 42.0 / 48.0));
        assert_eq!(slot_and_level(rows, 48.0, 150.0), (2, 1.0));
        assert_eq!(slot_and_level(rows, 48.0, 10.0).0, 0);
    }

    /// A, open group G with x and y, then B: between x and y into G; under y into G in the upper half, after G below.
    #[test]
    fn the_gap_goes_into_an_open_group_or_after_it() {
        let ids: Vec<CueId> = (0..5).map(|_| CueId::new()).collect();
        let spot = |i: usize, depth, parent, open| Spot { id: ids[i], depth, parent, open };
        let g = Some(ids[1]);
        let stay = [
            spot(0, 0, None, false),
            spot(1, 0, None, true),
            spot(2, 1, g, false),
            spot(3, 1, g, false),
            spot(4, 0, None, false),
        ];
        let into = |index| Target { group: g, index, depth: 1 };
        let main = |index| Target { group: None, index, depth: 0 };
        assert_eq!(target(&stay, 1, 0.5), main(1), "before G");
        assert_eq!(target(&stay, 2, 0.9), into(0), "under G's row: its first");
        assert_eq!(target(&stay, 3, 0.5), into(1), "between x and y");
        assert_eq!(target(&stay, 4, 0.2), into(2), "under y, upper half");
        assert_eq!(target(&stay, 4, 0.8), main(2), "under y, lower half: after G");
        assert_eq!(target(&stay, 5, 0.1), main(3), "at the end");
        // An open group without cues takes them in the upper half.
        let empty = [spot(0, 0, None, false), spot(1, 0, None, true)];
        assert_eq!(target(&empty, 2, 0.2), into(0));
        assert_eq!(target(&empty, 2, 0.7), main(2));
        // A group of groups goes no deeper than the main list here: not between a group's cues, below one after it.
        assert_eq!(target_within(&stay, 3, 0.5, 0), None, "between x and y");
        assert_eq!(target_within(&stay, 4, 0.2, 0), Some(main(2)), "under y: after G");
        // Groups and scene markers pass G with its cues as one.
        assert_eq!(units(&stay, |_| 48.0), [(0, 48.0), (1, 144.0), (4, 48.0)]);
    }

    #[test]
    fn a_group_goes_as_a_block_among_the_others() {
        let ids: Vec<CueId> = (0..5).map(|_| CueId::new()).collect();
        let moving = [ids[1], ids[3]];
        assert_eq!(moved_order(&ids, &moving, 0), [ids[1], ids[3], ids[0], ids[2], ids[4]]);
        assert_eq!(moved_order(&ids, &moving, 2), [ids[0], ids[2], ids[1], ids[3], ids[4]]);
        assert_eq!(moved_order(&ids, &moving, 9), [ids[0], ids[2], ids[4], ids[1], ids[3]]);
    }

    #[test]
    fn a_row_drag_scrolls_near_the_edges_where_there_is_room() {
        // Within 30 px of an edge, either side of it.
        assert_eq!(auto_scroll(100.0, 500.0, 480.0, 0.0, 200.0), 1.0);
        assert_eq!(auto_scroll(100.0, 500.0, 520.0, 0.0, 200.0), 1.0);
        assert_eq!(auto_scroll(100.0, 500.0, 300.0, 50.0, 200.0), 0.0);
        assert_eq!(auto_scroll(100.0, 500.0, 110.0, 50.0, 200.0), -1.0);
        // At the top already: nothing.
        assert_eq!(auto_scroll(100.0, 500.0, 110.0, 0.0, 200.0), 0.0);
        assert_eq!(auto_step(1.0, Duration::from_millis(24)), 10.0);
    }

    /// One audio file's row is titled by its name, several show their count; other files do not count.
    #[test]
    fn dragged_files_are_shown_as_the_cues_they_become() {
        let drag = |paths: &[&str]| FileDrag {
            paths: paths.iter().map(PathBuf::from).collect(),
            at: Point::default(),
            over: true,
        };
        let one = drag(&["/music/Rain on the roof.wav", "/notes.txt"]).look();
        assert_eq!(one, FilesLook { title: "Rain on the roof".into(), ..FilesLook::default() });
        let several = drag(&["/a.wav", "/b.mp3", "/c.flac"]).look();
        assert_eq!(several.title, "");
        assert!(several.count.is_some_and(|count| count.contains('3')));
    }

    #[test]
    fn a_file_drag_scrolls_faster_closer_to_the_edge() {
        // Over the header (the inset): fastest.
        assert_eq!(edge_speed(0.0, 400.0, 10.0, 32.0), -16.0);
        // Just below the zone: still.
        assert_eq!(edge_speed(0.0, 400.0, 200.0, 32.0), 0.0);
        // Deep in the lower zone: faster than at its start.
        assert!(edge_speed(0.0, 400.0, 398.0, 32.0) > edge_speed(0.0, 400.0, 372.0, 32.0));
        assert_eq!(edge_speed(0.0, 400.0, 369.0, 32.0), 1.0);
        // Off the list: nothing.
        assert_eq!(edge_speed(0.0, 400.0, 401.0, 32.0), 0.0);
    }

    #[test]
    fn rows_slide_from_where_they_were_drawn() {
        let id = CueId::new();
        let now = Instant::now();
        let mut shifts = Shifts::default();
        shifts.start(&HashMap::from([(id, 48.0)]), &HashMap::from([(id, 96.0)]), now);
        assert_eq!(shifts.offset(id, now), -48.0);
        assert!(shifts.offset(id, now + SHIFT / 2).abs() < 48.0);
        assert_eq!(shifts.offset(id, now + SHIFT), 0.0);
        assert!(!shifts.settle(now + SHIFT));
    }
}
