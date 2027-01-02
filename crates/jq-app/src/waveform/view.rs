//! The inspector's waveform of a sound cue: start, end, vamps and marks can be dragged, a double-click sets or removes
//! a mark. Fades show but are set in the fields. A view of its own (it keeps the drag and asks for the peaks); the
//! inspector hands it the cue's values with [`Waveform::show`] on every render.
//!
//! A cue with parts is drawn in its cue time, as the waveform dialog draws it (each pass in its part's colour, at its
//! level), without the dialog's lane of the whole file; its positions are cue time too.
//!
//! A cue played backwards as a whole stays the way round it is set; its time, and so the playhead, runs from right to
//! left over it.
//!
//! Drawn with a `canvas` (the peaks one column per pixel, the fades as paths) and absolutely placed boxes for the
//! regions, lines and handles. The handles are pointer only, no tab stops: the fields below set the same values.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, CursorStyle, DispatchPhase, ElementId, Hsla, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Subscription, TestSupportExt, Window, canvas, div, fill, point, px,
    relative, rgb, size,
};

use super::parts::{self as part_edit, sound_of};
use super::peaks::{Load, OVERVIEW_BUCKETS, Peaks, Tiles};
use super::timeline::{cue_columns, paint_diamond, paint_fade, paint_triangle};
use super::{
    Handle, Stretch, Times, computing, drag_handle, fade_segments, grip, level_of, outside, settle_times,
    toggle_mark, unreadable,
};
use crate::assets::Icon;
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::theme::{alpha, color, radius, space};
use crate::triggers::TriggerLooks;
use crate::widgets::{Tip, TipExt, outline};

/// What the waveform calls with the new positions (start, end, vamps, marks; the fades as they were).
pub type OnChange = Rc<dyn Fn(Times, &mut Window, &mut App)>;

/// What the expand button calls (opens the waveform dialog).
pub type OnExpand = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the inspector shows the waveform of.
#[derive(Clone)]
pub struct Shown {
    pub media_dir: PathBuf,
    pub file: String,
    pub version: u32,
    pub times: Times,
    /// How the triggers among the marks look.
    pub triggers: TriggerLooks,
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
        if !same_version && !shown.media_dir.as_os_str().is_empty() {
            Peaks::request(&shown.media_dir, &shown.file, shown.version, OVERVIEW_BUCKETS, !same_file, cx);
        }
        // Another file or a lock ends a drag; what it moved is not sent.
        if !same_file || shown.locked {
            self.dragging = None;
        }
        self.shown = Some(shown);
        self.on_change = Some(on_change);
        self.on_expand = on_expand;
    }

    fn load(&self, cx: &App) -> Option<Load> {
        let shown = self.shown.as_ref()?;
        Peaks::overview(&shown.media_dir, &shown.file, shown.version, OVERVIEW_BUCKETS, cx)
    }

    /// The seconds under `x` (window coordinates), to the hundredth, at the file's end to the millisecond before it.
    fn time_at(&self, x: Pixels, duration: f64) -> f64 {
        let bounds = self.bounds.get();
        if duration <= 0.0 || bounds.size.width <= px(0.0) {
            return 0.0;
        }
        let share = ((x - bounds.origin.x) / bounds.size.width).clamp(0.0, 1.0) as f64;
        let backwards = self.shown.as_ref().is_some_and(|shown| shown.times.reversed);
        let share = if backwards { 1.0 - share } else { share };
        ((share * duration * 100.0).round() / 100.0).min((duration * 1000.0).floor() / 1000.0)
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
        let peaks = match load {
            Load::Ready(peaks) => peaks,
            Load::Loading => {
                return div().flex().flex_col().child(area.child(computing()));
            }
            Load::Failed(detail) => {
                return div().flex().flex_col().child(area.child(unreadable(&detail)));
            }
        };
        let file_duration = peaks.to;
        let times = self.dragging.as_ref().map_or(&shown.times, |(_, times)| times).clone();
        // With parts or backwards: in cue time.
        let duration = part_edit::length(&times, file_duration);
        let sound = sound_of(&times);
        let spans = sound.spans(file_duration);
        let arranged = (!spans.is_empty()).then(|| {
            let colours = part_edit::colours(&times, &spans, file_duration);
            (spans, sound.resolve(file_duration), colours)
        });
        let end = times.end_in(duration);
        let backwards = times.reversed;
        let share = move |secs: f64| {
            let share = if duration > 0.0 { (secs / duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
            if backwards { 1.0 - share } else { share }
        };
        let at = |secs: f64| relative(share(secs));
        // The left side and the width of a stretch.
        let stretch = |from: f64, to: f64| {
            let (from, to) = (share(from), share(to));
            (relative(from.min(to)), relative((to - from).abs()))
        };
        let fades = fade_segments(&Times { start: times.start, ..shown.times.clone() }, end, shown.floor_db);
        let position = shown.progress.map(|progress| times.start + progress * (end - times.start));
        let entity = cx.entity();

        let picture = {
            let (bounds_cell, dragging, entity) =
                (self.bounds.clone(), self.dragging.is_some(), entity.clone());
            canvas(
                move |bounds, _, _| bounds_cell.set(bounds),
                move |bounds, _, window, _| {
                    match &arranged {
                        Some((spans, resolved, colours)) => paint_arranged(
                            &peaks, spans, resolved, colours, duration, backwards, bounds, window,
                        ),
                        None => paint_peaks(&peaks, bounds, window),
                    }
                    paint_fades(&fades, share, bounds, window);
                    if dragging {
                        // The drag follows the pointer anywhere in the window.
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
            let (left, width) = stretch(vamp.start, vamp.end);
            full_height()
                .left(left)
                .w(width)
                .border_x_1()
                .border_color(rgb(color::VAMP))
                .bg(alpha(color::VAMP, 0.2))
        });
        // Outside start–end is dimmed.
        let (first, last) = if backwards { (end, times.start) } else { (times.start, end) };
        let before = full_height().left_0().w(at(first)).bg(outside());
        let after = full_height().left(at(last)).right_0().bg(outside());
        let marks = times.marks.iter().map(|mark| {
            let colour = mark.as_trigger().map_or(color::PRIMARY, |own| shown.triggers.get(own).colour);
            full_height().left(at(mark.at)).w(px(1.0)).bg(alpha(colour, 0.8))
        });
        let playing = position.map(|secs| {
            full_height()
                .id("wave-playhead")
                .left(at(secs))
                // Within the waveform also where it begins at the right.
                .when(backwards, |this| this.ml(-space(0.5)))
                .w(space(0.5))
                .bg(rgb(color::GO))
                .test_support()
        });

        let handles = (!shown.locked).then(|| {
            let handle = |id: ElementId, secs: f64, which: Handle, tip: String, label: String| {
                let grabbing = entity.clone();
                let grab = move |_: &MouseDownEvent, cx: &mut App| {
                    grabbing.update(cx, |this, cx| this.grab(which, cx))
                };
                grip(full_height().left(at(secs)), id, tip, label, grab)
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
            for (number, (i, mark)) in times.jumps().enumerate() {
                let id = ElementId::NamedInteger("wave-mark".into(), i as u64);
                let tip = t!("wave.mark_at", time = fmt_position(mark));
                list.push(
                    handle(id, mark, Handle::Mark(i), tip, t!("wave.mark", number = number + 1))
                        .top_auto()
                        .h(space(3.0))
                        .child(
                            canvas(|_, _, _| {}, |bounds, _, window, _| paint_diamond(bounds, 8.0, window))
                                .size_full(),
                        )
                        .into_any_element(),
                );
            }
            // From their time on, beside a mark to jump to at the same one.
            for (i, mark) in times.marks.iter().enumerate() {
                let Some(trigger) = mark.as_trigger() else { continue };
                let look = shown.triggers.get(trigger);
                let (id, name) =
                    (ElementId::NamedInteger("wave-trigger".into(), i as u64), look.name(mark.at));
                list.push(
                    handle(id, mark.at, Handle::Mark(i), name.clone(), name)
                        .top_auto()
                        .h(space(3.0))
                        .ml(if backwards { px(1.0) - space(3.0) } else { px(-1.0) })
                        .child(
                            div()
                                .size_full()
                                // A double-click would set a mark to jump to beside it.
                                .on_mouse_down(MouseButton::Left, |e: &MouseDownEvent, _, cx| {
                                    if e.click_count > 1 {
                                        cx.stop_propagation();
                                    }
                                })
                                .child(
                                    canvas(
                                        |_, _, _| {},
                                        move |bounds, _, window, _| {
                                            paint_triangle(bounds, 1.0, 10.0, look.colour, backwards, window)
                                        },
                                    )
                                    .size_full(),
                                ),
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
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space(2.0))
                .child(
                    // Wraps instead of pushing the button out of the panel (GPUI's text does not shrink by itself).
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.0))
                        .line_height(px(16.5))
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(t!("wave.hint")),
                )
                .child(
                    div().id("wave-expand-tip").flex_none().with_tip(Tip::new(t!("wave.expand_tip"))).child(
                        outline("wave-expand", true)
                            .small_with(Icon::ArrowsOutSimple, 12.0, t!("wave.expand"))
                            .min_h(space(6.0))
                            .px(space(2.0))
                            .on_click(move |_, window, cx| {
                                if let Some(expand) = &expand {
                                    expand(window, cx);
                                }
                            }),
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

/// The passes of a cue with parts (`spans`, played as `resolved`, in `colours`) over `duration` seconds of cue time,
/// one column per pixel, mirrored around the middle; `backwards` from right to left.
#[allow(clippy::too_many_arguments)]
fn paint_arranged(
    peaks: &Stretch,
    spans: &[jq_show::parts::Span],
    resolved: &[jq_show::Pass],
    colours: &[Hsla],
    duration: f64,
    backwards: bool,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let width = f32::from(bounds.size.width).floor() as usize;
    if width == 0 || duration <= 0.0 {
        return;
    }
    let height = f32::from(bounds.size.height);
    let middle = bounds.origin.y + bounds.size.height / 2.0;
    let per_sec = width as f64 / duration;
    let mut columns =
        cue_columns(spans, resolved, colours, peaks, &Tiles::default(), None, per_sec, 0, width);
    if backwards {
        columns.reverse();
    }
    for (column, (peak, colour)) in columns.into_iter().enumerate() {
        let Some(colour) = colour else { continue };
        let half = (peak * height * 0.48).max(0.5);
        let origin = point(bounds.origin.x + px(column as f32), middle - px(half));
        window.paint_quad(fill(Bounds::new(origin, size(px(1.0), px(half * 2.0))), colour));
    }
}

/// What a fade takes away is shaded, its curve drawn over it; `share` is where a cue time is (0…1 of the width).
fn paint_fades(
    fades: &[super::FadeSegment],
    share: impl Fn(f64) -> f32,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let x = |secs: f64| bounds.origin.x + bounds.size.width * share(secs);
    let y = |gain: f64| bounds.origin.y + bounds.size.height * (1.0 - gain) as f32;
    for fade in fades {
        let curve: Vec<_> = (0..=32)
            .map(|i| {
                let pos = f64::from(i) / 32.0;
                point(x(fade.from + pos * (fade.to - fade.from)), y(fade.gain(pos)))
            })
            .collect();
        paint_fade(&curve, bounds.origin.y, window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A handle dragged to the right edge stays in the file where its length is no whole hundredth.
    #[gpui_kit::test]
    fn a_drag_to_the_edge_stays_in_the_file(cx: &mut gpui_kit::TestAppContext) {
        crate::theme::init_test(cx);
        let waveform = cx.new(Waveform::new);
        waveform.read_with(cx, |waveform, _| {
            waveform.bounds.set(Bounds::new(point(px(10.0), px(0.0)), size(px(300.0), px(80.0))));
            assert_eq!(waveform.time_at(px(310.0), 12.3467), 12.346);
            assert_eq!(waveform.time_at(px(310.0), 12.344), 12.34);
            assert_eq!(waveform.time_at(px(160.0), 12.3467), 6.17);
        });
    }
}
