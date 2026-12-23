//! The width or size an element was given, for a view that lays itself out by it.

use gpui_kit::prelude::*;
use gpui_kit::{Bounds, Context, Pixels, Size, canvas};

/// Keeps the width of the box it is put into (which must be `relative`) in the view's `width`, and draws the view again
/// when it changes. Draws nothing itself.
pub fn measured_width<V: 'static>(
    width: fn(&mut V) -> &mut Option<Pixels>,
    cx: &Context<V>,
) -> impl IntoElement + use<V> {
    measured(|bounds| bounds.size.width, width, cx)
}

/// [`measured_width`] with the height.
pub fn measured_size<V: 'static>(
    size: fn(&mut V) -> &mut Option<Size<Pixels>>,
    cx: &Context<V>,
) -> impl IntoElement + use<V> {
    measured(|bounds| bounds.size, size, cx)
}

fn measured<V: 'static, T: PartialEq + 'static>(
    of: fn(Bounds<Pixels>) -> T,
    kept: fn(&mut V) -> &mut Option<T>,
    cx: &Context<V>,
) -> impl IntoElement + use<V, T> {
    let this = cx.entity().downgrade();
    canvas(
        move |bounds, window, cx| {
            let now = Some(of(bounds));
            let _ = this.update(cx, |this, _| {
                let kept = kept(this);
                if *kept != now {
                    *kept = now;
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
