//! A plain multi-line text field (`textarea.svelte`): `field-sizing-content min-h-16 w-full rounded-lg border
//! border-input bg-background px-2.5 py-2 text-sm`, growing with its text. gpui-component's `Textarea` without its
//! own look (`appearance(false)`) inside our box, as its own box draws other edges and paddings than shadcn's; the
//! border turns `ring` while the keyboard brought the focus, as [`text_input`](super::text_input)'s does.

use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Focusable, SharedString, Window, div, rgb};

use super::controls::field_focus_visible;
use super::{reveal_focus, text_menu};
use crate::theme::{color, radius, space, text};

/// The rows it grows through: two lines (`min-h-16` with its padding) to twelve, then it scrolls.
pub const ROWS: (usize, usize) = (2, 12);

/// A new state for [`text_area`], growing with its text.
pub fn text_area_state(window: &mut Window, cx: &mut gpui_kit::Context<TextareaState>) -> TextareaState {
    TextareaState::new(window, cx).auto_grow(ROWS.0, ROWS.1)
}

/// The field of `state` (made by [`text_area_state`]), named `label` for accessibility clients.
pub fn text_area(
    state: &Entity<TextareaState>,
    label: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let focus = state.focus_handle(cx);
    let key = ("text-area-focus", state.entity_id().as_u64());
    let ring = field_focus_visible(key.into(), &focus, window, cx);
    let field = div()
        .w_full()
        .min_h(space(16.0))
        .rounded(radius::LG)
        .border_1()
        .border_color(rgb(if ring { color::RING } else { color::INPUT }))
        .bg(rgb(color::BACKGROUND))
        .px(space(2.5))
        .py(space(2.0))
        .child(
            text_menu(
                ("text-area-menu", state.entity_id().as_u64()),
                state,
                Textarea::new(state)
                    .appearance(false)
                    .aria_label(label)
                    .w_full()
                    .text_size(text::SM.size)
                    .line_height(text::SM.line)
                    .text_color(rgb(color::FOREGROUND)),
                cx,
            )
            .w_full(),
        );
    reveal_focus(&focus, field)
}
