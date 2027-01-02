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
//! A cue played backwards as a whole stays the way round it is set, and is heard from right to left. Inside the timeline
//! everything counts along what is heard all the same (the scroll offset from where the cue begins, the pointer as
//! mirrored by [`Timeline::along`]); only [`Lanes::x`] and what is placed by it turn it round.
//!
//! Whatever is dragged along the time line (a handle, a part's edge or block, a section, the cursor) scrolls the view
//! while the pointer is held near a side of it or past it, and goes along.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, CursorStyle, DispatchPhase, EventEmitter, FocusHandle, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Role, SharedString, Subscription, TestSupportExt,
    Window, canvas, div, px, rgb,
};
use jq_show::{SoundCue, round_ms};

use super::parts as part_edit;
use super::peaks::{Load, Peaks, Tiles};
use super::selection::Selection;
use super::{Stretch, Times, computing, fade_segments, outside, ruler_label, ruler_ticks, unreadable};
use crate::i18n::t;
use crate::theme::{alpha, color, font, radius, space};
use crate::timecode::Scale;
use crate::triggers::TriggerLooks;
use crate::widgets::{Glider, focus_visible};

mod drag;
mod lanes;
mod paint;

use drag::{Held, Press};
use lanes::Lanes;
pub(super) use paint::cue_columns;
use paint::{
    Ribbon, columns, file_columns, file_ranges, first_column, paint_columns, paint_fades, paint_lines,
    paint_ribbons,
};
pub use paint::{paint_diamond, paint_fade, paint_triangle};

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
/// Height of the scrollbar along the bottom (px).
const SCROLLBAR: f32 = 12.0;
/// The waveform's least height.
const WAVE_MIN: f32 = 80.0;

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
    /// It can have vamps and marks to jump to (a sound cue, not a playlist item, whose marks are all triggers): a
    /// double-click sets or removes one.
    pub jumps: bool,
    /// How the triggers among the marks look.
    pub triggers: TriggerLooks,
    /// The preview output is set, so it can be heard; and its preview runs.
    pub audible: bool,
    pub previewing: bool,
    /// Where the preview plays; `None` while it does not.
    pub playhead: Option<f64>,
    /// The show's minimum level, where fades in dB start.
    pub floor_db: f64,
    /// The addresses of a cue that sends timecode: the ruler can have them in place of the time.
    pub timecode: Option<Scale>,
}

pub struct Timeline {
    shown: Option<Shown>,
    /// The overview's resolution, fixed per file and version (its length arriving later must not read it again).
    buckets: usize,
    tiles: Tiles,
    zoom: f64,
    /// Content pixels scrolled out before the view: to the left, in a cue played backwards to the right.
    scroll_left: f32,
    glider: Glider,
    /// Direction of the last scroll (1 = later), so more detail is fetched ahead than behind.
    heading: i8,
    cursor: Option<f64>,
    selection: Selection,
    /// The source file's lane is shown.
    file_lane: bool,
    /// The ruler has the addresses of the cue's timecode, if it sends some.
    addresses: bool,
    press: Option<Press>,
    /// How far past the pressed handle's position the pointer is (px), so it does not jump there.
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
            addresses: false,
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

    /// Whether the ruler has addresses in place of the time; `None`: the cue sends no timecode.
    pub fn addresses(&self) -> Option<bool> {
        self.shown.as_ref()?.timecode.map(|_| self.addresses)
    }

    pub fn show_addresses(&mut self, on: bool, cx: &mut Context<Self>) {
        self.addresses = on;
        cx.notify();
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

    /// The cue plays backwards as a whole, so its time runs from right to left.
    fn backwards(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.times.reversed)
    }

    /// Window x `x` along the way the cue's time runs: in a cue played backwards mirrored in the view (and by the same
    /// again the window x).
    fn along(&self, x: Pixels) -> Pixels {
        if !self.backwards() {
            return x;
        }
        let view = self.view.get();
        view.left() + view.right() - x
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

    /// Whether it can have vamps and marks to jump to.
    fn jumps(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.jumps)
    }

    /// Where the lane of the marks starts: under that of the vamps, which a playlist item does not have.
    fn marks_top(&self) -> f32 {
        self.wave_top() + self.wave_height() + if self.jumps() { LANE } else { 0.0 }
    }

    /// Height of the lanes of the vamps and marks, and of all below the waveform.
    fn lanes_below(&self) -> f32 {
        if self.jumps() { LANE + MARKS } else { MARKS }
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

    /// Whether something of the times is dragged, also a part's block, of which there is no edited copy.
    pub fn is_dragging(&self) -> bool {
        self.dragged().is_some() || matches!(self.press, Some(Press::Move { .. }))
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

    /// Zooms around `anchor` (window x [`Timeline::along`]; default: the middle of the view).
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

    /// The seconds under window x `x` ([`Timeline::along`]), to the millisecond.
    fn time_at(&self, x: Pixels, cx: &App) -> f64 {
        let pps = self.px_per_sec(cx);
        if pps <= 0.0 {
            return 0.0;
        }
        let secs = f64::from(f32::from(x - self.view.get().origin.x) + self.scroll_left) / pps;
        round_ms(secs.clamp(0.0, self.duration(cx)))
    }

    /// The file's seconds under window x `x` ([`Timeline::along`]) on the file lane (the whole file across the view,
    /// always forwards).
    fn file_time_at(&self, x: Pixels, cx: &App) -> f64 {
        let x = self.along(x);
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
        let overview = match self.overview(cx) {
            Some(Load::Ready(peaks)) => peaks,
            Some(Load::Failed(detail)) => {
                return frame(area.child(unreadable(&detail)).into_any_element());
            }
            _ => {
                return frame(area.child(computing()).into_any_element());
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
        let sound = part_edit::sound_of(&times);
        let spans = sound.spans(file_duration);
        // Not just the file as it is.
        let arranged = !spans.is_empty();
        let overview_per_sec = overview.peaks.len() as f64 / file_duration.max(1e-9);
        let level =
            (pps > 0.0 && overview_per_sec < columns_per_sec).then(|| columns_per_sec.log2().ceil() as i32);
        if let Some(level) = level.filter(|_| width > 0.0 && pps > 0.0) {
            let (from, span) = (left / pps, f64::from(width) / pps);
            let ranges = if arranged { file_ranges(&spans, from, from + span) } else { vec![(from, span)] };
            self.load_tiles(level, &ranges, file_duration, cx);
        }
        let (ruler_top, wave_top, wave_height) = (self.ruler_top(), self.wave_top(), self.wave_height());
        let wave_bottom = wave_top + wave_height;
        let resolved = sound.resolve(file_duration);
        let lanes = Lanes {
            times: &times,
            spans: &spans,
            resolved: &resolved,
            file_duration,
            end: times.end_in(duration),
            locked: shown.locked,
            pps,
            content: f64::from(self.content_width()),
            left,
            width,
            backwards: self.backwards(),
        };
        let end = lanes.end;
        let x = |secs: f64| lanes.x(secs);
        let at = |secs: f64| px(lanes.x(secs));
        let selected = self.selected();
        let colours = part_edit::colours(&times, &spans, file_duration);

        let picture = {
            let count = (width.max(0.0) * scale).ceil() as usize;
            let mut peaks = if arranged {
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
            if lanes.backwards {
                peaks.reverse();
            }
            let file_lane = self.file_lane.then(|| file_columns(&overview, &times.parts, count));
            let ribbons: Vec<Ribbon> = spans
                .iter()
                .zip(&colours)
                .filter(|_| self.file_lane)
                .filter_map(|(span, colour)| {
                    let (from, to) = (span.file_at(0.0)?, span.file_at(span.len)?);
                    let mut colour = *colour;
                    colour.a *= if selected == Some(span.part) { 0.45 } else { 0.22 };
                    Some(Ribbon {
                        file: (lanes.file_x(from), lanes.file_x(to)),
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
            let backwards = lanes.backwards;
            let place = move |secs: f64| {
                let along = (secs * pps - left) as f32;
                if backwards { width - along } else { along }
            };
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    if let Some(file_lane) = &file_lane {
                        paint_columns(file_lane, 0.0, FILE_LANE, bounds, window);
                        paint_ribbons(&ribbons, ruler_top, bounds, window);
                    }
                    paint_columns(&peaks, wave_top, wave_height, bounds, window);
                    paint_lines(&lines, bounds, window);
                    paint_fades(&fades, pps, place, wave_top, wave_height, bounds, window);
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
            let right = left + f64::from(width);
            let labels = match shown.timecode.filter(|_| self.addresses) {
                // (From where the handle is that is being dragged.)
                Some(scale) => Scale { from: times.start, ..scale }.ticks(pps, left, right),
                None => {
                    let (step, ticks) = ruler_ticks(pps, left, right);
                    ticks.into_iter().map(|time| (time, ruler_label(time, step))).collect()
                }
            };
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
                .children(labels.into_iter().map(|(time, label)| {
                    div()
                        .absolute()
                        .top_0()
                        .h(px(RULER - 1.0))
                        // On the side its time goes on to.
                        .map(|this| {
                            if lanes.backwards {
                                this.right(px(lanes.along(time))).border_r_1().pr(space(1.0))
                            } else {
                                this.left(at(time)).border_l_1().pl(space(1.0))
                            }
                        })
                        .border_color(rgb(color::LINE_STRONG))
                        .font_family(font::MONO)
                        .text_size(px(11.0))
                        .line_height(px(RULER - 1.0))
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .whitespace_nowrap()
                        .child(label)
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
            let (left, width) = lanes.stretch(vamp.start, vamp.end);
            over_wave()
                .left(px(left))
                .w(px(width))
                .border_x_1()
                .border_color(rgb(color::VAMP))
                .bg(alpha(color::VAMP, if on { 0.3 } else { 0.14 }))
        });
        // Outside start–end is dimmed.
        let (from, to) = if lanes.backwards { (end, times.start) } else { (times.start, end) };
        let before = over_wave().left_0().w(px(x(from).max(0.0))).bg(outside());
        let after = over_wave().left(at(to)).right_0().bg(outside());
        let edges = [(times.start, color::GO), (end, color::STOP_SOFT)]
            .map(|(secs, colour)| line(secs, wave_top, wave_bottom, 2.0, rgb(colour).into()));
        let marks_top = self.marks_top();
        let marks = times.marks.iter().map(|mark| {
            let colour = mark.as_trigger().map_or(color::PRIMARY, |own| shown.triggers.get(own).colour);
            line(mark.at, wave_top, marks_top + 6.0, 1.0, alpha(colour, 0.6))
        });
        let bottom = wave_bottom + self.lanes_below();
        let cursor = self.cursor.map(|secs| line(secs, ruler_top, bottom, 1.0, rgb(color::FG).into()));
        let playhead = shown.playhead.map(|secs| line(secs, ruler_top, bottom, 2.0, rgb(color::GO).into()));
        let separators = [self.parts_top(), wave_top, wave_bottom, marks_top, bottom]
            .map(|top| div().absolute().left_0().right_0().top(px(top)).h(px(1.0)).bg(rgb(color::ROW_LINE)));

        let file = self.file_lane.then(|| self.file_marks(&lanes, &sound, &shown));
        let parts = self.has_parts().then(|| self.parts_layer(&lanes, cx));
        let mut blocks = self.cue_lane(&lanes, window, cx);
        if self.has_parts() {
            blocks.extend(self.parts_lane(&lanes, window, cx));
        }
        if shown.jumps {
            blocks.extend(self.vamps_lane(&lanes, window, cx));
            blocks.extend(self.marks_lane(&lanes, window, cx));
        }
        blocks.extend(self.triggers_in_lane(&lanes, &shown.triggers, window, cx));
        let section = self.section(&lanes, &shown, cx);

        let scrollbar = (self.scroll_range() > 0.0).then(|| {
            let range = self.scroll_range();
            let focused = focus_visible(&self.scrollbar, window, cx);
            let (mut thumb_left, mut scrolled) = (self.thumb_left(), self.scroll_left);
            if lanes.backwards {
                thumb_left = width - self.thumb_width() - thumb_left;
                scrolled = range - scrolled;
            }
            let thumb = div()
                .id("timeline-thumb")
                .absolute()
                .top(px(2.0))
                .bottom(px(2.0))
                .left(px(1.0 + thumb_left))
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
                .aria_numeric_value(f64::from(scrolled.round()))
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

#[cfg(test)]
mod tests;
