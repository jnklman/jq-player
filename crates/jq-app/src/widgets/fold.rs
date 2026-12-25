//! What folds a section of a dialog open: the caret that turns with it and the row that is pressed.

use std::time::Duration;

use gpui_kit::base::{Button as BaseButton, transition};
use gpui_kit::component::Icon as IconElement;
use gpui_kit::prelude::*;
use gpui_kit::{App, ClickEvent, ElementId, SharedString, Window, div, px, radians, rgb};

use super::controls::clickable;
use super::{eased, icon};
use crate::assets::Icon;
use crate::theme::{StyleExt, color, space, text};

/// How long the caret takes to turn.
const TURN: Duration = Duration::from_millis(150);

/// A 12 px caret to the right, turned down while `open`; it turns as that changes, which `id` keeps.
pub fn fold_caret(id: impl Into<ElementId>, open: bool, window: &mut Window, cx: &mut App) -> IconElement {
    let turn = if open { std::f32::consts::FRAC_PI_2 } else { 0.0 };
    let turn = transition((id.into(), "caret"), turn, eased(TURN), window, cx);
    icon(Icon::CaretRight, px(12.0)).rotate(radians(turn))
}

/// The row that folds a section open and closed: the [`fold_caret`] and `label` (`text::XS`, `muted_foreground`).
pub fn fold_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    open: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> BaseButton {
    let (id, label) = (id.into(), label.into());
    let caret = fold_caret(id.clone(), open, window, cx);
    clickable(BaseButton::new(id))
        .accessibility_label(label.clone())
        .aria_expanded(open)
        .on_click(on_click)
        .flex()
        .items_center()
        .justify_start()
        .gap(space(1.5))
        .text(text::XS)
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(div().flex().flex_none().child(caret))
        .child(label)
}
