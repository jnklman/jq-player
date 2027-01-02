//! The curve of an equalizer: how much it changes the level of each frequency ([`Equalizer::response_db`]), and a point
//! for each band to pull, with the band's number. A pull is heard at once and is one step where it ends. The wheel over
//! a point changes its Q, a double click on it takes its gain back to 0 dB, one beside the points adds a band there.
//! With the keyboard the arrows move the selected band (Shift: further) and Delete removes it. A cut or notch has no
//! gain: its point stays on the line of 0 dB.
//!
//! Behind it, on the same frequencies but a scale of its own ([`SPECTRUM_DB`], the faint numbers at the right), lies
//! the spectrum of what plays: a grey area what goes in, an amber line what comes out ([`EqShown::spectrum`]).
//!
//! A band's shape and exact numbers are the business of whoever draws the plot ([`EqHooks`]).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, CursorStyle, DispatchPhase, Entity, FocusHandle, FontWeight, HitboxBehavior,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Role,
    ScrollEvent, SharedString, TestSupportExt, Window, canvas, div, point, px, relative, rgb,
};
use jq_backend::displays::{Levels, Spectrum, freq_of};
use jq_core::MeterOf;
use jq_show::{BandShape, EffectType, EffectValue, EqBand, Equalizer, MAX_BANDS};

use super::values::{ValueField, shape_label, slope_label, value_text};
use crate::curve::editor::PLOT_CONTEXT;
use crate::curve::plot::{SmoothLine, paint_area, paint_line};
use crate::format::number;
use crate::i18n::t;
use crate::layout::SpectrumChoice;
use crate::meters::{EffectDisplays, shared_displays};
use crate::theme::{StyleExt, alpha, color, font, radius, text};
use crate::widgets::{RUN_GAP, focus_outline, focus_visible, in_step_run, new_step_run};

const HEIGHT: f32 = 162.0;
/// The width (px) below which only every other frequency is named.
const NARROW: Pixels = px(260.0);
/// Up to this gain, either way, is drawn: a little more than a band can have.
const TOP_DB: f64 = 21.0;
/// The top and the bottom of the spectrum's scale, in dB.
const SPECTRUM_DB: (f32, f32) = (0.0, -90.0);
/// The colours of the spectra before and after the equalizer, neither of them the curve's.
pub const BEFORE: u32 = color::DIM;
pub const AFTER: u32 = color::FADE;
const LOWEST: f64 = 20.0;
const HIGHEST: f64 = 20_000.0;
/// The sample rate the curve is drawn for; others differ only next to the upper end.
const RATE: f64 = 48_000.0;
/// The size of a point, and how near (px) the pointer has to be to its middle.
const POINT: f32 = 18.0;
const REACH: f32 = 14.0;
/// How far a pixel of the wheel changes a Q, as a power of 2.
const WHEEL: f64 = 1.0 / 120.0;

/// Where a frequency lies from left (0) to right (1): even steps of pitch.
fn across(freq: f64) -> f64 {
    ((freq / LOWEST).ln() / (HIGHEST / LOWEST).ln()).clamp(0.0, 1.0)
}

fn freq_at(across: f64) -> f64 {
    LOWEST * (HIGHEST / LOWEST).powf(across.clamp(0.0, 1.0))
}

/// Where a gain lies from top (0) to bottom (1).
fn down(gain_db: f64) -> f64 {
    0.5 - gain_db / (2.0 * TOP_DB)
}

fn gain_at(down: f64) -> f64 {
    (0.5 - down) * 2.0 * TOP_DB
}

/// Where a level of the spectrum lies from top (0) to bottom (1).
fn spectrum_down(db: f32) -> f32 {
    let (top, bottom) = SPECTRUM_DB;
    ((top - db) / (top - bottom)).clamp(0.0, 1.0)
}

/// Whether a plot drawn there has little room; one not drawn yet has enough.
fn narrow(bounds: Bounds<Pixels>) -> bool {
    bounds.size.width > px(0.0) && bounds.size.width < NARROW
}

/// The gain a band's point stands at.
fn gain_of(band: &EqBand) -> f64 {
    if band.shape.has_gain() { band.gain_db } else { 0.0 }
}

/// Puts `band` to a frequency and gain as a hand sets them: three digits, tenths of a dB.
fn put(band: &mut EqBand, freq: f64, gain_db: f64) {
    let field = ValueField::of(EffectValue::BandFreq { band: 1 });
    band.freq = field.saved(field.dragged(freq));
    if band.shape.has_gain() {
        band.gain_db =
            EffectValue::BandGain { band: 1 }.clamp_in(EffectType::Eq, (gain_db * 10.0).round() / 10.0);
    }
}

/// A band in words: "Bell, 500 Hz, −3.0 dB, Q 1.00", "Low cut, 24 dB/oct, 80 Hz, Q 0.70".
pub fn band_text(band: &EqBand) -> String {
    let mut parts = vec![shape_label(band.shape)];
    parts.extend(band.shape.has_slope().then(|| slope_label(band.slope)));
    parts.push(value_text(EffectValue::BandFreq { band: 1 }, band.freq));
    if band.shape.has_gain() {
        parts.push(value_text(EffectValue::BandGain { band: 1 }, band.gain_db));
    }
    if band.has_q() {
        parts.push(format!("Q {}", number(band.q, Some(2))));
    }
    if band.off {
        parts.push(t!("effects.is_off"));
    }
    parts.join(", ")
}

/// Takes an equalizer as the plot leaves it; the flag says that it is still being pulled.
type WriteEq = dyn Fn(Equalizer, bool, &mut App);

/// Told the place of a band.
type SelectBand = dyn Fn(usize, &mut App);

/// What the plot tells of. Neither may reach back into the plot.
#[derive(Clone)]
pub struct EqHooks {
    pub write: Rc<WriteEq>,
    /// A band was selected, by its place.
    pub select: Rc<SelectBand>,
}

/// What the plot shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EqShown {
    pub eq: Equalizer,
    /// As it plays now, where an effect cue has moved it.
    pub now: Option<Equalizer>,
    pub selected: usize,
    /// The effect is off.
    pub off: bool,
    pub locked: bool,
    /// Whose signal is shown behind the curve; that of several cues is not.
    pub of: Option<MeterOf>,
    pub spectrum: SpectrumChoice,
}

/// A point being pulled: its band, how far beside its middle it was taken, and whether it has moved.
struct Pull {
    band: usize,
    beside: Point<Pixels>,
    moved: bool,
}

pub struct EqPlot {
    shown: EqShown,
    hooks: EqHooks,
    pull: Option<Pull>,
    hovered: Option<usize>,
    /// The run of quick steps (keys, wheel) under way and when the last one was.
    run: Option<(u64, Instant)>,
    focus: FocusHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    displays: Entity<EffectDisplays>,
    /// What plays now.
    heard: Option<Arc<Spectrum>>,
}

impl EqPlot {
    pub fn new(hooks: EqHooks, cx: &mut Context<Self>) -> Self {
        let displays = shared_displays(cx);
        cx.observe(&displays, |this, _, cx| {
            if this.listen(cx) {
                cx.notify();
            }
        })
        .detach();
        Self {
            shown: EqShown::default(),
            hooks,
            pull: None,
            hovered: None,
            run: None,
            focus: cx.focus_handle().tab_stop(true),
            bounds: Rc::default(),
            displays,
            heard: None,
        }
    }

    /// Takes what is heard now; whether it looks different.
    fn listen(&mut self, cx: &App) -> bool {
        let of = self.shown.of.as_ref().filter(|_| self.shown.spectrum.any());
        let heard = of.and_then(|of| self.displays.read(cx).reading(of).spectrum);
        let changed = heard != self.heard;
        self.heard = heard;
        changed
    }

    /// Set each time the owner is drawn; what is being pulled stays under the pointer.
    pub fn show(&mut self, mut shown: EqShown, hooks: EqHooks, cx: &App) {
        self.hooks = hooks;
        if shown.locked {
            self.pull = None;
        }
        if self.pull.is_some() {
            shown.eq = std::mem::take(&mut self.shown.eq);
        }
        self.shown = shown;
        self.listen(cx);
    }

    fn place(&self, band: &EqBand) -> Point<Pixels> {
        let Bounds { origin, size } = self.bounds.get();
        let (x, y) = (across(band.freq) as f32, down(gain_of(band)) as f32);
        point(origin.x + size.width * x, origin.y + size.height * y)
    }

    /// The frequency and gain at a place in the window.
    fn at(&self, at: Point<Pixels>) -> (f64, f64) {
        let Bounds { origin, size } = self.bounds.get();
        let x = f64::from((at.x - origin.x) / size.width.max(px(1.0)));
        let y = f64::from((at.y - origin.y) / size.height.max(px(1.0)));
        (freq_at(x), gain_at(y))
    }

    /// The band whose point is under the pointer, the nearest of several; of those at one place the selected one.
    fn band_at(&self, at: Point<Pixels>) -> Option<usize> {
        let away = |band: &EqBand| {
            let place = self.place(band);
            f32::from(place.x - at.x).hypot(f32::from(place.y - at.y))
        };
        let bands = self.shown.eq.bands.iter().enumerate().map(|(i, band)| (i, away(band)));
        let near = bands.filter(|(_, away)| *away <= REACH);
        let order = |(i, away): &(usize, f32)| (*away, *i != self.shown.selected);
        near.min_by(|one, other| order(one).partial_cmp(&order(other)).unwrap()).map(|(i, _)| i)
    }

    fn select(&mut self, band: usize, cx: &mut Context<Self>) {
        self.shown.selected = band;
        (self.hooks.select.clone())(band, cx);
        cx.notify();
    }

    fn write(&mut self, live: bool, cx: &mut Context<Self>) {
        let (write, eq) = (self.hooks.write.clone(), self.shown.eq.clone());
        write(eq, live, cx);
        cx.notify();
    }

    /// Writes a step of the keys or the wheel: quick ones in a row are one step of the undo history.
    fn write_step(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let going = self.run.filter(|(_, last)| now.saturating_duration_since(*last) <= RUN_GAP);
        let run = going.map_or_else(|| new_step_run(cx), |(run, _)| run);
        self.run = Some((run, now));
        in_step_run(Some(run), cx, |cx| self.write(false, cx));
    }

    fn pressed(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        crate::widgets::commit_typing(window, cx);
        self.focus.focus(window, cx);
        let band = self.band_at(e.position);
        if let Some(band) = band {
            self.select(band, cx);
        }
        if self.shown.locked {
            return;
        }
        let double = e.click_count == 2;
        match band {
            Some(band) if double => {
                self.pull = None;
                self.shown.eq.bands[band].gain_db = 0.0;
                self.write(false, cx);
            }
            Some(band) => {
                let place = self.place(&self.shown.eq.bands[band]);
                self.pull = Some(Pull { band, beside: e.position - place, moved: false });
                cx.notify();
            }
            None if double && self.shown.eq.bands.len() < MAX_BANDS => {
                let (freq, gain_db) = self.at(e.position);
                let mut band = EqBand { shape: BandShape::Bell, ..EqBand::default() };
                put(&mut band, freq, gain_db);
                self.shown.eq.bands.push(band);
                self.write(false, cx);
                self.select(self.shown.eq.bands.len() - 1, cx);
            }
            None => {}
        }
    }

    fn pulled(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(pull) = &self.pull else { return };
        let (band, to) = (pull.band, e.position - pull.beside);
        let (freq, gain_db) = self.at(to);
        let Some(band) = self.shown.eq.bands.get_mut(band) else {
            self.pull = None;
            return;
        };
        let before = *band;
        put(band, freq, gain_db);
        if *band != before {
            if let Some(pull) = &mut self.pull {
                pull.moved = true;
            }
            self.write(true, cx);
        }
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        if self.pull.take().is_some_and(|pull| pull.moved) {
            self.write(false, cx);
        }
        cx.notify();
    }

    /// The wheel over a point; whether it was one.
    fn wheeled(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.band_at(e.position).filter(|_| !self.shown.locked && self.pull.is_none()) else {
            return false;
        };
        let by = f64::from(e.delta.pixel_delta(px(20.0)).y);
        let band = &mut self.shown.eq.bands[at];
        if !band.has_q() {
            return true;
        }
        let q = EffectValue::BandQ { band: 1 }.clamp_in(EffectType::Eq, band.q * (by * WHEEL).exp2());
        // In hundredths, but by at least one.
        let q = if by > 0.0 { (q * 100.0).ceil() } else { (q * 100.0).floor() } / 100.0;
        let q = EffectValue::BandQ { band: 1 }.clamp_in(EffectType::Eq, q);
        if by != 0.0 && q != band.q {
            band.q = q;
            if at != self.shown.selected {
                self.select(at, cx);
            }
            self.write_step(cx);
        }
        true
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = &e.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let (notes, db) = if modifiers.shift { (6.0, 3.0) } else { (1.0, 0.5) };
        let (by_notes, by_db) = match e.keystroke.key.as_str() {
            "left" => (-notes, 0.0),
            "right" => (notes, 0.0),
            "up" => (0.0, db),
            "down" => (0.0, -db),
            "delete" | "backspace" => {
                cx.stop_propagation();
                return self.remove(cx);
            }
            _ => return,
        };
        cx.stop_propagation();
        let selected = self.shown.selected;
        let locked = self.shown.locked || self.pull.is_some();
        let Some(band) = self.shown.eq.bands.get_mut(selected).filter(|_| !locked) else { return };
        let before = *band;
        put(band, band.freq * f64::exp2(by_notes / 12.0), band.gain_db + by_db);
        if by_notes == 0.0 {
            // As it was typed, not rounded as by a hand.
            band.freq = before.freq;
        } else if band.freq == before.freq {
            // A semitone is less than a step down there.
            put(band, before.freq + by_notes.signum(), before.gain_db);
        }
        if *band != before {
            self.write_step(cx);
        }
    }

    /// Takes the selected band out; the last one stays.
    fn remove(&mut self, cx: &mut Context<Self>) {
        let (selected, count) = (self.shown.selected, self.shown.eq.bands.len());
        if self.shown.locked || self.pull.is_some() || count < 2 || selected >= count {
            return;
        }
        self.shown.eq.bands.remove(selected);
        self.write(false, cx);
        self.select(selected.min(count - 2), cx);
    }

    /// The grid's lines and what they stand for, less of it in a `narrow` plot.
    fn grid(narrow: bool, spectrum: bool) -> impl Iterator<Item = gpui_kit::AnyElement> {
        let mark = || {
            div()
                .absolute()
                .text_size(px(10.0))
                .line_height(px(12.0))
                .text_color(rgb(color::DIM))
                .whitespace_nowrap()
                .font_family(font::MONO)
        };
        let gains = [12.0, 0.0, -12.0].into_iter().flat_map(move |gain: f64| {
            let y = relative(down(gain) as f32);
            let strong = if gain == 0.0 { 1.0 } else { 0.4 };
            let line = div().absolute().left_0().right_0().top(y).h(px(1.0));
            let sign = if gain > 0.0 { "+" } else { "" };
            let label = format!("{sign}{gain}").replace('-', "\u{2212}");
            [
                line.bg(alpha(color::LINE_STRONG, strong)).into_any_element(),
                mark().left(px(3.0)).top(y).mt(px(-13.0)).child(label).into_any_element(),
            ]
        });
        let freqs = [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0];
        let freqs = freqs.into_iter().flat_map(move |freq: f64| {
            let x = relative(across(freq) as f32);
            let line = div().absolute().top_0().bottom_0().left(x).w(px(1.0));
            let label = match freq as u32 {
                500 | 5000 if narrow => None,
                100 | 500 => Some(format!("{freq}")),
                1000 | 5000 | 10_000 => Some(format!("{}k", freq / 1000.0)),
                _ => None,
            };
            let label =
                label.map(|label| mark().left(x).ml(px(3.0)).bottom(px(2.0)).child(label).into_any_element());
            std::iter::once(line.bg(alpha(color::LINE_STRONG, 0.4)).into_any_element()).chain(label)
        });
        let levels = [-20.0, -40.0, -60.0].into_iter().filter(move |_| spectrum).map(move |level: f32| {
            let label = format!("{level}").replace('-', "\u{2212}");
            let y = relative(spectrum_down(level));
            mark().right(px(3.0)).top(y).mt(px(-6.0)).opacity(0.7).child(label).into_any_element()
        });
        gains.chain(freqs).chain(levels)
    }

    /// The points, the selected one on top.
    fn points(&self) -> Vec<gpui_kit::AnyElement> {
        let (selected, count) = (self.shown.selected, self.shown.eq.bands.len());
        let order = (0..count).filter(|&i| i != selected).chain((selected < count).then_some(selected));
        let point = |i: usize| {
            let band = &self.shown.eq.bands[i];
            let chosen = i == selected;
            let edge = if self.shown.off || band.off { color::DIM } else { color::PRIMARY };
            div()
                .id(("eq-point", i))
                .role(Role::Image)
                .aria_label(SharedString::from(t!("effects.band_is", number = i + 1, band = band_text(band))))
                .absolute()
                .left(relative(across(band.freq) as f32))
                .top(relative(down(gain_of(band)) as f32))
                .ml(px(-POINT / 2.0))
                .mt(px(-POINT / 2.0))
                .size(px(POINT))
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius::FULL)
                .border_1()
                .border_color(rgb(edge))
                .bg(rgb(if chosen { color::FG } else { color::PANEL_2 }))
                .text_color(rgb(if chosen { color::CANVAS } else { color::FG }))
                .text_size(px(10.0))
                .line_height(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child((i + 1).to_string())
                .test_support()
                .into_any_element()
        };
        order.map(point).collect()
    }

    fn drawing(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (measured, entity, resized) = (self.bounds.clone(), cx.entity(), cx.entity());
        let (eq, now, off) = (self.shown.eq.clone(), self.shown.now.clone(), self.shown.off);
        let pulling = self.pull.is_some();
        let (heard, choice) = (self.heard.clone(), self.shown.spectrum);
        canvas(
            move |bounds, window, cx| {
                let before = measured.replace(bounds);
                if narrow(before) != narrow(bounds) {
                    cx.defer(move |cx| resized.update(cx, |_, cx| cx.notify()));
                }
                // For the wheel: not where something covers the plot, nor while the area around it is scrolled.
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, _| {
                if let Some(heard) = &heard {
                    paint_spectrum(bounds, heard, choice, off, window);
                }
                let line = |eq: &Equalizer| -> Vec<Point<Pixels>> {
                    let steps = ((f32::from(bounds.size.width) / 2.0) as usize).clamp(8, 400);
                    let dot = |step| {
                        let x = step as f64 / steps as f64;
                        let y = down(eq.response_db(freq_at(x), RATE)).clamp(0.0, 1.0);
                        let Bounds { origin, size } = bounds;
                        point(origin.x + size.width * x as f32, origin.y + size.height * y as f32)
                    };
                    (0..=steps).map(dot).collect()
                };
                let dots = line(&eq);
                let colour = if off { color::DIM } else { color::PRIMARY };
                paint_area(&dots, bounds.center().y, alpha(colour, 0.14), window);
                paint_line(&dots, 2.0, rgb(colour), window);
                if let Some(now) = &now {
                    paint_line(&line(now), 1.5, rgb(color::GO), window);
                }
                let turned = entity.clone();
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture
                        && hitbox.should_handle_scroll(window)
                        && turned.update(cx, |this, cx| this.wheeled(e, cx))
                    {
                        cx.stop_propagation();
                    }
                });
                if pulling {
                    window.set_window_cursor_style(CursorStyle::ClosedHand);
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
        )
        .absolute()
        .inset_0()
    }
}

/// The spectra asked for: what goes in as a grey area, what comes out as a line in a colour of its own over a light
/// one, both smooth and under the curve.
fn paint_spectrum(
    bounds: Bounds<Pixels>,
    heard: &Spectrum,
    choice: SpectrumChoice,
    off: bool,
    window: &mut Window,
) {
    let line = |levels: &Levels| {
        let Bounds { origin, size } = bounds;
        let dots = levels.iter().enumerate().map(|(i, level)| {
            let x = across(freq_of(i)) as f32;
            point(origin.x + size.width * x, origin.y + size.height * spectrum_down(*level))
        });
        SmoothLine::through(&dots.collect::<Vec<_>>())
    };
    if let Some(before) = choice.before.then(|| line(&heard.before)).flatten() {
        before.paint_area(bounds.bottom(), alpha(BEFORE, 0.38), window);
    }
    if let Some(after) = choice.after.then(|| line(&heard.after)).flatten() {
        let colour = if off { color::DIM } else { AFTER };
        after.paint_area(bounds.bottom(), alpha(colour, 0.10), window);
        after.paint(1.0, alpha(colour, 0.90), window);
    }
}

impl Render for EqPlot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ring = focus_visible(&self.focus, window, cx);
        let read = self.pull.as_ref().map(|pull| pull.band).or(self.hovered);
        let read = read.and_then(|i| self.shown.eq.bands.get(i)).map(|band| {
            div()
                .absolute()
                .top(px(3.0))
                .right(px(6.0))
                .text(text::XS)
                .mono()
                .text_color(rgb(color::FG_2))
                .child(band_text(band))
        });
        div()
            .id("eq-plot")
            .role(Role::Group)
            .aria_label(t!("effects.plot"))
            .key_context(PLOT_CONTEXT)
            .test_support()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let hovered = this.band_at(e.position);
                if this.hovered != hovered {
                    this.hovered = hovered;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over && this.hovered.take().is_some() {
                    cx.notify();
                }
            }))
            .when(!self.shown.locked, |this| this.touch_drag())
            .when(self.hovered.is_some() && !self.shown.locked, |this| this.cursor_grab())
            .relative()
            .w_full()
            .flex_none()
            .h(px(HEIGHT))
            .rounded(radius::LG)
            .bg(rgb(color::CANVAS))
            .child(div().absolute().inset_0().overflow_hidden().rounded(radius::LG).children(Self::grid(
                narrow(self.bounds.get()),
                self.shown.of.is_some() && self.shown.spectrum.any(),
            )))
            .child(self.drawing(cx))
            .children(self.points())
            .children(read)
            .when(ring, |this| this.child(focus_outline(radius::LG, 1.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_a_frequency_and_a_gain() {
        assert_eq!((across(20.0), across(20_000.0)), (0.0, 1.0));
        assert!((across(632.455) - 0.5).abs() < 1e-3, "even steps of pitch");
        for freq in [20.0, 440.0, 20_000.0] {
            assert!((freq_at(across(freq)) - freq).abs() < 1e-6);
        }
        assert_eq!((down(0.0), down(TOP_DB)), (0.5, 0.0));
        assert!((gain_at(down(-7.5)) + 7.5).abs() < 1e-9);
    }

    #[test]
    fn a_cut_keeps_its_gain_and_stays_on_the_line() {
        let mut cut = EqBand { shape: BandShape::LowCut, gain_db: 3.0, ..EqBand::default() };
        put(&mut cut, 90.4, -10.0);
        assert_eq!((cut.freq, cut.gain_db, gain_of(&cut)), (90.0, 3.0, 0.0));
        let mut bell = EqBand::default();
        put(&mut bell, 30_000.0, 40.0);
        assert_eq!((bell.freq, bell.gain_db), (20_000.0, 18.0));
    }
}
