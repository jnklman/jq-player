//! Popovers: a 288 px panel (`radius::XL`, bordered, on `card`, `space(4)` padding, a large shadow), opened by a
//! button. The content is a view of its own, made each time the popover opens (so it starts from the current state) and
//! dropped when it closes.
//!
//! Built like [`super::MenuExt`]: gpui-component's `Popover` without its look anchors the content and gives the focus
//! back when it closes; the panel ([`panel`]) takes the focus, closes on Esc (the window decides, see `window_base`), on
//! a click outside (not one in a dialog opened over it, which leaves it open and inert; also one outside the window:
//! it closes when the window is no longer the active one) and when the view emits
//! `DismissEvent`.
//!
//! The content is never taller than the room on its side of the trigger, so it stays anchored there instead of being
//! pushed over the trigger; a long one scrolls ([`scrolling_panel`]).

use super::scroll_scope;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use super::Button;
use gpui_kit::base::actions::Cancel;
use gpui_kit::base::{POPUP_PRIORITY, Placement};
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnimationExt, AnyElement, App, Bounds, Context, Decorations, DismissEvent, Div, ElementId,
    Entity, EventEmitter, FocusHandle, Focusable, Global, Pixels, Render, Role, ScrollHandle, SharedString,
    Size, Stateful, StyleRefinement, Subscription, WeakFocusHandle, Window, anchored, canvas, deferred, div,
    px, rgb,
};

use super::menu::shadow_2xl;
use super::menu::side_of;
use super::reveal::{animation, leaving, origin, reveal, zoom_in};
use super::{native_scrollbar, smooth_wheel};
use crate::theme::{StyleExt, color, radius, space, text};

/// The panel of a popover's view: `track_focus`, the key context Esc closes it in, a click outside closing it, and the
/// look; 288 px wide unless the caller sets another width.
pub fn panel<V: EventEmitter<DismissEvent>>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    focus: &FocusHandle,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    frame(id, label, focus, cx).gap(space(3.0)).p(space(4.0))
}

/// A [`panel`] whose content scrolls where it is taller than the room it has, with a plain scrollbar
/// ([`native_scrollbar`]) and gliding wheel notches; `content` goes into the panel's padded column.
pub fn scrolling_panel<V: EventEmitter<DismissEvent>>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    focus: &FocusHandle,
    scroll: &ScrollHandle,
    content: impl IntoIterator<Item = AnyElement>,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    frame(id, label, focus, cx)
        .relative()
        .min_h_0()
        .flex_shrink(1.0)
        .overflow_hidden()
        .child(smooth_wheel("popover-wheel", scroll))
        .child(scroll_scope(
            scroll,
            div()
                .id("popover-scroll")
                .flex()
                .flex_col()
                .gap(space(3.0))
                .p(space(4.0))
                .min_h_0()
                .flex_shrink(1.0)
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(scroll)
                .children(content),
        ))
        .children(native_scrollbar(scroll))
}

/// What both panels share: focus, keys, closing and the box.
fn frame<V: EventEmitter<DismissEvent>>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    focus: &FocusHandle,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Dialog)
        .aria_label(label.into())
        .key_context("PopoverContent")
        .track_focus(focus)
        .on_action(cx.listener(|_, _: &Cancel, _, cx| cx.emit(DismissEvent)))
        .on_mouse_down_out({
            // A press in a dialog or a popover over the popover is not one outside it: only the topmost layer closes on it.
            let focus = focus.clone();
            cx.listener(move |_, _, window, cx| {
                if !super::dialog::covers(&focus, window, cx) && !has_nested(&focus, window, cx) {
                    cx.emit(DismissEvent)
                }
            })
        })
        .occlude()
        .flex()
        .flex_col()
        .w(space(72.0))
        .rounded(radius::XL)
        .border_1()
        .border_color(rgb(color::BORDER))
        .bg(rgb(color::CARD))
        .text(text::SM)
        .text_color(rgb(color::FOREGROUND))
}

/// The focus of every open popover's content.
#[derive(Default)]
struct OpenPopovers(Vec<WeakFocusHandle>);

impl Global for OpenPopovers {}

/// Whether a popover is open that was opened from within the one `focus` is of.
fn has_nested(focus: &FocusHandle, window: &Window, cx: &App) -> bool {
    let open = cx.try_global::<OpenPopovers>();
    open.is_some_and(|open| {
        let mut others = open.0.iter().filter_map(WeakFocusHandle::upgrade).filter(|other| other != focus);
        others.any(|other| focus.contains(&other, window))
    })
}

/// A popover's content: a view that takes the focus and says when it is done.
pub trait PopoverView: Render + Focusable + EventEmitter<DismissEvent> {}

impl<V: Render + Focusable + EventEmitter<DismissEvent>> PopoverView for V {}

/// Makes a popover's view when it opens.
type Builder<V> = Rc<dyn Fn(&mut Window, &mut App) -> Entity<V>>;

/// A button that opens a popover on the side `anchor` names, [`GAP`] away.
pub trait PopoverExt {
    fn popover<V: PopoverView>(
        self,
        anchor: Anchor,
        build: impl Fn(&mut Window, &mut App) -> Entity<V> + 'static,
    ) -> PopoverTrigger<V>;
}

impl PopoverExt for Button {
    fn popover<V: PopoverView>(
        mut self,
        anchor: Anchor,
        build: impl Fn(&mut Window, &mut App) -> Entity<V> + 'static,
    ) -> PopoverTrigger<V> {
        let id = self.interactivity().element_id.clone().unwrap_or_else(|| 0.into());
        PopoverTrigger {
            id: SharedString::from(format!("popover-trigger:{id:?}")).into(),
            anchor,
            trigger: self,
            fitting: None,
            build: Rc::new(build),
        }
    }
}

struct Open<V> {
    view: Option<Entity<V>>,
    /// Where the trigger was last drawn, for the room the content has.
    trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Where the open content was last drawn.
    drawn: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The content closed last, while it is on its way out: when it closed (the executor's time) and
    /// where it was.
    leaving: Option<(Entity<V>, Instant, Bounds<Pixels>)>,
    /// Closes the open content when the window is no longer the active one.
    activation: Option<Subscription>,
}

/// The gap between trigger and content: the popover's offset and the content's own 4 px.
const GAP: Pixels = px(8.0);
/// How far a popup keeps from the window's edge (gpui-base's popup margin, `WINDOW_MARGIN`).
pub(super) const EDGE: Pixels = px(8.0);

/// The height a popup `gap` away from `trigger` has on its `side` of it (below or above) in a window `height` tall
/// whose own frame (the shadow a window with client-side decorations draws around itself) takes `frame` at the top
/// and the bottom. gpui-base's positioner keeps popups out of that frame and [`EDGE`] more.
pub(super) fn room(
    side: Placement,
    trigger: Bounds<Pixels>,
    gap: Pixels,
    height: Pixels,
    frame: (Pixels, Pixels),
) -> Pixels {
    let (top, bottom) = frame;
    let room = match side {
        Placement::Bottom => height - bottom - trigger.bottom(),
        Placement::Top => trigger.top() - top,
        // Beside the trigger, moved up or down as it needs.
        Placement::Left | Placement::Right => return (height - top - bottom - EDGE * 2.0).max(px(0.0)),
    };
    (room - gap - EDGE).max(px(0.0))
}

/// The window frame's height at the top and the bottom, as gpui-base's positioner reckons it (`frame_insets`): the
/// client inset on the edges a window drawing its own decorations is not tiled at.
pub(super) fn window_frame(window: &Window) -> (Pixels, Pixels) {
    let inset = window.client_inset().unwrap_or(px(0.0));
    match window.window_decorations() {
        Decorations::Server => (px(0.0), px(0.0)),
        Decorations::Client { tiling } => {
            (if tiling.top { px(0.0) } else { inset }, if tiling.bottom { px(0.0) } else { inset })
        }
    }
}

#[derive(IntoElement)]
pub struct PopoverTrigger<V: PopoverView> {
    id: ElementId,
    anchor: Anchor,
    trigger: Button,
    /// The size of a large content, for which the side is chosen by the room there is.
    fitting: Option<Size<Pixels>>,
    build: Builder<V>,
}

impl<V: PopoverView> PopoverTrigger<V> {
    /// For a content of about `size`, too large for some sides of the trigger: it opens on the side it fits on, first
    /// of all the one of its anchor ([`side_for`]).
    pub fn fitting(mut self, size: Size<Pixels>) -> Self {
        self.fitting = Some(size);
        self
    }
}

/// The anchor for a content of `size` by `trigger` in a window `viewport` large: `anchor` where it fits, else below or
/// above, else beside the trigger, else below or above, where there is more room (and it scrolls).
fn side_for(
    anchor: Anchor,
    size: Size<Pixels>,
    trigger: Bounds<Pixels>,
    viewport: Size<Pixels>,
    frame: (Pixels, Pixels),
) -> Anchor {
    let below = room(Placement::Bottom, trigger, GAP, viewport.height, frame);
    let above = room(Placement::Top, trigger, GAP, viewport.height, frame);
    let (mine, _) = side_of(anchor);
    // Where that sticks out of the window, it is moved in.
    let (down, up) = (Anchor::TopLeft, Anchor::BottomLeft);
    let beside = |room: Pixels| room - GAP - EDGE >= size.width;
    match () {
        () if mine == Placement::Bottom && below >= size.height => anchor,
        () if below >= size.height => down,
        () if above >= size.height => up,
        () if beside(trigger.left()) => Anchor::RightCenter,
        () if beside(viewport.width - trigger.right()) => Anchor::LeftCenter,
        () if below >= above => down,
        () => up,
    }
}

impl<V: PopoverView> RenderOnce for PopoverTrigger<V> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| Open::<V> {
            view: None,
            trigger: Rc::new(Cell::new(None)),
            drawn: Rc::new(Cell::new(None)),
            leaving: None,
            activation: None,
        });
        let build = self.build;
        let trigger = state.read(cx).trigger.clone();
        let anchor = match (self.fitting, trigger.get()) {
            (Some(size), Some(at)) => {
                side_for(self.anchor, size, at, window.viewport_size(), window_frame(window))
            }
            _ => self.anchor,
        };
        let measured = trigger.clone();
        let kept = state.clone();
        let popover = Popover::new(SharedString::from(format!("popover:{}", self.id)))
            .appearance(false)
            .overlay_closable(false)
            .anchor(anchor)
            // With the content's own 4 px: 8 px.
            .offset(px(4.0))
            // A trigger that may shrink (the show's name) can, inside the popover's wrapper too.
            .trigger_style(StyleRefinement::default().min_w_0())
            .trigger(self.trigger)
            .content(move |_, window, cx| {
                // The content closure runs on every frame, the view is made once per opening.
                let height = window.viewport_size().height;
                let frame = window_frame(window);
                // The popover keeps its side: the content hangs below the trigger for the anchors on top, stands
                // above it for the others, and slides in from there. Lined up with the trigger's start, middle or end:
                // where it grows from (`reveal`).
                let (side, align) = side_of(anchor);
                let room = trigger
                    .get()
                    .map_or(height - px(64.0), |trigger| room(side, trigger, GAP, height, frame));
                // As large as the panel: it carries the panel's shadow, so the opening can fade it in after the panel
                // (`reveal`).
                let drawn = state.read(cx).drawn.clone();
                let fitted = move |view: Entity<V>| {
                    let key = ElementId::NamedInteger("popover-reveal".into(), view.entity_id().as_u64());
                    let drawn = drawn.clone();
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .max_h(room)
                        .rounded(radius::XL)
                        .child(view)
                        .child(
                            canvas(move |bounds, _, _| drawn.set(Some(bounds)), |_, _, _, _| {})
                                .absolute()
                                .inset_0(),
                        )
                        .with_animation(key, animation(), move |this, delta| {
                            reveal(this, side, align, &shadow_2xl(), delta)
                        })
                };
                if let Some(view) = state.read(cx).view.clone() {
                    return fitted(view);
                }
                let view = build(window, cx);
                // A click outside the window (another program, another of ours) closes it, as one outside it in the
                // window does: the window is no longer the active one.
                let activation = view.update(cx, |_, cx| {
                    cx.observe_window_activation(window, |_, window, cx| {
                        if !window.is_window_active() {
                            cx.emit(DismissEvent);
                        }
                    })
                });
                state.update(cx, |state, _| {
                    state.view = Some(view.clone());
                    state.activation = Some(activation);
                });
                let focus = view.focus_handle(cx);
                focus.focus(window, cx);
                let open = &mut cx.default_global::<OpenPopovers>().0;
                open.retain(|other| other.upgrade().is_some());
                open.push(focus.downgrade());
                let popover = cx.entity().downgrade();
                let state = state.downgrade();
                window
                    .subscribe(&view, cx, move |view, _: &DismissEvent, window, cx| {
                        // Once: a closed one on its way out still hears presses outside it.
                        let Some(open) =
                            state.upgrade().filter(|state| state.read(cx).view.as_ref() == Some(&view))
                        else {
                            return;
                        };
                        if let Some(popover) = popover.upgrade() {
                            popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        }
                        let focus = view.focus_handle(cx);
                        let others = &mut cx.default_global::<OpenPopovers>().0;
                        others.retain(|other| other.upgrade().is_some_and(|other| other != focus));
                        let now = cx.background_executor().now();
                        let still = !cx.reduce_motion();
                        open.update(cx, |state, cx| {
                            state.view = None;
                            state.activation = None;
                            state.leaving =
                                state.drawn.get().filter(|_| still).map(|bounds| (view, now, bounds));
                            cx.notify();
                        });
                    })
                    .detach();
                fitted(view)
            });
        // The content closed last on its way out, where it was, taking no input; gone, it is dropped.
        let leaving = kept.read(cx).leaving.clone().and_then(|(view, closing, bounds)| {
            let delta = leaving(closing, cx.background_executor().now(), cx);
            if delta.is_none() {
                kept.update(cx, |state, _| state.leaving = None);
            }
            Some((view, delta?, bounds))
        });
        if leaving.is_some() {
            window.request_animation_frame();
        }
        let (side, align) = side_of(anchor);
        let leaving = leaving.map(|(view, delta, bounds)| {
            let content = div()
                .relative()
                .flex()
                .flex_col()
                .w(bounds.size.width)
                .h(bounds.size.height)
                .rounded(radius::XL)
                .child(view)
                .child(div().absolute().inset_0().occlude());
            deferred(anchored().position(bounds.origin).child(zoom_in(
                content,
                origin(side, align),
                &shadow_2xl(),
                delta,
            )))
            .with_priority(POPUP_PRIORITY)
        });
        // The content is drawn deferred, so this wrapper has the trigger's bounds.
        div().relative().flex().min_w_0().child(popover).children(leaving).child(
            canvas(move |bounds, _, _| measured.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0(),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, size};

    use super::*;

    #[test]
    fn a_large_content_opens_where_it_fits() {
        let window = size(px(1200.0), px(700.0));
        let side = |x: f32, y: f32| {
            let trigger = Bounds::new(point(px(x), px(y)), size(px(100.0), px(20.0)));
            let none = (px(0.0), px(0.0));
            side_for(Anchor::TopRight, size(px(400.0), px(500.0)), trigger, window, none)
        };
        assert_eq!(side(1000.0, 50.0), Anchor::TopRight);
        assert_eq!(side(1000.0, 650.0), Anchor::BottomLeft);
        assert_eq!(side(100.0, 650.0), Anchor::BottomLeft);
        assert_eq!(side(1000.0, 350.0), Anchor::RightCenter, "to the left of the trigger");
        assert_eq!(side(100.0, 350.0), Anchor::LeftCenter, "to the right of it");
    }

    #[test]
    fn the_content_has_the_room_on_its_side_of_the_trigger() {
        let trigger = Bounds::new(point(px(100.0), px(30.0)), size(px(80.0), px(20.0)));
        let none = (px(0.0), px(0.0));
        // Below: 400 − 50 − 8 − 8.
        assert_eq!(room(Placement::Bottom, trigger, GAP, px(400.0), none), px(334.0));
        // Above: 30 − 8 − 8.
        assert_eq!(room(Placement::Top, trigger, GAP, px(400.0), none), px(14.0));
        assert_eq!(room(Placement::Bottom, trigger, GAP, px(40.0), none), px(0.0));
        // A menu's gap of 4 px.
        assert_eq!(room(Placement::Bottom, trigger, px(4.0), px(400.0), none), px(338.0));
        // Beside it the whole height but the margins.
        assert_eq!(room(Placement::Left, trigger, GAP, px(400.0), none), px(384.0));
        // A window's own frame of 20 px takes its part as well.
        assert_eq!(room(Placement::Bottom, trigger, GAP, px(400.0), (px(20.0), px(20.0))), px(314.0));
    }
}
