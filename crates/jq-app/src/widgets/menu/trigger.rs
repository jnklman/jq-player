//! What opens a menu below or beside itself: a [`Button`] with a menu ([`MenuExt::menu`]) and the room the menu gets.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::{Align, Placement, Positioner};
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, Context, DismissEvent, ElementId, Entity, Focusable, Pixels,
    SharedString, StyleRefinement, Window, canvas, deferred, div, px,
};

use super::{Builder, Menu};
use crate::theme::space;
use crate::widgets::Button;
use crate::widgets::popover::{EDGE, room, window_frame};

/// The width a menu takes at most: what is longer (the title of a cue) is cut off.
const MAX_WIDTH: Pixels = px(400.0);

/// [`MAX_WIDTH`], less where the window is narrower.
pub(super) fn max_width(window: &Window) -> Pixels {
    MAX_WIDTH.min(window.viewport_size().width - EDGE - EDGE)
}

/// The gap between a dropdown and its trigger.
const GAP: Pixels = px(4.0);

/// The height a dropdown on `placement`'s side of `trigger` may take: the room on that side, or the other side's
/// where the menu (`full` tall when it was last laid out) fits only there or its own side has next to no room
/// ([`LEAST_ROOM`]). gpui-base's positioner takes the preferred
/// side for a menu that fits its room and the gap (it does not count the gap), else the other side where it fits
/// there; so the other side's room is given only where the menu is taller than that, and the menu then fits there.
/// `None` beside the trigger (left or right), where the menu is only kept inside the window.
fn fitted(placement: Placement, trigger: Bounds<Pixels>, full: Pixels, window: &Window) -> Option<Pixels> {
    let other = match placement {
        Placement::Bottom => Placement::Top,
        Placement::Top => Placement::Bottom,
        Placement::Left | Placement::Right => return None,
    };
    let (height, frame) = (window.viewport_size().height, window_frame(window));
    Some(choose_room(
        room(placement, trigger, GAP, height, frame),
        room(other, trigger, GAP, height, frame),
        full,
    ))
}

/// Less room than this on a menu's own side (about three items) is no room: the menu takes the other side where
/// that has more.
const LEAST_ROOM: Pixels = px(96.0);

/// [`fitted`]'s choice between the room on the menu's own side and on the other.
pub(super) fn choose_room(own: Pixels, other: Pixels, full: Pixels) -> Pixels {
    let fits_only_there = full > own + GAP && full <= other;
    let none_here = own < LEAST_ROOM && other > own + GAP;
    if fits_only_there || none_here { other } else { own }
}

/// A button that opens a [`Menu`], below it, on the side `anchor` names.
pub trait MenuExt {
    /// `build` fills the menu each time it opens, so it can read the current state.
    fn menu(
        self,
        anchor: Anchor,
        build: impl Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu + 'static,
    ) -> MenuTrigger;
}

impl MenuExt for Button {
    fn menu(
        mut self,
        anchor: Anchor,
        build: impl Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu + 'static,
    ) -> MenuTrigger {
        let id = self.interactivity().element_id.clone().unwrap_or_else(|| 0.into());
        MenuTrigger {
            id: SharedString::from(format!("menu:{id:?}")).into(),
            anchor,
            trigger: self,
            build: Rc::new(build),
            stretch: false,
            fit: false,
        }
    }
}

#[derive(Default)]
struct MenuState {
    menu: Option<Entity<Menu>>,
    /// The menu closed last, while it is on its way out: drawn where it was, outside the popover.
    leaving: Option<Entity<Menu>>,
    /// The trigger's bounds in the last frame.
    trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
}

#[derive(IntoElement)]
pub struct MenuTrigger {
    id: ElementId,
    anchor: Anchor,
    trigger: Button,
    build: Builder,
    stretch: bool,
    fit: bool,
}

impl MenuTrigger {
    /// The menu is at least as wide as the trigger, its own padding and border around that (a select).
    pub fn fit_trigger(mut self) -> Self {
        self.fit = true;
        self
    }

    /// The trigger fills its place (a select in a form).
    pub fn stretch(mut self) -> Self {
        self.stretch = true;
        self
    }

    /// A select one step lower (`space(7)`), to sit in a row of such fields without making it taller.
    pub fn compact(mut self) -> Self {
        self.trigger = self.trigger.min_h(space(7.0));
        self
    }
}

impl RenderOnce for MenuTrigger {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| MenuState::default());
        let build = self.build;
        let (placement, align) = side_of(self.anchor);
        let fit = self.fit;
        let trigger = state.read(cx).trigger.clone();
        let placed_trigger = trigger.clone();
        let kept = state.clone();
        let measured = trigger.clone();
        let popover = Popover::new(SharedString::from(format!("popover:{}", self.id)))
            .appearance(false)
            .overlay_closable(false)
            .anchor(self.anchor)
            .when(self.stretch, |this| {
                this.trigger_style(StyleRefinement::default().w_full().min_w_0().flex_1())
            })
            .trigger(self.trigger)
            .content(move |_, window, cx| {
                // The content closure runs on every frame, the menu is made once per opening.
                let menu = match state.read(cx).menu.clone() {
                    Some(menu) => menu,
                    None => {
                        let menu = Menu::with_builder(build.clone(), window, cx);
                        menu.update(cx, |menu, _| {
                            menu.side.set(placement);
                            menu.align = align;
                        });
                        state.update(cx, |state, _| state.menu = Some(menu.clone()));
                        menu.focus_handle(cx).focus(window, cx);
                        // Held weakly: the subscription lives as long as the menu, which the state owns.
                        let popover = cx.entity().downgrade();
                        let state = state.downgrade();
                        window
                            .subscribe(&menu, cx, move |menu, _: &DismissEvent, window, cx| {
                                if let Some(popover) = popover.upgrade() {
                                    popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                                }
                                let still = !cx.reduce_motion();
                                let _ = state.update(cx, |state, cx| {
                                    if state.menu.as_ref() == Some(&menu) {
                                        state.menu = None;
                                        state.leaving = still.then(|| menu.clone());
                                        cx.notify();
                                    }
                                });
                                menu.update(cx, |menu, cx| menu.leave(cx));
                            })
                            .detach();
                        menu
                    }
                };
                div().children(placed(menu, trigger.get(), placement, align, fit, window, cx))
            });
        // A closed menu on its way out, where it was; gone, it is dropped.
        let leaving = kept.read(cx).leaving.clone();
        let leaving = leaving.filter(|menu| {
            let shown = menu.read(cx).shown(cx);
            if !shown {
                kept.update(cx, |state, _| state.leaving = None);
            }
            shown
        });
        if leaving.is_some() {
            window.request_animation_frame();
        }
        let leaving =
            leaving.and_then(|menu| placed(menu, placed_trigger.get(), placement, align, fit, window, cx));
        // The content is drawn deferred, so this wrapper has the trigger's bounds.
        div()
            .relative()
            .flex()
            .min_w_0()
            .when(self.stretch, |this| this.w_full().flex_1())
            .child(popover)
            .children(leaving)
            .child(
                canvas(move |bounds, _, _| measured.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0(),
            )
    }
}

/// A dropdown's `menu` placed beside its `trigger` (`None` before the trigger was drawn): open, or on its way out; with
/// `fit`, at least as wide as the trigger plus the menu's padding and border ([`MenuTrigger::fit_trigger`]).
///
/// The popover only clamps its content into the window, over the trigger where there is no room on its side. The menu
/// stays on its side and is never taller than the room there, scrolling, unless all of it fits on the other side and
/// not on its own, or its side has next to no room: then it opens there, as a select low in the window does.
pub(super) fn placed(
    menu: Entity<Menu>,
    trigger: Option<Bounds<Pixels>>,
    placement: Placement,
    align: Align,
    fit: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let bounds = trigger?;
    let full = menu.read(cx).full_height();
    let room = fitted(placement, bounds, full, window);
    let side = menu.read(cx).side.clone();
    // The menu's padding and border on both sides.
    let least = if fit { bounds.size.width + space(2.0) + px(2.0) } else { px(0.0) };
    Some(
        deferred(
            Positioner::side(bounds)
                .placement(placement)
                .align(align)
                .offset(GAP)
                .margin(EDGE)
                .on_position(move |position| side.set(position.placement.unwrap_or(placement)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .when_some(room, |this, room| this.max_h(room))
                        .max_w(max_width(window).max(least))
                        .min_w(least)
                        .child(menu),
                ),
        )
        .with_priority(gpui_kit::base::POPUP_PRIORITY + 1)
        .into_any_element(),
    )
}

/// The side of the trigger a menu or popover opens on and how it lines up with it, from the popover's `anchor` (the menu's own
/// corner: `TopLeft` opens below, left-aligned).
pub(in crate::widgets) fn side_of(anchor: Anchor) -> (Placement, Align) {
    match anchor {
        Anchor::TopLeft => (Placement::Bottom, Align::Start),
        Anchor::TopCenter => (Placement::Bottom, Align::Center),
        Anchor::TopRight => (Placement::Bottom, Align::End),
        Anchor::BottomLeft => (Placement::Top, Align::Start),
        Anchor::BottomCenter => (Placement::Top, Align::Center),
        Anchor::BottomRight => (Placement::Top, Align::End),
        Anchor::LeftCenter => (Placement::Right, Align::Center),
        Anchor::RightCenter => (Placement::Left, Align::Center),
    }
}
