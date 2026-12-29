//! An element painted in a scene layer of its own ([`layered`]), so an outline shows above the boxes after it.
//!
//! GPUI paints siblings in order, so a ring that reaches past its box (the focus ring, 1 px outside the border) is
//! covered by a following sibling's background where they overlap, as in a button group, whose buttons share their
//! borders. A layer painted inside another is drawn above everything of the outer one, also what is painted after it
//! (`Window::paint_layer`); the content mask still clips it, unlike a deferred draw, which would also go beneath the
//! dialog or popover the ring is in, as those are deferred with higher priorities. So the ring is painted in a layer,
//! which changes nothing where it is in none, and a box whose children overlap paints them in one.
//!
//! Nested layers are drawn in the order they begin, so a layer that begins after the ring's (a disabled button of the
//! group under its scrim, which is painted in a layer) would still cover it. So a ring ([`ring`]) inside a
//! [`Layered`] waits for it: the layer paints its rings in a layer of their own after all its content.
//!
//! The primitives of one layer are drawn by kind (quads, then paths, then text), not in the order they were painted,
//! so a layer suits a row of boxes that only meet at their edges, not a stack of them.

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, ContentMask, Corners, ElementId, Global, GlobalElementId,
    InspectorElementId, LayoutId, PaintQuad, Pixels, Window, px, quad, rgb, transparent_black,
};

use crate::theme::color;

/// `child`, painted in a layer of its own (see the module).
pub fn layered(child: impl IntoElement) -> Layered {
    Layered { child: child.into_any_element() }
}

/// The element of [`layered`].
pub struct Layered {
    child: AnyElement,
}

impl Element for Layered {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.paint_layer(|window| {
            cx.default_global::<PendingRings>().0.push(Vec::new());
            self.child.paint(window, cx);
            let rings = cx.default_global::<PendingRings>().0.pop().unwrap_or_default();
            if !rings.is_empty() {
                window.paint_layer(|window| {
                    for (ring, mask) in rings {
                        window.with_content_mask(Some(mask), |window| window.paint_quad(ring));
                    }
                });
            }
        });
    }
}

/// The rings painted inside each [`Layered`] being painted (innermost last), with the content mask each was in.
#[derive(Default)]
struct PendingRings(Vec<Vec<(PaintQuad, ContentMask<Pixels>)>>);

impl Global for PendingRings {}

/// The focus ring (2 px `ring`, see `controls::focus_ring`) over `frame`, which lays it out (`controls::ring_frame`)
/// and draws nothing, with `corners`. Painted after everything else of the [`Layered`] it is in, else in a layer of its
/// own (see the module).
pub(super) fn ring(frame: impl IntoElement, corners: Corners<Pixels>) -> Ring {
    Ring { frame: frame.into_any_element(), corners }
}

/// The ring over `bounds`. Its corners are made to fit, as a quad painted directly is not clamped as a box's style is:
/// with those of a round button (`radius::FULL`) nothing of it would be drawn.
fn ring_quad(bounds: Bounds<Pixels>, corners: Corners<Pixels>) -> PaintQuad {
    let corners = corners.clamp_radii_for_quad_size(bounds.size);
    quad(bounds, corners, transparent_black(), px(2.0), rgb(color::RING), BorderStyle::Solid)
}

/// The element of [`ring`].
pub(super) struct Ring {
    frame: AnyElement,
    corners: Corners<Pixels>,
}

impl Element for Ring {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.frame.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.frame.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.frame.paint(window, cx);
        let ring = ring_quad(bounds, self.corners);
        match cx.default_global::<PendingRings>().0.last_mut() {
            Some(pending) => pending.push((ring, window.content_mask())),
            None => window.paint_layer(|window| window.paint_quad(ring)),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, size};

    use super::*;
    use crate::theme::radius;

    /// The ring of a round button is a circle, one with smaller corners keeps them.
    #[test]
    fn the_corners_of_a_ring_fit_it() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(34.0), px(34.0)));
        let corners = |radius| ring_quad(bounds, Corners::all(radius)).corner_radii;
        assert_eq!(corners(radius::FULL + px(3.0)), Corners::all(px(17.0)));
        assert_eq!(corners(px(9.0)), Corners::all(px(9.0)));
    }
}
