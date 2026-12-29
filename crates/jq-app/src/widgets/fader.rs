//! A fader (of a bus, of an output): vertical, in dB on the fader's taper ([`crate::fader`]) with a scale beside it, the bottom silence.
//! One beside others can go without the scale's numbers ([`Fader::plain`]).
//!
//! - The mouse takes the cap where it is pressed, and moves it from there: a press alone never changes a level that is
//!   heard. A press beside the cap brings it to the pointer. A double click puts it to the level its owner names
//!   ([`Fader::show`]). The wheel does nothing here; it scrolls what is around. Only the cap has the hand as cursor.
//! - The keys, once Tab brought the focus here: arrows a tenth of a dB, Page Up and Page Down ten of them, Home silence
//!   and End the top. The window leaves them to it by [`FADER`] (`window_base.rs`). A click takes no focus.
//!
//! It holds no level: its owner tells it with [`Fader::show`], which a drag under way ignores, and hears of every
//! change by [`FaderEvent`]. A drag ends in [`FaderEvent::Dropped`], or in [`FaderEvent::Aborted`] where its end was
//! not seen (the button came up elsewhere, the window lost the keyboard).
//!
//! Built on the root of gpui-base's `Slider` (role, value, keys, what screen readers change), not on its track and
//! thumb, which bring the value to the pointer as soon as the thumb is pressed beside its middle: some dB on a fader
//! that is heard. For the same reason, and as it is laid out across, not [`super::SliderField`]. gpui-component's
//! `Slider` is built on that track and thumb too.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::slider::{SliderEvent, SliderState};
use gpui_kit::base::{Slider, ValueMapping};
use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Context, CursorStyle, DispatchPhase, Entity, EventEmitter, FocusHandle, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, SharedString, Subscription, TestSupportExt, Window,
    canvas, div, px, relative, rgb,
};
use jq_show::{LevelLimits, SILENCE_DB};

use super::{commit_typing, focus_outline, focus_visible, reveal_focus};
use crate::fader::{FADER_STEP_DB, db_to_fader, fader_to_db, round_fader_db};
use crate::format::number;
use crate::theme::{DISABLED, StyleExt, color, radius};

/// The key context of a fader or slider that has the focus: the window leaves it the keys of [`fader_keeps`].
pub const FADER: &str = "BusFader";

/// The cap's height and width.
const CAP: f32 = 24.0;
const CAP_WIDTH: f32 = 22.0;
/// The width of the scale's numbers.
const SCALE: f32 = 20.0;
/// The levels the scale names, the most important first: one that would touch another is left out.
const MARKS: [f64; 9] = [0.0, -10.0, 10.0, -20.0, -40.0, -5.0, 5.0, -30.0, -60.0];
/// The height of a number of the scale.
const MARK: f32 = 12.0;

/// Whether a fader or slider takes `key`, pressed without a modifier.
pub fn fader_keeps(key: &str) -> bool {
    matches!(key, "up" | "down" | "left" | "right" | "pageup" | "pagedown" | "home" | "end")
}

/// What was done with a fader; levels in dB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FaderEvent {
    /// Dragged to a level; more is to come.
    Dragged(f64),
    /// A drag ended at a level.
    Dropped(f64),
    /// A drag ended without its end being seen.
    Aborted,
    /// Set at once: a key, a double click, a screen reader.
    Set(f64),
}

/// A drag under way.
#[derive(Clone, Copy)]
struct Grab {
    /// How far above the cap's middle the pointer took it.
    offset: Pixels,
    /// Where the pointer was when it was pressed.
    from: Pixels,
    /// The level set, once it moved.
    level: Option<f64>,
}

pub struct Fader {
    /// It has the numbers of the scale beside it.
    scaled: bool,
    state: Entity<SliderState>,
    limits: LevelLimits,
    /// Where a double click puts it.
    home: f64,
    name: SharedString,
    pub focus: FocusHandle,
    grab: Option<Grab>,
    disabled: bool,
    /// The way of the cap's middle, as last drawn.
    travel: Rc<Cell<Bounds<Pixels>>>,
    _subscription: Subscription,
}

impl EventEmitter<FaderEvent> for Fader {}

impl Fader {
    pub fn new(name: SharedString, limits: LevelLimits, cx: &mut Context<Self>) -> Self {
        let (state, subscription) = Self::state(limits, cx);
        Self {
            scaled: true,
            state,
            limits,
            home: 0.0,
            name,
            focus: cx.focus_handle().tab_stop(true),
            grab: None,
            disabled: false,
            travel: Rc::default(),
            _subscription: subscription,
        }
    }

    /// Without the numbers of the scale, only its lines.
    pub fn plain(mut self) -> Self {
        self.scaled = false;
        self
    }

    /// The width of the scale's numbers with the gap after them.
    fn numbers(&self) -> f32 {
        if self.scaled { SCALE + 4.0 } else { 0.0 }
    }

    pub fn width(&self) -> f32 {
        self.numbers() + CAP_WIDTH
    }

    fn state(limits: LevelLimits, cx: &mut Context<Self>) -> (Entity<SliderState>, Subscription) {
        let mapping = ValueMapping::custom(
            move |db| db_to_fader(f64::from(db), limits) as f32,
            move |position| fader_to_db(f64::from(position), limits).max(limits.min_db) as f32,
        );
        let state = cx.new(|_| {
            SliderState::new()
                .min(limits.min_db as f32)
                .max(limits.max_db as f32)
                .step(FADER_STEP_DB as f32)
                .mapping(mapping)
                .default_value(limits.min_db as f32)
        });
        // Only the keys and screen readers change it by itself, each time with a change and a release.
        let subscription = cx.subscribe(&state, |this: &mut Self, _, event: &SliderEvent, cx| {
            if let SliderEvent::Release(value) = event
                && this.grab.is_none()
            {
                cx.emit(FaderEvent::Set(this.level_of(f64::from(value.end()))));
            }
        });
        (state, subscription)
    }

    /// `db` as the fader sets it: in its steps, the bottom as silence.
    fn level_of(&self, db: f64) -> f64 {
        let db = round_fader_db(db).min(self.limits.max_db);
        if db <= self.limits.min_db { SILENCE_DB } else { db }
    }

    /// Its accessible name, its limits, the level a double click puts it to and the one to show, as of now; the last
    /// waits while it is dragged.
    pub fn show(
        &mut self,
        name: SharedString,
        limits: LevelLimits,
        home: f64,
        level: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.name != name {
            self.name = name;
            cx.notify();
        }
        if self.limits != limits {
            self.limits = limits;
            (self.state, self._subscription) = Self::state(limits, cx);
            cx.notify();
        }
        self.home = home;
        if self.grab.is_none() {
            self.put(level, window, cx);
        }
    }

    /// Whether it only shows its level; a drag under way ends.
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            self.abort(cx);
        }
    }

    /// Puts the cap to `level`.
    fn put(&mut self, level: f64, window: &mut Window, cx: &mut Context<Self>) {
        let value = level.clamp(self.limits.min_db, self.limits.max_db) as f32;
        if self.state.read(cx).value().end() != value {
            self.state.update(cx, |state, cx| state.set_value(value, window, cx));
            cx.notify();
        }
    }

    pub fn is_dragged(&self) -> bool {
        self.grab.is_some()
    }

    /// Ends a drag whose end will not be seen.
    pub fn abort(&mut self, cx: &mut Context<Self>) {
        if self.grab.take().is_some_and(|grab| grab.level.is_some()) {
            cx.emit(FaderEvent::Aborted);
        }
        cx.notify();
    }

    fn position(&self, cx: &Context<Self>) -> f32 {
        self.state.read(cx).percentage().end.clamp(0.0, 1.0)
    }

    fn pressed(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.disabled {
            return;
        }
        if e.click_count == 2 {
            self.grab = None;
            // As it is, not in the fader's steps: a saved level may lie between them.
            let level = self.home;
            self.put(level, window, cx);
            cx.emit(FaderEvent::Set(level));
            return;
        }
        let travel = self.travel.get();
        let middle = travel.bottom() - travel.size.height * self.position(cx);
        let offset = middle - e.position.y;
        let on_cap = offset.abs() <= px(CAP / 2.0);
        self.grab =
            Some(Grab { offset: if on_cap { offset } else { px(0.0) }, from: e.position.y, level: None });
        if !on_cap {
            self.drag_to(e.position.y, window, cx);
        }
        cx.notify();
    }

    fn drag_to(&mut self, y: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let travel = self.travel.get();
        let Some(grab) = self.grab.filter(|_| travel.size.height > px(0.0)) else { return };
        let share = (travel.bottom() - (y + grab.offset)) / travel.size.height;
        let level = self.level_of(fader_to_db(f64::from(share), self.limits));
        if grab.level != Some(level) {
            self.grab = Some(Grab { level: Some(level), ..grab });
            self.put(level, window, cx);
            cx.emit(FaderEvent::Dragged(level));
        }
    }

    fn moved(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(grab) = self.grab else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            // The button came up where nobody told us.
            self.abort(cx);
        } else if grab.level.is_some() || e.position.y != grab.from {
            self.drag_to(e.position.y, window, cx);
        }
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        let Some(grab) = self.grab.take() else { return };
        if let Some(level) = grab.level {
            cx.emit(FaderEvent::Dropped(level));
        }
        cx.notify();
    }

    /// The numbers of the scale that have room on a way of `height`, with their place from the top.
    fn marks(&self, height: f32) -> Vec<(f64, f32)> {
        let mut shown: Vec<(f64, f32)> = Vec::new();
        for db in MARKS.into_iter().filter(|db| *db >= self.limits.min_db && *db <= self.limits.max_db) {
            let at = height * (1.0 - db_to_fader(db, self.limits) as f32);
            if shown.iter().all(|(_, other)| (other - at).abs() >= MARK + 2.0) {
                shown.push((db, at));
            }
        }
        shown
    }
}

/// A level of the scale: "10" above and below 0 dB alike, as on a desk; the bottom is silence.
fn mark_text(db: f64, limits: LevelLimits) -> String {
    if db <= limits.min_db { "∞".to_owned() } else { number(db.abs(), Some(0)) }
}

impl Render for Fader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let position = self.position(cx);
        let ring = focus_visible(&self.focus, window, cx);
        let dragged = self.grab.is_some();
        let half = px(CAP / 2.0);
        let (numbers, width) = (self.numbers(), self.width());
        let (measured, entity) = (self.travel.clone(), cx.entity());
        // The way of the cap's middle; a drag follows the pointer anywhere in the window. Always listening: the button
        // may come up before the next frame.
        let travel = canvas(
            move |bounds, window, _| {
                if measured.replace(bounds).size != bounds.size {
                    // For the scale, which leaves out what has no room.
                    window.request_animation_frame();
                }
            },
            move |_, _, window, _| {
                if dragged {
                    window.set_window_cursor_style(CursorStyle::ClosedHand);
                }
                let moving = entity.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && moving.read(cx).is_dragged() {
                        moving.update(cx, |this, cx| this.moved(e, window, cx));
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    let left = e.button == MouseButton::Left;
                    if phase == DispatchPhase::Capture && left && entity.read(cx).is_dragged() {
                        entity.update(cx, |this, cx| this.released(cx));
                    }
                });
            },
        )
        .absolute()
        .size_full();
        let marks = self.marks(f32::from(self.travel.get().size.height)).into_iter().map(|(db, at)| {
            div()
                .absolute()
                .left_0()
                .top(px(at - MARK / 2.0))
                .w(px(width))
                .h(px(MARK))
                .flex()
                .items_center()
                .gap(px(4.0))
                .children(self.scaled.then(|| {
                    div()
                        .w(px(SCALE))
                        .flex_none()
                        .text_right()
                        .mono()
                        .text_size(px(10.0))
                        .line_height(px(MARK))
                        .text_color(rgb(if db == 0.0 { color::FG_2 } else { color::DIM }))
                        .child(mark_text(db, self.limits))
                }))
                .child(div().flex_1().h(px(1.0)).bg(rgb(if db == 0.0 {
                    color::DIM
                } else {
                    color::LINE_STRONG
                })))
        });
        let slot = px(numbers + CAP_WIDTH / 2.0 - 2.0);
        let cap = div()
            .id("fader-cap")
            .absolute()
            .left(px(numbers))
            .top(relative(1.0 - position))
            .mt(-half)
            .w(px(CAP_WIDTH))
            .h(px(CAP))
            .flex()
            .items_center()
            .rounded(radius::SM)
            .border_1()
            .border_color(rgb(if dragged { color::PRIMARY } else { color::DIM }))
            // While it is dragged the whole window has the closed one.
            .when(!self.disabled, |this| this.cursor(CursorStyle::OpenHand))
            .bg(rgb(color::MODE))
            // The line that points at the scale.
            .child(div().w_full().h(px(2.0)).bg(rgb(color::FG)))
            .when(ring, |this| this.child(focus_outline(radius::SM, 2.0)))
            .test_support();
        let way = div()
            .absolute()
            .left_0()
            .right_0()
            .top(half)
            .bottom(half)
            .children(marks)
            // The slot, in the colour of the other sliders up to the cap.
            .child(
                div()
                    .absolute()
                    .left(slot)
                    .top_0()
                    .bottom_0()
                    .w(px(4.0))
                    .rounded(radius::FULL)
                    .bg(rgb(color::LINE)),
            )
            .child(
                div()
                    .absolute()
                    .left(slot)
                    .bottom_0()
                    .h(relative(position))
                    .w(px(4.0))
                    .rounded(radius::FULL)
                    .bg(rgb(color::PRIMARY)),
            )
            .child(cap)
            .child(travel);
        let slider = Slider::new(&self.state)
            .vertical()
            .disabled(self.disabled)
            .track_focus(&self.focus)
            .accessibility_label(self.name.clone())
            .relative()
            .w(px(width))
            .h_full()
            .child(way);
        div()
            .id("fader")
            .key_context(FADER)
            .h_full()
            .w(px(width))
            .touch_drag()
            .when(self.disabled, |this| this.opacity(DISABLED))
            // No focus: the keys stay the window's. Before the slider in it, which would take it. A field being typed
            // into, which loses none then, is done.
            .capture_any_mouse_down(|_, window, cx| {
                commit_typing(window, cx);
                window.prevent_default();
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            .child(reveal_focus(&self.focus, slider))
            .test_support()
    }
}
