//! A cue colour, the content of the popover under a colour swatch: "Color" over the colour as it is, "none" (clears it,
//! disabled without a colour unless the cues differ) and "mixed" where several cues differ.
//!
//! GPUI has no system colour dialog, and gpui-component's `ColorPicker` is a popover of its own (a popover in a
//! popover) with English-only texts ("Palette", "Hue", …) and HSLA sliders with an alpha one, so the field draws a
//! colour dialog's parts itself: a saturation/brightness area over a hue slider (gpui-base's `Slider`), a palette of
//! presets (gpui-base's `ColorSwatch`: radio role, the hex value as its name, activation) and a text field for any
//! `#rrggbb`.
//!
//! A click on a preset or a typed colour is sent at once (one edit, one undo step). What the area and the hue slider
//! pick is shown in the field as it goes and sent once it settles: a drag sends where it ends, keys once they pause
//! ([`SETTLE`]), and a colour still waiting goes out when the popover closes.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::slider::{SliderEvent, SliderState};
use gpui_kit::base::{ColorSwatch, Slider, SliderIndicator, SliderThumb, SliderTrack};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, BoxShadow, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Rgba, Role,
    ScrollHandle, SharedString, Subscription, Task, TestSupportExt, Window, canvas, div, hsla,
    linear_color_stop, linear_gradient, point, px, rgb,
};
use gpui_kit::{Corners, Edges};

use super::controls::{focus_outline, focus_visible, scrim};
use super::popover::scrolling_panel;
use super::{field, hint, outline, outline_content, text_input};
use crate::i18n::t;
use crate::theme::{DISABLED, color, radius, space};

/// What the field calls with a new colour (`None`: none).
type OnChange = Rc<dyn Fn(Option<String>, &mut App)>;

/// The palette's hues (degrees) and lightnesses: muted enough for a cue row's background in the dark list.
const HUES: [f32; 10] = [0.0, 25.0, 45.0, 90.0, 150.0, 185.0, 210.0, 240.0, 275.0, 320.0];
const LIGHTNESS: [f32; 4] = [0.25, 0.35, 0.47, 0.6];
const GREYS: [f32; 10] = [0.08, 0.14, 0.2, 0.28, 0.36, 0.45, 0.55, 0.66, 0.78, 0.9];

/// What the picker starts on without a colour: `panel`.
const NO_COLOR: u32 = 0x14171b;
/// How long the picker's colour must stay before it is sent.
const SETTLE: Duration = Duration::from_millis(250);
/// The area's height; its width is the palette's.
const AREA_HEIGHT: f32 = 128.0;
/// The handles of the area and the hue slider.
const HANDLE: f32 = 14.0;
/// One arrow key's step in the area; with Shift (or Page Up/Down) ten of them.
const STEP: f32 = 0.01;

/// `#rrggbb` of a colour.
pub fn hex_of(color: Hsla) -> String {
    let rgba = Rgba::from(color);
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", channel(rgba.r), channel(rgba.g), channel(rgba.b))
}

/// The colour of `#rrggbb` (or `rrggbb`, `#rgb`); `None` for anything else.
pub fn parse_hex(text: &str) -> Option<Hsla> {
    let digits = text.trim().trim_start_matches('#');
    // `from_str_radix` would take a sign for a digit.
    if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let value = match digits.len() {
        6 => u32::from_str_radix(digits, 16).ok()?,
        3 => {
            let short = u32::from_str_radix(digits, 16).ok()?;
            let spread = |shift: u32| ((short >> shift) & 0xf) * 0x11;
            (spread(8) << 16) | (spread(4) << 8) | spread(0)
        }
        _ => return None,
    };
    Some(rgb(value).into())
}

/// The palette, row by row.
fn palette() -> Vec<Vec<Hsla>> {
    let mut rows: Vec<Vec<Hsla>> = LIGHTNESS
        .iter()
        .map(|&lightness| HUES.iter().map(|&hue| hsla(hue / 360.0, 0.5, lightness, 1.0)).collect())
        .collect();
    rows.push(GREYS.iter().map(|&lightness| hsla(0.0, 0.0, lightness, 1.0)).collect());
    rows
}

/// A colour as the picker holds it: hue, saturation and brightness (value), each 0–1. Kept apart from the colour
/// so that the hue stays where it was while the colour is a grey.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hsv {
    hue: f32,
    saturation: f32,
    brightness: f32,
}

impl Hsv {
    /// `color` in the picker's terms; a grey keeps `hue`.
    fn of(color: Hsla, hue: f32) -> Self {
        let brightness = color.l + color.s * color.l.min(1.0 - color.l);
        let saturation = if brightness <= 0.0 { 0.0 } else { 2.0 * (1.0 - color.l / brightness) };
        let hue = if saturation > 0.0 { color.h } else { hue };
        Self { hue, saturation: saturation.clamp(0.0, 1.0), brightness: brightness.clamp(0.0, 1.0) }
    }

    fn color(self) -> Hsla {
        let lightness = self.brightness * (1.0 - self.saturation / 2.0);
        let saturation = if lightness <= 0.0 || lightness >= 1.0 {
            0.0
        } else {
            (self.brightness - lightness) / lightness.min(1.0 - lightness)
        };
        hsla(self.hue, saturation, lightness, 1.0)
    }

    /// Where `position` lies in the area `bounds`: saturation to the right, brightness upwards.
    fn at(self, position: Point<Pixels>, bounds: Bounds<Pixels>) -> Self {
        let fraction = |offset: Pixels, length: Pixels| {
            if length > px(0.0) { (offset / length).clamp(0.0, 1.0) } else { 0.0 }
        };
        Self {
            saturation: fraction(position.x - bounds.left(), bounds.size.width),
            brightness: 1.0 - fraction(position.y - bounds.top(), bounds.size.height),
            ..self
        }
    }

    /// An arrow key in the area (`None` for any other key): left/right the saturation, up/down the brightness, a
    /// step at a time, ten with Shift; Page Up/Down ten steps of brightness, Home/End the saturation's ends.
    fn stepped(self, key: &str, shift: bool) -> Option<Self> {
        let step = if shift { STEP * 10.0 } else { STEP };
        let (saturation, brightness) = match key {
            "left" => (-step, 0.0),
            "right" => (step, 0.0),
            "down" => (0.0, -step),
            "up" => (0.0, step),
            "pagedown" => (0.0, -STEP * 10.0),
            "pageup" => (0.0, STEP * 10.0),
            "home" => (-1.0, 0.0),
            "end" => (1.0, 0.0),
            _ => return None,
        };
        Some(Self {
            saturation: (self.saturation + saturation).clamp(0.0, 1.0),
            brightness: (self.brightness + brightness).clamp(0.0, 1.0),
            ..self
        })
    }
}

/// The dragged area (a [`ColorField`] has one at most).
struct AreaDrag;

/// The field, made each time its popover opens.
pub struct ColorField {
    focus: FocusHandle,
    /// Where there is less room than the palette takes.
    scroll: ScrollHandle,
    /// The colour shown; follows what this field sent.
    value: Option<String>,
    mixed: bool,
    disabled: bool,
    hex: Entity<InputState>,
    /// The picker's colour: the value's, or what the area and the hue slider moved it to.
    picked: Hsv,
    /// A colour the picker settled on that is not sent yet.
    pending: Option<String>,
    area_focus: FocusHandle,
    /// The area as last laid out, to map the pointer.
    area_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The hue slider's indicator as last laid out, to place its handle.
    hue_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The area is being dragged.
    dragging: Option<AreaDrag>,
    hue: Entity<SliderState>,
    hue_focus: FocusHandle,
    on_change: OnChange,
    _settle: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<DismissEvent> for ColorField {}

impl Focusable for ColorField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ColorField {
    /// `value` of the cues (`None`: none), `mixed` where several differ; `disabled` in show mode.
    pub fn new(
        value: Option<String>,
        mixed: bool,
        disabled: bool,
        on_change: impl Fn(Option<String>, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shown = value.clone().unwrap_or_default();
        let hex = cx.new(|cx| InputState::new(window, cx).default_value(shown));
        let typed = cx.subscribe_in(&hex, window, |this, hex, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                || super::sends_on_blur(hex.entity_id(), event, Self::typed, cx)
            {
                this.typed(window, cx);
            }
        });
        let start = value.as_deref().and_then(parse_hex).unwrap_or_else(|| rgb(NO_COLOR).into());
        let picked = Hsv::of(start, 0.0);
        let hue =
            cx.new(|_| SliderState::new().min(0.0).max(360.0).step(1.0).default_value(picked.hue * 360.0));
        let hue_moved =
            cx.subscribe_in(&hue, window, |this, _, event: &SliderEvent, window, cx| match event {
                SliderEvent::Change(value) => {
                    let picked = Hsv { hue: value.end() / 360.0, ..this.picked };
                    this.pick(picked, window, cx);
                }
                SliderEvent::Release(_) => this.settle(cx),
            });
        // A colour still waiting goes out when the popover closes.
        cx.on_release(|this, cx| this.flush(cx)).detach();
        Self {
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            value,
            mixed,
            disabled,
            hex,
            picked,
            pending: None,
            area_focus: cx.focus_handle().tab_stop(true),
            area_bounds: Rc::new(Cell::new(Bounds::default())),
            hue_bounds: Rc::new(Cell::new(Bounds::default())),
            dragging: None,
            hue,
            hue_focus: cx.focus_handle().tab_stop(true),
            on_change: Rc::new(on_change),
            _settle: None,
            _subscriptions: [typed, hue_moved],
        }
    }

    /// The colour shown: what the picker holds while it is not sent, else the value.
    fn shown(&self) -> Option<&str> {
        self.pending.as_deref().or(self.value.as_deref())
    }

    /// A preset, a typed colour or none: sent at once, and the picker moves to it.
    fn send(&mut self, next: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        self.pending = None;
        self._settle = None;
        if let Some(color) = next.as_deref().and_then(parse_hex) {
            self.picked = Hsv::of(color, self.picked.hue);
            let hue = self.picked.hue * 360.0;
            self.hue.update(cx, |state, cx| state.set_value(hue, window, cx));
        }
        self.show_hex(next.clone().unwrap_or_default(), window, cx);
        if next == self.value && !self.mixed {
            cx.notify();
            return;
        }
        self.value = next.clone();
        self.mixed = false;
        (self.on_change)(next, cx);
        cx.notify();
    }

    /// The area or the hue slider moved the picker: shown at once, sent once it settles.
    fn pick(&mut self, picked: Hsv, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled || picked == self.picked {
            return;
        }
        self.picked = picked;
        let hex = hex_of(picked.color());
        self.show_hex(hex.clone(), window, cx);
        self.pending = Some(hex);
        cx.notify();
    }

    /// Sends the picker's colour after [`SETTLE`] unless it moves again first.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_none() {
            return;
        }
        self._settle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |this, cx| {
                this.flush(cx);
                cx.notify();
            });
        }));
    }

    /// Sends the picker's colour if one is waiting and differs from the value.
    fn flush(&mut self, cx: &mut App) {
        let Some(next) = self.pending.take() else {
            return;
        };
        if self.value.as_deref() == Some(next.as_str()) && !self.mixed {
            return;
        }
        self.value = Some(next.clone());
        self.mixed = false;
        (self.on_change)(Some(next), cx);
    }

    /// Puts `text` into the hex field unless it already holds it.
    fn show_hex(&self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.hex.read(cx).value().as_ref() == text {
            return;
        }
        self.hex.update(cx, |hex, cx| hex.set_value(text, window, cx));
    }

    /// The text field was left or Enter pressed: a colour typed is sent, anything else is put back. The colour shown
    /// is not one typed: the value, or one the picker sends once it settles.
    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.hex.read(cx).value().to_string();
        if self.shown() == Some(typed.as_str()) {
            return;
        }
        match parse_hex(&typed) {
            Some(color) => self.send(Some(hex_of(color)), window, cx),
            None => self.show_hex(self.shown().unwrap_or_default().to_owned(), window, cx),
        }
    }

    /// The pointer pressed or dragged in the area.
    fn drag_to(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self.picked.at(position, self.area_bounds.get());
        self.pick(picked, window, cx);
    }

    /// The drag ends where the pointer is let go.
    fn drop_drag(&mut self, cx: &mut Context<Self>) {
        if self.dragging.take().is_some() {
            self.settle(cx);
            cx.notify();
        }
    }

    /// The saturation/brightness area: the hue at full strength, white towards the left, black towards the bottom,
    /// and a ring where the picker is.
    ///
    /// Built by hand: neither gpui-component nor gpui-base has a two-dimensional slider. It brings what
    /// `base::Slider` would: an id, the slider role with its name and value, a Tab stop, the arrow keys
    /// ([`Hsv::stepped`]) and a drag that follows the pointer outside the area.
    fn area(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let area = self.area_bounds.get();
        let picked = self.picked;
        let pure = hsla(picked.hue, 1.0, 0.5, 1.0);
        let corner = radius::MD;
        let bounds = self.area_bounds.clone();
        let dragging = self.dragging.is_some();
        let this = cx.entity().downgrade();
        // Records the area's box and, during a drag, follows the pointer anywhere in the window.
        let tracker = canvas(
            move |area, window, _| track_bounds(&bounds, area, window),
            move |_, _, window, _| {
                if !dragging {
                    return;
                }
                let moved = this.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if !phase.bubble() {
                        return;
                    }
                    let _ = moved.update(cx, |this, cx| match e.pressed_button {
                        Some(MouseButton::Left) => this.drag_to(e.position, window, cx),
                        _ => this.drop_drag(cx),
                    });
                });
                let released = this.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase.bubble() && e.button == MouseButton::Left {
                        let _ = released.update(cx, |this, cx| this.drop_drag(cx));
                    }
                });
            },
        )
        .absolute()
        .size_full();
        let ring = focus_visible(&self.area_focus, window, cx);
        let value = t!(
            "field.color_area_value",
            saturation = (picked.saturation * 100.0).round(),
            brightness = (picked.brightness * 100.0).round(),
        );
        div()
            .id("color-area")
            .role(Role::Slider)
            .aria_label(t!("field.color_area"))
            .aria_value(value)
            .test_support()
            .when(!self.disabled, |this| this.track_focus(&self.area_focus))
            .relative()
            .w_full()
            .h(px(AREA_HEIGHT))
            .rounded(corner)
            .when(self.disabled, |this| this.cursor_not_allowed())
            // The hue a pixel inside the gradients over it: where layers of the same rounded shape are stacked, the
            // corners' antialiased pixels let the lower one show through, a bright fringe under the black.
            .child(div().absolute().inset(px(1.0)).rounded(corner - px(1.0)).bg(pure))
            .child(div().absolute().inset_0().rounded(corner).bg(linear_gradient(
                90.0,
                linear_color_stop(hsla(0.0, 0.0, 1.0, 1.0), 0.0),
                linear_color_stop(hsla(0.0, 0.0, 1.0, 0.0), 1.0),
            )))
            .child(div().absolute().inset_0().rounded(corner).bg(linear_gradient(
                180.0,
                linear_color_stop(hsla(0.0, 0.0, 0.0, 0.0), 0.0),
                linear_color_stop(hsla(0.0, 0.0, 0.0, 1.0), 1.0),
            )))
            // The frame (`line_strong`, as the colour box) over the gradients' rim.
            .child(
                div().absolute().inset_0().rounded(corner).border_1().border_color(rgb(color::LINE_STRONG)),
            )
            .child(
                handle(picked.color())
                    .absolute()
                    .left(snapped(area.left(), area.size.width, picked.saturation, window))
                    .top(snapped(area.top(), area.size.height, 1.0 - picked.brightness, window))
                    .when(ring, |this| this.child(focus_outline(radius::FULL, 1.0))),
            )
            .child(tracker)
            // Gradients, frame and handle lie on each other.
            .when(self.disabled, |this| this.child(scrim(Corners::all(corner), Edges::default())))
            .when(!self.disabled, |this| {
                this.cursor_crosshair()
                    .touch_drag()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, window, cx| {
                            this.area_focus.focus(window, cx);
                            this.dragging = Some(AreaDrag);
                            this._settle = None;
                            this.drag_to(e.position, window, cx);
                            // Draws again even where the press kept the colour, so the drag starts following.
                            cx.notify();
                        }),
                    )
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        let modifiers = e.keystroke.modifiers;
                        if modifiers.control || modifiers.alt || modifiers.platform {
                            return;
                        }
                        if let Some(picked) = this.picked.stepped(&e.keystroke.key, modifiers.shift) {
                            cx.stop_propagation();
                            this.pick(picked, window, cx);
                            this.settle(cx);
                        }
                    }))
            })
    }

    /// The hue slider: gpui-base's `Slider` over a 12 px rainbow track, its handle as the area's.
    fn hue_slider(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.hue.read(cx);
        let percentage = state.percentage().end.clamp(0.0, 1.0);
        let track = self.hue_bounds.get();
        let bounds = self.hue_bounds.clone();
        let disabled = self.disabled;
        let ring = focus_visible(&self.hue_focus, window, cx);
        let height = space(3.0);
        // Six two-stop gradients through red, yellow, green, cyan, blue, magenta and back to red.
        let segments = (0..6).map(|at| {
            let stop = |at: usize| hsla(at as f32 / 6.0 % 1.0, 1.0, 0.5, 1.0);
            div()
                .flex_1()
                .h_full()
                .when(at == 0, |this| this.rounded_l(radius::FULL))
                .when(at == 5, |this| this.rounded_r(radius::FULL))
                .bg(linear_gradient(
                    90.0,
                    linear_color_stop(stop(at), 0.0),
                    linear_color_stop(stop(at + 1), 1.0),
                ))
        });
        Slider::new(&self.hue)
            .track_focus(&self.hue_focus)
            .accessibility_label(t!("field.hue"))
            .disabled(disabled)
            .flex()
            .w_full()
            .min_h(px(HANDLE + 2.0))
            .items_center()
            .when(disabled, |this| this.cursor_not_allowed())
            .child(
                SliderTrack::new(&self.hue)
                    .disabled(disabled)
                    .when(!disabled, |this| this.touch_drag())
                    .relative()
                    .w_full()
                    .h(px(HANDLE + 2.0))
                    .flex()
                    .items_center()
                    .child(div().flex().w_full().h(height).children(segments))
                    .child(
                        // As the app's slider's, the handle stays inside the track.
                        SliderIndicator::new(&self.hue)
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(HANDLE / 2.0))
                            .right(px(HANDLE / 2.0))
                            .child(
                                canvas(
                                    move |laid_out, window, _| track_bounds(&bounds, laid_out, window),
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .size_full(),
                            )
                            .child(
                                SliderThumb::new(&self.hue)
                                    .disabled(disabled)
                                    .absolute()
                                    .left(snapped(track.left(), track.size.width, percentage, window))
                                    .top(px(1.0))
                                    .size(px(HANDLE))
                                    .rounded(radius::FULL)
                                    .child(handle(hsla(self.picked.hue, 1.0, 0.5, 1.0)).size_full())
                                    .when(ring, |this| this.child(focus_outline(radius::FULL, 1.0))),
                            ),
                    ),
            )
            // The handle lies on the rainbow.
            .when(disabled, |this| this.child(scrim(Corners::all(radius::FULL), Edges::default())))
    }
}

/// Keeps `laid_out`, where a handle is placed from; draws another frame when it moved, as the handle was placed from
/// the old one (and from none in the first frame).
fn track_bounds(bounds: &Cell<Bounds<Pixels>>, laid_out: Bounds<Pixels>, window: &mut Window) {
    if bounds.replace(laid_out) != laid_out {
        window.request_animation_frame();
    }
}

/// Where a handle's box starts inside a box at `start` that is `length` long, its middle at `fraction` of it: on a
/// whole device pixel, as a circle drawn off the pixel grid has a stepped rim.
fn snapped(start: Pixels, length: Pixels, fraction: f32, window: &Window) -> Pixels {
    let scale = window.scale_factor();
    let left = start + length * fraction - px(HANDLE / 2.0);
    px((f32::from(left) * scale).round() / scale) - start
}

/// A picker's handle: a white ring around `fill`, outlined in black and with a soft shadow, to stand out on light and
/// dark colours alike.
fn handle(fill: Hsla) -> gpui_kit::Div {
    div()
        .size(px(HANDLE))
        .rounded(radius::FULL)
        .border_2()
        .border_color(hsla(0.0, 0.0, 1.0, 1.0))
        .bg(fill)
        .shadow(vec![
            // A crisp dark ring around the white one, for light colours…
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.55),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(1.0),
                inset: false,
            },
            // …and a soft shadow that lifts it off any colour.
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.35),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(3.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ])
}

impl Render for ColorField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.shown().and_then(parse_hex);
        let unset = self.mixed && self.pending.is_none();
        // A 32 × 60 px box bordered in `line_strong` on `canvas`, the colour inside (`panel` for none).
        let shown = div()
            .id("color-shown")
            .flex_none()
            .h(space(8.0))
            .w(space(15.0))
            .p(space(0.5))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::LINE_STRONG))
            .bg(rgb(color::CANVAS))
            .child(
                div()
                    .size_full()
                    .rounded(radius::SM)
                    .bg(chosen.filter(|_| !unset).unwrap_or_else(|| rgb(color::PANEL).into())),
            );
        let none = outline("color-none", !self.disabled && (self.mixed || self.shown().is_some()))
            .accessibility_label(t!("keycapture.none"))
            .on_click(cx.listener(|this, _, window, cx| this.send(None, window, cx)))
            .child(outline_content().child(t!("keycapture.none")));
        let row = div()
            .flex()
            .items_center()
            .gap(space(2.0))
            .child(shown)
            .child(none)
            .when(unset, |this| this.child(hint(t!("field.mixed"))));
        let this = cx.entity().downgrade();
        let swatches: Vec<_> = palette()
            .into_iter()
            .enumerate()
            .map(|(row_at, colors)| {
                div().flex().gap(space(1.0)).children(colors.into_iter().enumerate().map(|(i, color)| {
                    let hex = hex_of(color);
                    let selected = !unset && self.shown() == Some(hex.as_str());
                    let target = this.clone();
                    ColorSwatch::new(("color-swatch", row_at * HUES.len() + i), color)
                        .selected(selected)
                        .disabled(self.disabled)
                        .tab_stop(false)
                        .size(px(20.0))
                        .rounded(radius::SM)
                        .bg(color)
                        .border_1()
                        .border_color(if selected {
                            rgb(color::FG).into()
                        } else {
                            Hsla::transparent_black()
                        })
                        .map(|this| {
                            if self.disabled {
                                this.opacity(DISABLED).cursor_not_allowed()
                            } else {
                                this.cursor_pointer().hover(|style| style.border_color(rgb(color::FG_2)))
                            }
                        })
                        .on_click(move |color, _, window, cx| {
                            let _ = target.update(cx, |this, cx| this.send(Some(hex_of(color)), window, cx));
                        })
                }))
            })
            .collect();
        let label: SharedString = t!("field.color").into();
        let picker = div()
            .flex()
            .flex_col()
            .gap(space(2.0))
            .child(self.area(window, cx))
            .child(self.hue_slider(window, cx));
        let content = [
            field(label.clone(), row).into_any_element(),
            picker.into_any_element(),
            div().flex().flex_col().gap(space(1.0)).children(swatches).into_any_element(),
            text_input(&self.hex, self.disabled)
                .aria_label(label.clone())
                .font_family(crate::theme::font::MONO)
                .into_any_element(),
        ];
        scrolling_panel("color-field", label, &self.focus, &self.scroll, content, cx).w_auto()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::size;

    use super::*;

    #[test]
    fn colours_go_to_hex_and_back() {
        let red = parse_hex("#ff0000").unwrap();
        assert_eq!(hex_of(red), "#ff0000");
        assert_eq!(parse_hex("5b4a8a").map(hex_of).as_deref(), Some("#5b4a8a"));
        assert_eq!(parse_hex("#abc").map(hex_of).as_deref(), Some("#aabbcc"));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("blue"), None);
        assert_eq!((parse_hex("+12345"), parse_hex("#+12")), (None, None));
        // Every swatch reads back as itself.
        for color in palette().into_iter().flatten() {
            assert_eq!(parse_hex(&hex_of(color)).map(hex_of), Some(hex_of(color)));
        }
    }

    #[test]
    fn the_picker_holds_a_colour_as_it_is() {
        for hex in ["#ff0000", "#5b4a8a", "#14171b", "#ffffff", "#000000", "#2e7d32"] {
            let color = parse_hex(hex).unwrap();
            assert_eq!(hex_of(Hsv::of(color, 0.0).color()), hex, "{hex}");
        }
        let red = Hsv::of(parse_hex("#ff0000").unwrap(), 0.5);
        assert_eq!((red.hue, red.saturation, red.brightness), (0.0, 1.0, 1.0));
        // A grey keeps the hue it is given.
        let grey = Hsv::of(parse_hex("#808080").unwrap(), 0.4);
        assert_eq!((grey.hue, grey.saturation), (0.4, 0.0));
    }

    #[test]
    fn the_area_maps_the_pointer_and_the_keys() {
        let bounds = Bounds::new(point(px(10.0), px(20.0)), size(px(200.0), px(100.0)));
        let start = Hsv { hue: 0.3, saturation: 0.5, brightness: 0.5 };
        let picked = start.at(point(px(60.0), px(45.0)), bounds);
        assert_eq!((picked.hue, picked.saturation, picked.brightness), (0.3, 0.25, 0.75));
        // Outside the area, the nearest edge.
        let corner = start.at(point(px(500.0), px(500.0)), bounds);
        assert_eq!((corner.saturation, corner.brightness), (1.0, 0.0));

        let right = start.stepped("right", false).unwrap();
        assert!((right.saturation - 0.51).abs() < 1e-6);
        let up = start.stepped("up", true).unwrap();
        assert!((up.brightness - 0.6).abs() < 1e-6);
        assert_eq!(start.stepped("end", false).unwrap().saturation, 1.0);
        assert_eq!(start.stepped("space", false), None);
    }

    #[gpui_kit::test]
    fn the_picker_sends_what_it_settles_on(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::test::{TestQueryExt, TestWindowExt};
        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let record = sent.clone();
        let window = cx.add_window(move |window, cx| {
            let record = record.clone();
            ColorField::new(
                Some("#ff0000".into()),
                false,
                false,
                move |next, _| record.borrow_mut().push(next),
                window,
                cx,
            )
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let area = window.find_by_label("Saturation and brightness");
            assert_eq!(
                (area.role(), area.value()),
                (Some(Role::Slider), Some("Saturation 100 %, brightness 100 %"))
            );
            assert_eq!(window.find_by_label("Hue").role(), Some(Role::Slider));
            // The top left corner: no saturation, full brightness.
            window.click_at("color-area", point(px(0.0), px(0.0)), cx);
        })
        .unwrap();
        assert!(sent.borrow().is_empty(), "the colour waits until it settles");
        cx.executor().advance_clock(SETTLE);
        cx.run_until_parked();
        assert_eq!(*sent.borrow(), [Some("#ffffff".to_owned())]);

        // A key moves it; closing the popover sends what is still waiting.
        cx.update_window(window.into(), |_, window, cx| window.press("down", cx)).unwrap();
        assert_eq!(sent.borrow().len(), 1);
        cx.update_window(window.into(), |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
        assert_eq!(sent.borrow().last(), Some(&Some("#fcfcfc".to_owned())));
    }

    /// Leaving the hex field without typing sends nothing: neither a value written another way nor a colour the area
    /// is being dragged to.
    #[gpui_kit::test]
    fn the_hex_field_sends_only_what_was_typed(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let record = sent.clone();
        let window = cx.add_window(move |window, cx| {
            let on_change = move |next, _: &mut App| record.borrow_mut().push(next);
            ColorField::new(Some("#FF0000".into()), false, false, on_change, window, cx)
        });
        cx.update_window(window.into(), |_, window, _| window.activate_window()).unwrap();
        let frame = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
            cx.run_until_parked();
        };
        let focus_hex = |cx: &mut gpui_kit::TestAppContext| {
            window.update(cx, |field, window, cx| field.hex.focus_handle(cx).focus(window, cx)).unwrap();
            frame(cx);
        };
        focus_hex(cx);
        cx.update_window(window.into(), |_, window, cx| window.blur(cx)).unwrap();
        frame(cx);
        assert!(sent.borrow().is_empty(), "{:?}", sent.borrow());

        // Pressed in the area: the field is left with the colour under the pointer in it.
        focus_hex(cx);
        window
            .update(cx, |field, window, cx| {
                field.area_focus.focus(window, cx);
                field.pick(Hsv { saturation: 0.5, ..field.picked }, window, cx);
            })
            .unwrap();
        frame(cx);
        assert!(sent.borrow().is_empty(), "it waits until it settles: {:?}", sent.borrow());
    }

    /// The handles are placed once the first frame has told where their boxes are: it asks for another one.
    #[gpui_kit::test]
    fn the_handles_are_placed_in_the_second_frame(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        struct Host(Entity<ColorField>, usize);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                self.1 += 1;
                div().child(self.0.clone())
            }
        }
        let window = cx.add_window(|window, cx| {
            Host(cx.new(|cx| ColorField::new(None, false, false, |_, _| {}, window, cx)), 0)
        });
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        let renders = window.read_with(cx, |host, _| host.1).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.simulate_next_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(window.read_with(cx, |host, _| host.1).unwrap() > renders, "drawn again");
    }

    /// A finger picks in the area and moves the hue.
    #[gpui_kit::test]
    fn area_and_hue_take_a_finger(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::{TestQueryExt, TestWindowExt};
        crate::theme::init_test(cx);
        for disabled in [false, true] {
            let window =
                cx.add_window(|window, cx| ColorField::new(None, false, disabled, |_, _| {}, window, cx));
            let hue = cx
                .update_window(window.into(), |_, window, cx| {
                    window.render_frame(cx);
                    let area = window.find("color-area").bounds();
                    assert_eq!(window.takes_touch_drag(area.center()), !disabled);
                    window.find_by_label(&t!("field.hue")).bounds()
                })
                .unwrap();
            cx.update_window(window.into(), |_, window, _| {
                assert_eq!(window.takes_touch_drag(hue.center()), !disabled)
            })
            .unwrap();
        }
    }
}
