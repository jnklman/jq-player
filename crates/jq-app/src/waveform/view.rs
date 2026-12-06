//! The inspector's waveform of a sound cue (`Waveform.svelte`): start, end, vamps and marks can be dragged, a
//! double-click sets or removes a mark. Fades show but are set in the fields. A view of its own (it keeps the drag
//! and asks for the peaks); the inspector hands it the cue's values with [`Waveform::show`] on every render.
//!
//! Drawn with a `canvas` (the peaks one column per pixel, the fades as paths) and absolutely placed boxes for the
//! regions, lines and handles. The handles are pointer only, no tab stops: the fields below set the same values.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, CursorStyle, DispatchPhase, ElementId, Hsla, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Role, SharedString, Subscription, TestSupportExt,
    Window, black, canvas, div, fill, point, px, relative, rgb, size,
};

use super::peaks::{Load, Peaks};
use super::{Handle, Stretch, Times, drag_handle, fade_segments, level_of, settle_times, toggle_mark};
use crate::assets::Icon;
use crate::errors::detail_text;
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::theme::{StyleExt, alpha, color, radius, space, text};
use crate::widgets::{Tip, TipExt, icon, outline, outline_content};

/// What the waveform calls with the new positions (start, end, vamps, marks; the fades as they were).
pub type OnChange = Rc<dyn Fn(Times, &mut Window, &mut App)>;

/// What the expand button calls (opens the waveform dialog).
pub type OnExpand = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the inspector shows the waveform of.
#[derive(Clone)]
pub struct Shown {
    pub media_dir: String,
    pub file: String,
    pub version: u32,
    pub times: Times,
    pub locked: bool,
    /// The show's minimum level, where fades in dB start.
    pub floor_db: f64,
    /// Where the running cue is, as its progress (0…1) within start–end.
    pub progress: Option<f64>,
}

pub struct Waveform {
    shown: Option<Shown>,
    on_change: Option<OnChange>,
    on_expand: Option<OnExpand>,
    /// While dragging: the handle and the edited copy.
    dragging: Option<(Handle, Times)>,
    /// The area inside the border, as last painted.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    _peaks: Subscription,
}

impl Waveform {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            shown: None,
            on_change: None,
            on_expand: None,
            dragging: None,
            bounds: Rc::default(),
            _peaks: cx.observe_global::<Peaks>(|_, cx| cx.notify()),
        }
    }

    /// Shows `shown`; asks for the peaks of a file (or version) not shown before. A file shown anew tries again
    /// after a failure.
    pub fn show(
        &mut self,
        shown: Shown,
        on_change: OnChange,
        on_expand: Option<OnExpand>,
        cx: &mut Context<Self>,
    ) {
        let same_file =
            self.shown.as_ref().is_some_and(|old| old.media_dir == shown.media_dir && old.file == shown.file);
        let same_version = same_file && self.shown.as_ref().is_some_and(|old| old.version == shown.version);
        // Without a media folder nothing is read ("Computing …" stays).
        if !same_version && !shown.media_dir.is_empty() {
            Peaks::request(&shown.media_dir, &shown.file, shown.version, !same_file, cx);
        }
        if !same_file {
            self.dragging = None;
        }
        self.shown = Some(shown);
        self.on_change = Some(on_change);
        self.on_expand = on_expand;
    }

    fn load(&self, cx: &App) -> Option<Load> {
        let shown = self.shown.as_ref()?;
        Peaks::overview(&shown.media_dir, &shown.file, shown.version, cx)
    }

    /// The seconds under `x` (window coordinates), to the hundredth (`timeAt`).
    fn time_at(&self, x: Pixels, duration: f64) -> f64 {
        let bounds = self.bounds.get();
        if duration <= 0.0 || bounds.size.width <= px(0.0) {
            return 0.0;
        }
        let share = ((x - bounds.origin.x) / bounds.size.width).clamp(0.0, 1.0) as f64;
        (share * duration * 100.0).round() / 100.0
    }

    fn grab(&mut self, handle: Handle, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.locked) else {
            return;
        };
        self.dragging = Some((handle, shown.times.clone()));
        cx.notify();
    }

    fn drag_to(&mut self, x: Pixels, duration: f64, cx: &mut Context<Self>) {
        let at = self.time_at(x, duration);
        if let Some((handle, times)) = self.dragging.as_mut() {
            drag_handle(times, *handle, at, duration);
            cx.notify();
        }
    }

    /// Ends a drag; a plain click on a handle moves nothing: no update, no undo step.
    fn drop_handle(&mut self, duration: f64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, mut times)) = self.dragging.take() else {
            return;
        };
        cx.notify();
        settle_times(&mut times, duration, 0.005);
        let (Some(shown), Some(on_change)) = (self.shown.as_ref(), self.on_change.clone()) else {
            return;
        };
        if !times.same_positions(&shown.times) {
            on_change(times, window, cx);
        }
    }

    /// Sets a mark under the pointer, or removes one within a few pixels of it.
    fn toggle_mark_at(&mut self, x: Pixels, duration: f64, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(shown), Some(on_change)) = (self.shown.as_ref(), self.on_change.clone()) else {
            return;
        };
        if shown.locked || duration <= 0.0 {
            return;
        }
        let width = f64::from(self.bounds.get().size.width).max(1.0);
        let near = 8.0 / width * duration;
        let mut times = shown.times.clone();
        times.marks = toggle_mark(&shown.times.marks, self.time_at(x, duration), near);
        on_change(times, window, cx);
    }
}

impl Render for Waveform {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = self.shown.clone() else {
            return div();
        };
        let load = self.load(cx).unwrap_or(Load::Loading);
        let area = div()
            .id("waveform")
            .relative()
            .h(space(20.0))
            .overflow_hidden()
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::LINE))
            .bg(rgb(color::CANVAS))
            .test_support();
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
        let peaks = match load {
            Load::Ready(peaks) => peaks,
            Load::Loading => {
                return div()
                    .flex()
                    .flex_col()
                    .child(area.child(message(t!("wave.computing"), color::MUTED_FOREGROUND)));
            }
            Load::Failed(detail) => {
                return div()
                    .flex()
                    .flex_col()
                    .child(area.child(message(detail_text(&detail), color::STOP_SOFT)));
            }
        };
        let duration = peaks.to;
        let times = self.dragging.as_ref().map_or(&shown.times, |(_, times)| times).clone();
        let end = times.end.unwrap_or(duration).min(duration);
        let share =
            move |secs: f64| if duration > 0.0 { (secs / duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let at = |secs: f64| relative(share(secs));
        let span = |from: f64, to: f64| relative((share(to) - share(from)).max(0.0));
        let fades = fade_segments(&Times { start: times.start, ..shown.times.clone() }, end, shown.floor_db);
        let position = shown.progress.map(|progress| times.start + progress * (end - times.start));
        let entity = cx.entity();

        let picture = {
            let (bounds_cell, dragging, entity) =
                (self.bounds.clone(), self.dragging.is_some(), entity.clone());
            canvas(
                move |bounds, _, _| bounds_cell.set(bounds),
                move |bounds, _, window, _| {
                    paint_peaks(&peaks, bounds, window);
                    paint_fades(&fades, duration, bounds, window);
                    if dragging {
                        // Like the web UI's pointer capture: the drag follows the pointer anywhere in the window.
                        window.set_window_cursor_style(CursorStyle::ResizeLeftRight);
                        let moving = entity.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                            if phase != DispatchPhase::Bubble {
                                return;
                            }
                            // Let go where the window did not hear it: the drag ends there.
                            if e.pressed_button == Some(MouseButton::Left) {
                                moving.update(cx, |this, cx| this.drag_to(e.position.x, duration, cx));
                            } else {
                                moving.update(cx, |this, cx| this.drop_handle(duration, window, cx));
                            }
                        });
                        let dropping = entity.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble {
                                dropping.update(cx, |this, cx| this.drop_handle(duration, window, cx));
                            }
                        });
                    }
                },
            )
            .absolute()
            .inset_0()
        };

        let full_height = || div().absolute().top_0().bottom_0();
        let vamps = times.vamps.iter().map(|vamp| {
            full_height()
                .left(at(vamp.start))
                .w(span(vamp.start, vamp.end))
                .border_x_1()
                .border_color(rgb(color::VAMP))
                .bg(alpha(color::VAMP, 0.2))
        });
        // Outside start–end is dimmed.
        let dim: Hsla = black().opacity(0.55);
        let before = full_height().left_0().w(at(times.start)).bg(dim);
        let after = full_height().left(at(end)).right_0().bg(dim);
        let marks = times
            .marks
            .iter()
            .map(|&mark| full_height().left(at(mark)).w(px(1.0)).bg(alpha(color::PRIMARY, 0.8)));
        let playing = position.map(|secs| full_height().left(at(secs)).w(space(0.5)).bg(rgb(color::GO)));

        let handles = (!shown.locked).then(|| {
            let handle = |id: ElementId, secs: f64, which: Handle, tip: String, label: String| {
                let grabbing = entity.clone();
                full_height()
                    .id(id)
                    .left(at(secs))
                    .ml(-space(1.5))
                    .w(space(3.0))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .role(Role::Button)
                    .aria_label(SharedString::from(label))
                    .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, cx| {
                        // A double-click goes on to the area: on a mark it removes the mark.
                        if e.click_count < 2 {
                            cx.stop_propagation();
                            grabbing.update(cx, |this, cx| this.grab(which, cx));
                        }
                    })
                    .with_tip(Tip::new(tip))
                    .test_support()
            };
            let line = |colour: u32| div().mx_auto().h_full().w(space(0.5)).bg(rgb(colour));
            let mut list = vec![
                handle(
                    "wave-start".into(),
                    times.start,
                    Handle::Start,
                    t!("wave.drag_start"),
                    t!("check.field.start"),
                )
                .child(line(color::GO))
                .into_any_element(),
                handle("wave-end".into(), end, Handle::End, t!("wave.drag_end"), t!("overrides.end"))
                    .child(line(color::STOP_SOFT))
                    .into_any_element(),
            ];
            for (i, vamp) in times.vamps.iter().enumerate() {
                let start = t!("sound_main.vamp_start", number = i + 1);
                let end = t!("sound_main.vamp_end", number = i + 1);
                let id = |edge: &str| ElementId::NamedInteger(format!("wave-vamp-{edge}").into(), i as u64);
                list.push(
                    handle(id("start"), vamp.start, Handle::VampStart(i), start.clone(), start)
                        .into_any_element(),
                );
                list.push(
                    handle(id("end"), vamp.end, Handle::VampEnd(i), end.clone(), end).into_any_element(),
                );
            }
            for (i, &mark) in times.marks.iter().enumerate() {
                let id = ElementId::NamedInteger("wave-mark".into(), i as u64);
                let tip = t!("wave.mark_at", time = fmt_position(mark));
                list.push(
                    handle(id, mark, Handle::Mark(i), tip, t!("wave.mark", number = i + 1))
                        .top_auto()
                        .h(space(3.0))
                        .child(
                            canvas(|_, _, _| {}, |bounds, _, window, _| paint_diamond(bounds, window))
                                .size_full(),
                        )
                        .into_any_element(),
                );
            }
            list
        });

        let double_click = cx.listener(move |this, e: &MouseDownEvent, window, cx| {
            if e.click_count == 2 {
                this.toggle_mark_at(e.position.x, duration, window, cx);
            }
        });
        let area = area
            .on_mouse_down(MouseButton::Left, double_click)
            .child(picture)
            .children(vamps)
            .child(before)
            .child(after)
            .children(marks)
            .children(playing)
            .children(handles.into_iter().flatten());

        let footer = (!shown.locked).then(|| {
            let expand = self.on_expand.clone();
            let label = t!("wave.expand");
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space(2.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .line_height(px(16.5))
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(t!("wave.hint")),
                )
                .child(
                    div().id("wave-expand-tip").flex_none().with_tip(Tip::new(t!("wave.expand_tip"))).child(
                        outline("wave-expand", true, cx)
                            .min_h(space(6.0))
                            .px(space(2.0))
                            .rounded(radius::MD)
                            .accessibility_label(label.clone())
                            .on_click(move |_, window, cx| {
                                if let Some(expand) = &expand {
                                    expand(window, cx);
                                }
                            })
                            .child(
                                outline_content()
                                    .gap(space(1.0))
                                    .text(text::XS)
                                    .child(icon(Icon::ArrowsOutSimple, px(12.0)))
                                    .child(label),
                            ),
                    ),
                )
        });
        div().flex().flex_col().gap(space(1.0)).child(area).children(footer)
    }
}

/// One column per pixel, mirrored around the middle: the loudest peak under it.
fn paint_peaks(peaks: &Arc<Stretch>, bounds: Bounds<Pixels>, window: &mut Window) {
    let width = f32::from(bounds.size.width).floor() as usize;
    let height = f64::from(bounds.size.height);
    let duration = peaks.to;
    if width == 0 || duration <= 0.0 {
        return;
    }
    let middle = bounds.origin.y + bounds.size.height / 2.0;
    let per_column = duration / width as f64;
    for column in 0..width {
        let since = column as f64 * per_column;
        let half = (level_of(peaks, since, since + per_column) * height * 0.48).max(0.5) as f32;
        let origin = point(bounds.origin.x + px(column as f32), middle - px(half));
        window.paint_quad(fill(Bounds::new(origin, size(px(1.0), px(half * 2.0))), rgb(color::FG_2)));
    }
}

/// What a fade takes away is shaded, its curve drawn over it.
fn paint_fades(fades: &[super::FadeSegment], duration: f64, bounds: Bounds<Pixels>, window: &mut Window) {
    if duration <= 0.0 {
        return;
    }
    let x = |secs: f64| bounds.origin.x + bounds.size.width * (secs / duration) as f32;
    let y = |gain: f64| bounds.origin.y + bounds.size.height * (1.0 - gain) as f32;
    for fade in fades {
        let curve: Vec<_> = (0..=32)
            .map(|i| {
                let pos = f64::from(i) / 32.0;
                point(x(fade.from + pos * (fade.to - fade.from)), y(fade.gain(pos)))
            })
            .collect();
        let mut area = PathBuilder::fill();
        area.move_to(point(x(fade.from), bounds.origin.y));
        for &at in &curve {
            area.line_to(at);
        }
        area.line_to(point(x(fade.to), bounds.origin.y));
        area.close();
        if let Ok(path) = area.build() {
            window.paint_path(path, black().opacity(0.45));
        }
        let mut line = PathBuilder::stroke(px(1.5));
        line.move_to(curve[0]);
        for &at in &curve[1..] {
            line.line_to(at);
        }
        if let Ok(path) = line.build() {
            window.paint_path(path, rgb(color::FADE));
        }
    }
}

/// A mark's handle: `size-2 rotate-45 bg-primary` in the middle of its box.
fn paint_diamond(bounds: Bounds<Pixels>, window: &mut Window) {
    let middle = bounds.center();
    // Half the diagonal of an 8 px square.
    let reach = px(8.0 * std::f32::consts::FRAC_1_SQRT_2);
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
