//! The width an element was given, for a view that lays itself out by it.

use gpui_kit::prelude::*;
use gpui_kit::{Context, Pixels, canvas};

/// Keeps the width of the box it is put into (which must be `relative`) in the view's `width`, and draws the view again
/// when it changes. Draws nothing itself.
pub fn measured_width<V: 'static>(
    width: fn(&mut V) -> &mut Option<Pixels>,
    cx: &Context<V>,
) -> impl IntoElement + use<V> {
    let this = cx.entity().downgrade();
    canvas(
        move |bounds, window, cx| {
            let now = Some(bounds.size.width);
            let _ = this.update(cx, |this, _| {
                let width = width(this);
                if *width != now {
                    *width = now;
                    // `notify` does nothing while drawing.
                    window.request_animation_frame();
                }
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
