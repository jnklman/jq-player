//! How menus, popovers and dialogs open and close, as shadcn's do (`data-open:animate-in fade-in-0 zoom-in-95
//! duration-100 data-[side=bottom]:slide-in-from-top-2 … data-closed:animate-out fade-out-0 zoom-out-95`,
//! tw-animate-css with its `ease`): over 100 ms the surface fades in, grows from 95 % and, for a dropdown, a select or
//! a popover, slides the last 8 px out of the trigger's side; closing, it fades out shrinking to 95 % where it rests,
//! without a slide ([`leaving`]). It grows and shrinks about the
//! point bits-ui gives as `--bits-*-content-transform-origin` (the trigger's side and the alignment, [`origin`]); a
//! dialog about its middle. The growth is the vendored GPUI's `scale` (`vendor/README.md`): only what is painted
//! grows, not where the pointer hits it, which matters for 100 ms.
//!
//! A closed surface no longer takes input: its owner keeps drawing it until it is gone, as bits-ui's `Presence` keeps
//! the content mounted while it animates out.
//!
//! Departures from shadcn:
//! - The shadow fades in later than the surface (with the cube of the fade). GPUI's `opacity` goes into each
//!   primitive on its own instead of fading the composited surface, and a shadow is painted as a whole blurred
//!   rectangle under it: mid-fade it would show through the half transparent surface as a dark slab. (gpui-component's
//!   dropdowns do the same.)
//! - Text and icons are stretched as rasterized while they grow, not drawn sharp at each size; at 95 % to 100 % over
//!   100 ms, as a browser also does with a layer it animates.

use std::time::{Duration, Instant};

use gpui_kit::base::{Align, Easing, Placement};
use gpui_kit::{Animation, App, BoxShadow, Point, Styled, point, px};

/// `duration-100`.
pub const DURATION: Duration = Duration::from_millis(100);
/// `slide-in-from-*-2`: 0.5 rem.
const SLIDE: f32 = 8.0;
/// `zoom-in-95`: the scale an opening starts at.
const ZOOM: f32 = 0.95;
/// A dialog's transform origin: its middle (CSS's default).
pub const MIDDLE: Point<f32> = Point { x: 0.5, y: 0.5 };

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

/// How far a surface that began closing at `closing` (the executor's time, which tests advance) is still shown at
/// `now`: from 1 down towards 0, for [`zoom_in`] (`animate-out fade-out-0 zoom-out-95`, the opening backwards without
/// its slide). `None` once it is gone, and at once where the system asks for less motion.
pub fn leaving(closing: Instant, now: Instant, cx: &App) -> Option<f32> {
    let delta = 1.0 - progress(closing, now, cx);
    (delta > 0.0).then_some(delta)
}

fn ease(delta: f32) -> f32 {
    Easing::Ease.sample(delta)
}

/// Where a surface on `side` of its trigger, lined up with it by `align`, grows from, as fractions of its size: the
/// middle of its edge at the trigger for `Align::Center`, that edge's start or end corner otherwise (bits-ui's
/// `transformOrigin` middleware without an arrow).
pub fn origin(side: Placement, align: Align) -> Point<f32> {
    let along = match align {
        Align::Start => 0.0,
        Align::Center => 0.5,
        Align::End => 1.0,
    };
    match side {
        Placement::Bottom => point(along, 0.0),
        Placement::Top => point(along, 1.0),
        Placement::Right => point(0.0, along),
        Placement::Left => point(1.0, along),
    }
}

/// The surface `delta` of the way into its opening, on `side` of its trigger and lined up with it by `align`, with its
/// resting `shadows`: it fades in, grows from [`origin`] and slides out of the trigger's side.
pub fn reveal<E: Styled>(surface: E, side: Placement, align: Align, shadows: &[BoxShadow], delta: f32) -> E {
    let slide = px(SLIDE * (1.0 - delta));
    let surface = zoom_in(surface, origin(side, align), shadows, delta);
    match side {
        // Below the trigger it comes down out of the trigger's edge (`slide-in-from-top-2`), and so on.
        Placement::Bottom => surface.top(-slide),
        Placement::Top => surface.top(slide),
        Placement::Right => surface.left(-slide),
        Placement::Left => surface.left(slide),
    }
}

/// The surface `delta` of the way into an opening without a slide (`fade-in-0 zoom-in-95`: a context menu's, which
/// has no `slide-in-from-*`, and a dialog's about its [`MIDDLE`]): it fades in and grows from `origin`, with its
/// resting `shadows`.
pub fn zoom_in<E: Styled>(surface: E, origin: Point<f32>, shadows: &[BoxShadow], delta: f32) -> E {
    surface
        .opacity(delta)
        .scale(ZOOM + (1.0 - ZOOM) * delta)
        .transform_origin(origin)
        .shadow(faded(shadows, delta * delta * delta))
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
    fn fades_in_grows_and_slides_out_of_the_triggers_side() {
        let mut start = reveal(div(), Placement::Bottom, Align::Start, &[shadow()], 0.0);
        let style = start.style();
        assert_eq!(style.opacity, Some(0.0));
        assert_eq!(style.scale, Some(0.95), "zoom-in-95");
        assert_eq!(style.transform_origin, Some(point(0.0, 0.0)), "the trigger's corner it lines up with");
        assert_eq!(style.inset.top, Some(px(-8.0).into()), "above its place, under the trigger");
        assert_eq!(style.box_shadow.as_ref().map(|shadows| shadows[0].color.a), Some(0.0));
        let mut above = reveal(div(), Placement::Top, Align::End, &[shadow()], 0.0);
        assert_eq!(above.style().inset.top, Some(px(8.0).into()), "below its place, over the trigger");
        assert_eq!(above.style().transform_origin, Some(point(1.0, 1.0)));
        let mut beside = reveal(div(), Placement::Left, Align::Center, &[shadow()], 0.0);
        assert_eq!(beside.style().inset.left, Some(px(8.0).into()));
        assert_eq!(beside.style().transform_origin, Some(point(1.0, 0.5)));
        let mut end = reveal(div(), Placement::Bottom, Align::Start, &[shadow()], 1.0);
        let style = end.style();
        assert_eq!(
            (style.opacity, style.scale, style.inset.top),
            (Some(1.0), Some(1.0), Some(px(0.0).into()))
        );
        assert_eq!(style.box_shadow.as_ref().map(|shadows| shadows[0].color.a), Some(0.5), "resting shadow");
    }

    #[test]
    fn grows_from_the_triggers_side_as_bits_ui_says() {
        assert_eq!(origin(Placement::Bottom, Align::Center), point(0.5, 0.0));
        assert_eq!(origin(Placement::Top, Align::Start), point(0.0, 1.0));
        assert_eq!(origin(Placement::Right, Align::Start), point(0.0, 0.0));
        assert_eq!(origin(Placement::Left, Align::End), point(1.0, 1.0));
    }

    #[test]
    fn a_zoom_has_no_slide() {
        let mut half = zoom_in(div(), MIDDLE, &[shadow()], 0.5);
        let style = half.style();
        assert_eq!((style.scale, style.transform_origin), (Some(0.975), Some(MIDDLE)));
        assert_eq!((style.inset.top, style.inset.left), (None, None));
    }

    #[test]
    fn the_shadow_comes_in_after_the_surface() {
        let mut half = reveal(div(), Placement::Bottom, Align::Start, &[shadow()], 0.5);
        let shadow = half.style().box_shadow.as_ref().unwrap()[0].color.a;
        assert!(shadow < 0.5 * 0.5 * 0.5, "{shadow}");
    }

    /// The vendored GPUI's scale (`vendor/gpui-pre`, whose own tests do not build outside Zed's workspace): what a
    /// `scale` style paints where.
    #[test]
    fn the_scale_paints_about_its_origin() {
        use gpui_kit::{
            Bounds, Corners, Edges, ElementTransform, Primitive, Quad, ScaledPixels, TransformationMatrix,
        };
        let at = |x: f32, y: f32| point(ScaledPixels(x), ScaledPixels(y));
        let square =
            Bounds { origin: at(10.0, 0.0), size: gpui_kit::size(ScaledPixels(10.0), ScaledPixels(10.0)) };

        let half = ElementTransform::about(0.5, at(10.0, 20.0));
        assert_eq!(half.apply_point(at(10.0, 20.0)), at(10.0, 20.0), "the origin stays");
        let painted = half.apply_bounds(square);
        assert_eq!((painted.origin, painted.size.width), (at(10.0, 10.0), ScaledPixels(5.0)));
        let nested = half.then_inner(ElementTransform::about(0.5, at(0.0, 0.0)));
        assert_eq!(nested.scale, 0.25);
        assert_eq!(nested.apply_point(at(8.0, 4.0)), half.apply_point(at(4.0, 2.0)), "the inner scale first");

        let quad = Quad {
            bounds: square,
            content_mask: gpui_kit::ContentMask { bounds: square },
            corner_radii: Corners::all(ScaledPixels(4.0)),
            border_widths: Edges::all(ScaledPixels(2.0)),
            ..Quad::default()
        };
        let Primitive::Quad(quad) = ElementTransform::about(0.5, at(0.0, 0.0)).apply(Primitive::Quad(quad))
        else {
            panic!("still a quad");
        };
        assert_eq!((quad.bounds.origin, quad.content_mask.bounds), (at(5.0, 0.0), quad.bounds));
        assert_eq!(
            (quad.corner_radii.top_left, quad.border_widths.left),
            (ScaledPixels(2.0), ScaledPixels(1.0))
        );

        let matrix = ElementTransform::about(2.0, at(1.0, 1.0)).apply_matrix(TransformationMatrix::unit());
        assert_eq!((matrix.rotation_scale, matrix.translation), ([[2.0, 0.0], [0.0, 2.0]], [-1.0, -1.0]));
    }
}
