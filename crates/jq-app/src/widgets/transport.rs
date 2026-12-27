//! The big transport buttons (GO, FADE ALL, PAUSE ALL, STOP ALL). Coloured, on a solid ledge in a darker shade 4 px
//! below that the button sinks onto while pressed (in 100 ms); at least 96 px high, `radius::XL`, bold; disabled at
//! [`DISABLED`], the button with its ledge faded as one (drawn in the faded colours over the
//! panel, see [`over`]).
//!
//! gpui-base's `Button` gives it its role, name, focus and keyboard (Enter; Space is GO, see `keys`); the look is
//! drawn here. Not gpui-component's `Button`: its pressed look is a colour only and replaces any pressed style of the
//! caller, so the sinking can't be had. A press does not take the focus (like the header's controls), and the
//! pressed state is kept here (rather than as GPUI's `active` style) so it can move in a transition.

use std::time::Duration;

use gpui_kit::base::{Button as BaseButton, Transition, transition};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, BoxShadow, Div, ElementId, Entity, FontWeight, Hsla, MouseButton, Pixels, SharedString, Window, div,
    point, px, rgb,
};

use super::controls::{EASE_IN_OUT, focus_handle, focus_outline, focus_visible};
use crate::theme::{DISABLED, StyleExt, color, over, radius, space, text};

/// How long the button takes to sink or rise.
const PRESS: Duration = Duration::from_millis(100);
/// How far the button sinks, the height of its ledge.
pub const LEDGE: f32 = 4.0;

/// A transport button's colours: face, text and ledge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub fill: u32,
    pub foreground: u32,
    pub ledge: u32,
}

impl Look {
    /// The colours of the disabled button over the panel it sits on.
    pub fn disabled(self) -> Look {
        let fade = |value: u32| over(value, DISABLED, color::PANEL);
        Look { fill: fade(self.fill), foreground: fade(self.foreground), ledge: fade(self.ledge) }
    }

    pub const GO: Look = Look { fill: color::GO, foreground: color::GO_FG, ledge: color::GO_BG };
    pub const FADE: Look = Look { fill: color::FADE, foreground: color::FADE_FG, ledge: color::FADE_BG };
    pub const PAUSE: Look = Look { fill: color::PAUSE, foreground: color::PAUSE_FG, ledge: color::PAUSE_BG };
    pub const STOP: Look = Look { fill: color::STOP, foreground: color::STOP_FG, ledge: color::STOP_BG };
}

/// A transport button `id` in `look`, named `label` for accessibility clients; `flash` rings it 4 px wide in
/// `stop_soft` (GO's lockout flash). The caller adds the label and the key hint ([`transport_hint`]) and its size; it
/// reports clicks through `on_click`.
pub fn transport_button(
    id: impl Into<SharedString>,
    look: Look,
    label: impl Into<SharedString>,
    enabled: bool,
    flash: bool,
    window: &mut Window,
    cx: &mut App,
) -> BaseButton {
    ledge_button(id, look, label, enabled, flash, radius::XL, window, cx)
        .flex_col()
        .gap(space(0.5))
        .min_h(space(24.0))
}

/// How far a button on a ledge has sunk onto it: all of it while `down`, with a short transition both ways, kept by `id`.
pub fn sunk(id: impl Into<SharedString>, down: bool, window: &mut Window, cx: &mut App) -> Pixels {
    let policy = Transition::new(PRESS).easing(EASE_IN_OUT);
    let target = px(if down { LEDGE } else { 0.0 });
    transition((ElementId::Name(id.into()), "sunk"), target, policy, window, cx)
}

/// What shows of the ledge under a button that has [`sunk`] so far.
pub fn ledge(colour: Hsla, sunk: Pixels) -> BoxShadow {
    BoxShadow {
        color: colour,
        offset: point(px(0.0), px(LEDGE) - sunk),
        blur_radius: px(0.0),
        spread_radius: px(0.0),
        inset: false,
    }
}

/// A button in a transport [`Look`] on its ledge, at any size (the start screen's "Open show"), its corners `rounded`;
/// the caller gives the size and layout.
#[allow(clippy::too_many_arguments)]
pub fn ledge_button(
    id: impl Into<SharedString>,
    look: Look,
    label: impl Into<SharedString>,
    enabled: bool,
    flash: bool,
    rounded: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> BaseButton {
    let id: SharedString = id.into();
    let look = if enabled { look } else { look.disabled() };
    let pressed = window.use_keyed_state(ElementId::Name(format!("{id}-pressed").into()), cx, |_, _| false);
    let down = enabled && *pressed.read(cx);
    let sunk = sunk(id.clone(), down, window, cx);
    let focus = focus_handle(format!("{id}-focus"), window, cx);
    let ring = focus_visible(&focus, window, cx);
    let set = move |pressed: &Entity<bool>, value: bool, cx: &mut App| {
        pressed.update(cx, |pressed, cx| {
            if *pressed != value {
                *pressed = value;
                cx.notify();
            }
        })
    };
    let (press, release, release_out) = (pressed.clone(), pressed.clone(), pressed);
    let mut shadows = vec![ledge(rgb(look.ledge).into(), sunk)];
    if flash {
        // The ring is a box shadow drawn above the ledge.
        let ring: Hsla = rgb(color::STOP_SOFT).into();
        shadows.push(BoxShadow {
            color: ring,
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(4.0),
            inset: false,
        });
    }
    BaseButton::new(ElementId::Name(id))
        .disabled(!enabled)
        .accessibility_label(label)
        .track_focus(&focus)
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            // No focus from a press (see the module documentation).
            window.prevent_default();
            if enabled {
                set(&press, true, cx);
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| set(&release, false, cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| set(&release_out, false, cx))
        .relative()
        .top(sunk)
        .rounded(rounded)
        .bg(rgb(look.fill))
        .text_color(rgb(look.foreground))
        .font_weight(FontWeight::BOLD)
        .shadow(shadows)
        .map(|this| if enabled { this.cursor_pointer() } else { this.cursor_not_allowed() })
        .when(ring, |this| this.child(focus_outline(rounded, 1.0)))
}

/// The key hint under a transport button's label (medium `text::XS`); a line of its own even when empty, so the labels
/// of a row line up.
pub fn transport_hint(hint: impl Into<SharedString>) -> Div {
    let hint: SharedString = hint.into();
    div().text(text::XS).font_weight(FontWeight::MEDIUM).whitespace_normal().child(if hint.is_empty() {
        SharedString::from("\u{a0}")
    } else {
        hint
    })
}
