//! The waveform dialog's zoomable waveform: a time ruler, the waveform with start, end, fades, vamps and marks as
//! handles, the click cursor and the preview's position. Edits go out as [`TimelineEvent::Commit`]; while a handle is
//! dragged, [`Timeline::dragged`] is the dragged copy, which the dialog shows in its fields.
//!
//! The timeline keeps its own scroll offset and draws everything in the view's coordinates: the peaks one column per
//! device pixel (from detail [`Tiles`] where the overview is too coarse), the rest as placed boxes. A column always
//! covers the same stretch of the file and the picture moves by whole device pixels, so scrolling shifts it without
//! changing it (it would flicker otherwise). Its scrollbar is drawn by hand: a thumb shown under the pointer, dragged,
//! or moved with the keys while focused (and then shown too).

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, CursorStyle, DispatchPhase, ElementId, EventEmitter, FocusHandle, Hsla,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, PinchEvent, Pixels,
    Point, Role, ScrollDelta, ScrollEvent, SharedString, Subscription, TestSupportExt, Window, black, canvas,
    div, fill, point, px, rgb, size,
};

use super::peaks::{Load, Peaks, Tiles};
use super::{
    FadeSegment, Handle, Stretch, Times, drag_handle, fade_segments, level_of, ruler_label, ruler_ticks,
    settle_times, toggle_mark,
};
use crate::errors::detail_text;
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::input::round_ms;
use crate::theme::{StyleExt, alpha, color, font, radius, space, text};
use crate::widgets::{Glider, Tip, TipExt, WHEEL_GLIDE};

/// Height of the time ruler above the waveform.
const RULER: f32 = 20.0;
/// Closest zoom, in pixels per second.
const MAX_PX_PER_SEC: f64 = 2000.0;
/// Peaks asked for per second of audio; the backend has about 190 (one per 256 frames at 48 kHz).
const PEAKS_PER_SEC: f64 = 200.0;
/// How far a mouse wheel's notch moves, in px.
const NOTCH: f32 = 100.0;

/// What the dialog hears from its timeline.
#[derive(Clone, Debug, PartialEq)]
pub enum TimelineEvent {
    /// A handle was let go somewhere else, or a double-click set or removed a mark.
    Commit(Times),
    /// The cursor was placed (a click or a scrub ended).
    Scrub(f64),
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
    press: Option<Press>,
    hovered: bool,
    /// The box inside its border, as last laid out.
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
            press: None,
            hovered: false,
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
        }
        if let Some(playhead) = shown.playhead
            && !matches!(self.press, Some(Press::Handle(..)))
            && self.zoom > 1.0
        {
            let at = (playhead * self.px_per_sec(cx)) as f32;
            let width = self.view_width();
            if at < self.scroll_left || at > self.scroll_left + width - 24.0 {
                self.set_scroll(at - width * 0.1, cx);
            }
        }
        self.shown = Some(shown);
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
    pub fn duration(&self, cx: &App) -> f64 {
        self.peaks(cx).map_or(0.0, |peaks| peaks.to)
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

    /// The dragged copy while a handle moves.
    pub fn dragged(&self) -> Option<&Times> {
        match &self.press {
            Some(Press::Handle(_, times)) => Some(times),
            _ => None,
        }
    }

    fn view_width(&self) -> f32 {
        f32::from(self.view.get().size.width)
    }

    fn content_width(&self) -> f32 {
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

    /// The seconds under window x `x`, to the millisecond.
    fn time_at(&self, x: Pixels, cx: &App) -> f64 {
        let pps = self.px_per_sec(cx);
        if pps <= 0.0 {
            return 0.0;
        }
        let secs = f64::from(f32::from(x - self.view.get().origin.x) + self.scroll_left) / pps;
        round_ms(secs.clamp(0.0, self.duration(cx)))
    }

    fn press_area(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.duration(cx) <= 0.0 {
            return;
        }
        self.cursor = Some(self.time_at(e.position.x, cx));
        self.press = Some(Press::Scrub);
        if e.click_count == 2 {
            self.toggle_mark(e.position.x, cx);
        }
        cx.notify();
    }

    /// A mark under the pointer, or the one within 8 px of it removed.
    fn toggle_mark(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let pps = self.px_per_sec(cx);
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.locked && pps > 0.0) else {
            return;
        };
        let mut times = shown.times.clone();
        times.marks = toggle_mark(&times.marks, self.time_at(x, cx), 8.0 / pps);
        cx.emit(TimelineEvent::Commit(times));
    }

    fn grab(&mut self, handle: Handle, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.locked) else {
            return;
        };
        self.press = Some(Press::Handle(handle, shown.times.clone()));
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
        let at = self.time_at(e.position.x, cx);
        let duration = self.duration(cx);
        match self.press.as_mut() {
            Some(Press::Scrub) => self.cursor = Some(at),
            Some(Press::Handle(handle, times)) => drag_handle(times, *handle, at, duration),
            Some(Press::Thumb(from, left)) => {
                let (from, left) = (*from, *left);
                let travel = self.view_width() - self.thumb_width();
                if travel > 0.0 {
                    let moved = f32::from(e.position.x - from) / travel * self.scroll_range();
                    self.set_scroll(left + moved, cx);
                }
            }
            None => return,
        }
        cx.notify();
    }

    fn release(&mut self, _: &mut Window, cx: &mut Context<Self>) {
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
            Press::Handle(_, mut times) => {
                settle_times(&mut times, self.duration(cx), 0.0005);
                // A click on a handle moves nothing: no commit, no undo step.
                if self.shown.as_ref().is_some_and(|shown| shown.times != times) {
                    cx.emit(TimelineEvent::Commit(times));
                }
            }
            Press::Thumb(..) => {}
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

    /// Asks for the detail tiles the view needs at `level`; each arrives on its own and draws again.
    fn load_tiles(&mut self, level: i32, pps: f64, duration: f64, cx: &mut Context<Self>) {
        let span = f64::from(self.view_width()) / pps;
        let from = f64::from(self.scroll_left) / pps;
        let generation = self.tiles.generation();
        for key in self.tiles.wanted(level, from, span, self.heading, duration) {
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

impl Render for Timeline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_width();
        // A wheel's glide moves on each frame.
        let current = self.scroll_left;
        if let Some(left) = self.glider.frame(current, Instant::now()) {
            self.set_scroll(left, cx);
            if self.glider.active() {
                window.request_animation_frame();
            }
        }
        let area = div()
            .id("timeline")
            .relative()
            .flex_1()
            .min_h(space(48.0))
            .overflow_hidden()
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::LINE))
            .bg(rgb(color::CANVAS))
            .test_support()
            .child({
                let view = self.view.clone();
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
                .inset_0()
            });
        let Some(shown) = self.shown.clone() else {
            return area;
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
            Some(Load::Failed(detail)) => return area.child(message(detail_text(&detail), color::STOP_SOFT)),
            _ => return area.child(message(t!("wave.computing"), color::MUTED_FOREGROUND)),
        };
        let duration = overview.to;
        let pps = self.px_per_sec(cx);
        let width = self.view_width();
        let scale = window.scale_factor();
        let first = first_column(self.scroll_left, scale);
        // Where the content is drawn: scrolled by whole device pixels.
        let left = first as f64 / f64::from(scale);
        let columns_per_sec = pps * f64::from(scale);
        let level = (pps > 0.0 && (overview.peaks.len() as f32) < self.content_width() * scale)
            .then(|| columns_per_sec.log2().ceil() as i32);
        if let Some(level) = level.filter(|_| width > 0.0) {
            self.load_tiles(level, pps, duration, cx);
        }
        let times = self.dragged().cloned().unwrap_or_else(|| shown.times.clone());
        let end = times.end.unwrap_or(duration).min(duration);
        // Content x of a time (clamped to the content, as `px`), then in the view.
        let content = f64::from(self.content_width());
        let x = move |secs: f64| ((secs * pps).clamp(0.0, content) - left) as f32;
        let at = move |secs: f64| px(x(secs));

        let picture = {
            let count = (width.max(0.0) * scale).ceil() as usize;
            let peaks = columns(&overview, &self.tiles, level, columns_per_sec, first, count);
            let fades = fade_segments(&times, end, shown.floor_db);
            let press = self.press.is_some();
            let dragging_handle = self.dragged().is_some();
            let entity = cx.entity();
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    paint_columns(&peaks, bounds, window);
                    paint_fades(&fades, pps, left, bounds, window);
                    if press {
                        if dragging_handle {
                            window.set_window_cursor_style(CursorStyle::ResizeLeftRight);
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
                .top_0()
                .left_0()
                .right_0()
                .h(px(RULER))
                .border_b_1()
                .border_color(rgb(color::LINE))
                .bg(rgb(color::PANEL))
                .children(ticks.into_iter().map(move |time| {
                    div()
                        .absolute()
                        .top_0()
                        .h(px(RULER))
                        .left(at(time))
                        .border_l_1()
                        .border_color(rgb(color::LINE_STRONG))
                        .pl(space(1.0))
                        .font_family(font::MONO)
                        .text_size(px(10.0))
                        .line_height(px(RULER))
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .whitespace_nowrap()
                        .child(ruler_label(time, step))
                }))
        };

        let below_ruler = || div().absolute().top(px(RULER)).bottom_0();
        let full_height = || div().absolute().top_0().bottom_0();
        let vamps = times.vamps.iter().enumerate().flat_map(|(i, vamp)| {
            [
                below_ruler()
                    .left(at(vamp.start))
                    .w(px((x(vamp.end) - x(vamp.start)).max(0.0)))
                    .border_x_1()
                    .border_color(rgb(color::VAMP))
                    .bg(alpha(color::VAMP, 0.15))
                    .into_any_element(),
                div()
                    .absolute()
                    .top(px(RULER))
                    .left(at(vamp.start))
                    .ml(space(1.5))
                    .text_size(px(10.0))
                    .line_height(px(15.0))
                    .text_color(rgb(color::VAMP_SOFT))
                    .whitespace_nowrap()
                    .child(t!("sound_main.vamp", number = i + 1))
                    .into_any_element(),
            ]
        });
        // Outside start–end is dimmed.
        let dim: Hsla = black().opacity(0.55);
        let before = below_ruler().left_0().w(px(x(times.start).max(0.0))).bg(dim);
        let after = below_ruler().left(at(end)).right_0().bg(dim);
        let marks = times
            .marks
            .iter()
            .map(|&mark| below_ruler().left(at(mark)).w(px(1.0)).bg(alpha(color::PRIMARY, 0.7)));
        let cursor = self.cursor.map(|secs| full_height().left(at(secs)).w(px(1.0)).bg(rgb(color::FG)));
        let playhead = shown
            .playhead
            .map(|secs| full_height().left(at(secs)).ml(px(-1.0)).w(space(0.5)).bg(rgb(color::GO)));

        let entity = cx.entity();
        let handles = (!shown.locked).then(|| {
            let handle = |id: ElementId, secs: f64, which: Handle, tip: String, label: String| {
                let grabbing = entity.clone();
                below_ruler()
                    .id(id)
                    .left(at(secs))
                    .ml(-space(1.5))
                    .w(space(3.0))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .touch_drag()
                    .role(Role::Button)
                    .aria_label(SharedString::from(label))
                    .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, cx| {
                        // A double-click goes on to the waveform: on a mark it removes the mark.
                        if e.click_count < 2 {
                            cx.stop_propagation();
                            grabbing.update(cx, |this, cx| this.grab(which, cx));
                        }
                    })
                    .with_tip(Tip::new(tip))
                    .test_support()
            };
            let line = |colour: u32| div().mx_auto().h_full().w(space(0.5)).bg(rgb(colour));
            let tag = |label: String, background: u32, foreground: u32| {
                div()
                    .absolute()
                    .bottom(space(1.0))
                    .rounded(radius::SM)
                    .bg(rgb(background))
                    .px(space(1.0))
                    .text_size(px(10.0))
                    .line_height(px(15.0))
                    .text_color(rgb(foreground))
                    .whitespace_nowrap()
                    .child(label)
            };
            let (start, end_label) = (t!("check.field.start"), t!("overrides.end"));
            let mut list = vec![
                handle(
                    "timeline-start".into(),
                    times.start,
                    Handle::Start,
                    t!("wave.drag_start"),
                    start.clone(),
                )
                .child(line(color::GO))
                .child(tag(start, color::GO, color::GO_FG).left(space(2.0)))
                .into_any_element(),
                handle("timeline-end".into(), end, Handle::End, t!("wave.drag_end"), end_label.clone())
                    .child(line(color::STOP_SOFT))
                    .child(tag(end_label, color::STOP_SOFT, color::STOP_FG).right(space(2.0)))
                    .into_any_element(),
            ];
            for (i, vamp) in times.vamps.iter().enumerate() {
                let number = i + 1;
                let id =
                    |edge: &str| ElementId::NamedInteger(format!("timeline-vamp-{edge}").into(), i as u64);
                list.push(
                    handle(
                        id("start"),
                        vamp.start,
                        Handle::VampStart(i),
                        t!("wave.drag_vamp_start", number = number),
                        t!("sound_main.vamp_start", number = number),
                    )
                    .into_any_element(),
                );
                list.push(
                    handle(
                        id("end"),
                        vamp.end,
                        Handle::VampEnd(i),
                        t!("wave.drag_vamp_end", number = number),
                        t!("sound_main.vamp_end", number = number),
                    )
                    .into_any_element(),
                );
            }
            for (i, &mark) in times.marks.iter().enumerate() {
                let id = ElementId::NamedInteger("timeline-mark".into(), i as u64);
                list.push(
                    handle(
                        id,
                        mark,
                        Handle::Mark(i),
                        t!("wave.mark_at", time = fmt_position(mark)),
                        t!("wave.mark", number = i + 1),
                    )
                    .top_auto()
                    .h(space(4.0))
                    .child(
                        canvas(|_, _, _| {}, |bounds, _, window, _| paint_diamond(bounds, 10.0, window))
                            .size_full(),
                    )
                    .into_any_element(),
                );
            }
            // Fade handles last, so they win over start and end where they meet.
            let fade = |id: &'static str, secs: f64, which: Handle, tip: String, label: String| {
                handle(id.into(), secs, which, tip, label)
                    .bottom_auto()
                    .ml(-space(2.0))
                    .size(space(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(space(2.5)).rounded(radius::SM).bg(rgb(color::FADE)))
                    .into_any_element()
            };
            list.push(fade(
                "timeline-fade-in",
                (times.start + times.fade_in).min(end),
                Handle::FadeIn,
                t!("wave.drag_fade_in"),
                t!("check.field.fade_in"),
            ));
            if times.end_fade {
                list.push(fade(
                    "timeline-fade-out",
                    (end - times.fade_out).max(times.start),
                    Handle::FadeOut,
                    t!("wave.drag_fade_out"),
                    t!("check.field.fade_out"),
                ));
            }
            list
        });

        let scrollbar = (self.scroll_range() > 0.0
            && (self.hovered
                || matches!(self.press, Some(Press::Thumb(..)))
                || self.scrollbar.is_focused(window)))
        .then(|| {
            let range = self.scroll_range();
            let thumb = div()
                .id("timeline-thumb")
                .absolute()
                .top(px(1.0))
                .bottom(px(1.0))
                .left(px(1.0 + self.thumb_left()))
                .w(px(self.thumb_width()))
                .rounded_full()
                .bg(alpha(color::DIM, 0.4))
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
                .h(space(2.5))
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

        area.on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            this.hovered = *hovered;
            cx.notify();
        }))
        .on_scroll(cx.listener(Self::wheel))
        .on_pinch(cx.listener(Self::pinch))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, e: &MouseDownEvent, _, cx| this.press_area(e, cx)),
        )
        .child(picture)
        .child(ruler)
        .children(vamps)
        .child(before)
        .child(after)
        .children(marks)
        .children(cursor)
        .children(playhead)
        .children(handles.into_iter().flatten())
        .children(scrollbar)
    }
}

/// One column per device pixel, mirrored around the middle of what lies below the ruler.
fn paint_columns(peaks: &[f32], bounds: Bounds<Pixels>, window: &mut Window) {
    let height = f32::from(bounds.size.height) - RULER;
    if height <= 0.0 {
        return;
    }
    let middle = bounds.origin.y + px(RULER + height / 2.0);
    let reach = height / 2.0 - 4.0;
    // From a whole device pixel on, so every column is exactly one wide.
    let left = window.pixel_snap(bounds.origin.x);
    let width = 1.0 / window.scale_factor();
    for (column, &peak) in peaks.iter().enumerate() {
        let half = (peak * reach).max(0.5);
        let origin = point(left + px(column as f32 * width), middle - px(half));
        window.paint_quad(fill(Bounds::new(origin, size(px(width), px(half * 2.0))), rgb(color::FG_2)));
    }
}

/// What a fade takes away is shaded, its curve drawn over it.
fn paint_fades(fades: &[FadeSegment], pps: f64, left: f64, bounds: Bounds<Pixels>, window: &mut Window) {
    let height = f32::from(bounds.size.height) - RULER;
    if height <= 0.0 || pps <= 0.0 {
        return;
    }
    let x = |secs: f64| bounds.origin.x + px((secs * pps - left) as f32);
    let y = |gain: f64| bounds.origin.y + px(RULER + (1.0 - gain as f32) * height);
    let top = bounds.origin.y + px(RULER);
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
    let middle = bounds.center();
    let reach = px(side * std::f32::consts::FRAC_1_SQRT_2);
    let mut path = PathBuilder::fill();
    path.move_to(point(middle.x, middle.y - reach));
    path.line_to(point(middle.x + reach, middle.y));
    path.line_to(point(middle.x, middle.y + reach));
    path.line_to(point(middle.x - reach, middle.y));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, rgb(color::PRIMARY));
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

    /// The timeline in a box as wide as its second field says.
    struct Host(gpui_kit::Entity<Timeline>, Pixels);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().w(self.1).h(px(200.0)).child(self.0.clone())
        }
    }

    fn shown(locked: bool) -> Shown {
        Shown {
            media_dir: PathBuf::new(),
            file: "a.wav".into(),
            version: 0,
            file_duration: Some(100.0),
            times: Times {
                start: 0.0,
                end: None,
                vamps: Vec::new(),
                marks: Vec::new(),
                fade_in: 0.0,
                fade_out: 0.0,
                end_fade: false,
                curve: jq_show::FadeCurve::Linear,
            },
            locked,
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

    /// The scrollbar goes with the pointer, but stays while the keys scroll it.
    #[gpui_kit::test]
    fn the_scrollbar_stays_while_focused(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| Host(cx.new(Timeline::new), px(400.0)));
        let timeline = window.read_with(cx, |host, _| host.0.clone()).unwrap();
        let frame = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find("timeline-scrollbar").is_some()
            })
            .unwrap()
        };
        timeline.update(cx, |timeline, cx| {
            timeline.show(shown(false), cx);
            let peaks = Stretch { from: 0.0, to: 100.0, peaks: vec![0.5; 8000] };
            let file = timeline.shown.clone().unwrap().file;
            Peaks::put(Path::new(""), &file, 0, timeline.buckets, Load::Ready(Arc::new(peaks)), cx);
        });
        frame(cx);
        timeline.update(cx, |timeline, cx| {
            timeline.zoom = 4.0;
            cx.notify();
        });
        assert!(!frame(cx), "no pointer, no focus");
        window.update(cx, |_, window, cx| window.focus(&timeline.read(cx).scrollbar.clone(), cx)).unwrap();
        assert!(frame(cx));
        cx.update_window(window.into(), |_, window, cx| window.press("right", cx)).unwrap();
        assert_eq!(timeline.read_with(cx, |timeline, _| timeline.scroll_left), 40.0);
        assert!(frame(cx));
        window.update(cx, |_, window, cx| window.blur(cx)).unwrap();
        assert!(!frame(cx));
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
}
