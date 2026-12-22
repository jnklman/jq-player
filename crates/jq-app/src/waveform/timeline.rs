//! The waveform dialog's zoomable timeline, in lanes named at its left: the source file (only when asked for), a time
//! ruler, the cue as a whole (a bar from start to end with the handles of its fades), its parts, the waveform, the
//! vamps and the marks. Edits go out as [`TimelineEvent::Commit`]; while a handle is dragged, [`Timeline::dragged`] is
//! the dragged copy, which the dialog shows in its fields.
//!
//! One thing is selected at a time ([`Selection`]): a click on a bar, block or mark selects it, a click on the
//! waveform sets the cursor, a drag across the waveform selects a section (its edges, draggable afterwards, snap to
//! what is on the time line, Alt freely), with buttons over it to make a vamp of it and to hear it. The cursor is
//! dragged on the ruler, which leaves the selection as it is.
//!
//! A cue with parts is drawn in its cue time: each pass from the file's peaks in the colour of its place in the file.
//! Its part's block selects it and drags it elsewhere, the selected part's edges trim it. Each pass is drawn at its
//! level, which a yellow line shows through the whole cue (following the level fades between parts, broken at jumps
//! and silence; no line while all of it is at 0 dB and no part is selected); the selected part's is stronger, reaches
//! into its neighbours as far as level fades do, and is dragged up and down to set the level (snapping to 0 dB, Alt
//! freely). A yellow bar at the selected part's split shows the fade into it, dragged sideways to shift that fade
//! around the split (snapping to all before, centred and all after it). In the file's lane what plays is coloured, the
//! rest dim; a drag across it picks a stretch to insert, and ribbons join each pass to its place there.
//!
//! The timeline keeps its own scroll offset and draws everything in the view's coordinates: the peaks one column per
//! device pixel (from detail [`Tiles`] where the overview is too coarse), the rest as placed boxes. A column always
//! covers the same stretch of the file and the picture moves by whole device pixels, so scrolling shifts it without
//! changing it (it would flicker otherwise). Its scrollbar is drawn by hand, while zoomed in: a thumb, dragged or
//! moved with the keys while focused.
//!
//! Whatever is dragged along the time line (a handle, a part's edge or block, a section, the cursor) scrolls the view
//! while the pointer is held near a side of it or past it, and goes along.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::accesskit::Toggled;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, ClickEvent, Context, CursorStyle, DispatchPhase, Div, ElementId, EventEmitter, FocusHandle,
    Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, PinchEvent,
    Pixels, Point, Role, ScrollDelta, ScrollEvent, SharedString, Stateful, Subscription, TestSupportExt,
    Window, black, canvas, div, fill, point, px, rgb, size,
};

use jq_show::parts::{Join, Span, level_at};
use jq_show::{Pass, SoundCue};

use super::parts::{
    self as part_edit, FadeWindow, bounds, db_share, dragged_db, fade_window, levels, move_slot, passes,
    section_targets, shifted_before, snap, snap_targets, trimmed,
};
use super::peaks::{Load, Peaks, Tiles};
use super::selection::Selection;
use super::{
    Edge, FadeSegment, Handle, Stretch, Times, drag_handle, fade_segments, grip, handle_time, level_of,
    ruler_label, ruler_ticks, settle_times, toggle_mark,
};
use crate::assets::Icon;
use crate::errors::detail_text;
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::input::round_ms;
use crate::theme::{StyleExt, alpha, color, font, radius, space, text};
use crate::widgets::{
    Button, Glider, Tip, TipExt, WHEEL_GLIDE, filled, focus_handle, focus_outline, focus_visible, ghost_with,
    icon, outline_content,
};

/// Height of the time ruler above the waveform.
const RULER: f32 = 24.0;
/// Closest zoom, in pixels per second.
const MAX_PX_PER_SEC: f64 = 2000.0;
/// Peaks asked for per second of audio; the backend has about 190 (one per 256 frames at 48 kHz).
const PEAKS_PER_SEC: f64 = 200.0;
/// How far a mouse wheel's notch moves, in px.
const NOTCH: f32 = 100.0;
/// Height of the lane with the whole file, above a cue with parts.
const FILE_LANE: f32 = 44.0;
/// Height of the ribbons between the file lane and the passes.
const RIBBONS: f32 = 28.0;
/// Width of the lanes' names, left of them.
const GUTTER: f32 = 76.0;
/// Height of the lanes of the cue, the parts and the vamps, and of the marks'; the blocks in them, and the room above.
const LANE: f32 = 32.0;
const MARKS: f32 = 28.0;
const BLOCK: f32 = 22.0;
const BLOCK_TOP: f32 = 5.0;
/// Width of an edge's handle in a lane, and how much further than that it is grabbed on each side.
const EDGE: f32 = 7.0;
const EDGE_REACH: f32 = 2.5;
/// Side of a fade's square handle, and how far it keeps from the start or end (px), to be grabbed beside its handle.
const FADE_SQUARE: f32 = 10.0;
const FADE_AWAY: f32 = 15.0;
/// How near a side of the view the middle of the buttons over a section comes (px).
const CHIP_REACH: f32 = 210.0;
/// How near (px) an edge snaps to a mark or another part's edge, and how far the pointer moves before it drags.
const SNAP_PX: f64 = 8.0;
const DRAG_PX: f32 = 4.0;
/// How near (px) a side of the view the pointer dragging something along the time line scrolls the view, and how fast
/// (px a second for each px it is in that strip or past it, at most `DRAG_SCROLL_MAX`).
const DRAG_SCROLL_ZONE: f32 = 24.0;
const DRAG_SCROLL_SPEED: f32 = 12.0;
const DRAG_SCROLL_MAX: f32 = 3000.0;
/// Room above and below the level lines in the waveform (px).
const LINE_MARGIN: f32 = 6.0;
/// Height of the fade bar at the top of the waveform, and of the level line's grip.
const FADE_BAR: f32 = 8.0;
/// Width and height of the handle at an end of that bar, and how much of its width lies within the fade.
const FADE_EDGE: f32 = 12.0;
const FADE_EDGE_HEIGHT: f32 = 18.0;
const FADE_EDGE_IN: f32 = 4.0;
const LINE_GRIP: f32 = 12.0;
/// Height of the scrollbar along the bottom (px).
const SCROLLBAR: f32 = 12.0;
/// The waveform's least height, and the room the label of the cue's bar takes.
const WAVE_MIN: f32 = 80.0;
const CUE_LABEL: f32 = 84.0;

/// What the dialog hears from its timeline.
#[derive(Clone, Debug, PartialEq)]
pub enum TimelineEvent {
    /// A handle was let go somewhere else, or a double-click set or removed a mark.
    Commit(Box<Times>),
    /// The cursor was placed (a click or a scrub ended).
    Scrub(f64),
    /// A button over the selected section.
    Section(SectionAction),
}

/// What the buttons over the selected section do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionAction {
    /// Makes a vamp of it.
    Vamp,
    /// Plays it, or stops the preview.
    Play,
    /// Plays its loop point as if it were a vamp.
    Loop,
}

/// What the dialog shows on the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub media_dir: PathBuf,
    pub file: String,
    pub version: u32,
    /// Known length of the file, for the overview's resolution.
    pub file_duration: Option<f64>,
    pub times: Times,
    pub locked: bool,
    /// It can have vamps and marks (a sound cue, not a playlist item): a double-click sets or removes a mark.
    pub marks: bool,
    /// The preview output is set, so it can be heard; and its preview runs.
    pub audible: bool,
    pub previewing: bool,
    /// Where the preview plays; `None` while it does not.
    pub playhead: Option<f64>,
    /// The show's minimum level, where fades in dB start.
    pub floor_db: f64,
}

/// What is pressed and moving.
#[derive(Clone, Debug)]
enum Press {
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
struct Trim {
    part: usize,
    edge: Edge,
    /// The cue time the edge was at.
    at: f64,
    /// The times when it was pressed, and the length of the time line then.
    base: Times,
    span: f64,
    /// The edited copy, and the length of its time line.
    times: Times,
    length: f64,
    /// The scale when pressed (px a second), which the view keeps meanwhile, and whether the whole cue was in view.
    pps: f64,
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
    fn edge_x(&self, file: f64) -> Option<f32> {
        let first = passes(&self.times.parts, file).into_iter().find(|span| span.part == self.part)?;
        let at = if self.edge == Edge::Start { first.at - self.shift(file) } else { first.end() };
        Some((at * self.pps) as f32 - self.scroll)
    }
}

/// The pressed pointer while it moves: where it is (window), whether Alt is held, and when the view last scrolled by
/// itself under it.
#[derive(Clone, Copy, Debug)]
struct Held {
    position: Point<Pixels>,
    alt: bool,
    tick: Option<Instant>,
}

pub struct Timeline {
    shown: Option<Shown>,
    /// The overview's resolution, fixed per file and version (its length arriving later must not read it again).
    buckets: usize,
    tiles: Tiles,
    zoom: f64,
    /// Content pixels scrolled out to the left.
    scroll_left: f32,
    glider: Glider,
    /// Direction of the last scroll (1 = later), so more detail is fetched ahead than behind.
    heading: i8,
    cursor: Option<f64>,
    selection: Selection,
    /// The source file's lane is shown.
    file_lane: bool,
    press: Option<Press>,
    /// How far right of the pressed handle's position the pointer is (px), so it does not jump there.
    grip: f32,
    /// The pointer of the press, once it moved.
    held: Option<Held>,
    /// The box of the lanes (without their names), as last laid out.
    view: Rc<Cell<Bounds<Pixels>>>,
    /// The width `scroll_left` is for.
    width: f32,
    scrollbar: FocusHandle,
    _peaks: Subscription,
}

impl EventEmitter<TimelineEvent> for Timeline {}

impl Timeline {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            shown: None,
            buckets: 0,
            tiles: Tiles::default(),
            zoom: 1.0,
            scroll_left: 0.0,
            glider: Glider::default(),
            heading: 1,
            cursor: None,
            selection: Selection::Cursor,
            file_lane: false,
            press: None,
            grip: 0.0,
            held: None,
            view: Rc::default(),
            width: 0.0,
            scrollbar: cx.focus_handle().tab_stop(true),
            _peaks: cx.observe_global::<Peaks>(|_, cx| cx.notify()),
        }
    }

    /// Shows `shown`; a file (or version) not shown before is read anew. Zoomed in, the view follows the preview once
    /// it runs out of sight.
    pub fn show(&mut self, shown: Shown, cx: &mut Context<Self>) {
        let old = self.shown.as_ref();
        let same_file = old.is_some_and(|old| old.media_dir == shown.media_dir && old.file == shown.file);
        let same_version = same_file && old.is_some_and(|old| old.version == shown.version);
        if !same_version {
            let seconds = shown.file_duration.unwrap_or(600.0);
            self.buckets = (seconds * PEAKS_PER_SEC).clamp(4000.0, 200_000.0).round() as usize;
            self.tiles.reset(&shown.media_dir, &shown.file);
            if !shown.media_dir.as_os_str().is_empty() {
                Peaks::request(&shown.media_dir, &shown.file, shown.version, self.buckets, !same_file, cx);
            }
        }
        // Another file or a lock ends a handle's drag; what it moved is not sent.
        if (!same_file || shown.locked) && self.dragged().is_some() {
            self.press = None;
            self.held = None;
            self.scroll_left = self.scroll_left.clamp(0.0, self.scroll_range());
        }
        if let Some(playhead) = shown.playhead
            && self.press.is_none()
            && self.zoom > 1.0
        {
            let at = (playhead * self.px_per_sec(cx)) as f32;
            let width = self.view_width();
            if at < self.scroll_left || at > self.scroll_left + width - 24.0 {
                self.set_scroll(at - width * 0.1, cx);
            }
        }
        if let Some(old) = &self.shown {
            self.selection = self.selection.after(&old.times, &shown.times);
        }
        self.shown = Some(shown);
        self.selection = self.selection.within(self.duration(cx));
    }

    /// Takes `times` at once, before the next [`Timeline::show`]; what is selected goes along.
    pub fn put(&mut self, times: &Times, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown.as_mut() {
            self.selection = self.selection.after(&shown.times, times);
            shown.times = times.clone();
            cx.notify();
        }
    }

    fn overview(&self, cx: &App) -> Option<Load> {
        let shown = self.shown.as_ref()?;
        Peaks::overview(&shown.media_dir, &shown.file, shown.version, self.buckets, cx)
    }

    fn peaks(&self, cx: &App) -> Option<Arc<Stretch>> {
        match self.overview(cx)? {
            Load::Ready(peaks) => Some(peaks),
            _ => None,
        }
    }

    /// Length of the file once read; 0 before.
    pub fn file_duration(&self, cx: &App) -> f64 {
        self.peaks(cx).map_or(0.0, |peaks| peaks.to)
    }

    /// Length of the cue's time line once the file is read (the file's without parts); 0 before. While an edge of a
    /// part is dragged, the length it had when pressed or, once longer, the edited one's.
    pub fn duration(&self, cx: &App) -> f64 {
        if let Some(Press::Trim(trim)) = &self.press {
            return trim.span.max(trim.length);
        }
        let file = self.file_duration(cx);
        match &self.shown {
            Some(shown) if !shown.times.parts.is_empty() && file > 0.0 => {
                part_edit::length(&shown.times, file)
            }
            _ => file,
        }
    }

    fn has_parts(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| !shown.times.parts.is_empty())
    }

    /// Where the time ruler starts: below the file lane and the ribbons.
    fn ruler_top(&self) -> f32 {
        if self.file_lane { FILE_LANE + RIBBONS } else { 0.0 }
    }

    /// Where the lane of the cue starts, and that of the parts.
    fn cue_top(&self) -> f32 {
        self.ruler_top() + RULER
    }

    fn parts_top(&self) -> f32 {
        self.cue_top() + LANE
    }

    /// Where the waveform starts: below the lanes above it.
    fn wave_top(&self) -> f32 {
        self.parts_top() + if self.has_parts() { LANE } else { 0.0 }
    }

    /// Height of the lanes of the vamps and marks, which a playlist item does not have, and of all below the waveform.
    fn lanes_below(&self) -> f32 {
        if self.shown.as_ref().is_some_and(|shown| shown.marks) { LANE + MARKS } else { 0.0 }
    }

    fn below_wave(&self) -> f32 {
        self.lanes_below() + SCROLLBAR
    }

    /// The least height it needs: its lanes and a waveform still to be read.
    pub fn min_height(&self) -> Pixels {
        px(self.wave_top() + WAVE_MIN + self.below_wave())
    }

    fn wave_height(&self) -> f32 {
        (f32::from(self.view.get().size.height) - self.wave_top() - self.below_wave()).max(0.0)
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.selection = selection.within(self.duration(cx));
        cx.notify();
    }

    /// The selected part.
    pub fn selected(&self) -> Option<usize> {
        let count = self.shown.as_ref().map_or(0, |shown| shown.times.parts.len());
        match self.selection {
            Selection::Part(part) if part < count => Some(part),
            _ => None,
        }
    }

    /// Whether the source file's lane is shown.
    pub fn file_lane(&self) -> bool {
        self.file_lane
    }

    /// Shows or hides the source file's lane; hidden, no stretch of it stays selected.
    pub fn show_file_lane(&mut self, on: bool, cx: &mut Context<Self>) {
        self.file_lane = on;
        if !on && matches!(self.selection, Selection::Stretch { .. }) {
            self.selection = Selection::Cursor;
        }
        cx.notify();
    }

    /// Places the cursor (or takes it away).
    pub fn set_cursor(&mut self, cursor: Option<f64>, cx: &mut Context<Self>) {
        self.cursor = cursor;
        cx.notify();
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    /// Closest zoom for this file.
    pub fn max_zoom(&self, cx: &App) -> f64 {
        (self.duration(cx) * MAX_PX_PER_SEC / f64::from(self.view_width().max(1.0))).max(1.0)
    }

    /// The click position in the waveform; playing starts here.
    pub fn cursor(&self) -> Option<f64> {
        self.cursor
    }

    /// The dragged copy while a handle or a part's edge moves.
    pub fn dragged(&self) -> Option<&Times> {
        match &self.press {
            Some(Press::Handle(_, times)) => Some(times),
            Some(Press::Trim(trim)) => Some(&trim.times),
            Some(Press::Level { times, .. } | Press::Fade { times, .. } | Press::FadeEdge { times, .. }) => {
                Some(times)
            }
            _ => None,
        }
    }

    fn view_width(&self) -> f32 {
        f32::from(self.view.get().size.width)
    }

    /// Width of the whole time line (px); while a part's edge is dragged, at the scale it had when pressed.
    fn content_width(&self) -> f32 {
        if let Some(Press::Trim(trim)) = &self.press {
            return (trim.span.max(trim.length) * trim.pps) as f32;
        }
        self.view_width() * self.zoom as f32
    }

    fn px_per_sec(&self, cx: &App) -> f64 {
        let duration = self.duration(cx);
        if duration > 0.0 { f64::from(self.content_width()) / duration } else { 0.0 }
    }

    fn scroll_range(&self) -> f32 {
        (self.content_width() - self.view_width()).max(0.0)
    }

    fn set_scroll(&mut self, left: f32, cx: &mut Context<Self>) {
        let left = left.clamp(0.0, self.scroll_range());
        if left != self.scroll_left {
            self.heading = if left > self.scroll_left { 1 } else { -1 };
            self.scroll_left = left;
            cx.notify();
        }
    }

    /// Laid out with another width: the view keeps the time at its left edge.
    fn follow_width(&mut self) {
        let width = self.view_width();
        if width == self.width {
            return;
        }
        if self.width > 0.0 {
            self.glider.cancel();
            self.scroll_left = (self.scroll_left * width / self.width).clamp(0.0, self.scroll_range());
        }
        self.width = width;
    }

    /// Zooms around `anchor` (window x; default: the middle of the view).
    pub fn set_zoom(&mut self, next: f64, anchor: Option<Pixels>, cx: &mut Context<Self>) {
        let view = self.view.get();
        let width = self.view_width();
        let offset = anchor.map_or(width / 2.0, |x| f32::from(x - view.origin.x));
        let content = self.content_width();
        let fraction = if content > 0.0 { (self.scroll_left + offset) / content } else { 0.0 };
        self.zoom = next.clamp(1.0, self.max_zoom(cx));
        self.glider.cancel();
        self.scroll_left = (fraction * self.content_width() - offset).clamp(0.0, self.scroll_range());
        cx.notify();
    }

    /// Zooms by `factor` around the middle of what is selected, else around the playhead or the cursor; around the
    /// middle of the view where that is out of sight.
    pub fn zoom_by(&mut self, factor: f64, cx: &mut Context<Self>) {
        let at = self.span(cx).map(|(from, to)| (from + to) / 2.0);
        let playhead = self.shown.as_ref().and_then(|shown| shown.playhead);
        let x = at
            .or(playhead)
            .or(self.cursor)
            .map(|at| (at * self.px_per_sec(cx)) as f32 - self.scroll_left)
            .filter(|x| (0.0..=self.view_width()).contains(x));
        self.set_zoom(self.zoom * factor, x.map(|x| self.view.get().origin.x + px(x)), cx);
    }

    /// The stretch of the time line that is selected.
    fn span(&self, cx: &App) -> Option<(f64, f64)> {
        let shown = self.shown.as_ref()?;
        self.selection.span(&shown.times, self.duration(cx), self.file_duration(cx))
    }

    /// Whether [`Timeline::zoom_to_selection`] has somewhere to go.
    pub fn can_zoom_to_selection(&self, cx: &App) -> bool {
        self.span(cx).is_some()
    }

    /// Zooms so that what is selected fills most of the view.
    pub fn zoom_to_selection(&mut self, cx: &mut Context<Self>) {
        let Some((from, to)) = self.span(cx) else { return };
        let room = (to - from) * 0.15;
        self.set_zoom(self.duration(cx) / (to - from + 2.0 * room), None, cx);
        let left = ((from + to) / 2.0 * self.px_per_sec(cx)) as f32 - self.view_width() / 2.0;
        self.set_scroll(left, cx);
    }

    /// The seconds under window x `x`, to the millisecond.
    fn time_at(&self, x: Pixels, cx: &App) -> f64 {
        let pps = self.px_per_sec(cx);
        if pps <= 0.0 {
            return 0.0;
        }
        let secs = f64::from(f32::from(x - self.view.get().origin.x) + self.scroll_left) / pps;
        round_ms(secs.clamp(0.0, self.duration(cx)))
    }

    /// The file's seconds under window x `x` on the file lane (the whole file across the view).
    fn file_time_at(&self, x: Pixels, cx: &App) -> f64 {
        let view = self.view.get();
        let width = f32::from(view.size.width);
        if width <= 0.0 {
            return 0.0;
        }
        let share = (f32::from(x - view.origin.x) / width).clamp(0.0, 1.0);
        round_ms(f64::from(share) * self.file_duration(cx))
    }

    /// The shown times as a sound cue (to ask where its times lie in the file).
    fn sound(&self) -> Option<SoundCue> {
        let shown = self.shown.as_ref()?;
        let mut sound = SoundCue::placeholder();
        shown.times.apply_to(&mut sound);
        Some(sound)
    }

    /// A press on the lanes beside everything in them.
    fn press_area(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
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
    fn grab(&mut self, handle: Handle, cx: &mut Context<Self>) {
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
    fn keep_grip(&mut self, secs: f64, x: Pixels, cx: &App) {
        if self.press.is_some() {
            let at = (secs * self.px_per_sec(cx)) as f32 - self.scroll_left;
            self.grip = f32::from(x - self.view.get().origin.x) - at;
        }
    }

    /// Presses an edge of the selected section; the other one stays.
    fn grab_section(&mut self, edge: Edge, cx: &mut Context<Self>) {
        if let Selection::Section { from, to } = self.selection {
            let anchor = if edge == Edge::Start { to } else { from };
            self.press = Some(Press::Section { anchor, from: None });
            cx.notify();
        }
    }

    /// Presses an edge of part `part`: the first pass's start or end.
    fn grab_edge(&mut self, part: usize, edge: Edge, cx: &mut Context<Self>) {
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
    fn scroll_drag(&mut self, now: Instant, cx: &mut Context<Self>) -> bool {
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
    fn grab_level(&mut self, part: usize, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.locked) else {
            return;
        };
        let base = shown.times.clone();
        self.press = Some(Press::Level { part, times: base.clone(), base });
        cx.notify();
    }

    /// Presses the bar of the fade into part `part` at window x `x`.
    fn grab_fade(&mut self, part: usize, x: Pixels, cx: &mut Context<Self>) {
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
    fn grab_fade_edge(&mut self, part: usize, edge: Edge, x: Pixels, cx: &mut Context<Self>) {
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
    fn grab_part(&mut self, part: usize, x: Pixels, cx: &mut Context<Self>) {
        self.selection = Selection::Part(part);
        if self.shown.as_ref().is_some_and(|shown| !shown.locked) {
            self.press = Some(Press::Move { part, from: x, slot: None });
        }
        cx.notify();
    }

    fn grab_thumb(&mut self, e: &MouseDownEvent, on_thumb: bool, cx: &mut Context<Self>) {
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

    fn pointer_moved(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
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

    fn release(&mut self, _: &mut Window, cx: &mut Context<Self>) {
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
    fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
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
    fn pinch(&mut self, e: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if e.delta != 0.0 {
            let factor = (1.0 + f64::from(e.delta)).max(0.1);
            self.set_zoom(self.zoom * factor, Some(e.position.x), cx);
        }
    }

    fn scrollbar_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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

    fn thumb_width(&self) -> f32 {
        let width = self.view_width();
        if width > 0.0 { width.min((width / self.zoom as f32).max(18.0)) } else { 0.0 }
    }

    fn thumb_left(&self) -> f32 {
        let range = self.scroll_range();
        if range > 0.0 {
            self.scroll_left.clamp(0.0, range) / range * (self.view_width() - self.thumb_width())
        } else {
            0.0
        }
    }

    /// Asks for the detail tiles the view needs at `level`: of the stretches of the file it shows (`from`, `span`,
    /// file seconds); each arrives on its own and draws again.
    fn load_tiles(&mut self, level: i32, ranges: &[(f64, f64)], duration: f64, cx: &mut Context<Self>) {
        let generation = self.tiles.generation();
        let heading = self.heading;
        let keys: Vec<_> = ranges
            .iter()
            .flat_map(|&(from, span)| self.tiles.wanted(level, from, span, heading, duration))
            .collect();
        for key in keys {
            let load = self.tiles.load(key, Peaks::cache(cx));
            let reading = cx.background_executor().spawn(async move { load() });
            cx.spawn(async move |this, cx| {
                let tile = reading.await;
                let _ = this.update(cx, |this, cx| {
                    this.tiles.arrive(generation, key, tile);
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

/// The content's device pixel at the view's left edge, scrolled by `scroll_left`.
fn first_column(scroll_left: f32, scale: f32) -> i64 {
    (f64::from(scroll_left) * f64::from(scale)).round() as i64
}

/// The loudest peak under each of `count` columns from the content's column `first` on, `per_sec` of them a second.
/// Columns are counted from the file's start, so one shows the same wherever the view is scrolled to.
fn columns(
    overview: &Stretch,
    tiles: &Tiles,
    level: Option<i32>,
    per_sec: f64,
    first: i64,
    count: usize,
) -> Vec<f32> {
    (first..)
        .take(count)
        .map(|column| {
            let since = column as f64 / per_sec;
            let detail = level.and_then(|level| tiles.at(level, since));
            level_of(detail.unwrap_or(overview), since, (column + 1) as f64 / per_sec) as f32
        })
        .collect()
}

/// The stretches of the file (start, length) the passes of `spans` play between cue times `from` and `to`.
fn file_ranges(spans: &[Span], from: f64, to: f64) -> Vec<(f64, f64)> {
    spans
        .iter()
        .filter_map(|span| {
            let file = span.from?;
            let (since, until) = (from.max(span.at), to.min(span.end()));
            (until > since).then_some((file + since - span.at, until - since))
        })
        .take(16)
        .collect()
}

/// [`columns`] of a cue with parts, in cue time: each column from the file's peaks where its pass plays (pieced
/// together from the overview and the detail tiles, as the file's own) at the level it plays at there (`resolved`), in
/// its pass's colour (`colours`, one per pass); nothing where no pass is.
#[allow(clippy::too_many_arguments)]
pub(super) fn cue_columns(
    spans: &[Span],
    resolved: &[Pass],
    colours: &[Hsla],
    overview: &Stretch,
    tiles: &Tiles,
    level: Option<i32>,
    per_sec: f64,
    first: i64,
    count: usize,
) -> Vec<(f32, Option<Hsla>)> {
    let mut pass = 0;
    (first..)
        .take(count)
        .map(|column| {
            let since = column as f64 / per_sec;
            while pass < spans.len() && spans[pass].end() <= since {
                pass += 1;
            }
            let Some(span) = spans.get(pass).filter(|span| span.at <= since) else {
                return (0.0, None);
            };
            let colour = colours.get(pass).copied();
            let Some(from) = span.from else {
                return (0.0, colour);
            };
            let file_since = from + (since - span.at);
            let file_until = from + (((column + 1) as f64 / per_sec).min(span.end()) - span.at);
            let detail = level.and_then(|level| tiles.at(level, file_since));
            let peak = level_of(detail.unwrap_or(overview), file_since, file_until.max(file_since));
            let middle = since + (file_until - file_since) / 2.0;
            let gain = level_at(resolved, middle).map_or(1.0, |db| 10f64.powf(db / 20.0));
            ((peak * gain).min(1.0) as f32, colour)
        })
        .collect()
}

/// The whole file in `count` columns for the file lane: what the parts play in their colours, the rest dim (without
/// parts all of it plays).
fn file_columns(overview: &Stretch, parts: &[jq_show::Part], count: usize) -> Vec<(f32, Option<Hsla>)> {
    let file = overview.to;
    if count == 0 || file <= 0.0 {
        return Vec::new();
    }
    let per = file / count as f64;
    let ranges: Vec<_> = parts
        .iter()
        .filter_map(|part| part.range(file).map(|range| (range, part_edit::colour(part, 0, file))))
        .collect();
    let rest = if parts.is_empty() { rgb(color::FG_2).into() } else { alpha(color::DIM, 0.6) };
    (0..count)
        .map(|column| {
            let since = column as f64 * per;
            let middle = since + per / 2.0;
            let colour = ranges
                .iter()
                .find(|((from, to), _)| *from <= middle && middle < *to)
                .map_or(rest, |(_, colour)| *colour);
            (level_of(overview, since, since + per) as f32, Some(colour))
        })
        .collect()
}

/// A pass's ribbon: its place on the file lane, its place in the cue (view x), its colour.
struct Ribbon {
    file: (f32, f32),
    cue: (f32, f32),
    colour: Hsla,
}

/// A block in a lane: the bar of the cue, a part, a vamp.
struct Block {
    id: ElementId,
    /// Where the lane starts, and the block in it (view px).
    lane: f32,
    left: f32,
    width: f32,
    colour: Hsla,
    label: String,
    /// Its accessible name.
    name: String,
    /// What a press selects.
    selects: Selection,
}

/// What a frame draws the lanes with: the times (the dragged copy while something is dragged), where its times are in
/// the view, and what follows from them.
struct Lanes<'a> {
    times: &'a Times,
    spans: &'a [Span],
    resolved: &'a [Pass],
    file_duration: f64,
    end: f64,
    locked: bool,
    /// Pixels a second, the content's width and how far it is scrolled.
    pps: f64,
    content: f64,
    left: f64,
    width: f32,
}

impl Lanes<'_> {
    /// View x of a cue time (clamped to the content, as `px`).
    fn x(&self, secs: f64) -> f32 {
        ((secs * self.pps).clamp(0.0, self.content) - self.left) as f32
    }

    /// View x of a place in the file on the file lane.
    fn file_x(&self, secs: f64) -> f32 {
        if self.file_duration > 0.0 {
            self.width * (secs / self.file_duration).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

impl Timeline {
    /// `element` as a button named `name` that selects `selects` with Enter, and with the pointer calls `press`; a
    /// double-click with `through` goes on to what lies under it.
    #[allow(clippy::too_many_arguments)]
    fn pressable(
        &self,
        element: Stateful<Div>,
        id: &ElementId,
        name: String,
        selects: Selection,
        through: bool,
        press: impl Fn(&mut Self, &MouseDownEvent, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let focus = focus_handle(format!("{id}-focus"), window, cx).tab_stop(true);
        let ring = focus_visible(&focus, window, cx);
        element
            .track_focus(&focus)
            .role(Role::Button)
            .aria_label(SharedString::from(name))
            .aria_toggled(if self.selection == selects { Toggled::True } else { Toggled::False })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    if !(through && e.click_count > 1) {
                        // As a button's, a press takes no focus.
                        window.prevent_default();
                        cx.stop_propagation();
                        press(this, e, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                // The pointer's press did it already.
                if let ClickEvent::Keyboard(_) = e {
                    this.select(selects, cx);
                }
            }))
            .when(ring, |this| this.child(focus_outline(radius::SM, 0.0)))
    }

    /// A block (still to get its `test_support`), filled with its colour while selected; its label stays in view while the block starts left of it.
    fn block(
        &self,
        block: Block,
        press: impl Fn(&mut Self, &MouseDownEvent, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let on = self.selection == block.selects;
        let mut faint = block.colour;
        faint.a *= if on { 1.0 } else { 0.2 };
        let hidden = (-block.left).max(0.0);
        let label = div()
            .size_full()
            .overflow_hidden()
            .pl(px(12.0 + hidden))
            .pr(px(4.0))
            .text_size(px(12.0))
            .line_height(px(BLOCK - 2.0))
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .text_color(rgb(if on { color::CANVAS } else { color::FG }))
            .whitespace_nowrap()
            .child(block.label);
        let element = div()
            .id(block.id.clone())
            .absolute()
            .top(px(block.lane + BLOCK_TOP))
            .h(px(BLOCK))
            .left(px(block.left))
            .w(px(block.width.max(2.0)))
            .rounded(radius::SM)
            .border_1()
            .border_color(block.colour)
            .bg(faint)
            .cursor_pointer()
            .child(label);
        self.pressable(element, &block.id, block.name, block.selects, false, press, window, cx)
    }

    /// The handle of an edge in the lane starting at `lane`: a bar just inside the block whose `edge` is at `secs`.
    #[allow(clippy::too_many_arguments)]
    fn edge(
        &self,
        lanes: &Lanes,
        lane: f32,
        id: ElementId,
        edge: Edge,
        secs: f64,
        colour: u32,
        tip: String,
        label: String,
        grab: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let entity = cx.entity();
        let left = if edge == Edge::Start { -EDGE_REACH } else { -(EDGE + EDGE_REACH) };
        let place = div().absolute().top(px(lane + BLOCK_TOP)).h(px(BLOCK)).left(px(lanes.x(secs)));
        grip(place, id, tip, label, move |e, cx| {
            entity.update(cx, |this, cx| {
                grab(this, cx);
                this.keep_grip(secs, e.position.x, cx);
            });
        })
        .ml(px(left))
        .w(px(EDGE + 2.0 * EDGE_REACH))
        .child(div().ml(px(EDGE_REACH)).w(px(EDGE)).h_full().rounded(px(3.0)).bg(rgb(colour)))
        .into_any_element()
    }

    /// The lane of the cue: its bar from start to end, the handles of start and end and, as squares, of the fades.
    fn cue_lane(
        &self,
        lanes: &Lanes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let (times, end, lane) = (lanes.times, lanes.end, self.cue_top());
        let (from, to) = (lanes.x(times.start), lanes.x(end));
        let bar = Block {
            id: "timeline-cue".into(),
            lane,
            left: from,
            width: to - from,
            colour: rgb(color::PRIMARY).into(),
            label: t!("wave.whole_cue"),
            name: t!("wave.whole_cue"),
            selects: Selection::Cue,
        };
        let press =
            |this: &mut Self, _: &MouseDownEvent, cx: &mut Context<Self>| this.select(Selection::Cue, cx);
        // Its label goes behind the square of a fade-in it would lie under.
        let fade_in = (times.start + times.fade_in).min(end);
        let fade_in_at = lanes.x(fade_in).max(from + FADE_AWAY);
        let after = fade_in_at - from.max(0.0);
        let room = if !lanes.locked && (0.0..CUE_LABEL).contains(&after) { after } else { 0.0 };
        let mut list =
            vec![self.block(bar, press, window, cx).pl(px(room)).test_support().into_any_element()];
        if lanes.locked {
            return list;
        }
        let (start, end_label) = (t!("check.field.start"), t!("overrides.end"));
        list.push(self.edge(
            lanes,
            lane,
            "timeline-start".into(),
            Edge::Start,
            times.start,
            color::GO,
            t!("wave.drag_start"),
            start,
            |this, cx| this.grab(Handle::Start, cx),
            cx,
        ));
        list.push(self.edge(
            lanes,
            lane,
            "timeline-end".into(),
            Edge::End,
            end,
            color::STOP_SOFT,
            t!("wave.drag_end"),
            end_label,
            |this, cx| this.grab(Handle::End, cx),
            cx,
        ));
        let entity = cx.entity();
        let fade = |id: &'static str, secs: f64, x: f32, which: Handle, tip: String, label: String| {
            let entity = entity.clone();
            let place = div().absolute().top(px(lane + BLOCK_TOP)).h(px(BLOCK)).left(px(x));
            grip(place, id.into(), tip, label, move |e, cx| {
                entity.update(cx, |this, cx| {
                    this.grab(which, cx);
                    this.keep_grip(secs, e.position.x, cx);
                });
            })
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(FADE_SQUARE)).rounded(px(3.0)).bg(rgb(color::FADE)))
            .into_any_element()
        };
        list.push(fade(
            "timeline-fade-in",
            fade_in,
            fade_in_at,
            Handle::FadeIn,
            t!("wave.drag_fade_in"),
            t!("check.field.fade_in"),
        ));
        if times.end_fade {
            let fade_out = (end - times.fade_out).max(times.start);
            list.push(fade(
                "timeline-fade-out",
                fade_out,
                lanes.x(fade_out).min(to - FADE_AWAY),
                Handle::FadeOut,
                t!("wave.drag_fade_out"),
                t!("check.field.fade_out"),
            ));
        }
        list
    }

    /// The lane of the parts: a block each, in the colour of its place in the file, and the edges of the selected one
    /// (of its first pass).
    fn parts_lane(
        &self,
        lanes: &Lanes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let (parts, lane) = (&lanes.times.parts, self.parts_top());
        let mut list = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            let Some((from, to)) = bounds(parts, i, lanes.file_duration) else { continue };
            let block = Block {
                id: ElementId::NamedInteger("timeline-part".into(), i as u64),
                lane,
                left: lanes.x(from),
                // A gap to the next one.
                width: lanes.x(to) - lanes.x(from) - 1.0,
                colour: part_edit::colour(part, 0, lanes.file_duration),
                label: part_edit::title(i, part),
                name: part_edit::label(i, part),
                selects: Selection::Part(i),
            };
            let press = move |this: &mut Self, e: &MouseDownEvent, cx: &mut Context<Self>| {
                this.grab_part(i, e.position.x, cx)
            };
            list.push(self.block(block, press, window, cx).test_support().into_any_element());
        }
        let Some(part) = self.selected().filter(|_| !lanes.locked) else { return list };
        let Some(first) = lanes.spans.iter().find(|span| span.part == part) else { return list };
        let number = part + 1;
        list.push(self.edge(
            lanes,
            lane,
            "timeline-part-start".into(),
            Edge::Start,
            first.at,
            color::FG,
            t!("wave.drag_part_start"),
            t!("wave.part_start", number = number),
            move |this, cx| this.grab_edge(part, Edge::Start, cx),
            cx,
        ));
        list.push(self.edge(
            lanes,
            lane,
            "timeline-part-end".into(),
            Edge::End,
            first.end(),
            color::FG,
            t!("wave.drag_part_end"),
            t!("wave.part_end", number = number),
            move |this, cx| this.grab_edge(part, Edge::End, cx),
            cx,
        ));
        list
    }

    /// The lane of the vamps: a block each with its edges; without any, how to make one.
    fn vamps_lane(
        &self,
        lanes: &Lanes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let lane = self.wave_top() + self.wave_height();
        let vamps = &lanes.times.vamps;
        if vamps.is_empty() && !lanes.locked {
            return vec![
                div()
                    .absolute()
                    .top(px(lane))
                    .left(space(2.5))
                    .text_size(px(12.0))
                    .line_height(px(LANE))
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .whitespace_nowrap()
                    .child(t!("wave.vamps_empty"))
                    .into_any_element(),
            ];
        }
        let mut list = Vec::new();
        for (i, vamp) in vamps.iter().enumerate() {
            let number = i + 1;
            let block = Block {
                id: ElementId::NamedInteger("timeline-vamp".into(), i as u64),
                lane,
                left: lanes.x(vamp.start),
                width: lanes.x(vamp.end) - lanes.x(vamp.start),
                colour: rgb(color::VAMP).into(),
                label: t!("sound_main.vamp", number = number),
                name: t!("sound_main.vamp", number = number),
                selects: Selection::Vamp(i),
            };
            let press = move |this: &mut Self, _: &MouseDownEvent, cx: &mut Context<Self>| {
                this.select(Selection::Vamp(i), cx)
            };
            list.push(self.block(block, press, window, cx).test_support().into_any_element());
            if lanes.locked {
                continue;
            }
            let id = |edge: &str| ElementId::NamedInteger(format!("timeline-vamp-{edge}").into(), i as u64);
            list.push(self.edge(
                lanes,
                lane,
                id("start"),
                Edge::Start,
                vamp.start,
                color::VAMP,
                t!("wave.drag_vamp_start", number = number),
                t!("sound_main.vamp_start", number = number),
                move |this, cx| this.grab(Handle::VampStart(i), cx),
                cx,
            ));
            list.push(self.edge(
                lanes,
                lane,
                id("end"),
                Edge::End,
                vamp.end,
                color::VAMP,
                t!("wave.drag_vamp_end", number = number),
                t!("sound_main.vamp_end", number = number),
                move |this, cx| this.grab(Handle::VampEnd(i), cx),
                cx,
            ));
        }
        list
    }

    /// The lane of the marks: a diamond each, filled while selected; pressed twice it goes on to the lane, which
    /// removes the mark.
    fn marks_lane(
        &self,
        lanes: &Lanes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let lane = self.wave_top() + self.wave_height() + LANE;
        let mut list = Vec::new();
        for (i, &mark) in lanes.times.marks.iter().enumerate() {
            let id = ElementId::NamedInteger("timeline-mark".into(), i as u64);
            let on = self.selection == Selection::Mark(i);
            let element = div()
                .id(id.clone())
                .absolute()
                .top(px(lane + 2.0))
                .left(px(lanes.x(mark) - 12.0))
                .size(px(24.0))
                .map(|this| {
                    if lanes.locked {
                        this.cursor_pointer()
                    } else {
                        this.cursor(CursorStyle::ResizeLeftRight).touch_drag()
                    }
                })
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            paint_diamond(bounds, 11.0, window);
                            if !on {
                                paint_diamond_in(bounds, 8.0, color::CANVAS, window);
                            }
                        },
                    )
                    .size_full(),
                );
            let press = move |this: &mut Self, e: &MouseDownEvent, cx: &mut Context<Self>| {
                this.grab(Handle::Mark(i), cx);
                this.keep_grip(mark, e.position.x, cx);
            };
            let name = t!("wave.mark", number = i + 1);
            list.push(
                self.pressable(element, &id, name, Selection::Mark(i), true, press, window, cx)
                    .with_tip(Tip::new(t!("wave.mark_at", time = fmt_position(mark))))
                    .test_support()
                    .into_any_element(),
            );
        }
        list
    }

    /// The selected section over the waveform with its edges and, while nothing is dragged, the buttons for it.
    fn section(&self, lanes: &Lanes, shown: &Shown, cx: &mut Context<Self>) -> Vec<gpui_kit::AnyElement> {
        let Selection::Section { from, to } = self.selection else { return Vec::new() };
        let (top, height) = (self.wave_top(), self.wave_height());
        let place = || div().absolute().top(px(top)).h(px(height));
        let mut list = vec![
            place()
                .id("timeline-section")
                .left(px(lanes.x(from)))
                .w(px(lanes.x(to) - lanes.x(from)))
                .bg(alpha(color::FG, 0.13))
                .test_support()
                .into_any_element(),
        ];
        let entity = cx.entity();
        for (edge, secs, id, label) in [
            (Edge::Start, from, "timeline-section-start", t!("wave.section_start")),
            (Edge::End, to, "timeline-section-end", t!("wave.section_end")),
        ] {
            let entity = entity.clone();
            list.push(
                grip(
                    place().left(px(lanes.x(secs))),
                    id.into(),
                    t!("wave.drag_section"),
                    label,
                    move |e, cx| {
                        entity.update(cx, |this, cx| {
                            this.grab_section(edge, cx);
                            this.keep_grip(secs, e.position.x, cx);
                        });
                    },
                )
                .child(div().mx_auto().h_full().w(px(2.0)).bg(rgb(color::FG)))
                .into_any_element(),
            );
        }
        if self.press.is_some() {
            return list;
        }
        let button = |button: Button, glyph: Icon, label: String, does: SectionAction| {
            button
                .min_h(space(7.5))
                .px(space(3.0))
                .rounded(radius::MD)
                .accessibility_label(label.clone())
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(TimelineEvent::Section(does))))
                .child(outline_content().child(icon(glyph, px(14.0))).child(label))
        };
        let (glyph, play) = if shown.previewing {
            (Icon::StopFill, t!("type.stop"))
        } else {
            (Icon::PlayFill, t!("wave.play_section"))
        };
        let vamp = (shown.marks && !shown.locked).then(|| {
            button(
                filled("section-vamp", color::VAMP, color::CANVAS),
                Icon::Repeat,
                t!("wave.make_vamp"),
                SectionAction::Vamp,
            )
        });
        let hear = shown.marks.then(|| {
            button(
                ghost_with("section-loop", shown.audible, color::FG),
                Icon::SpeakerHighFill,
                t!("wave.try_loop"),
                SectionAction::Loop,
            )
        });
        let play =
            button(ghost_with("section-play", shown.audible, color::FG), glyph, play, SectionAction::Play);
        let chip = div()
            .id("timeline-section-chip")
            .flex()
            .flex_none()
            .gap(space(1.0))
            .p(space(1.0))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::LINE_STRONG))
            .bg(rgb(color::POPOVER))
            .shadow_lg()
            .cursor_default()
            // A press beside the buttons does not reach the waveform.
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(vamp)
            .child(play)
            .children(hear);
        // Centred on the section by a box without a width, which the buttons stick out of on both sides.
        let middle = (lanes.x(from) + lanes.x(to)) / 2.0;
        let reach = CHIP_REACH.min(lanes.width / 2.0);
        let middle = middle.clamp(reach, lanes.width - reach);
        list.push(
            div()
                .absolute()
                .top(px(top + 12.0))
                .left(px(middle))
                .w(px(0.0))
                .flex()
                .justify_center()
                .child(chip)
                .into_any_element(),
        );
        list
    }

    /// The file lane's line below it, the stretch picked on it, and where its cursor and playhead are.
    fn file_marks(&self, lanes: &Lanes, sound: &SoundCue, shown: &Shown) -> Vec<gpui_kit::AnyElement> {
        let lane = || div().absolute().top_0().h(px(FILE_LANE));
        let line = div().absolute().top(px(FILE_LANE)).left_0().right_0().h(px(1.0)).bg(rgb(color::LINE));
        let mut list = vec![line.into_any_element()];
        if let Selection::Stretch { from, to } = self.selection {
            list.push(
                lane()
                    .id("timeline-pick")
                    .left(px(lanes.file_x(from)))
                    .w(px((lanes.file_x(to) - lanes.file_x(from)).max(1.0)))
                    .border_1()
                    .border_color(rgb(color::PRIMARY))
                    .bg(alpha(color::PRIMARY, 0.28))
                    .test_support()
                    .into_any_element(),
            );
        }
        let in_file = |secs: f64| sound.file_time(secs, lanes.file_duration);
        if let Some(cursor) = self.cursor.and_then(in_file) {
            list.push(lane().left(px(lanes.file_x(cursor))).w(px(1.0)).bg(rgb(color::FG)).into_any_element());
        }
        if let Some(playhead) = shown.playhead.and_then(in_file) {
            list.push(
                lane()
                    .left(px(lanes.file_x(playhead)))
                    .ml(px(-1.0))
                    .w(space(0.5))
                    .bg(rgb(color::GO))
                    .into_any_element(),
            );
        }
        list
    }

    /// What a cue with parts adds to the waveform: the joins, the levels as numbers, the selected part's fade and the
    /// grip of its level line, and where a dragged part would go.
    fn parts_layer(&self, lanes: &Lanes, cx: &mut Context<Self>) -> Vec<gpui_kit::AnyElement> {
        let (times, file) = (lanes.times, lanes.file_duration);
        let (top, height) = (self.wave_top(), self.wave_height());
        let x = |secs: f64| lanes.x(secs);
        let mut list = Vec::new();
        for span in lanes.spans.iter().skip(1) {
            let line = if span.pass > 0 { rgb(color::LINE_STRONG).into() } else { alpha(color::FG, 0.35) };
            list.push(
                div()
                    .absolute()
                    .top(px(top))
                    .h(px(height))
                    .left(px(x(span.at)))
                    .w(px(1.0))
                    .bg(line)
                    .into_any_element(),
            );
        }
        for span in lanes.spans.iter().filter(|span| span.pass == 0 && span.from.is_some()) {
            let Some(part) = times.parts.get(span.part).filter(|part| part.gain_db() != 0.0) else {
                continue;
            };
            if x(span.end()) - x(span.at) < 64.0 {
                continue;
            }
            let db = part.gain_db();
            let y = self.line_y(db);
            list.push(
                div()
                    .absolute()
                    .top(px(if db < -24.0 { y - 18.0 } else { y + 3.0 }))
                    .left(px(x(span.at) + 10.0))
                    .font_family(font::MONO)
                    .text_size(px(11.0))
                    .line_height(px(15.0))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(rgb(color::FADE_SOFT))
                    .whitespace_nowrap()
                    .child(crate::format::db(Some(db)))
                    .into_any_element(),
            );
        }
        if let Some(part) = self.selected() {
            list.extend(self.fade_bar(times, part, file, x, lanes.locked, cx));
            if !lanes.locked
                && let Some(item) = times.parts.get(part).filter(|part| !part.is_silence())
                && let Some((from, to)) = bounds(&times.parts, part, file)
            {
                let level = lanes
                    .resolved
                    .iter()
                    .find(|pass| pass.part == part)
                    .map_or(item.gain_db(), |p| p.gain_db);
                list.push(
                    div()
                        .id("timeline-level")
                        .absolute()
                        .top(px(self.line_y(level) - LINE_GRIP / 2.0))
                        .h(px(LINE_GRIP))
                        .left(px(x(from)))
                        .w(px((x(to) - x(from)).max(4.0)))
                        .cursor(CursorStyle::ResizeUpDown)
                        .touch_drag()
                        .role(Role::Button)
                        .aria_label(SharedString::from(t!("wave.part_level_line", number = part + 1)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.grab_level(part, cx);
                            }),
                        )
                        .with_tip(Tip::new(t!("wave.drag_level")))
                        .test_support()
                        .into_any_element(),
                );
            }
        }
        if let Some(Press::Move { slot: Some((_, secs)), .. }) = &self.press {
            let from = self.parts_top();
            list.push(
                div()
                    .absolute()
                    .top(px(from))
                    .h(px(top + height - from))
                    .left(px(x(*secs)))
                    .ml(px(-2.0))
                    .w(px(4.0))
                    .bg(rgb(color::FG))
                    .into_any_element(),
            );
        }
        list
    }

    /// The level lines: a thin one through every pass of the file and, for the selected part, a stronger one that
    /// reaches into its neighbours as far as the level fades on both sides of it do. None while all of it is at 0 dB
    /// and no part is selected.
    fn level_lines(&self, lanes: &Lanes) -> Vec<LevelLine> {
        let (parts, file) = (&lanes.times.parts, lanes.file_duration);
        let selected = self.selected();
        if lanes.pps <= 0.0 || (selected.is_none() && parts.iter().all(|part| part.gain_db() == 0.0)) {
            return Vec::new();
        }
        let shown_from = lanes.left / lanes.pps;
        let shown_to = (lanes.left + f64::from(lanes.width)) / lanes.pps;
        // From one cue time to another, where it is in view, a point every 3 px.
        let line = |from: f64, to: f64, width: f32, opacity: f32| {
            let (from, to) = (from.max(shown_from), (to - 1e-6).min(shown_to));
            if to <= from {
                return None;
            }
            let count = (((to - from) * lanes.pps / 3.0).ceil() as usize).clamp(2, 2000);
            let step = (to - from) / (count - 1) as f64;
            let points = levels(lanes.resolved, from, to, count)
                .into_iter()
                .enumerate()
                .map(|(i, db)| (lanes.x(from + step * i as f64), self.line_y(db)))
                .collect();
            Some(LevelLine { points, width, opacity })
        };
        let mut lines: Vec<_> = lanes
            .spans
            .iter()
            .filter(|span| span.from.is_some())
            .filter_map(|span| line(span.at, span.end(), 1.5, 0.55))
            .collect();
        if let Some(part) = selected.filter(|&part| !parts[part].is_silence())
            && let Some((from, to)) = bounds(parts, part, file)
        {
            let fade = |into: usize| fade_window(lanes.times, into, file).filter(|w| w.join == Join::Level);
            let from = fade(part).map_or(from, |window| from - window.before);
            let to = fade(part + 1).map_or(to, |window| to + window.after);
            lines.extend(line(from, to, 2.5, 1.0));
        }
        lines
    }

    /// The y (in the view) of the level line at `db`.
    pub(crate) fn line_y(&self, db: f64) -> f32 {
        let height = self.wave_height() - 2.0 * LINE_MARGIN;
        self.wave_top() + LINE_MARGIN + db_share(db) as f32 * height.max(0.0)
    }

    /// The fade into part `part` as a window over the waveform with a yellow bar at its top, which is dragged sideways,
    /// and a handle at each of its ends, which changes its length (unless `locked`); nothing where no fade joins the part.
    fn fade_bar(
        &self,
        times: &Times,
        part: usize,
        file_duration: f64,
        x: impl Fn(f64) -> f32,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let Some(window) = fade_window(times, part, file_duration) else {
            return Vec::new();
        };
        let wave_top = self.wave_top();
        let (from, to) = (x(window.at - window.before), x(window.at + window.after));
        let width = (to - from).max(1.0);
        let shade = div()
            .absolute()
            .top(px(wave_top))
            .h(px(self.wave_height()))
            .left(px(from))
            .w(px(width))
            .bg(alpha(color::FADE_SOFT, 0.14))
            .into_any_element();
        // At least as wide as a handle, around the window.
        let grip = width.max(12.0);
        let bar = div()
            .id("timeline-fade-bar")
            .absolute()
            .top(px(wave_top))
            .h(px(FADE_BAR + 4.0))
            .left(px(from + width / 2.0 - grip / 2.0))
            .w(px(grip))
            .flex()
            .justify_center()
            .role(Role::Button)
            .aria_label(SharedString::from(t!("wave.fade_into", number = part + 1)))
            .when(!locked, |this| {
                this.cursor(CursorStyle::ResizeLeftRight).touch_drag().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.grab_fade(part, e.position.x, cx);
                    }),
                )
            })
            .with_tip(Tip::new(t!("wave.drag_fade_bar")))
            .child(div().mt(px(1.0)).w(px(width.max(3.0))).h(px(FADE_BAR)).bg(rgb(color::FADE_SOFT)))
            .test_support()
            .into_any_element();
        if locked {
            return vec![shade, bar];
        }
        // The handles lie over the bar's ends; where it is too narrow for all three, beside it.
        let middle = from + width / 2.0;
        let handle = |edge: Edge, cx: &mut Context<Self>| {
            let (id, left, label) = match edge {
                Edge::Start => (
                    "timeline-fade-start",
                    (from + FADE_EDGE_IN).min(middle - 6.0) - FADE_EDGE,
                    t!("wave.fade_start", number = part + 1),
                ),
                Edge::End => (
                    "timeline-fade-end",
                    (from + width - FADE_EDGE_IN).max(middle + 6.0),
                    t!("wave.fade_end", number = part + 1),
                ),
            };
            let line = div().w(px(3.0)).h_full().rounded(px(1.5)).bg(rgb(color::FADE_SOFT));
            div()
                .id(id)
                .absolute()
                .top(px(wave_top))
                .h(px(FADE_EDGE_HEIGHT))
                .left(px(left))
                .w(px(FADE_EDGE))
                .flex()
                // Its line at the edge of the fade.
                .map(|this| match edge {
                    Edge::Start => this.justify_end().pr(px(FADE_EDGE_IN - 3.0)),
                    Edge::End => this.pl(px(FADE_EDGE_IN - 3.0)),
                })
                .role(Role::Button)
                .aria_label(SharedString::from(label))
                .cursor(CursorStyle::ResizeLeftRight)
                .touch_drag()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.grab_fade_edge(part, edge, e.position.x, cx);
                    }),
                )
                .with_tip(Tip::new(t!("wave.drag_fade_edge")))
                .child(line)
                .test_support()
                .into_any_element()
        };
        vec![shade, bar, handle(Edge::Start, cx), handle(Edge::End, cx)]
    }

    /// The names of the lanes, left of them.
    fn gutter(&self) -> impl IntoElement + use<> {
        let name = |top: f32, height: f32, name: String, colour: u32| {
            div()
                .absolute()
                .top(px(top))
                .left(space(2.5))
                .line_height(px(height))
                .text_color(rgb(colour))
                .whitespace_nowrap()
                .child(name)
        };
        let muted = color::MUTED_FOREGROUND;
        let below = self.wave_top() + self.wave_height();
        let has_marks = self.lanes_below() > 0.0;
        div()
            .relative()
            .flex_none()
            .w(px(GUTTER))
            .overflow_hidden()
            .rounded_l(radius::LG)
            .border_r_1()
            .border_color(rgb(color::LINE))
            .bg(rgb(color::PANEL))
            .text_size(px(12.0))
            .children(self.file_lane.then(|| name(0.0, FILE_LANE, t!("wave.lane_file"), muted)))
            .child(name(self.cue_top(), LANE, t!("wave.lane_cue"), color::FG))
            .children(self.has_parts().then(|| name(self.parts_top(), LANE, t!("wave.parts"), muted)))
            .children(has_marks.then(|| name(below, LANE, t!("sound_main.vamps"), color::VAMP_SOFT)))
            .children(has_marks.then(|| name(below + LANE, MARKS, t!("sound_main.marks"), muted)))
    }
}

/// A level line: its points (view x, y), how wide and how strong it is drawn.
struct LevelLine {
    points: Vec<(f32, f32)>,
    width: f32,
    opacity: f32,
}

impl Render for Timeline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_width();
        if self.scroll_drag(Instant::now(), cx) {
            window.request_animation_frame();
        }
        // A wheel's glide moves on each frame.
        let current = self.scroll_left;
        if let Some(left) = self.glider.frame(current, Instant::now()) {
            self.set_scroll(left, cx);
            if self.glider.active() {
                window.request_animation_frame();
            }
        }
        let view = self.view.clone();
        let area = div().id("timeline").relative().flex_1().min_w_0().overflow_hidden().test_support().child(
            canvas(
                move |bounds, window, _| {
                    // Laid out anew (the dialog's size changed): the next frame is drawn with it.
                    if view.replace(bounds).size != bounds.size {
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        let (gutter, min_height) = (self.gutter(), self.min_height());
        let frame = move |area: gpui_kit::AnyElement| {
            div()
                .flex()
                .flex_1()
                .min_h(min_height)
                .overflow_hidden()
                .rounded(radius::LG)
                .border_1()
                .border_color(rgb(color::LINE))
                .bg(rgb(color::CANVAS))
                .child(gutter)
                .child(area)
        };
        let Some(shown) = self.shown.clone() else {
            return frame(area.into_any_element());
        };
        let message = |text_: String, colour: u32| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text(text::XS)
                .text_color(rgb(colour))
                .child(text_)
        };
        let overview = match self.overview(cx) {
            Some(Load::Ready(peaks)) => peaks,
            Some(Load::Failed(detail)) => {
                return frame(area.child(message(detail_text(&detail), color::STOP_SOFT)).into_any_element());
            }
            _ => {
                return frame(
                    area.child(message(t!("wave.computing"), color::MUTED_FOREGROUND)).into_any_element(),
                );
            }
        };
        let file_duration = overview.to;
        let duration = self.duration(cx);
        let pps = self.px_per_sec(cx);
        let width = self.view_width();
        let scale = window.scale_factor();
        let first = first_column(self.scroll_left, scale);
        // Where the content is drawn: scrolled by whole device pixels.
        let left = first as f64 / f64::from(scale);
        let columns_per_sec = pps * f64::from(scale);
        let times = self.dragged().cloned().unwrap_or_else(|| shown.times.clone());
        let has_parts = !times.parts.is_empty();
        let spans = passes(&times.parts, file_duration);
        let overview_per_sec = overview.peaks.len() as f64 / file_duration.max(1e-9);
        let level =
            (pps > 0.0 && overview_per_sec < columns_per_sec).then(|| columns_per_sec.log2().ceil() as i32);
        if let Some(level) = level.filter(|_| width > 0.0 && pps > 0.0) {
            let (from, span) = (left / pps, f64::from(width) / pps);
            let ranges = if has_parts { file_ranges(&spans, from, from + span) } else { vec![(from, span)] };
            self.load_tiles(level, &ranges, file_duration, cx);
        }
        let (ruler_top, wave_top, wave_height) = (self.ruler_top(), self.wave_top(), self.wave_height());
        let wave_bottom = wave_top + wave_height;
        let sound = part_edit::sound_of(&times);
        let resolved = if has_parts { sound.resolve(file_duration) } else { Vec::new() };
        let lanes = Lanes {
            times: &times,
            spans: &spans,
            resolved: &resolved,
            file_duration,
            end: times.end.unwrap_or(duration).min(duration),
            locked: shown.locked,
            pps,
            content: f64::from(self.content_width()),
            left,
            width,
        };
        let end = lanes.end;
        let x = |secs: f64| lanes.x(secs);
        let at = |secs: f64| px(lanes.x(secs));
        let selected = self.selected();
        let colours: Vec<Hsla> = spans
            .iter()
            .map(|span| part_edit::colour(&times.parts[span.part], span.pass, file_duration))
            .collect();

        let picture = {
            let count = (width.max(0.0) * scale).ceil() as usize;
            let peaks = if has_parts {
                // What is not selected steps back while a part is.
                let colours: Vec<Hsla> = spans
                    .iter()
                    .zip(&colours)
                    .map(|(span, colour)| {
                        let back = selected.is_some_and(|part| part != span.part);
                        if back { colour.opacity(0.5) } else { *colour }
                    })
                    .collect();
                cue_columns(
                    &spans,
                    &resolved,
                    &colours,
                    &overview,
                    &self.tiles,
                    level,
                    columns_per_sec,
                    first,
                    count,
                )
            } else {
                let colour: Hsla = rgb(color::FG_2).into();
                columns(&overview, &self.tiles, level, columns_per_sec, first, count)
                    .into_iter()
                    .map(|peak| (peak, Some(colour)))
                    .collect()
            };
            let file_lane = self.file_lane.then(|| file_columns(&overview, &times.parts, count));
            let ribbons: Vec<Ribbon> = spans
                .iter()
                .zip(&colours)
                .filter(|_| self.file_lane)
                .filter_map(|(span, colour)| {
                    let from = span.from?;
                    let mut colour = *colour;
                    colour.a *= if selected == Some(span.part) { 0.45 } else { 0.22 };
                    Some(Ribbon {
                        file: (lanes.file_x(from), lanes.file_x(from + span.len)),
                        cue: (x(span.at), x(span.end())),
                        colour,
                    })
                })
                .collect();
            let lines = self.level_lines(&lanes);
            let fades = fade_segments(&times, end, shown.floor_db);
            let press = self.press.is_some();
            let cursor = match &self.press {
                Some(Press::Level { .. }) => Some(CursorStyle::ResizeUpDown),
                Some(Press::Section { from: None, .. }) => Some(CursorStyle::ResizeLeftRight),
                _ => self.dragged().map(|_| CursorStyle::ResizeLeftRight),
            };
            let entity = cx.entity();
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    if let Some(file_lane) = &file_lane {
                        paint_columns(file_lane, 0.0, FILE_LANE, bounds, window);
                        paint_ribbons(&ribbons, ruler_top, bounds, window);
                    }
                    paint_columns(&peaks, wave_top, wave_height, bounds, window);
                    paint_lines(&lines, bounds, window);
                    paint_fades(&fades, pps, left, wave_top, wave_height, bounds, window);
                    if press {
                        if let Some(cursor) = cursor {
                            window.set_window_cursor_style(cursor);
                        }
                        // The press follows the pointer anywhere in the window.
                        let moving = entity.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                moving.update(cx, |this, cx| this.pointer_moved(e, window, cx));
                            }
                        });
                        let releasing = entity.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                releasing.update(cx, |this, cx| this.release(window, cx));
                            }
                        });
                    }
                },
            )
            .absolute()
            .inset_0()
        };

        let ruler = {
            let (step, ticks) = ruler_ticks(pps, left, left + f64::from(width));
            div()
                .absolute()
                .top(px(ruler_top))
                .left_0()
                .right_0()
                .h(px(RULER))
                .border_b_1()
                .border_color(rgb(color::LINE))
                .bg(rgb(color::PANEL))
                .cursor_pointer()
                .children(ticks.into_iter().map(|time| {
                    div()
                        .absolute()
                        .top_0()
                        .h(px(RULER - 1.0))
                        .left(at(time))
                        .border_l_1()
                        .border_color(rgb(color::LINE_STRONG))
                        .pl(space(1.0))
                        .font_family(font::MONO)
                        .text_size(px(11.0))
                        .line_height(px(RULER - 1.0))
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .whitespace_nowrap()
                        .child(ruler_label(time, step))
                }))
        };

        let over_wave = || div().absolute().top(px(wave_top)).h(px(wave_height));
        // From `top` down to the lanes of the vamps and marks, or through them.
        let line = |secs: f64, top: f32, bottom: f32, width: f32, colour: Hsla| {
            div()
                .absolute()
                .top(px(top))
                .h(px((bottom - top).max(0.0)))
                .left(at(secs))
                .ml(px(-width / 2.0))
                .w(px(width))
                .bg(colour)
        };
        let vamps = times.vamps.iter().enumerate().map(|(i, vamp)| {
            let on = self.selection == Selection::Vamp(i);
            over_wave()
                .left(at(vamp.start))
                .w(px((x(vamp.end) - x(vamp.start)).max(0.0)))
                .border_x_1()
                .border_color(rgb(color::VAMP))
                .bg(alpha(color::VAMP, if on { 0.3 } else { 0.14 }))
        });
        // Outside start–end is dimmed.
        let dim: Hsla = black().opacity(0.55);
        let before = over_wave().left_0().w(px(x(times.start).max(0.0))).bg(dim);
        let after = over_wave().left(at(end)).right_0().bg(dim);
        let edges = [(times.start, color::GO), (end, color::STOP_SOFT)]
            .map(|(secs, colour)| line(secs, wave_top, wave_bottom, 2.0, rgb(colour).into()));
        let marks = times
            .marks
            .iter()
            .map(|&mark| line(mark, wave_top, wave_bottom + LANE + 6.0, 1.0, alpha(color::PRIMARY, 0.6)));
        let bottom = wave_bottom + self.lanes_below();
        let cursor = self.cursor.map(|secs| line(secs, ruler_top, bottom, 1.0, rgb(color::FG).into()));
        let playhead = shown.playhead.map(|secs| line(secs, ruler_top, bottom, 2.0, rgb(color::GO).into()));
        let separators = [self.parts_top(), wave_top, wave_bottom, wave_bottom + LANE, bottom]
            .map(|top| div().absolute().left_0().right_0().top(px(top)).h(px(1.0)).bg(rgb(color::ROW_LINE)));

        let file = self.file_lane.then(|| self.file_marks(&lanes, &sound, &shown));
        let parts = has_parts.then(|| self.parts_layer(&lanes, cx));
        let mut blocks = self.cue_lane(&lanes, window, cx);
        if has_parts {
            blocks.extend(self.parts_lane(&lanes, window, cx));
        }
        if shown.marks {
            blocks.extend(self.vamps_lane(&lanes, window, cx));
            blocks.extend(self.marks_lane(&lanes, window, cx));
        }
        let section = self.section(&lanes, &shown, cx);

        let scrollbar = (self.scroll_range() > 0.0).then(|| {
            let range = self.scroll_range();
            let focused = focus_visible(&self.scrollbar, window, cx);
            let thumb = div()
                .id("timeline-thumb")
                .absolute()
                .top(px(2.0))
                .bottom(px(2.0))
                .left(px(1.0 + self.thumb_left()))
                .w(px(self.thumb_width()))
                .rounded_full()
                .bg(alpha(color::DIM, if focused { 0.9 } else { 0.4 }))
                .hover(|this| this.bg(alpha(color::DIM, 0.7)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.grab_thumb(e, true, cx);
                    }),
                );
            div()
                .id("timeline-scrollbar")
                .track_focus(&self.scrollbar)
                .role(Role::ScrollBar)
                .aria_label(SharedString::from(t!("wave.scroll")))
                .aria_orientation(gpui_kit::Orientation::Horizontal)
                .aria_min_numeric_value(0.0)
                .aria_max_numeric_value(f64::from(range.ceil()))
                .aria_numeric_value(f64::from(self.scroll_left.round()))
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(SCROLLBAR))
                .touch_drag()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        window.focus(&this.scrollbar, cx);
                        this.grab_thumb(e, false, cx);
                    }),
                )
                .on_key_down(cx.listener(Self::scrollbar_key))
                .child(thumb)
                .test_support()
        });

        let area = area
            .on_scroll(cx.listener(Self::wheel))
            .on_pinch(cx.listener(Self::pinch))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| this.press_area(e, cx)),
            )
            .child(picture)
            .children(separators)
            .child(ruler)
            .child(over_wave().left_0().right_0().cursor_text())
            .children(vamps)
            .child(before)
            .child(after)
            .children(edges)
            .children(marks)
            .children(file.into_iter().flatten())
            .children(parts.into_iter().flatten())
            .children(blocks)
            .children(cursor)
            .children(playhead)
            .children(section)
            .children(scrollbar)
            .into_any_element();
        frame(area)
    }
}

/// One column per device pixel in its colour (none: not drawn), mirrored around the middle of the stretch `height` px
/// high from `top` down.
fn paint_columns(
    peaks: &[(f32, Option<Hsla>)],
    top: f32,
    height: f32,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    if height <= 0.0 {
        return;
    }
    let middle = bounds.origin.y + px(top + height / 2.0);
    let reach = (height / 2.0 - 4.0).max(1.0);
    // From a whole device pixel on, so every column is exactly one wide.
    let left = window.pixel_snap(bounds.origin.x);
    let width = 1.0 / window.scale_factor();
    for (column, &(peak, colour)) in peaks.iter().enumerate() {
        let Some(colour) = colour else { continue };
        let half = (peak * reach).max(0.5);
        let origin = point(left + px(column as f32 * width), middle - px(half));
        window.paint_quad(fill(Bounds::new(origin, size(px(width), px(half * 2.0))), colour));
    }
}

/// The level lines, in the colour of levels.
fn paint_lines(lines: &[LevelLine], bounds: Bounds<Pixels>, window: &mut Window) {
    for line in lines {
        let Some(&(x0, y0)) = line.points.first() else { continue };
        let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
        let mut path = PathBuilder::stroke(px(line.width));
        path.move_to(at(x0, y0));
        for &(x, y) in &line.points[1..] {
            path.line_to(at(x, y));
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, alpha(color::FADE_SOFT, line.opacity));
        }
    }
}

/// Each pass's ribbon from its place on the file lane down to its place in the cue, at `lane_top`.
fn paint_ribbons(ribbons: &[Ribbon], lane_top: f32, bounds: Bounds<Pixels>, window: &mut Window) {
    let (y0, y1) = (bounds.origin.y + px(FILE_LANE), bounds.origin.y + px(lane_top));
    let middle = (y0 + y1) / 2.0;
    let x = |at: f32| bounds.origin.x + px(at);
    for ribbon in ribbons {
        let (file_from, file_to) = (x(ribbon.file.0), x(ribbon.file.1));
        let (cue_from, cue_to) = (x(ribbon.cue.0), x(ribbon.cue.1));
        let mut path = PathBuilder::fill();
        path.move_to(point(file_from, y0));
        path.cubic_bezier_to(point(cue_from, y1), point(file_from, middle), point(cue_from, middle));
        path.line_to(point(cue_to, y1));
        path.cubic_bezier_to(point(file_to, y0), point(cue_to, middle), point(file_to, middle));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, ribbon.colour);
        }
    }
}

/// What a fade takes away is shaded, its curve drawn over it, in the stretch `height` px high from `top` down.
fn paint_fades(
    fades: &[FadeSegment],
    pps: f64,
    left: f64,
    top: f32,
    height: f32,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    if height <= 0.0 || pps <= 0.0 {
        return;
    }
    let x = |secs: f64| bounds.origin.x + px((secs * pps - left) as f32);
    let y = |gain: f64| bounds.origin.y + px(top + (1.0 - gain as f32) * height);
    let top = bounds.origin.y + px(top);
    for fade in fades {
        let steps = (((fade.to - fade.from) * pps / 4.0).ceil() as usize).clamp(8, 400);
        let curve: Vec<_> = (0..=steps)
            .map(|i| {
                let pos = i as f64 / steps as f64;
                point(x(fade.from + pos * (fade.to - fade.from)), y(fade.gain(pos)))
            })
            .collect();
        paint_fade(&curve, top, window);
    }
}

/// A fade's `curve`, the stretch between it and `top` shaded.
pub fn paint_fade(curve: &[Point<Pixels>], top: Pixels, window: &mut Window) {
    let (Some(first), Some(last)) = (curve.first(), curve.last()) else {
        return;
    };
    let mut area = PathBuilder::fill();
    area.move_to(point(first.x, top));
    for &at in curve {
        area.line_to(at);
    }
    area.line_to(point(last.x, top));
    area.close();
    if let Ok(path) = area.build() {
        window.paint_path(path, black().opacity(0.45));
    }
    let mut line = PathBuilder::stroke(px(1.5));
    line.move_to(*first);
    for &at in &curve[1..] {
        line.line_to(at);
    }
    if let Ok(path) = line.build() {
        window.paint_path(path, rgb(color::FADE));
    }
}

/// A mark's handle: a square `side` px wide in `primary`, turned 45°, in the middle of its box.
pub fn paint_diamond(bounds: Bounds<Pixels>, side: f32, window: &mut Window) {
    paint_diamond_in(bounds, side, color::PRIMARY, window);
}

/// [`paint_diamond`] in `colour`.
fn paint_diamond_in(bounds: Bounds<Pixels>, side: f32, colour: u32, window: &mut Window) {
    let middle = bounds.center();
    let reach = px(side * std::f32::consts::FRAC_1_SQRT_2);
    let mut path = PathBuilder::fill();
    path.move_to(point(middle.x, middle.y - reach));
    path.line_to(point(middle.x + reach, middle.y));
    path.line_to(point(middle.x, middle.y + reach));
    path.line_to(point(middle.x - reach, middle.y));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, rgb(colour));
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// Scrolled by any fraction of a pixel, the columns only move: each keeps its height.
    #[test]
    fn scrolling_moves_the_columns_without_changing_them() {
        // Uneven peaks, between one and two of them a column.
        let peaks = (0..8000u32).map(|i| (i * 7919 % 101) as f32 / 100.0).collect();
        let overview = Stretch { from: 0.0, to: 40.0, peaks };
        let tiles = Tiles::default();
        for scale in [1.0, 1.25, 1.5, 1.75] {
            let per_sec = 73.3 * f64::from(scale);
            let whole = columns(&overview, &tiles, None, per_sec, 0, 2000);
            for step in 0..200 {
                let first = first_column(step as f32 * 0.37, scale);
                let view = columns(&overview, &tiles, None, per_sec, first, 500);
                assert_eq!(view, whole[first as usize..][..500], "scale {scale}, step {step}");
            }
        }
    }

    /// The timeline with lanes as wide as its second field says.
    struct Host(gpui_kit::Entity<Timeline>, Pixels);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().w(self.1 + px(GUTTER + 2.0)).h(px(200.0)).child(self.0.clone())
        }
    }

    fn shown(locked: bool) -> Shown {
        Shown {
            media_dir: PathBuf::new(),
            file: "a.wav".into(),
            version: 0,
            file_duration: Some(100.0),
            times: Times {
                parts: Vec::new(),
                start: 0.0,
                end: None,
                vamps: Vec::new(),
                marks: Vec::new(),
                fade_in: 0.0,
                fade_out: 0.0,
                end_fade: false,
                curves: jq_show::FadeCurves::both(jq_show::FadeCurve::LINEAR),
            },
            locked,
            marks: true,
            audible: true,
            previewing: false,
            playhead: None,
            floor_db: -60.0,
        }
    }

    /// Laid out with another width, the timeline draws once more with it and keeps the time at its left edge.
    #[gpui_kit::test]
    fn a_resize_keeps_the_time_at_the_left_edge(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| Host(cx.new(Timeline::new), px(400.0)));
        let frame = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        };
        let state = |cx: &mut gpui_kit::TestAppContext| {
            window
                .read_with(cx, |host, cx| {
                    let timeline = host.0.read(cx);
                    (timeline.width, timeline.view_width(), timeline.scroll_left / timeline.content_width())
                })
                .unwrap()
        };
        frame(cx);
        window
            .update(cx, |host, _, cx| {
                host.0.update(cx, |timeline, cx| {
                    timeline.zoom = 4.0;
                    timeline.set_scroll(timeline.scroll_range(), cx);
                });
            })
            .unwrap();
        frame(cx);
        assert_eq!(state(cx).2, 0.75);
        for width in [200.0, 600.0] {
            window.update(cx, |host, _, _| host.1 = px(width)).unwrap();
            frame(cx);
            cx.update_window(window.into(), |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
            let (drawn, laid_out, left) = state(cx);
            assert_eq!(drawn, laid_out, "drawn again with the new width");
            assert!((left - 0.75).abs() < 1e-3, "{width}: {left}");
        }
    }

    /// Zoomed in, the scrollbar shows, and its keys scroll.
    #[gpui_kit::test]
    fn the_scrollbar_shows_zoomed_in_and_takes_keys(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let (window, timeline) = with_parts(cx, &[]);
        let frame = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find("timeline-scrollbar").is_some()
            })
            .unwrap()
        };
        assert!(!frame(cx), "the whole cue is in view");
        timeline.update(cx, |timeline, cx| {
            timeline.zoom = 4.0;
            cx.notify();
        });
        assert!(frame(cx));
        window.update(cx, |_, window, cx| window.focus(&timeline.read(cx).scrollbar.clone(), cx)).unwrap();
        frame(cx);
        cx.update_window(window.into(), |_, window, cx| window.press("right", cx)).unwrap();
        assert_eq!(timeline.read_with(cx, |timeline, _| timeline.scroll_left), 40.0);
    }

    /// The first part's start and the last part's end, which lie on the cue's ends, drag outward too: as far as the
    /// file goes.
    #[gpui_kit::test]
    fn the_outer_edges_drag_outward(cx: &mut gpui_kit::TestAppContext) {
        let (window, timeline) = with_two_parts(cx);
        let mut drag = |part: usize, edge: Edge, x: f32| {
            cx.update_window(window.into(), |_, window, cx| {
                timeline.update(cx, |timeline, cx| {
                    timeline.grab_edge(part, edge, cx);
                    move_to(timeline, x, window, cx);
                    timeline.dragged().unwrap().parts[part].range(100.0).unwrap()
                })
            })
            .unwrap()
        };
        assert_eq!(drag(1, Edge::End, 2000.0), (50.0, 100.0));
        assert_eq!(drag(0, Edge::Start, -2000.0), (0.0, 40.0));
    }

    /// A timeline 400 px wide with parts 10–40 s and 50–90 s of a 100 s file, drawn once.
    fn with_two_parts(
        cx: &mut gpui_kit::TestAppContext,
    ) -> (gpui_kit::WindowHandle<Host>, gpui_kit::Entity<Timeline>) {
        with_parts(cx, &[(10.0, 40.0), (50.0, 90.0)])
    }

    /// A timeline 400 px wide with parts (from, to) of a 100 s file, drawn once.
    fn with_parts(
        cx: &mut gpui_kit::TestAppContext,
        parts: &[(f64, f64)],
    ) -> (gpui_kit::WindowHandle<Host>, gpui_kit::Entity<Timeline>) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| Host(cx.new(Timeline::new), px(400.0)));
        let timeline = window.read_with(cx, |host, _| host.0.clone()).unwrap();
        let mut with_parts = shown(false);
        with_parts.times.parts = parts.iter().map(|&(from, to)| jq_show::Part::file(from, to)).collect();
        timeline.update(cx, |timeline, cx| {
            timeline.show(with_parts, cx);
            let peaks = Stretch { from: 0.0, to: 100.0, peaks: vec![0.5; 8000] };
            let file = timeline.shown.clone().unwrap().file;
            Peaks::put(Path::new(""), &file, 0, timeline.buckets, Load::Ready(Arc::new(peaks)), cx);
        });
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        (window, timeline)
    }

    /// Moves the pressed pointer to `x` (in the view), without snapping.
    fn move_to(timeline: &mut Timeline, x: f32, window: &mut Window, cx: &mut Context<Timeline>) {
        let e = MouseMoveEvent {
            position: point(timeline.view.get().origin.x + px(x), px(100.0)),
            pressed_button: Some(MouseButton::Left),
            modifiers: gpui_kit::Modifiers { alt: true, ..gpui_kit::Modifiers::default() },
        };
        timeline.pointer_moved(&e, window, cx);
    }

    /// Where the dragged edge is in the view.
    fn trim_edge_x(timeline: &Timeline) -> f32 {
        let Some(Press::Trim(trim)) = &timeline.press else { panic!("no edge dragged") };
        trim.edge_x(100.0).unwrap()
    }

    /// Held past a side of the view, a part's edge scrolls the view and goes along, under the pointer; let go, the
    /// view that had the whole cue has it again.
    #[gpui_kit::test]
    fn a_dragged_edge_scrolls_the_view(cx: &mut gpui_kit::TestAppContext) {
        let (window, timeline) = with_two_parts(cx);
        let t0 = Instant::now();
        let step = std::time::Duration::from_millis(50);
        cx.update_window(window.into(), |_, window, cx| {
            timeline.update(cx, |timeline, cx| {
                // The last part's end, past the right side.
                timeline.grab_edge(1, Edge::End, cx);
                move_to(timeline, 410.0, window, cx);
                let end = |timeline: &Timeline| timeline.dragged().unwrap().parts[1].range(100.0).unwrap().1;
                let before = end(timeline);
                for i in 0..3 {
                    timeline.scroll_drag(t0 + step * i, cx);
                }
                assert!(end(timeline) > before + 5.0, "{before} → {}", end(timeline));
                assert!(
                    (trim_edge_x(timeline) - 410.0).abs() < 0.5,
                    "under the pointer: {}",
                    trim_edge_x(timeline)
                );
                timeline.release(window, cx);
                assert_eq!(timeline.zoom, 1.0);
                assert_eq!(timeline.scroll_left, 0.0);

                // The first part's start, past the left side.
                timeline.grab_edge(0, Edge::Start, cx);
                move_to(timeline, -10.0, window, cx);
                let start =
                    |timeline: &Timeline| timeline.dragged().unwrap().parts[0].range(100.0).unwrap().0;
                let before = start(timeline);
                for i in 0..2 {
                    timeline.scroll_drag(t0 + step * i, cx);
                }
                assert!(start(timeline) < before - 3.0, "{before} → {}", start(timeline));
                assert!(
                    (trim_edge_x(timeline) + 10.0).abs() < 0.5,
                    "under the pointer: {}",
                    trim_edge_x(timeline)
                );

                // Back inside the view, it stops.
                move_to(timeline, 200.0, window, cx);
                let scroll = timeline.scroll_left;
                timeline.scroll_drag(t0 + step * 4, cx);
                timeline.scroll_drag(t0 + step * 5, cx);
                assert_eq!(timeline.scroll_left, scroll);
            });
        })
        .unwrap();
    }

    /// Far past the side the view goes on scrolling; once the edge ends at the file, it stops with the edge at the
    /// side, not past it.
    #[gpui_kit::test]
    fn the_scrolling_ends_with_the_file(cx: &mut gpui_kit::TestAppContext) {
        let (window, timeline) = with_parts(cx, &[(10.0, 40.0), (50.0, 60.0)]);
        let t0 = Instant::now();
        let step = std::time::Duration::from_millis(50);
        cx.update_window(window.into(), |_, window, cx| {
            timeline.update(cx, |timeline, cx| {
                // Zoomed in, so the view keeps its place when let go.
                timeline.set_zoom(2.0, None, cx);
                timeline.grab_edge(1, Edge::End, cx);
                move_to(timeline, 600.0, window, cx);
                let end = |timeline: &Timeline| timeline.dragged().unwrap().parts[1].range(100.0).unwrap().1;
                let before = end(timeline);
                assert!(timeline.scroll_drag(t0, cx));
                assert!(timeline.scroll_drag(t0 + step, cx));
                assert!(end(timeline) > before, "goes on far past the side");
                let mut i = 2;
                while timeline.scroll_drag(t0 + step * i, cx) {
                    i += 1;
                    assert!(i < 100, "never stops");
                }
                assert_eq!(end(timeline), 100.0);
                let width = timeline.view_width();
                assert!(
                    (trim_edge_x(timeline) - width).abs() < 0.5,
                    "at the side: {}",
                    trim_edge_x(timeline)
                );
                assert!((timeline.scroll_left - timeline.scroll_range()).abs() < 0.5, "no gap");
                // Let go, the view stays where it is.
                let scroll = timeline.scroll_left;
                timeline.release(window, cx);
                assert!((timeline.scroll_left - scroll).abs() < 0.5);
            });
        })
        .unwrap();
    }

    /// Zoomed in, a handle held past a side scrolls the view and follows the pointer, up to the end of the time line;
    /// one that cannot follow (the start, held at the end) stops it.
    #[gpui_kit::test]
    fn a_dragged_handle_scrolls_the_view(cx: &mut gpui_kit::TestAppContext) {
        let (window, timeline) = with_parts(cx, &[]);
        let t0 = Instant::now();
        let step = std::time::Duration::from_millis(50);
        cx.update_window(window.into(), |_, window, cx| {
            timeline.update(cx, |timeline, cx| {
                timeline.set_zoom(4.0, None, cx);
                timeline.set_scroll(0.0, cx);
                let mut times = timeline.shown.as_ref().unwrap().times.clone();
                times.end = Some(10.0);
                timeline.shown.as_mut().unwrap().times = times;
                timeline.grab(Handle::End, cx);
                move_to(timeline, 450.0, window, cx);
                let end = |timeline: &Timeline| timeline.dragged().unwrap().end.unwrap_or(100.0);
                let before = end(timeline);
                assert!(timeline.scroll_drag(t0, cx));
                assert!(timeline.scroll_drag(t0 + step, cx));
                assert!(timeline.scroll_left > 0.0);
                assert!(end(timeline) > before, "{before} → {}", end(timeline));
                let mut i = 2;
                while timeline.scroll_drag(t0 + step * i, cx) {
                    i += 1;
                    assert!(i < 200, "never stops");
                }
                assert_eq!(timeline.scroll_left, timeline.scroll_range());
                assert_eq!(end(timeline), 100.0);
                timeline.release(window, cx);

                // The start cannot pass the end: held past the right side, it stops the view.
                let mut times = timeline.shown.as_ref().unwrap().times.clone();
                times.end = Some(30.0);
                timeline.shown.as_mut().unwrap().times = times;
                timeline.set_scroll(0.0, cx);
                timeline.grab(Handle::Start, cx);
                move_to(timeline, 450.0, window, cx);
                let mut i = 0;
                while timeline.scroll_drag(t0 + step * i, cx) {
                    i += 1;
                    assert!(i < 200, "never stops");
                }
                let start = timeline.dragged().unwrap().start;
                assert!(start < 30.0 && start > 29.0, "{start}");
                assert!(timeline.scroll_left < timeline.scroll_range());
            });
        })
        .unwrap();
    }

    /// Zoomed in, a trimmed part leaves the view at its scale.
    #[gpui_kit::test]
    fn a_trim_keeps_the_scale(cx: &mut gpui_kit::TestAppContext) {
        let (window, timeline) = with_two_parts(cx);
        cx.update_window(window.into(), |_, window, cx| {
            timeline.update(cx, |timeline, cx| {
                timeline.set_zoom(2.0, None, cx);
                let pps = timeline.px_per_sec(cx);
                timeline.grab_edge(0, Edge::End, cx);
                move_to(timeline, 100.0, window, cx);
                timeline.release(window, cx);
                assert!(timeline.zoom > 1.0 && timeline.zoom < 2.0, "{}", timeline.zoom);
                assert!((timeline.px_per_sec(cx) - pps).abs() < 1e-6);
            });
        })
        .unwrap();
    }

    /// Locked or given another file in the middle of a drag, the handle is let go and nothing is sent.
    #[gpui_kit::test]
    fn a_lock_ends_a_handles_drag(cx: &mut gpui_kit::TestAppContext) {
        crate::theme::init_test(cx);
        let timeline = cx.new(Timeline::new);
        for next in [shown(true), Shown { file: "b.wav".into(), ..shown(false) }] {
            timeline.update(cx, |timeline, cx| {
                timeline.show(shown(false), cx);
                timeline.grab(Handle::Start, cx);
                timeline.show(shown(false), cx);
                assert!(timeline.dragged().is_some(), "the drag goes on");
                timeline.show(next, cx);
                assert!(timeline.dragged().is_none());
            });
        }
    }

    /// Presses the waveform at `from` (view x).
    fn press_wave(timeline: &mut Timeline, from: f32, clicks: usize, cx: &mut Context<Timeline>) {
        let origin = timeline.view.get().origin;
        let y = timeline.wave_top() + timeline.wave_height() / 2.0;
        let e = MouseDownEvent {
            position: origin + point(px(from), px(y)),
            click_count: clicks,
            ..MouseDownEvent::default()
        };
        timeline.press_area(&e, cx);
    }

    /// A click on the waveform sets the cursor; a drag selects a section, whose edges snap unless Alt is held; the
    /// ruler moves the cursor and leaves the section.
    #[gpui_kit::test]
    fn a_drag_across_the_waveform_selects_a_section(cx: &mut gpui_kit::TestAppContext) {
        let (window, timeline) = with_parts(cx, &[]);
        cx.update_window(window.into(), |_, window, cx| {
            timeline.update(cx, |timeline, cx| {
                // 4 px a second.
                timeline.shown.as_mut().unwrap().times.marks = vec![20.0];
                press_wave(timeline, 200.0, 1, cx);
                timeline.release(window, cx);
                assert_eq!((timeline.cursor(), timeline.selection()), (Some(50.0), Selection::Cursor));

                press_wave(timeline, 200.0, 1, cx);
                move_to(timeline, 202.0, window, cx);
                assert_eq!(timeline.selection(), Selection::Cursor, "not yet a drag");
                move_to(timeline, 84.0, window, cx);
                assert_eq!(timeline.selection(), Selection::Section { from: 21.0, to: 50.0 }, "Alt: freely");
                let e = MouseMoveEvent {
                    position: point(timeline.view.get().origin.x + px(84.0), px(100.0)),
                    pressed_button: Some(MouseButton::Left),
                    modifiers: gpui_kit::Modifiers::default(),
                };
                timeline.pointer_moved(&e, window, cx);
                assert_eq!(timeline.selection(), Selection::Section { from: 20.0, to: 50.0 }, "to the mark");
                timeline.release(window, cx);
                assert_eq!(timeline.cursor(), Some(50.0), "the cursor stays");

                // An edge over the other one.
                timeline.grab_section(Edge::Start, cx);
                move_to(timeline, 240.0, window, cx);
                timeline.release(window, cx);
                assert_eq!(timeline.selection(), Selection::Section { from: 50.0, to: 60.0 });

                let origin = timeline.view.get().origin;
                let on_ruler = MouseDownEvent {
                    position: origin + point(px(40.0), px(10.0)),
                    click_count: 1,
                    ..MouseDownEvent::default()
                };
                timeline.press_area(&on_ruler, cx);
                timeline.release(window, cx);
                assert_eq!(timeline.cursor(), Some(10.0));
                assert_eq!(timeline.selection(), Selection::Section { from: 50.0, to: 60.0 });

                timeline.zoom_to_selection(cx);
                assert!((timeline.zoom() - 100.0 / 13.0).abs() < 1e-6, "{}", timeline.zoom());
                assert!((timeline.scroll_left / timeline.content_width() - 0.485).abs() < 1e-3);
            });
        })
        .unwrap();
    }

    /// A double-click sets a mark and selects it; another one there removes it.
    #[gpui_kit::test]
    fn a_double_click_sets_a_mark_and_selects_it(cx: &mut gpui_kit::TestAppContext) {
        let (window, timeline) = with_parts(cx, &[]);
        cx.update_window(window.into(), |_, _, cx| {
            timeline.update(cx, |timeline, cx| {
                timeline.shown.as_mut().unwrap().times.marks = vec![80.0];
                press_wave(timeline, 200.0, 2, cx);
                assert_eq!(timeline.shown.as_ref().unwrap().times.marks, [50.0, 80.0]);
                assert_eq!(timeline.selection(), Selection::Mark(0));
                press_wave(timeline, 201.0, 2, cx);
                assert_eq!(timeline.shown.as_ref().unwrap().times.marks, [80.0]);
                assert_eq!(timeline.selection(), Selection::Cursor);
            });
        })
        .unwrap();
    }

    /// A vamp dragged past another stays selected; its edge snaps to a mark.
    #[gpui_kit::test]
    fn a_dragged_vamp_stays_selected(cx: &mut gpui_kit::TestAppContext) {
        let (window, timeline) = with_parts(cx, &[]);
        cx.update_window(window.into(), |_, window, cx| {
            timeline.update(cx, |timeline, cx| {
                let vamp = |start: f64, end: f64| jq_show::Vamp { start, end };
                let times = &mut timeline.shown.as_mut().unwrap().times;
                times.vamps = vec![vamp(20.0, 30.0), vamp(40.0, 50.0)];
                times.marks = vec![10.0];
                timeline.grab(Handle::VampStart(1), cx);
                assert_eq!(timeline.selection(), Selection::Vamp(1));
                let e = MouseMoveEvent {
                    position: point(timeline.view.get().origin.x + px(43.0), px(100.0)),
                    pressed_button: Some(MouseButton::Left),
                    modifiers: gpui_kit::Modifiers::default(),
                };
                timeline.pointer_moved(&e, window, cx);
                timeline.release(window, cx);
                let vamps = &timeline.shown.as_ref().unwrap().times.vamps;
                assert_eq!(*vamps, [vamp(10.0, 50.0), vamp(20.0, 30.0)]);
                assert_eq!(timeline.selection(), Selection::Vamp(0));
            });
        })
        .unwrap();
    }

    /// The level line runs through the whole cue once one part has a level or one is selected; the selected part's
    /// reaches over the level fades at its sides, not over a jump.
    #[gpui_kit::test]
    fn the_level_line_shows_the_level_fades(cx: &mut gpui_kit::TestAppContext) {
        let (_, timeline) = with_parts(cx, &[(0.0, 40.0), (40.0, 60.0), (80.0, 100.0)]);
        timeline.update(cx, |timeline, cx| {
            let lines = |timeline: &Timeline| {
                let times = timeline.shown.as_ref().unwrap().times.clone();
                let resolved = part_edit::sound_of(&times).resolve(100.0);
                let spans = passes(&times.parts, 100.0);
                let lanes = Lanes {
                    times: &times,
                    spans: &spans,
                    resolved: &resolved,
                    file_duration: 100.0,
                    end: 80.0,
                    locked: false,
                    pps: 5.0,
                    content: 400.0,
                    left: 0.0,
                    width: 400.0,
                };
                timeline.level_lines(&lanes)
            };
            assert!(lines(timeline).is_empty(), "all at 0 dB");
            timeline.select(Selection::Part(1), cx);
            assert_eq!(lines(timeline).len(), 4);
            let part = &mut timeline.shown.as_mut().unwrap().times.parts[1];
            *part = part.gain(-12.0).fade(Some(4.0), Some(4.0));
            let all = lines(timeline);
            let own = &all[3];
            assert_eq!((own.width, own.opacity), (2.5, 1.0));
            assert_eq!(own.points[0].0, 180.0, "from the beginning of the fade");
            assert!((own.points.last().unwrap().0 - 300.0).abs() < 0.1, "to the jump");
            timeline.select(Selection::Cursor, cx);
            assert_eq!(lines(timeline).len(), 3, "still there without a selection");
        });
    }
}
