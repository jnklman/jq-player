//! Popovers as the web UI draws them (`app/src/lib/components/ui/popover/popover-content.svelte`): `flex w-72
//! flex-col gap-3 rounded-xl border border-border bg-card p-4 text-sm text-card-foreground shadow-2xl`, opened by a
//! button (`Popover.Trigger`). The content is a view of its own, made each time the popover opens (so it starts from
//! the current state, as the web UI's content mounts anew) and dropped when it closes.
//!
//! Built like [`super::MenuExt`]: gpui-component's `Popover` without its look anchors the content and gives the focus
//! back when it closes; the panel ([`panel`]) takes the focus, closes on Esc (the window decides, see `main.rs`), on
//! a click outside and when the view emits `DismissEvent`.

use std::rc::Rc;

use gpui_kit::base::actions::Cancel;
use gpui_kit::component::button::Button;
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, App, Context, DismissEvent, Div, ElementId, Entity, EventEmitter, FocusHandle, Focusable, Render,
    Role, SharedString, Stateful, StyleRefinement, Window, div, px, rgb,
};

use super::menu::shadow_2xl;
use crate::theme::{StyleExt, color, radius, space, text};

/// The panel of a popover's view: `track_focus`, the key context Esc closes it in, a click outside closing it, and
/// the look; `w-72` unless the caller sets another width.
pub fn panel<V: EventEmitter<DismissEvent>>(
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
        .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
        .occlude()
        .flex()
        .flex_col()
        .gap(space(3.0))
        .w(space(72.0))
        .p(space(4.0))
        .rounded(radius::XL)
        .border_1()
        .border_color(rgb(color::BORDER))
        .bg(rgb(color::CARD))
        .text(text::SM)
        .text_color(rgb(color::FOREGROUND))
        .shadow(shadow_2xl())
}

/// A popover's content: a view that takes the focus and says when it is done.
pub trait PopoverView: Render + Focusable + EventEmitter<DismissEvent> {}

impl<V: Render + Focusable + EventEmitter<DismissEvent>> PopoverView for V {}

/// Makes a popover's view when it opens.
type Builder<V> = Rc<dyn Fn(&mut Window, &mut App) -> Entity<V>>;

/// A button that opens a popover (`Popover.Trigger`) on the side `anchor` names, `sideOffset={8}` away.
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
            build: Rc::new(build),
        }
    }
}

struct Open<V> {
    view: Option<Entity<V>>,
}

#[derive(IntoElement)]
pub struct PopoverTrigger<V: PopoverView> {
    id: ElementId,
    anchor: Anchor,
    trigger: Button,
    build: Builder<V>,
}

impl<V: PopoverView> RenderOnce for PopoverTrigger<V> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| Open::<V> { view: None });
        let build = self.build;
        Popover::new(SharedString::from(format!("popover:{}", self.id)))
            .appearance(false)
            .overlay_closable(false)
            .anchor(self.anchor)
            // With the content's own `top-1`: 8 px.
            .offset(px(4.0))
            // A trigger that may shrink (the show's name) can, inside the popover's wrapper too.
            .trigger_style(StyleRefinement::default().min_w_0())
            .trigger(self.trigger)
            .content(move |_, window, cx| {
                // The content closure runs on every frame, the view is made once per opening.
                if let Some(view) = state.read(cx).view.clone() {
                    return view;
                }
                let view = build(window, cx);
                state.update(cx, |state, _| state.view = Some(view.clone()));
                view.focus_handle(cx).focus(window, cx);
                let popover = cx.entity().downgrade();
                let state = state.downgrade();
                window
                    .subscribe(&view, cx, move |_, _: &DismissEvent, window, cx| {
                        if let Some(popover) = popover.upgrade() {
                            popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        }
                        let _ = state.update(cx, |state, _| state.view = None);
                    })
                    .detach();
                view
            })
    }
}
