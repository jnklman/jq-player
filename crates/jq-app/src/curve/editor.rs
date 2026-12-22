//! The editor of a fade's curve, a popover: in what the fade is even (its domain), its shape (a made one or drawn),
//! curves stored in the cue libraries, and the curve itself, on which it is drawn: points to pull, two handles at each
//! that say how steep it is there, and the line between them, which bends where it is pulled. A made shape becomes a
//! drawn one as soon as something is pulled.
//!
//! What is done is written at once (a pull where it ends, so it is one step of the undo history); the curve shown is
//! the one the owner has, so undo shows here too.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::component::Disableable;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, CursorStyle, DismissEvent, DispatchPhase, Div, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Render, Role, ScrollHandle, SharedString, Subscription, TestSupportExt,
    Window, canvas, div, point, px, rgb, size,
};
use jq_show::{CURVE_POINTS_MAX, CurvePoint, FadeCurve, FadeDomain, FadeShape, SILENCE_DB};
use uuid::Uuid;

use super::button::{CurveHooks, CurveSpec, thumbnail};
use super::edit::{self, Side};
use super::morph::{Morph, Pose};
use super::plot::{Frame, paint_handle, paint_line, paint_point, paint_under};
use super::{DOMAINS, Way, curve_text, domain_hint, domain_text, level_of, presets, shape_text, share_of};
use crate::assets::Icon;
use crate::format::{db, number};
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, radius, space, text};
use crate::widgets::{
    Button, Choice, NumberField, NumberSpec, Tip, TipExt, Toggle, ToggleLook, focus_outline, focus_visible,
    ghost, hint, icon, outline, outline_content, primary, scrolling_panel, select, text_input,
    toggle_group_with,
};

/// The popover's width.
pub const WIDTH: f32 = 424.0;
/// About its height, by which the side it opens on is chosen.
pub const HEIGHT: f32 = 590.0;
/// The key context of the drawn curve while it has the focus: it keeps the arrow keys and Delete.
pub const PLOT_CONTEXT: &str = "CurvePlot";

/// The drawn curve's box and the room for the axes in it.
const PLOT: (f32, f32) = (WIDTH - 34.0, 212.0);
const LEFT: f32 = 44.0;
const TOP: f32 = 8.0;
const BOTTOM: f32 = 20.0;
const RIGHT: f32 = 8.0;
/// How near (px) the pointer has to be to a point, a handle or the line.
const REACH: f32 = 9.0;

/// What is being pulled, with the points as they were.
#[derive(Clone, Debug)]
struct Pull {
    what: Grip,
    from: Vec<CurvePoint>,
    /// Where it began, in shares.
    start: [f64; 2],
    /// It moved; a mere click changes nothing.
    moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    Point(usize),
    Handle(usize, Side),
    /// The line after this point, grabbed there along it.
    Line(usize, f64),
}

/// The name for a new preset being typed, and the library it goes into (`None`: a new one).
struct Naming {
    name: Entity<InputState>,
    library: Option<Uuid>,
    _subscription: Subscription,
}

pub struct CurveEditor {
    spec: CurveSpec,
    hooks: CurveHooks,
    store: Entity<Store>,
    curve: FadeCurve,
    pull: Option<Pull>,
    /// The line is still on its way to the shape chosen last.
    morph: Option<Morph>,
    /// The point whose handles are shown.
    selected: Option<usize>,
    /// The points last drawn, which "Custom" brings back after a look at a made shape.
    drawn: Option<Vec<CurvePoint>>,
    /// The share of the time under the pointer.
    hovered: Option<f64>,
    naming: Option<Naming>,
    time: Entity<NumberField>,
    level: Entity<NumberField>,
    focus: FocusHandle,
    plot_focus: FocusHandle,
    plot: Rc<Cell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    _observe: Subscription,
}

impl EventEmitter<DismissEvent> for CurveEditor {}

impl Focusable for CurveEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CurveEditor {
    pub fn new(
        spec: CurveSpec,
        hooks: CurveHooks,
        store: Entity<Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let curve = spec.way.fitted((hooks.read)(cx).unwrap_or_else(|| spec.default.clone()));
        let this = cx.entity().downgrade();
        let mut field = |name: String, write: fn(&mut Self, Option<f64>, &mut Context<Self>)| {
            let this = this.clone();
            cx.new(|cx| {
                let mut field = NumberField::new(name, NumberSpec::default(), window, cx);
                field.set_height(space(7.0));
                field.on_change(move |value, _, cx| {
                    let _ = this.update(cx, |this, cx| write(this, value, cx));
                });
                field
            })
        };
        let time = field(t!("curve.point_time"), Self::set_time);
        let level = field(t!("curve.point_level"), Self::set_level);
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            spec,
            hooks,
            store,
            curve,
            pull: None,
            morph: None,
            selected: None,
            drawn: None,
            hovered: None,
            naming: None,
            time,
            level,
            focus: cx.focus_handle(),
            plot_focus: cx.focus_handle().tab_stop(true),
            plot: Rc::default(),
            scroll: ScrollHandle::new(),
            _observe: observe,
        }
    }

    fn way(&self) -> Way {
        self.spec.way
    }

    fn levels(&self) -> bool {
        self.way() != Way::Value
    }

    fn points(&self) -> Vec<CurvePoint> {
        self.curve.shape.points(self.way().rising())
    }

    /// The curve as the owner has it.
    fn owned(&self, cx: &App) -> Option<FadeCurve> {
        (self.hooks.read)(cx).map(|curve| self.way().fitted(curve))
    }

    /// `curve` from now on, written where it is another one.
    fn set(&mut self, curve: FadeCurve, cx: &mut Context<Self>) {
        let curve = self.way().fitted(curve);
        if let FadeShape::Custom(points) = &curve.shape {
            self.drawn = Some(points.clone());
        }
        if self.curve != curve || self.owned(cx).as_ref() != Some(&curve) {
            self.curve = curve.clone();
            (self.hooks.write)(curve, cx);
        }
        cx.notify();
    }

    /// As [`Self::set`], for another curve chosen whole: the line moves there from where it is.
    fn morph_to(&mut self, curve: FadeCurve, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        self.morph = Some(Morph::new(self.pose(now, cx), now));
        self.set(curve, cx);
    }

    /// The curve as it is painted at `now`.
    fn pose(&self, now: Instant, cx: &App) -> Pose {
        let there = Pose::of(&self.curve.shape, self.way());
        match self.morph.as_ref().filter(|morph| morph.moves(now, cx)) {
            Some(morph) => morph.pose(there, now),
            None => there,
        }
    }

    /// The curve changed by hand: it is no preset's any more.
    fn set_shape(&mut self, shape: FadeShape, cx: &mut Context<Self>) {
        self.set(FadeCurve::new(self.curve.domain, shape), cx);
    }

    fn set_points(&mut self, points: Vec<CurvePoint>, cx: &mut Context<Self>) {
        self.set_shape(FadeShape::Custom(points), cx);
    }

    fn choose_shape(&mut self, shape: &FadeShape, cx: &mut Context<Self>) {
        self.selected = None;
        let shape = match shape {
            FadeShape::Custom(_) => match &self.curve.shape {
                FadeShape::Custom(_) => return,
                _ => FadeShape::Custom(self.drawn.clone().unwrap_or_else(|| self.points())),
            },
            shape => shape.clone(),
        };
        self.morph_to(FadeCurve::new(self.curve.domain, shape), cx);
    }

    /// Which point is selected, if it can be moved.
    fn inner(&self) -> Option<usize> {
        self.selected.filter(|at| edit::is_inner(&self.points(), *at))
    }

    fn set_time(&mut self, value: Option<f64>, cx: &mut Context<Self>) {
        if let (Some(at), Some(value)) = (self.inner(), value) {
            let points = self.points();
            let x = value / self.secs().unwrap_or(100.0);
            self.set_points(edit::move_point(&points, at, x, points[at].y), cx);
        }
    }

    fn set_level(&mut self, value: Option<f64>, cx: &mut Context<Self>) {
        let Some(at) = self.inner() else { return };
        let up = match value {
            Some(value) if self.levels() => share_of(self.curve.domain, value, self.spec.floor_db),
            Some(value) => value / 100.0,
            None => 0.0,
        };
        let points = self.points();
        self.set_points(edit::move_point(&points, at, points[at].x, self.up(up)), cx);
    }

    /// The share of the way at the height `y`, or the height at that share.
    fn up(&self, y: f64) -> f64 {
        if self.way().rising() { y } else { 1.0 - y }
    }

    fn secs(&self) -> Option<f64> {
        self.spec.secs.filter(|secs| *secs > 0.0)
    }

    fn add_point(&mut self, cx: &mut Context<Self>) {
        let points = self.points();
        // In the widest stretch.
        let widest = points.windows(2).map(|two| (two[1].x - two[0].x, (two[0].x + two[1].x) / 2.0));
        let Some((_, x)) = widest.max_by(|one, other| one.0.total_cmp(&other.0)) else { return };
        if let Some((points, at)) = edit::add_point(&points, x) {
            self.selected = Some(at);
            self.set_points(points, cx);
        }
    }

    fn remove_point(&mut self, cx: &mut Context<Self>) {
        if let Some(at) = self.inner() {
            self.selected = None;
            self.set_points(edit::remove_point(&self.points(), at), cx);
        }
    }

    /// Selects the next (or previous) point that can be moved.
    fn step_point(&mut self, by: isize, cx: &mut Context<Self>) {
        let inner = self.points().len().saturating_sub(2) as isize;
        if inner > 0 {
            let at = self.inner().map_or(if by > 0 { 0 } else { inner - 1 }, |at| at as isize - 1 + by);
            self.selected = Some(at.rem_euclid(inner) as usize + 1);
            cx.notify();
        }
    }

    fn frame(&self) -> Frame {
        Frame { bounds: self.plot.get(), way: self.way() }
    }

    /// The points whose handles are shown: with only the ends both, else the selected one.
    fn shows_handles(&self, points: &[CurvePoint]) -> Vec<usize> {
        if points.len() == 2 { vec![0, 1] } else { self.selected.into_iter().collect() }
    }

    /// What is under the pointer; handles are above points, these above the line.
    fn grip_at(&self, at: Point<Pixels>) -> Option<Grip> {
        let (frame, points) = (self.frame(), self.points());
        let away = |place: Point<Pixels>| f32::from(place.x - at.x).hypot(f32::from(place.y - at.y));
        let near = |place: Point<Pixels>| away(place) <= REACH;
        let handles = self.shows_handles(&points).into_iter().flat_map(|i| {
            let point = points[i];
            let before = (i > 0).then_some((Side::Before, point.before));
            let after = (i + 1 < points.len()).then_some((Side::After, point.after));
            [before, after].into_iter().flatten().map(move |(side, handle)| (i, side, handle))
        });
        // One that lies in its point leaves the pull to the point.
        let handle = handles
            .filter(|(i, _, handle)| {
                let (tip, own) = (frame.tip(&points[*i], *handle), frame.place(points[*i].x, points[*i].y));
                near(tip) && (!edit::is_inner(&points, *i) || f32::from((tip - own).x.abs()) > 3.0)
            })
            .min_by(|one, other| {
                let far = |(i, _, handle): &(usize, Side, [f64; 2])| away(frame.tip(&points[*i], *handle));
                far(one).total_cmp(&far(other))
            });
        if let Some((i, side, _)) = handle {
            return Some(Grip::Handle(i, side));
        }
        let inner = (0..points.len()).filter(|i| near(frame.place(points[*i].x, points[*i].y)));
        if let Some(point) = inner.min_by(|one, other| {
            let far = |i: usize| away(frame.place(points[i].x, points[i].y));
            far(*one).total_cmp(&far(*other))
        }) {
            return Some(Grip::Point(point));
        }
        let [x, _] = frame.shares(at);
        // The nearest dot of the line, as a steep one passes the pointer sideways.
        let line = frame.line(&self.curve.shape);
        let on_line = line.into_iter().any(near);
        let (stretch, u) = edit::stretch_at(&points, x.clamp(0.0, 1.0))?;
        on_line.then_some(Grip::Line(stretch, u))
    }

    fn pressed(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.plot_focus.focus(window, cx);
        self.morph = None;
        let grip = self.grip_at(e.position);
        let points = self.points();
        let start = self.frame().shares(e.position);
        if e.click_count == 2 && !matches!(grip, Some(Grip::Point(_) | Grip::Handle(..))) {
            if let Some((added, at)) = edit::add_point(&points, start[0].clamp(0.0, 1.0)) {
                let [x, y] = start;
                // On the line it stays there; elsewhere the line comes to it.
                let moved = if grip.is_none() { edit::move_point(&added, at, x, y) } else { added };
                self.selected = Some(at);
                self.set_points(moved, cx);
            }
            return;
        }
        match grip {
            Some(Grip::Point(at)) => self.selected = Some(at),
            Some(Grip::Handle(..)) => {}
            _ => self.selected = None,
        }
        self.pull = grip
            .filter(|grip| !matches!(grip, Grip::Point(at) if !edit::is_inner(&points, *at)))
            .map(|what| Pull { what, from: points, start, moved: false });
        cx.notify();
    }

    fn pulled(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let [x, y] = self.frame().shares(e.position);
        let Some(pull) = &mut self.pull else { return };
        let by = [x - pull.start[0], y - pull.start[1]];
        let from = &pull.from;
        let points = match pull.what {
            Grip::Point(at) => edit::move_point(from, at, from[at].x + by[0], from[at].y + by[1]),
            Grip::Handle(at, side) => {
                let was = if side == Side::Before { from[at].before } else { from[at].after };
                edit::move_handle(from, at, side, [was[0] + by[0], was[1] + by[1]])
            }
            Grip::Line(at, u) => edit::bend(from, at, u, by),
        };
        pull.moved |= by != [0.0, 0.0];
        if pull.moved {
            self.curve = FadeCurve::new(self.curve.domain, FadeShape::Custom(points));
        }
        cx.notify();
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        if self.pull.take().is_some_and(|pull| pull.moved) {
            let curve = self.curve.clone();
            self.set(curve, cx);
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = &e.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let step = if modifiers.shift { 0.1 } else { 0.01 };
        let by = match e.keystroke.key.as_str() {
            "left" => [-step, 0.0],
            "right" => [step, 0.0],
            "up" => [0.0, step],
            "down" => [0.0, -step],
            "delete" | "backspace" => {
                self.remove_point(cx);
                cx.stop_propagation();
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        let Some(at) = self.inner() else { return self.step_point(1, cx) };
        let points = self.points();
        let y = points[at].y + if self.way().rising() { by[1] } else { -by[1] };
        self.set_points(edit::move_point(&points, at, points[at].x + by[0], y), cx);
    }

    fn time_text(&self, x: f64) -> String {
        match self.secs() {
            Some(secs) => format!("{} s", number(x * secs, Some(if secs < 10.0 { 2 } else { 1 }))),
            None => format!("{} %", number(x * 100.0, Some(0))),
        }
    }

    /// The level (or the share of the way, of what is no level) at the share `way` of the way.
    fn level_text(&self, way: f64) -> String {
        if !self.levels() {
            return format!("{} %", number(way * 100.0, Some(0)));
        }
        let level = level_of(self.curve.domain, self.up(way), self.spec.floor_db);
        db(Some(level).filter(|level| *level > SILENCE_DB))
    }

    fn head(&self) -> Div {
        let shown = match self.hovered {
            Some(x) => {
                let way = self.curve.shape.at(x, self.way().rising());
                format!("{} · {}", self.time_text(x), self.level_text(way))
            }
            None => self.secs().map(|secs| format!("{} s", number(secs, None))).unwrap_or_default(),
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space(2.0))
            .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(self.spec.name.clone()))
            .child(
                div().flex_none().mono().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(shown),
            )
    }

    fn domains(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let items = DOMAINS.map(|domain| Toggle { value: domain, label: domain_text(domain).into() }).into();
        let this = cx.entity().downgrade();
        let choose = move |domain: FadeDomain, _: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                let shape = this.curve.shape.clone();
                this.set(FadeCurve::new(domain, shape), cx);
            });
        };
        let look = ToggleLook { small: true, disabled: false };
        let group =
            toggle_group_with("curve-domain", items, Some(self.curve.domain), look, choose, window, cx);
        div()
            .flex()
            .flex_col()
            .gap(space(1.0))
            .child(div().flex().child(group.aria_label(t!("curve.domain"))))
            .child(hint(domain_hint(self.curve.domain)))
    }

    /// The shapes as small drawings, side by side.
    fn shapes(&self, cx: &mut Context<Self>) -> Div {
        let way = self.way();
        let drawn = match &self.curve.shape {
            FadeShape::Custom(points) => points.clone(),
            _ => self.drawn.clone().unwrap_or_else(|| self.points()),
        };
        let mut shapes = vec![FadeShape::Linear, FadeShape::SCurve, FadeShape::EaseIn, FadeShape::EaseOut];
        if way == Way::Level {
            shapes.push(FadeShape::SlowTop);
            // Offered only where it is in use, so an old show keeps it.
            if self.curve.shape == FadeShape::SlowBottom {
                shapes.push(FadeShape::SlowBottom);
            }
        }
        shapes.push(FadeShape::Custom(drawn));
        let tiles = shapes.into_iter().enumerate().map(|(i, shape)| {
            let chosen = std::mem::discriminant(&shape) == std::mem::discriminant(&self.curve.shape);
            let label: SharedString = shape_text(&shape).into();
            let content = div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(space(0.5))
                .py(space(1.0))
                .child(thumbnail(shape.clone(), way, 40.0, 22.0))
                .child(
                    // On two lines where the tiles are narrow.
                    div()
                        .w_full()
                        .text_center()
                        .whitespace_normal()
                        .text_size(px(11.0))
                        .line_height(px(13.0))
                        .child(label.clone()),
                );
            let choose = cx.listener(move |this, _, _, cx| this.choose_shape(&shape, cx));
            outline(("curve-shape", i), true)
                .flex_1()
                .min_w_0()
                .px(space(0.5))
                .toggled(chosen)
                .accessibility_label(label)
                .when(chosen, |this| this.bg(rgb(color::MODE)).border_color(rgb(color::PRIMARY)))
                .child(content)
                .on_click(choose)
        });
        div().flex().gap(space(1.0)).children(tiles)
    }

    /// The libraries' curves to take, library by library, and what can be done with the one in use.
    fn presets(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (way, store) = (self.way(), self.store.clone());
        let all = presets::all(&store, cx);
        let changed = presets::changed(&self.curve, way, &store, cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        for (row, group) in all.chunk_by(|one, other| one.library == other.library).enumerate() {
            let chips = group.iter().enumerate().map(|(i, preset)| {
                let id =
                    |curve: &FadeCurve| curve.preset.as_ref().map(|from| (from.library, from.preset.clone()));
                let chosen = id(&preset.curve) == id(&self.curve) && changed.is_none();
                let label: SharedString = preset.name().to_owned().into();
                let content = div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space(1.0))
                    .text(text::XS)
                    .child(thumbnail(preset.curve.shape.clone(), way, 18.0, 12.0))
                    .child(div().min_w_0().truncate().child(label.clone()));
                let curve = preset.curve.clone();
                outline(SharedString::from(format!("curve-preset-{row}-{i}")), true)
                    .min_h(space(6.5))
                    .max_w(px(180.0))
                    .px(space(1.5))
                    .rounded(radius::MD)
                    .toggled(chosen)
                    .accessibility_label(label)
                    .when(chosen, |this| this.bg(rgb(color::MODE)).border_color(rgb(color::PRIMARY)))
                    .child(content)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = None;
                        this.morph_to(curve.clone(), cx);
                    }))
            });
            let chips = div().flex().flex_wrap().gap(space(1.0)).children(chips);
            let library = div()
                .text_size(px(11.0))
                .line_height(px(16.0))
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(group[0].library.clone());
            rows.push(div().flex().flex_col().gap(space(0.5)).child(library).child(chips).into_any_element());
        }
        if let (Some(now), Some(from)) = (changed, &self.curve.preset) {
            let update = small("curve-update", t!("curve.update"), true)
                .on_click(cx.listener(move |this, _, _, cx| this.morph_to(now.clone(), cx)));
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(space(2.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text(text::XS)
                            .text_color(rgb(color::FADE_SOFT))
                            .child(t!("curve.changed", name = from.name.as_str())),
                    )
                    .child(update)
                    .into_any_element(),
            );
        }
        rows.push(if self.naming.is_some() {
            self.naming_row(cx).into_any_element()
        } else {
            self.preset_buttons(window, cx).into_any_element()
        });
        div().flex().flex_col().gap(space(1.5)).children(rows)
    }

    fn preset_buttons(&self, _: &mut Window, cx: &mut Context<Self>) -> Div {
        let store = &self.store;
        let own = presets::own(store, cx);
        // One that is there, in a library that can be changed.
        let known = |from: &jq_show::CurveRef| {
            store.read(cx).libraries().is_some_and(|libraries| libraries.curve(from).is_some())
        };
        let from = self.curve.preset.clone();
        let mine = from.filter(|from| own.iter().any(|(id, _)| *id == from.library) && known(from));
        let can_store = store.read(cx).libraries().is_some_and(|libraries| libraries.dir().is_some());
        let store_as = small("curve-store", t!("curve.store"), can_store)
            .on_click(cx.listener(|this, _, window, cx| this.start_naming(window, cx)));
        let delete = mine.map(|from| {
            let store = store.clone();
            small("curve-delete", t!("curve.delete"), true)
                .on_click(move |_, _, cx| presets::delete(&store, from.clone(), cx))
        });
        div().flex().gap(space(1.0)).ml(space(-2.0)).child(store_as).children(delete)
    }

    fn start_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let own = presets::own(&self.store, cx);
        let library = presets::target(&own, &self.store, cx);
        // Under its own name again is how a preset is changed.
        let from = self.curve.preset.as_ref().map(|from| from.name.clone()).unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(from));
        name.update(cx, |name, cx| {
            name.focus(window, cx);
            name.select_all(window, cx);
        });
        let subscription =
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.store_preset(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            });
        self.naming = Some(Naming { name, library, _subscription: subscription });
        cx.notify();
    }

    fn store_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(naming) = &self.naming else { return };
        let (name, library) = (naming.name.read(cx).value().trim().to_owned(), naming.library);
        if name.is_empty() {
            return;
        }
        if let Some(curve) = presets::save(&self.store.clone(), library, &name, self.curve.clone(), cx) {
            self.naming = None;
            self.focus.focus(window, cx);
            self.set(curve, cx);
        }
    }

    fn naming_row(&self, cx: &mut Context<Self>) -> Div {
        let Some(naming) = &self.naming else { return div() };
        let own = presets::own(&self.store, cx);
        let name = naming.name.read(cx).value().trim().to_owned();
        let replaces = presets::all(&self.store, cx).iter().any(|preset| {
            preset.name() == name && preset.curve.preset.as_ref().map(|from| from.library) == naming.library
        });
        // With one library, or none yet, there is nothing to choose.
        let library = (own.len() > 1).then(|| {
            let choices = own.iter().map(|(id, name)| Choice::new(Some(*id), name.clone())).collect();
            let this = cx.entity().downgrade();
            let choose = move |library, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    if let Some(naming) = &mut this.naming {
                        naming.library = library;
                    }
                    cx.notify();
                });
            };
            let select =
                select("curve-library", choices, &naming.library, false, t!("curve.library"), choose);
            div().w(space(32.0)).flex_none().child(select)
        });
        let label = if replaces { t!("curve.replace") } else { t!("curve.store_button") };
        let store = primary("curve-store-now")
            .min_h(space(8.0))
            .px(space(3.0))
            .accessibility_label(label.clone())
            .disabled(name.is_empty())
            .child(outline_content().child(label))
            .on_click(cx.listener(|this, _, window, cx| this.store_preset(window, cx)));
        let cancel = small("curve-store-cancel", t!("common.cancel"), true).on_click(cx.listener(
            |this, _, window, cx| {
                this.naming = None;
                this.focus.focus(window, cx);
                cx.notify();
            },
        ));
        let input = text_input(&naming.name, false).aria_label(t!("curve.preset_name"));
        div()
            .flex()
            .items_center()
            .gap(space(1.5))
            .child(div().flex_1().min_w_0().child(input))
            .children(library)
            .child(store)
            .child(cancel)
    }

    /// The axes' marks: levels where the domain puts them, and four steps of time.
    fn axes(&self) -> Vec<AnyElement> {
        let (width, height) = (PLOT.0 - LEFT - RIGHT, PLOT.1 - TOP - BOTTOM);
        let mark = || {
            div()
                .absolute()
                .text_size(px(10.0))
                .line_height(px(12.0))
                .text_color(rgb(color::DIM))
                .font_family(crate::theme::font::MONO)
        };
        let floor = self.spec.floor_db;
        let levels: Vec<(f64, String)> = if self.levels() {
            let mut shown: Vec<(f64, String)> = vec![(0.0, "−∞".to_owned())];
            let marks = [0.0, -3.0, -6.0, -12.0, -20.0, -30.0, -40.0, -50.0, -60.0, -80.0, -100.0];
            for level in marks.into_iter().filter(|level| *level > floor) {
                let up = share_of(self.curve.domain, level, floor);
                // Where there is room between the marks.
                if shown.iter().all(|(other, _)| (other - up).abs() * f64::from(height) >= 14.0) {
                    shown.push((up, number(level, Some(0)).replace('-', "\u{2212}")));
                }
            }
            shown
        } else {
            [0.0, 0.5, 1.0].map(|up| (up, format!("{} %", up * 100.0))).into()
        };
        let mut found: Vec<AnyElement> = Vec::new();
        for (up, label) in levels {
            let y = TOP + (1.0 - up as f32) * height;
            let line = div().absolute().left(px(LEFT)).top(px(y)).w(px(width)).h(px(1.0));
            found.push(line.bg(alpha(color::LINE_STRONG, 0.6)).into_any_element());
            found.push(
                mark()
                    .left_0()
                    .w(px(LEFT - 8.0))
                    .top(px(y - 6.0))
                    .text_align(gpui_kit::TextAlign::Right)
                    .whitespace_nowrap()
                    .child(label)
                    .into_any_element(),
            );
        }
        for step in 0..=4u8 {
            let x = f64::from(step) / 4.0;
            let left = LEFT + x as f32 * width;
            let line = div().absolute().left(px(left)).top(px(TOP)).w(px(1.0)).h(px(height));
            found.push(line.bg(alpha(color::LINE_STRONG, 0.35)).into_any_element());
            let (at, align) = match step {
                0 => (left, gpui_kit::TextAlign::Left),
                4 => (left - 60.0, gpui_kit::TextAlign::Right),
                _ => (left - 30.0, gpui_kit::TextAlign::Center),
            };
            let label = match self.secs() {
                Some(secs) => {
                    number((x * secs * 100.0).round() / 100.0, None) + if step == 4 { " s" } else { "" }
                }
                None => format!("{} %", number(x * 100.0, Some(0))),
            };
            let mark = mark().left(px(at)).w(px(60.0)).top(px(TOP + height + 5.0)).text_align(align);
            found.push(mark.child(label).into_any_element());
        }
        found
    }

    fn plot(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let now = cx.background_executor().now();
        self.morph = self.morph.take().filter(|morph| morph.moves(now, cx));
        if self.morph.is_some() {
            window.request_animation_frame();
        }
        let pose = self.pose(now, cx);
        let points = pose.points.clone();
        let (way, selected, handles) = (self.way(), self.selected, self.shows_handles(&points));
        let (measured, entity, pulling) = (self.plot.clone(), cx.entity(), self.pull.is_some());
        let hovered = self.hovered;
        let drawing = canvas(
            move |bounds, _, _| {
                let inner = Bounds::new(
                    point(bounds.origin.x + px(LEFT), bounds.origin.y + px(TOP)),
                    size(bounds.size.width - px(LEFT + RIGHT), bounds.size.height - px(TOP + BOTTOM)),
                );
                measured.set(inner);
                inner
            },
            move |_, inner, window, _| {
                let frame = Frame { bounds: inner, way };
                let line = frame.dots(&pose.line);
                paint_under(&frame, &line, window);
                paint_line(&line, 2.0, color::FADE, window);
                for i in handles {
                    let point = &points[i];
                    let from = frame.place(point.x, point.y);
                    if i > 0 {
                        paint_handle(from, frame.tip(point, point.before), window);
                    }
                    if i + 1 < points.len() {
                        paint_handle(from, frame.tip(point, point.after), window);
                    }
                }
                for (i, point) in points.iter().enumerate() {
                    let end = i == 0 || i + 1 == points.len();
                    paint_point(frame.place(point.x, point.y), end, selected == Some(i), window);
                }
                if let Some(x) = hovered.filter(|_| !pulling) {
                    let at = frame.place(x, pose.at(x));
                    let down = point(at.x, inner.bottom());
                    paint_line(&[at, down], 1.0, color::DIM, window);
                }
                if pulling {
                    window.set_window_cursor_style(CursorStyle::ClosedHand);
                    // The pull follows the pointer anywhere in the window.
                    let moving = entity.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            moving.update(cx, |this, cx| this.pulled(e, cx));
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            entity.update(cx, |this, cx| this.released(cx));
                        }
                    });
                }
            },
        )
        .absolute()
        .inset_0();
        let ring = focus_visible(&self.plot_focus, window, cx);
        let name = t!("curve.plot", curve = curve_text(&self.curve, self.levels()));
        div()
            .id("curve-plot")
            .test_support()
            .role(Role::Group)
            .aria_label(name)
            .key_context(PLOT_CONTEXT)
            .track_focus(&self.plot_focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let [x, _] = this.frame().shares(e.position);
                let hovered = Some(x.clamp(0.0, 1.0));
                if this.hovered != hovered {
                    this.hovered = hovered;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over {
                    this.hovered = None;
                    cx.notify();
                }
            }))
            .touch_drag()
            .relative()
            .flex_none()
            .w(px(PLOT.0))
            .h(px(PLOT.1))
            .rounded(radius::LG)
            .bg(rgb(color::CANVAS))
            .children(self.axes())
            .child(drawing)
            .when(ring, |this| this.child(focus_outline(radius::LG, 1.0)))
    }

    /// The selected point in numbers, or how to draw; adding and removing points.
    fn point_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let points = self.points();
        let room = points.len() < CURVE_POINTS_MAX;
        let on_add = cx.listener(|this, _, _, cx| this.add_point(cx));
        let row = div().flex().items_center().gap(space(1.5)).min_h(space(7.0));
        let Some(at) = self.inner() else {
            let add = small("curve-add", t!("curve.add_point"), room).on_click(on_add);
            return row.child(div().flex_1().min_w_0().child(hint(t!("curve.draw_hint")))).child(add);
        };
        let point = points[at];
        let secs = self.secs();
        self.time.update(cx, |field, cx| {
            let (max, step, unit) = secs.map_or((100.0, 1.0, "%"), |secs| (secs, 0.1, "s"));
            let spec = NumberSpec { min: Some(0.0), max: Some(max), step, ..NumberSpec::default() };
            field.set_name(t!("curve.point_time"), cx);
            field.configure(spec, Some(unit.into()), SharedString::default(), window, cx);
            field.show(Some((point.x * max * 1000.0).round() / 1000.0), false, window, cx);
        });
        let (levels, up) = (self.levels(), self.up(point.y));
        let level = level_of(self.curve.domain, up, self.spec.floor_db);
        self.level.update(cx, |field, cx| {
            let (min, max) = if levels { (None, 0.0) } else { (Some(0.0), 100.0) };
            let spec = NumberSpec { min, max: Some(max), step: 1.0, integer: false, optional: levels };
            let (unit, empty) = if levels { ("dB", "−∞") } else { ("%", "") };
            let shown = if levels { Some(level).filter(|db| *db > SILENCE_DB) } else { Some(up * 100.0) };
            field.set_name(t!("curve.point_level"), cx);
            field.configure(spec, Some(unit.into()), empty.into(), window, cx);
            field.show(shown.map(|shown| (shown * 100.0).round() / 100.0), false, window, cx);
        });
        let kinds = vec![
            Toggle { value: false, label: t!("curve.smooth").into() },
            Toggle { value: true, label: t!("curve.corner").into() },
        ];
        let this = cx.entity().downgrade();
        let choose = move |corner: bool, _: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                if let Some(at) = this.inner() {
                    this.set_points(edit::set_corner(&this.points(), at, corner), cx);
                }
            });
        };
        let look = ToggleLook { small: true, disabled: false };
        let kind = toggle_group_with("curve-corner", kinds, Some(point.corner), look, choose, window, cx);
        // Beside the numbers there is no room for words.
        let add = glyph("curve-add", Icon::Plus, room, t!("curve.add_point"))
            .on_click(on_add)
            .with_tip(Tip::new(t!("curve.add_point")));
        let remove = glyph("curve-remove", Icon::Trash, true, t!("curve.remove_point"))
            .on_click(cx.listener(|this, _, _, cx| this.remove_point(cx)))
            .with_tip(Tip::new(t!("curve.remove_point")));
        row.child(div().flex_none().w(px(92.0)).child(self.time.clone()))
            .child(div().flex_none().w(px(92.0)).child(self.level.clone()))
            .child(kind)
            .child(div().ml_auto().flex().child(add).child(remove))
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let listen = self.hooks.listen.clone().map(|listen| {
            small("curve-listen", t!("curve.listen"), true).on_click(move |_, _, cx| listen(cx))
        });
        let mirror = self.hooks.mirror.clone().map(|mirror| {
            let label = if self.way() == Way::In { t!("curve.to_fade_out") } else { t!("curve.to_fade_in") };
            let curve = self.curve.reversed();
            small("curve-mirror", label, true)
                .on_click(move |_, _, cx| mirror(curve.clone(), cx))
                .with_tip(Tip::new(t!("curve.mirror_tip")))
        });
        let default = self.way().fitted(self.spec.default.clone());
        let reset = small("curve-reset", t!("curve.reset"), self.curve != default).on_click(cx.listener(
            move |this, _, _, cx| {
                this.selected = None;
                this.morph_to(default.clone(), cx);
            },
        ));
        div()
            .flex()
            .items_center()
            .gap(space(1.0))
            .mx(space(-2.0))
            .children(listen)
            .children(mirror)
            .child(div().ml_auto().child(reset))
    }
}

/// A small quiet button with a word on it.
fn small(id: &'static str, label: String, enabled: bool) -> Button {
    let label: SharedString = label.into();
    ghost(id, enabled)
        .min_h(space(7.0))
        .px(space(2.0))
        .rounded(radius::MD)
        .accessibility_label(label.clone())
        .child(outline_content().text(text::XS).child(label))
}

/// A small quiet button with an icon on it.
fn glyph(id: &'static str, glyph: Icon, enabled: bool, label: String) -> Button {
    ghost(id, enabled)
        .size(space(7.0))
        .rounded(radius::MD)
        .accessibility_label(label)
        .child(div().flex().child(icon(glyph, px(14.0))))
}

impl Render for CurveEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // As the owner has it now (undone, or changed elsewhere), but for a pull under way.
        if self.pull.is_none()
            && let Some(now) = self.owned(cx)
            && now != self.curve
        {
            self.curve = now;
        }
        if self.selected.is_some_and(|at| at >= self.points().len()) {
            self.selected = None;
        }
        let mut content = vec![self.head().into_any_element()];
        if self.levels() {
            content.push(self.domains(window, cx).into_any_element());
        }
        content.push(self.shapes(cx).into_any_element());
        content.push(self.presets(window, cx).into_any_element());
        content.push(self.plot(window, cx).into_any_element());
        content.push(self.point_row(window, cx).into_any_element());
        content.push(self.footer(cx).into_any_element());
        let (focus, scroll) = (self.focus.clone(), self.scroll.clone());
        scrolling_panel("curve-editor", self.spec.name.clone(), &focus, &scroll, content, cx)
            .w(px(WIDTH))
            .test_support()
    }
}
