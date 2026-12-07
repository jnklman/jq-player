//! An element painted in a scene layer of its own ([`layered`]), the stand-in for CSS painting an outline above the
//! boxes after it.
//!
//! GPUI paints siblings in order, so a ring that reaches past its box (the focus ring, 1 px outside the border) is
//! covered by a following sibling's background where they overlap, as in a button group, whose buttons share their
//! borders. A layer painted inside another is drawn above everything of the outer one, also what is painted after it
//! (`Window::paint_layer`); the content mask still clips it, unlike a deferred draw, which would also go beneath the
//! dialog or popover the ring is in, as those are deferred with higher priorities. So the ring is painted in a layer,
//! which changes nothing where it is in none, and a box whose children overlap paints them in one.
//!
//! The primitives of one layer are drawn by kind (quads, then paths, then text), not in the order they were painted,
//! so a layer suits a row of boxes that only meet at their edges, not a stack of them.

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ElementId, GlobalElementId, InspectorElementId, LayoutId, Pixels, Window,
};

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
        window.paint_layer(|window| self.child.paint(window, cx));
    }
}
