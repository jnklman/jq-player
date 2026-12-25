//! How something is doing: a dot in the colour of its state, a line with the dot and a text, and a circle that turns
//! while something is worked on.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, BoxShadow, Div, ElementId, Role, SharedString, Stateful, div,
    point, px, radians, rgb,
};

use super::icon;
use crate::assets::Icon;
use crate::theme::{StyleExt, alpha, color, radius, space, text};

/// The state a [`status_dot`] shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    /// Running, but not as it should.
    Warning,
    Error,
    Off,
}

/// A dot in the colour of a state (green running, orange for a warning, red failed, grey off): 8 px with a 3 px ring of
/// its colour at 15 %.
pub fn status_dot(status: Status) -> impl IntoElement {
    let dot = match status {
        Status::Running => color::GO,
        Status::Warning => color::FADE_SOFT,
        Status::Error => color::STOP_SOFT,
        Status::Off => color::MUTED_FOREGROUND,
    };
    div().flex_none().size(space(2.0)).rounded(radius::FULL).bg(rgb(dot)).shadow(vec![BoxShadow {
        color: alpha(dot, 0.15),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(3.0),
        inset: false,
    }])
}

/// A 16 px circle that turns while something is worked on, `id` its animation's; it stands still with reduced motion.
pub fn spinner(id: &'static str, colour: u32, cx: &App) -> AnyElement {
    let circle = icon(Icon::CircleNotch, px(16.0)).text_color(rgb(colour));
    if cx.reduce_motion() {
        return circle.into_any_element();
    }
    let turn = Animation::new(Duration::from_secs(1)).repeat();
    circle
        .with_animation(id, turn, |circle, progress| circle.rotate(radians(progress * std::f32::consts::TAU)))
        .into_any_element()
}

/// A [`status_dot`] with what it stands for beside it (`text::XS`), in the colour of a warning or a failure.
pub fn status_line(id: impl Into<ElementId>, status: Status, said: impl Into<SharedString>) -> Stateful<Div> {
    let said = said.into();
    let colour = match status {
        Status::Error => color::STOP_SOFT,
        Status::Warning => color::FADE_SOFT,
        Status::Running | Status::Off => color::FG_2,
    };
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(said.clone())
        .flex()
        .items_center()
        .gap(space(2.5))
        // Room for the ring of the dot.
        .pl(px(3.0))
        .text(text::XS)
        .text_color(rgb(colour))
        .child(status_dot(status))
        .child(div().flex_1().min_w_0().child(said))
}
