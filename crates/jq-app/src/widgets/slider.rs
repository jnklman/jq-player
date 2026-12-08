//! The slider with a button that swaps it for a number field (`components/fields/SliderField.svelte` over
//! `slider.svelte`): to enter an exact value. The choice holds for this field only, or, for a field
//! [remembered](SliderField::remembered) under a name, for every field of that name from then on (the inspector's: a
//! volume set by number on one cue is set by number on the next). The number field works in the units it shows, which
//! need not be the slider's (a fader position against dB).
//!
//! The slider is gpui-base's unstyled `Slider` with its track, indicator and thumb (role, value, keyboard: the arrows
//! step, Page Up/Down ten steps, Home/End to the ends; Space stays GO), drawn as shadcn's: a `h-1` track in `bg-muted`
//! with the range in `bg-primary` up to the thumb, the thumb `size-3 rounded-full bg-fg`, a little larger while dragged
//! (`active:scale-115`, here the size: GPUI cannot scale), faded when disabled (`theme::DISABLED`). As bits-ui's
//! `thumbPositioning="contain"`, the thumb stays inside the track: the indicator that maps the pointer is inset by half
//! a thumb on either side. While the pointer is over the slider or the thumb is dragged (also while disabled), a tooltip
//! over the thumb shows the value (`keepOpen`); a double click puts the value back to `reset`. Not gpui-component's
//! `Slider`: its thumb is a ring in the bar's colour with a halo that grows on hover, hidden when disabled, and it has
//! no tooltip or reset.
//!
//! A drag reports each value as it goes ([`SliderField::on_change`], the inspector's live set) and the value it
//! ends on ([`SliderField::on_commit`]); a step from the keyboard is both at once.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::slider::{SliderEvent, SliderState};
use gpui_kit::base::{
    Slider, SliderIndicator, SliderThumb, SliderTrack, Transition, ValueMapping, transition,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, ElementId, Entity, FocusHandle, Global, MouseButton, MouseDownEvent, SharedString,
    Subscription, TestSupportExt, Window, div, point, px, relative, rgb, size,
};
use gpui_kit::{Corners, Edges};

use super::controls::{EASE_IN_OUT, focus_outline, focus_visible, ghost, scrim};
use super::{NumberField, NumberSpec, Tip, TipExt, icon, pinned, reveal_focus};
use crate::assets::Icon;
use crate::i18n::t;
use crate::theme::{color, radius, space};

/// The thumb (`size-3`).
const THUMB: f32 = 12.0;
/// The thumb while dragged (`active:scale-115`).
const THUMB_PRESSED: f32 = THUMB * 1.15;
/// `transition-transform` (150 ms, Tailwind's default easing).
const PRESS: Duration = Duration::from_millis(150);

/// The range of a [`SliderField`] and what a double click puts it back to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderSpec {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub reset: Option<f64>,
}

/// What a [`SliderField`] calls with a value.
type ValueHandler = dyn Fn(f64, &mut Window, &mut App);
/// How the tooltip words a value (`format`).
type Format = dyn Fn(f64) -> String;

/// `value` on the slider's step grid from `min`, without the float noise of the steps (0.30000000000000004).
pub fn snapped(value: f64, spec: &SliderSpec) -> f64 {
    let on_grid =
        if spec.step > 0.0 { spec.min + ((value - spec.min) / spec.step).round() * spec.step } else { value };
    (on_grid.clamp(spec.min, spec.max) * 1e9).round() / 1e9
}

/// The names of the remembered fields that show the number field ([`SliderField::remembered`]).
#[derive(Default)]
struct Typed(HashSet<&'static str>);

impl Global for Typed {}

/// A slider or, after its button, a number field (`SliderField`); see the module documentation. Kept by its owner
/// (a keyed state), told the value each frame ([`SliderField::show`]).
pub struct SliderField {
    state: Entity<SliderState>,
    number: Entity<NumberField>,
    focus: FocusHandle,
    /// The accessible name of the slider and the number field.
    name: SharedString,
    spec: SliderSpec,
    format: Rc<Format>,
    disabled: bool,
    /// The number field is shown instead of the slider.
    typing: bool,
    /// The name its choice is remembered under.
    remembered: Option<&'static str>,
    /// Only the slider, without the button to the number field (the web UI's bare `Slider`).
    bare: bool,
    /// A drag is under way: the value from outside waits for its end.
    dragging: bool,
    /// The mouse button is down on the slider: what it set is not reported yet (the slider's events come later),
    /// so the value from outside must not put it back meanwhile.
    held: bool,
    hovered: bool,
    on_change: Option<Rc<ValueHandler>>,
    on_commit: Option<Rc<ValueHandler>>,
    _subscription: Subscription,
}

impl SliderField {
    pub fn new(
        name: impl Into<SharedString>,
        spec: SliderSpec,
        number: NumberSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::mapped(name, spec, None, number, window, cx)
    }

    /// A slider whose values do not spread evenly along the track: `mapping` takes a value to its place (0…1)
    /// and back (a fader's taper).
    pub fn mapped(
        name: impl Into<SharedString>,
        spec: SliderSpec,
        mapping: Option<ValueMapping>,
        number: NumberSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name: SharedString = name.into();
        let state = cx.new(|_| {
            let state = slider_state(&spec);
            match mapping {
                Some(mapping) => state.mapping(mapping),
                None => state,
            }
        });
        let subscription = cx.subscribe_in(&state, window, |this, _, event: &SliderEvent, window, cx| {
            match event {
                SliderEvent::Change(value) => {
                    this.dragging = true;
                    let value = snapped(f64::from(value.end()), &this.spec);
                    if let Some(handler) = this.on_change.clone() {
                        handler(value, window, cx);
                    }
                }
                SliderEvent::Release(value) => {
                    this.dragging = false;
                    let value = snapped(f64::from(value.end()), &this.spec);
                    if let Some(handler) = this.on_commit.clone() {
                        handler(value, window, cx);
                    }
                }
            }
            cx.notify();
        });
        let number = cx.new(|cx| NumberField::new(name.clone(), number, window, cx));
        Self {
            state,
            number,
            focus: cx.focus_handle().tab_stop(true),
            name,
            spec,
            format: Rc::new(|value| value.to_string()),
            disabled: false,
            typing: false,
            remembered: None,
            bare: false,
            dragging: false,
            held: false,
            hovered: false,
            on_change: None,
            on_commit: None,
            _subscription: subscription,
        }
    }

    /// Called with each value while the slider is dragged (`onValueChange`); replaces the handler set before.
    pub fn on_change(&mut self, handler: impl Fn(f64, &mut Window, &mut App) + 'static) {
        self.on_change = Some(Rc::new(handler));
    }

    /// Called with the value a drag, a click, a key or a double click ends on (`onValueCommit`).
    pub fn on_commit(&mut self, handler: impl Fn(f64, &mut Window, &mut App) + 'static) {
        self.on_commit = Some(Rc::new(handler));
    }

    /// Called with a value entered in the number field (`number.onchange`).
    pub fn on_number(
        &mut self,
        handler: impl Fn(f64, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.number.update(cx, |field, _| {
            field.on_change(move |value, window, cx| {
                if let Some(value) = value {
                    handler(value, window, cx);
                }
            })
        });
    }

    /// The number field's range, step and unit (`number.min`, `number.unit`, …), as it is now.
    pub fn number(
        &mut self,
        spec: NumberSpec,
        unit: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.number.update(cx, |field, cx| field.configure(spec, unit, SharedString::default(), window, cx));
    }

    /// Only the slider, without the button that swaps it for the number field (`slider.svelte` alone).
    pub fn bare(&mut self) {
        self.bare = true;
    }

    /// How the tooltip words a value (`format`, by default the plain number).
    pub fn format(&mut self, format: impl Fn(f64) -> String + 'static) {
        self.format = Rc::new(format);
    }

    /// The value from outside (the slider's, and the number field's in its own units), unless a drag is under way;
    /// `disabled` locks both.
    pub fn show(
        &mut self,
        value: f64,
        number: f64,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if disabled != self.disabled {
            self.disabled = disabled;
            cx.notify();
        }
        if !self.dragging && !self.held && f64::from(self.state.read(cx).value().end()) != value {
            self.state.update(cx, |state, cx| state.set_value(value as f32, window, cx));
        }
        self.number.update(cx, |field, cx| field.show(Some(number), disabled, window, cx));
    }

    /// Keeps the choice between slider and number field under `name`: the field starts with the one last chosen in
    /// a field of that name, and a choice here holds for those made later.
    pub fn remembered(mut self, name: &'static str, cx: &App) -> Self {
        self.remembered = Some(name);
        self.typing = cx.try_global::<Typed>().is_some_and(|typed| typed.0.contains(name));
        self
    }

    /// Swaps slider and number field, also while disabled (to read the exact value); an enabled number field comes
    /// with its text selected.
    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.typing = !self.typing;
        if let Some(name) = self.remembered {
            let typed = &mut cx.default_global::<Typed>().0;
            if self.typing {
                typed.insert(name);
            } else {
                typed.remove(name);
            }
        }
        if self.typing && !self.disabled {
            self.number.update(cx, |field, cx| field.focus(window, cx));
        }
        cx.notify();
    }

    /// A double click: back to `reset`, as a change and a commit.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reset) = self.spec.reset else {
            return;
        };
        self.dragging = false;
        self.state.update(cx, |state, cx| state.set_value(reset as f32, window, cx));
        if let Some(handler) = self.on_change.clone() {
            handler(reset, window, cx);
        }
        if let Some(handler) = self.on_commit.clone() {
            handler(reset, window, cx);
        }
        cx.notify();
    }

    fn slider(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let percentage = state.percentage().end.clamp(0.0, 1.0);
        let value = f64::from(state.value().end());
        let bounds = state.bounds();
        let disabled = self.disabled;
        let key = (ElementId::Name(format!("slider-thumb-{}", self.state.entity_id()).into()), "size");
        let thumb = if self.dragging { THUMB_PRESSED } else { THUMB };
        let thumb = transition(key, px(thumb), Transition::new(PRESS).easing(EASE_IN_OUT), window, cx);
        let ring = focus_visible(&self.focus, window, cx);
        let tip = (self.hovered || self.dragging) && bounds.size.width > px(0.0);
        let tip = tip.then(|| {
            // The thumb's box: its middle at the value along the indicator, which is half a thumb inside the track.
            let middle = point(bounds.left() + bounds.size.width * percentage, bounds.center().y);
            let half = px(THUMB / 2.0);
            let thumb_bounds =
                Bounds::new(point(middle.x - half, middle.y - half), size(half * 2.0, half * 2.0));
            let tip = Tip::new((self.format)(snapped(value, &self.spec)));
            pinned(thumb_bounds, &tip).into_any_element()
        });
        let line = space(1.0);
        let middle = (space(8.0) - line) / 2.0;
        let slider = Slider::new(&self.state)
            .track_focus(&self.focus)
            .accessibility_label(self.name.clone())
            .disabled(disabled)
            .flex()
            .w_full()
            .min_h(space(8.0))
            .items_center()
            .when(disabled, |this| this.cursor_not_allowed())
            .child(
                SliderTrack::new(&self.state)
                    .disabled(disabled)
                    .relative()
                    .w_full()
                    .h(space(8.0))
                    // The track (`h-1 rounded-full bg-muted`).
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(middle)
                            .h(line)
                            .rounded(radius::FULL)
                            .bg(rgb(color::MUTED)),
                    )
                    .child(
                        SliderIndicator::new(&self.state)
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(THUMB / 2.0))
                            .right(px(THUMB / 2.0))
                            // The range from the track's start to the thumb's middle.
                            .child(
                                div()
                                    .absolute()
                                    .top(middle)
                                    .h(line)
                                    .left(px(-THUMB / 2.0))
                                    .right(relative(1.0 - percentage))
                                    .rounded_l(radius::FULL)
                                    .bg(rgb(color::PRIMARY)),
                            )
                            .child(
                                SliderThumb::new(&self.state)
                                    .disabled(disabled)
                                    .absolute()
                                    .left(relative(percentage))
                                    .ml(-thumb / 2.0)
                                    .top((space(8.0) - thumb) / 2.0)
                                    .size(thumb)
                                    .rounded(radius::FULL)
                                    .bg(rgb(color::FG))
                                    .when(ring, |this| this.child(focus_outline(radius::FULL, 1.0))),
                            ),
                    ),
            )
            // The thumb lies on the track.
            .when(disabled, |this| this.child(scrim(Corners::default(), Edges::default())));
        div()
            .id("slider")
            .flex()
            .flex_1()
            .min_w_0()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            // A double click resets; its second press must not move the thumb to the pointer first.
            .capture_any_mouse_down(cx.listener(|this, e: &MouseDownEvent, window, cx| {
                if e.button != MouseButton::Left || this.disabled {
                    return;
                }
                if e.click_count == 2 && this.spec.reset.is_some() {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.reset(window, cx);
                } else {
                    this.held = true;
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, _, _, _| this.held = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.held = false))
            .child(reveal_focus(&self.focus, slider))
            .children(tip)
            .test_support()
    }
}

fn slider_state(spec: &SliderSpec) -> SliderState {
    SliderState::new().min(spec.min as f32).max(spec.max as f32).step(spec.step as f32)
}

impl Render for SliderField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.bare {
            return div().flex().min_w_0().child(self.slider(window, cx));
        }
        let label = if self.typing { t!("field.use_slider") } else { t!("field.enter_value") };
        let glyph = if self.typing { Icon::SlidersHorizontal } else { Icon::Textbox };
        // `variant="ghost" size="icon-xs"`: `size-6 rounded-md`, the icon 1.2 em of `text-sm`.
        // Never disabled: a locked value can still be read as a number.
        let button = ghost("slider-mode", true)
            .size(space(6.0))
            .rounded(radius::MD)
            .ml_auto()
            .flex_none()
            .accessibility_label(label.clone())
            .toggled(self.typing)
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
            .child(icon(glyph, px(14.0 * 1.2)))
            .with_tip(Tip::new(label));
        let control = if self.typing {
            div().w(space(28.0)).child(self.number.clone()).into_any_element()
        } else {
            self.slider(window, cx).into_any_element()
        };
        div().flex().min_w_0().items_center().gap(space(2.0)).child(control).child(button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_land_on_the_step_grid() {
        let pan = SliderSpec { min: -1.0, max: 1.0, step: 0.01, reset: Some(0.0) };
        assert_eq!(snapped(0.299_999_99, &pan), 0.3);
        assert_eq!(snapped(-0.004, &pan), 0.0);
        assert_eq!(snapped(1.7, &pan), 1.0);
        let whole = SliderSpec { min: 0.0, max: 10.0, step: 2.0, reset: None };
        assert_eq!(snapped(4.9, &whole), 4.0);
    }
}
