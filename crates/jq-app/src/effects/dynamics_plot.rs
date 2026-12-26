//! What a compressor, limiter or gate does with the level: its curve, from what goes in (left to right) to what comes
//! out (bottom to top), on which a dot rides at the level now; beside it how loud it goes in and comes out with what is
//! taken away between them, from the top down; and the last seconds, the level from the bottom and what was taken away
//! from the top. Curve, meters and history have the same scale up, that of all meters ([`share_of`]).
//!
//! The threshold (of a limiter the ceiling) is a line with a point, pulled to and fro (a ceiling up and down): heard at
//! once and one step where it ends. The keyboard sets it with its slider below.
//!
//! A gate has two curves, as it opens at its threshold and closes at a level below: the way up, and fainter that down,
//! with a fainter line at the level where it closes. Its dot is where it really is between them, and a lamp says
//! whether it is open. As an expander it has one curve and no such level.
//!
//! Without somebody to listen to ([`DynamicsShown::of`]) there is only the curve.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, Div, Entity, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Role, SharedString, TestSupportExt, Window, canvas, div,
    fill, point, px, relative, rgb, size,
};
use jq_backend::displays::{Dynamics, HISTORY};
use jq_core::MeterOf;
use jq_show::{EffectKind, EffectValue, Gate, GateMode};

use super::values::{value_label, value_text};
use crate::curve::plot::{paint_area, paint_line};
use crate::i18n::t;
use crate::meters::{
    EffectDisplays, EffectReading, FLOOR_DB, METER_WIDTH, ReductionMeter, Side, TOP_DB, paint_pair, share_of,
    shared_displays, taken_share,
};
use crate::theme::{StyleExt, alpha, color, font, radius, space, text};
use crate::widgets::{Tip, TipExt};

/// The height of the curve, the bars and the history, and the width of the curve.
const HEIGHT: f32 = 132.0;
/// The height of what is written below them.
pub const FOOT: f32 = 14.0;
/// The size of the point, and how near (px) the pointer has to be to its line.
const POINT: f32 = 12.0;
const REACH: f32 = 8.0;
/// The size of the dot at the level now.
const DOT: f32 = 8.0;

/// Where a level lies from the left or from the bottom (0) to the other end (1).
fn along(db: f64) -> f32 {
    share_of(db as f32)
}

pub(super) fn level_at(along: f32) -> f64 {
    f64::from(FLOOR_DB + along * (TOP_DB - FLOOR_DB))
}

/// How loud a level that stays at `input_db` comes out; of a gate that was closed.
fn output_db(kind: &EffectKind, input_db: f64) -> f64 {
    match kind {
        EffectKind::Compressor(compressor) => compressor.output_db(input_db),
        EffectKind::Limiter(limiter) => limiter.output_db(input_db),
        EffectKind::Gate(gate) => gate.output_db(input_db, false),
        _ => input_db,
    }
}

/// The value the line stands for; `None` for effects that are not drawn here.
pub fn line_value(kind: &EffectKind) -> Option<EffectValue> {
    match kind {
        EffectKind::Compressor(_) | EffectKind::Gate(_) => Some(EffectValue::Threshold),
        EffectKind::Limiter(_) => Some(EffectValue::Ceiling),
        _ => None,
    }
}

/// Whether a gate lets the signal through.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Door {
    Open,
    Opening,
    Closing,
    /// An expander takes something away, which may be as much as belongs to the level.
    Lowering,
    Closed,
}

impl Door {
    /// Of a gate that took `before` dB away a moment ago and takes `now` away.
    fn of(gate: &Gate, before: f32, now: f32) -> Self {
        // (A long release never quite comes to its end.)
        const NEAR_DB: f32 = 0.5;
        if now < NEAR_DB {
            Self::Open
        } else if now >= -gate.range_db as f32 - NEAR_DB {
            Self::Closed
        } else if gate.mode != GateMode::Gate {
            Self::Lowering
        } else if now < before {
            Self::Opening
        } else {
            Self::Closing
        }
    }

    fn label(self) -> String {
        match self {
            Self::Open => t!("effects.gate.open"),
            Self::Opening => t!("effects.gate.opening"),
            Self::Closing => t!("effects.gate.closing"),
            Self::Lowering => t!("effects.gate.lowering"),
            Self::Closed => t!("effects.gate.closed"),
        }
    }

    fn colour(self) -> u32 {
        match self {
            Self::Open => color::GO,
            Self::Opening | Self::Closing | Self::Lowering => color::FADE,
            Self::Closed => color::DIM,
        }
    }
}

/// Takes the threshold or ceiling; the flag says that it is still being pulled. It may not reach back into the plot.
pub type WriteLine = Rc<dyn Fn(EffectValue, f64, bool, &mut App)>;

#[derive(Clone, Debug, PartialEq)]
pub struct DynamicsShown {
    /// A compressor, limiter or gate.
    pub kind: EffectKind,
    /// As it plays now, where an effect cue has moved it.
    pub now: Option<EffectKind>,
    /// The bus whose level it goes by now, by name (empty: one that is not there); `None`: its own signal.
    pub key: Option<String>,
    /// The effect is off.
    pub off: bool,
    pub locked: bool,
    /// Whose level is shown; that of several cues is not.
    pub of: Option<MeterOf>,
}

/// The line being pulled: how far (dB) beside it it was taken, and whether it has moved.
struct Pull {
    beside: f64,
    moved: bool,
}

pub struct DynamicsPlot {
    shown: DynamicsShown,
    write: WriteLine,
    pull: Option<Pull>,
    hovered: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    displays: Entity<EffectDisplays>,
    /// What plays now.
    heard: EffectReading,
    reduction: Option<Entity<ReductionMeter>>,
}

impl DynamicsPlot {
    pub fn new(shown: DynamicsShown, write: WriteLine, cx: &mut Context<Self>) -> Self {
        let displays = shared_displays(cx);
        cx.observe(&displays, |this, _, cx| {
            if this.listen(cx) {
                cx.notify();
            }
        })
        .detach();
        let bounds = Rc::default();
        let heard = EffectReading::default();
        Self { shown, write, pull: None, hovered: false, bounds, displays, heard, reduction: None }
    }

    /// Takes what is heard now; whether it looks different.
    fn listen(&mut self, cx: &App) -> bool {
        let of = self.shown.of.as_ref();
        let heard = of.map(|of| self.displays.read(cx).reading(of)).unwrap_or_default();
        let changed = heard != self.heard;
        self.heard = heard;
        changed
    }

    /// Set each time the owner is drawn; what is being pulled stays under the pointer.
    pub fn show(&mut self, mut shown: DynamicsShown, write: WriteLine, cx: &mut Context<Self>) {
        self.write = write;
        if shown.locked {
            self.pull = None;
        }
        if self.pull.is_some()
            && let Some((value, db)) = self.line()
        {
            shown.kind.set_value(value, db);
        }
        self.shown = shown;
        self.reduction = self.shown.of.clone().map(|of| {
            let kept = self.reduction.take();
            let made = of.clone();
            let meter = kept.unwrap_or_else(|| cx.new(|cx| ReductionMeter::new(made, cx)));
            meter.update(cx, |meter, cx| meter.set(of, cx));
            meter
        });
        self.listen(cx);
    }

    /// The threshold or ceiling.
    fn line(&self) -> Option<(EffectValue, f64)> {
        let value = line_value(&self.shown.kind)?;
        Some((value, self.shown.kind.value(value)?))
    }

    fn is_limiter(&self) -> bool {
        matches!(self.shown.kind, EffectKind::Limiter(_))
    }

    /// The level the pointer stands for: a ceiling goes by its height, a threshold by its place across.
    fn level(&self, at: Point<Pixels>) -> f64 {
        let Bounds { origin, size } = self.bounds.get();
        level_at(if self.is_limiter() {
            1.0 - (at.y - origin.y) / size.height.max(px(1.0))
        } else {
            (at.x - origin.x) / size.width.max(px(1.0))
        })
    }

    /// Whether the pointer is at the line.
    fn is_near(&self, at: Point<Pixels>) -> bool {
        let per_db = HEIGHT / (TOP_DB - FLOOR_DB);
        self.line().is_some_and(|(_, db)| (self.level(at) - db).abs() as f32 * per_db <= REACH)
    }

    fn pressed(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        crate::widgets::commit_typing(window, cx);
        let Some((_, db)) = self.line().filter(|_| !self.shown.locked && self.is_near(e.position)) else {
            return;
        };
        self.pull = Some(Pull { beside: self.level(e.position) - db, moved: false });
        cx.notify();
    }

    fn pulled(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (Some(pull), Some((value, before))) = (&self.pull, self.line()) else { return };
        let to = ((self.level(e.position) - pull.beside) * 10.0).round() / 10.0;
        let to = value.clamp_in(self.shown.kind.of(), to);
        if to == before {
            return;
        }
        self.shown.kind.set_value(value, to);
        if let Some(pull) = &mut self.pull {
            pull.moved = true;
        }
        (self.write.clone())(value, to, true, cx);
        cx.notify();
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        if self.pull.take().is_some_and(|pull| pull.moved)
            && let Some((value, db)) = self.line()
        {
            (self.write.clone())(value, db, false, cx);
        }
        cx.notify();
    }

    /// The gate as it plays, if it is one.
    fn gate(&self) -> Option<&Gate> {
        match self.shown.now.as_ref().unwrap_or(&self.shown.kind) {
            EffectKind::Gate(gate) => Some(gate),
            _ => None,
        }
    }

    /// Whether the gate is open; `None` while nothing goes through it.
    fn door(&self, cx: &App) -> Option<Door> {
        let gate = self.gate().filter(|_| !self.shown.off)?;
        let [.., before, last] = self.heard.dynamics.as_ref()?.history[..] else { return None };
        let at = cx.background_executor().now();
        let sounds = self.heard.input.iter().any(|side| side.at(at) > 0.0);
        (sounds || last.reduction_db > 0.0).then(|| Door::of(gate, before.reduction_db, last.reduction_db))
    }

    /// The level at which a gate that is open closes, as it is set; `None` for an expander, which has none of its own.
    fn closing_db(&self) -> Option<f64> {
        match &self.shown.kind {
            EffectKind::Gate(gate) if gate.mode == GateMode::Gate => Some(gate.closing_db()),
            _ => None,
        }
    }

    fn colour(&self) -> u32 {
        if self.shown.off { color::DIM } else { color::PRIMARY }
    }

    /// The curve with its line and point, and the dot on it.
    fn curve(&self, cx: &mut Context<Self>) -> AnyElement {
        let (measured, entity) = (self.bounds.clone(), cx.entity());
        let (kind, now, colour) = (self.shown.kind.clone(), self.shown.now.clone(), self.colour());
        let (line, limiter, pulling) = (self.line(), self.is_limiter(), self.pull.is_some());
        let (heard, off) = (self.heard.heard, self.shown.off);
        let (closing, gate) = (self.closing_db(), self.gate().cloned());
        let last = self.heard.dynamics.as_ref().and_then(|heard| heard.history.last()).copied();
        let cursor = if limiter { CursorStyle::ResizeUpDown } else { CursorStyle::ResizeLeftRight };
        let drawing = canvas(
            move |bounds, _, _| measured.set(bounds),
            move |bounds, _, window, cx| {
                let place = |input: f64, output: f64| {
                    let Bounds { origin, size } = bounds;
                    let (x, y) = (along(input), 1.0 - along(output));
                    point(origin.x + size.width * x, origin.y + size.height * y)
                };
                let (floor, top) = (f64::from(FLOOR_DB), f64::from(TOP_DB));
                paint_line(&[place(floor, floor), place(top, top)], 1.0, rgb(color::LINE_STRONG), window);
                if let Some((_, db)) = line {
                    let ends = if limiter {
                        [place(floor, db), place(top, db)]
                    } else {
                        [place(db, floor), place(db, top)]
                    };
                    paint_line(&ends, 1.0, alpha(colour, 0.45), window);
                }
                let curve = |kind: &EffectKind| -> Vec<Point<Pixels>> {
                    let steps = (floor * 2.0) as i32..=(top * 2.0) as i32;
                    let level = |step| f64::from(step) / 2.0;
                    steps.map(|step| place(level(step), output_db(kind, level(step)))).collect()
                };
                if let (Some(db), EffectKind::Gate(gate)) = (closing, &kind) {
                    paint_line(&[place(db, floor), place(db, top)], 1.0, alpha(colour, 0.2), window);
                    // Between the two levels, and down to where the ways meet.
                    let way = [
                        place(gate.threshold_db, gate.output_db(gate.threshold_db, true)),
                        place(db, gate.output_db(db, true)),
                        place(db, gate.output_db(db, false)),
                    ];
                    paint_line(&way, 1.5, alpha(colour, 0.5), window);
                }
                paint_line(&curve(&kind), 2.0, rgb(colour), window);
                if let Some(now) = &now {
                    paint_line(&curve(now), 1.5, rgb(color::GO), window);
                }
                let at = cx.background_executor().now();
                let loudest = heard.iter().map(|side| side.at(at)).fold(0.0, f32::max);
                let shown = (loudest > 0.0).then(|| level_at(loudest));
                let shown = match (&gate, last) {
                    // Off, it leaves the level as it is.
                    _ if off => shown.map(|level| (level, level, color::DIM)),
                    // Both of the same moment, as a level that falls slowly on the meter is above the gate long after.
                    (Some(gate), Some(last)) if last.level_db > FLOOR_DB => {
                        let level = f64::from(last.level_db);
                        Some((level, gate.lowered_db(level, f64::from(last.reduction_db)), color::FADE))
                    }
                    (Some(_), _) => None,
                    _ => shown
                        .map(|level| (level, output_db(now.as_ref().unwrap_or(&kind), level), color::FADE)),
                };
                if let Some((level, output, colour)) = shown {
                    paint_dot(place(level, output), colour, window);
                }
                if pulling {
                    window.set_window_cursor_style(cursor);
                    // The pull follows the pointer anywhere in the window.
                    let moving = entity.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            // Let go where the window did not hear it: the pull ends there.
                            moving.update(cx, |this, cx| match e.pressed_button {
                                Some(MouseButton::Left) => this.pulled(e, cx),
                                _ => this.released(cx),
                            });
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            entity.update(cx, |this, cx| this.released(cx));
                        }
                    });
                }
            },
        );
        let handle = line.map(|(value, db)| {
            let place = if limiter { db } else { output_db(&self.shown.kind, db) };
            let name = format!("{}: {}", value_label(value), value_text(value, db));
            div()
                .id("dynamics-point")
                .role(Role::Image)
                .aria_label(SharedString::from(name))
                .absolute()
                .left(relative(along(db)))
                .top(relative(1.0 - along(place)))
                .ml(px(-POINT / 2.0))
                .mt(px(-POINT / 2.0))
                .size(px(POINT))
                .rounded(radius::FULL)
                .border_2()
                .border_color(rgb(colour))
                .bg(rgb(if pulling { color::FG } else { color::PANEL_2 }))
                .test_support()
        });
        let read = line.filter(|_| pulling || self.hovered).map(|(value, db)| {
            div()
                .absolute()
                .top(px(3.0))
                .left(px(6.0))
                .text(text::XS)
                .mono()
                .text_color(rgb(color::FG_2))
                .child(value_text(value, db))
        });
        let name = match self.shown.kind {
            EffectKind::Limiter(_) => t!("effects.limiter_plot"),
            EffectKind::Gate(_) => t!("effects.gate_plot"),
            _ => t!("effects.compressor_plot"),
        };
        let door = self.door(cx).map(|door| {
            let told = SharedString::from(door.label());
            div()
                .id("gate-state")
                .role(Role::Label)
                .aria_label(told.clone())
                .absolute()
                // (Below what is read while the threshold is pulled.)
                .top(px(17.0))
                .left(px(6.0))
                .flex()
                .items_center()
                .gap(space(1.0))
                .text(text::XS)
                .text_color(rgb(door.colour()))
                .child(div().flex_none().size(px(6.0)).rounded(radius::FULL).bg(rgb(door.colour())))
                .child(told)
                .test_support()
        });
        let free = !self.shown.locked;
        div()
            .id("dynamics-plot")
            .role(Role::Group)
            .aria_label(SharedString::from(name))
            .test_support()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let hovered = this.is_near(e.position);
                if this.hovered != hovered {
                    this.hovered = hovered;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over && std::mem::take(&mut this.hovered) {
                    cx.notify();
                }
            }))
            .when(free, |this| this.touch_drag())
            .when(free && self.hovered, |this| this.cursor(cursor))
            .relative()
            .flex_none()
            .size(px(HEIGHT))
            .rounded(radius::LG)
            .bg(rgb(color::CANVAS))
            .child(div().absolute().inset_0().overflow_hidden().rounded(radius::LG).children(grid()))
            .child(drawing.absolute().inset_0())
            .children(handle)
            .children(read)
            .children(door)
            .into_any_element()
    }

    /// The levels in and out, and what is taken away between them; one that goes by a bus has the level of that, as it
    /// hears it, in place of its input.
    fn meters(&self) -> impl IntoElement + use<> {
        // (One that is not there has no name.)
        let key_tip = |bus: &str| match bus {
            "" => t!("effects.key"),
            bus => t!("effects.key_tip", bus = bus),
        };
        div()
            .flex()
            .flex_none()
            .h_full()
            .gap(space(1.0))
            .child(match &self.shown.key {
                None => level_pair(self.heard.input, t!("effects.in")).into_any_element(),
                Some(bus) => level_pair(self.heard.heard, t!("effects.key"))
                    .id("dynamics-key")
                    .role(Role::Group)
                    .aria_label(SharedString::from(key_tip(bus)))
                    .with_tip(Tip::new(key_tip(bus)))
                    .test_support()
                    .into_any_element(),
            })
            .children(self.reduction.clone())
            .child(level_pair(self.heard.output, t!("effects.out")))
    }

    /// The last seconds: the level from the bottom, what was taken away from the top, on the reduction meter's scale.
    fn history(&self) -> impl IntoElement + use<> {
        let (heard, off) = (self.heard.dynamics.clone(), self.shown.off);
        let (line, closing, colour) = (self.line(), self.closing_db(), self.colour());
        let drawing = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let height = |share: f32| bounds.bottom() - bounds.size.height * share;
                if let Some(heard) = &heard {
                    paint_history(bounds, heard, off, window);
                }
                for (db, strong) in
                    line.map(|(_, db)| (db, 0.45)).into_iter().chain(closing.map(|db| (db, 0.2)))
                {
                    let y = height(along(db));
                    let ends = [point(bounds.left(), y), point(bounds.right(), y)];
                    paint_line(&ends, 1.0, alpha(colour, strong), window);
                }
            },
        );
        div()
            .id("dynamics-history")
            .role(Role::Group)
            .aria_label(SharedString::from(t!("effects.history")))
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(HEIGHT))
            .rounded(radius::LG)
            .overflow_hidden()
            .bg(rgb(color::CANVAS))
            .child(drawing.absolute().inset_0())
            .test_support()
    }
}

/// The levels of both sides as bars that keep falling between two readings, with what they are at the foot.
pub fn level_pair(sides: [Side; 2], name: String) -> Div {
    let bars = canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            paint_pair(bounds, &sides, window, cx.background_executor().now());
        },
    );
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .child(bars.w(px(METER_WIDTH)).flex_1())
        .child(foot(name))
}

/// What is written below a meter.
pub fn foot(told: impl Into<SharedString>) -> impl IntoElement {
    div()
        .h(px(FOOT))
        .pt(px(2.0))
        .text_size(px(10.0))
        .line_height(px(12.0))
        .text_color(rgb(color::MUTED_FOREGROUND))
        .whitespace_nowrap()
        .child(told.into())
}

fn paint_dot(middle: Point<Pixels>, colour: u32, window: &mut Window) {
    let around = |side: f32| {
        let half = px(side / 2.0);
        Bounds::new(point(middle.x - half, middle.y - half), size(px(side), px(side)))
    };
    window.paint_quad(fill(around(DOT + 3.0), rgb(color::CANVAS)).corner_radii(px((DOT + 3.0) / 2.0)));
    window.paint_quad(fill(around(DOT), rgb(colour)).corner_radii(px(DOT / 2.0)));
}

fn paint_history(bounds: Bounds<Pixels>, heard: &Arc<Dynamics>, off: bool, window: &mut Window) {
    let Bounds { origin, size } = bounds;
    let across = |i: usize| origin.x + size.width * (i as f32 / (HISTORY - 1) as f32);
    let moments = || heard.history.iter().enumerate();
    let levels: Vec<_> = moments()
        .map(|(i, now)| point(across(i), bounds.bottom() - size.height * share_of(now.level_db)))
        .collect();
    paint_area(&levels, bounds.bottom(), alpha(color::DIM, 0.35), window);
    let taken: Vec<_> = moments()
        .map(|(i, now)| point(across(i), origin.y + size.height * taken_share(now.reduction_db)))
        .collect();
    let colour = if off { color::DIM } else { color::FADE };
    paint_area(&taken, origin.y, alpha(colour, 0.30), window);
    if heard.history.iter().any(|now| now.reduction_db > 0.0) {
        paint_line(&taken, 1.0, alpha(colour, 0.9), window);
    }
}

/// Lines every 12 dB both ways, every other with its number at the right, where the curve is not.
fn grid() -> impl Iterator<Item = AnyElement> {
    [0.0, -12.0, -24.0, -36.0, -48.0].into_iter().flat_map(|db: f64| {
        let (share, faint) = (along(db), alpha(color::LINE_STRONG, 0.4));
        let across = div().absolute().left_0().right_0().top(relative(1.0 - share)).h(px(1.0)).bg(faint);
        let up = div().absolute().top_0().bottom_0().left(relative(share)).w(px(1.0)).bg(faint);
        let label = (db % 24.0 == 0.0).then(|| {
            div()
                .absolute()
                .right(px(3.0))
                .top(relative(1.0 - share))
                .mt(px(1.0))
                .text_size(px(10.0))
                .line_height(px(12.0))
                .text_color(rgb(color::DIM))
                .font_family(font::MONO)
                .child(format!("{db}").replace('-', "\u{2212}"))
        });
        [Some(across), Some(up), label].into_iter().flatten().map(IntoElement::into_any_element)
    })
}

impl Render for DynamicsPlot {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.shown.of.is_some();
        div()
            .flex()
            .h(px(HEIGHT + if live { FOOT } else { 0.0 }))
            .gap(space(2.0))
            .child(self.curve(cx))
            .children(live.then(|| self.meters()))
            .children(live.then(|| self.history()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gate_is_open_closed_or_on_its_way() {
        let gate = Gate { range_db: -30.0, ..Gate::default() };
        let of = |before, now| Door::of(&gate, before, now);
        assert_eq!([of(30.0, 0.0), of(0.0, 30.0), of(30.0, 29.8)], [Door::Open, Door::Closed, Door::Closed]);
        assert_eq!([of(30.0, 12.0), of(3.0, 12.0)], [Door::Opening, Door::Closing]);
        let silent = Gate { range_db: -80.0, ..gate.clone() };
        assert_eq!(Door::of(&silent, 80.0, 80.0), Door::Closed);
        let expander = Gate { mode: GateMode::Exp2, ..gate };
        assert_eq!(
            [(12.0, 12.0), (30.0, 12.0)].map(|(before, now)| Door::of(&expander, before, now)),
            [Door::Lowering; 2]
        );
        assert_eq!(Door::of(&expander, 12.0, 30.0), Door::Closed);
        // It keeps nothing back.
        assert_eq!(Door::of(&Gate { range_db: 0.0, ..silent }, 0.0, 0.0), Door::Open);
    }

    #[test]
    fn a_place_is_a_level() {
        assert_eq!((along(-60.0), along(6.0)), (0.0, 1.0));
        for db in [-48.0, -12.5, 0.0] {
            assert!((level_at(along(db)) - db).abs() < 1e-4, "{db}");
        }
    }
}
