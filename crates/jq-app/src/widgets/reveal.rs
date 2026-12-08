//! How menus and popovers open, as shadcn's do (`data-open:animate-in fade-in-0 zoom-in-95 duration-100
//! data-[side=bottom]:slide-in-from-top-2 …`, tw-animate-css with its `ease`): over 100 ms the surface fades in and
//! slides the last 8 px out of the trigger's side.
//!
//! Departures from shadcn:
//! - No `zoom-in-95`: GPUI has no transform for elements (only images and SVGs take one).
//! - No exit motion (`animate-out fade-out-0 zoom-out-95`): a closing menu or popover is gone in the frame its state
//!   flips.
//! - The shadow fades in later than the surface (with the cube of the fade). GPUI's `opacity` goes into each
//!   primitive on its own instead of fading the composited surface, and a shadow is painted as a whole blurred
//!   rectangle under it: mid-fade it would show through the half transparent surface as a dark slab. (gpui-component's
//!   dropdowns do the same.)

use std::time::{Duration, Instant};

use gpui_kit::base::{Easing, Placement};
use gpui_kit::{Animation, App, BoxShadow, Styled, px};

/// `duration-100`.
pub const DURATION: Duration = Duration::from_millis(100);
/// `slide-in-from-*-2`: 0.5 rem.
const SLIDE: f32 = 8.0;

/// The opening's timing: [`DURATION`] on CSS's `ease`, for an element of its own (`with_animation`).
pub fn animation() -> Animation {
    Animation::new(DURATION).with_easing(ease)
}

/// How far a surface opened at `opened` is into its opening at `now`, eased; at once 1 where the system asks for less
/// motion. For a surface that cannot be wrapped in an animation element (it is found by tests through
/// `test_support`, which an animation element cannot take): its view asks for animation frames while this is below 1.
pub fn progress(opened: Instant, now: Instant, cx: &App) -> f32 {
    if cx.reduce_motion() {
        return 1.0;
    }
    let elapsed = now.saturating_duration_since(opened).as_secs_f32() / DURATION.as_secs_f32();
    ease(elapsed.min(1.0))
}

fn ease(delta: f32) -> f32 {
    Easing::Ease.sample(delta)
}

/// The surface `delta` of the way into its opening, on `side` of its trigger, with its resting `shadows`.
pub fn reveal<E: Styled>(surface: E, side: Placement, shadows: &[BoxShadow], delta: f32) -> E {
    let slide = px(SLIDE * (1.0 - delta));
    let surface = surface.opacity(delta).shadow(faded(shadows, delta * delta * delta));
    match side {
        // Below the trigger it comes down out of the trigger's edge (`slide-in-from-top-2`), and so on.
        Placement::Bottom => surface.top(-slide),
        Placement::Top => surface.top(slide),
        Placement::Right => surface.left(-slide),
        Placement::Left => surface.left(slide),
    }
}

/// The surface `delta` of the way into an opening without a slide, only fading in (a context menu's: `fade-in-0`
/// without `slide-in-from-*`), with its resting `shadows`.
pub fn fade_in<E: Styled>(surface: E, shadows: &[BoxShadow], delta: f32) -> E {
    surface.opacity(delta).shadow(faded(shadows, delta * delta * delta))
}

/// `shadows` at `share` of their strength.
fn faded(shadows: &[BoxShadow], share: f32) -> Vec<BoxShadow> {
    shadows
        .iter()
        .map(|shadow| {
            let mut shadow = shadow.clone();
            shadow.color.a *= share;
            shadow
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Hsla, div, point};

    use super::*;

    fn shadow() -> BoxShadow {
        BoxShadow {
            color: Hsla { h: 0.0, s: 0.0, l: 0.0, a: 0.5 },
            offset: point(px(0.0), px(4.0)),
            blur_radius: px(8.0),
            spread_radius: px(0.0),
            inset: false,
        }
    }

    #[test]
    fn fades_in_and_slides_out_of_the_triggers_side() {
        let mut start = reveal(div(), Placement::Bottom, &[shadow()], 0.0);
        let style = start.style();
        assert_eq!(style.opacity, Some(0.0));
        assert_eq!(style.inset.top, Some(px(-8.0).into()), "above its place, under the trigger");
        assert_eq!(style.box_shadow.as_ref().map(|shadows| shadows[0].color.a), Some(0.0));
        let mut above = reveal(div(), Placement::Top, &[shadow()], 0.0);
        assert_eq!(above.style().inset.top, Some(px(8.0).into()), "below its place, over the trigger");
        let mut beside = reveal(div(), Placement::Left, &[shadow()], 0.0);
        assert_eq!(beside.style().inset.left, Some(px(8.0).into()));
        let mut end = reveal(div(), Placement::Bottom, &[shadow()], 1.0);
        let style = end.style();
        assert_eq!((style.opacity, style.inset.top), (Some(1.0), Some(px(0.0).into())));
        assert_eq!(style.box_shadow.as_ref().map(|shadows| shadows[0].color.a), Some(0.5), "resting shadow");
    }

    #[test]
    fn the_shadow_comes_in_after_the_surface() {
        let mut half = reveal(div(), Placement::Bottom, &[shadow()], 0.5);
        let shadow = half.style().box_shadow.as_ref().unwrap()[0].color.a;
        assert!(shadow < 0.5 * 0.5 * 0.5, "{shadow}");
    }
}
