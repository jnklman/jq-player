//! The parts of a form round its controls: a labelled field (its caption above it in `text::XS`, `muted_foreground`), a
//! hint, a warning and a section's heading.

use gpui_kit::prelude::*;
use gpui_kit::{Div, IntoElement, SharedString, div, rgb};

use crate::theme::{StyleExt, color, space, text};

/// A field with its label above.
pub fn field(label: impl IntoElement, control: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .items_stretch()
        .gap(space(1.0))
        .text(text::XS)
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(label)
        .child(control)
}

/// A hint under a field (`text::XS`, `muted_foreground`).
pub fn hint(text_: impl Into<SharedString>) -> Div {
    div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(text_.into())
}

/// What is wrong, under the field it is about (`text::XS`, `stop_soft`).
pub fn warning(text_: impl Into<SharedString>) -> Div {
    div().text(text::XS).text_color(rgb(color::STOP_SOFT)).child(text_.into())
}

/// The heading of a section of a form: semibold `text::XS` in `fg_2`, a `line` under it.
pub fn section_heading(title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(rgb(color::LINE))
        .pb(space(1.5))
        .text(text::XS)
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(rgb(color::FG_2))
        .child(title.into())
}
