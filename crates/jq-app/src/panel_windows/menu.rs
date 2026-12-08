//! A panel window's own settings (`layout/PanelWindowMenu.svelte`), a popover behind the sliders button in its title
//! row: window or overlay (where overlays are offered), the overlay's opacity, back to the main window. Each change
//! goes into the layout at once; the main window's [`super::sync`] makes the window follow it.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render,
    Subscription, TestSupportExt, Window, div, px, rgb,
};

use super::overlays;
use crate::assets::Icon;
use crate::i18n::t;
use crate::layout::{MIN_OPACITY, Placement};
use crate::panels::PanelId;
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    NumberSpec, PopoverExt, SliderField, SliderSpec, Tip, TipExt, Toggle, ToggleLook, icon, icon_button,
    outline, outline_content, popover_panel, toggle_group_with,
};

/// The opacity in percent (`Math.round(opacity * 100)`).
pub fn percent(opacity: f64) -> String {
    format!("{} %", (opacity * 100.0).round())
}

/// The sliders button and its popover (`align="end"`). `open` is set while the popover is open: the overlay keeps
/// its opacity meanwhile, so the slider shows what it sets (`data-window-menu`).
pub fn window_menu(store: &Entity<Store>, id: PanelId, open: Rc<Cell<bool>>) -> AnyElement {
    let store = store.clone();
    // `size-6 rounded-md text-muted-foreground hover:bg-hover hover:text-fg`, the icon `size-4`.
    icon_button("window-menu", Icon::SlidersHorizontal, 16.0, true)
        .flex_none()
        .accessibility_label(t!("window.label"))
        .with_tip(Tip::new(t!("window.label")).side(crate::widgets::Side::Bottom))
        .popover(Anchor::TopRight, move |window, cx| {
            let (store, open) = (store.clone(), open.clone());
            cx.new(|cx| WindowMenu::new(store, id, open, window, cx))
        })
        .into_any_element()
}

pub struct WindowMenu {
    store: Entity<Store>,
    id: PanelId,
    focus: FocusHandle,
    opacity: Entity<SliderField>,
    _subscriptions: Vec<Subscription>,
}

impl WindowMenu {
    fn new(
        store: Entity<Store>,
        id: PanelId,
        open: Rc<Cell<bool>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        open.set(true);
        cx.refresh_windows();
        let opacity = cx.new(|cx| {
            let spec = SliderSpec { min: MIN_OPACITY, max: 1.0, step: 0.01, reset: Some(1.0) };
            let number = NumberSpec {
                min: Some(MIN_OPACITY),
                max: Some(1.0),
                step: 0.01,
                integer: false,
                optional: false,
            };
            let mut slider = SliderField::new(t!("layout.opacity"), spec, number, window, cx);
            slider.bare();
            slider.format(percent);
            let (live, commit) = (store.clone(), store.clone());
            slider.on_change(move |value, _, cx| set_opacity(&live, id, value, cx));
            slider.on_commit(move |value, _, cx| set_opacity(&commit, id, value, cx));
            slider
        });
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.on_release(move |_, cx| {
                open.set(false);
                cx.refresh_windows();
            }),
        ];
        Self { store, id, focus: cx.focus_handle(), opacity, _subscriptions: subscriptions }
    }
}

/// The overlay's opacity, stored once the slider stays still.
fn set_opacity(store: &Entity<Store>, id: PanelId, opacity: f64, cx: &mut App) {
    store.update(cx, |store, cx| store.change_layout_later(|layout| layout.set_opacity(id, opacity), cx));
}

/// Puts the panel elsewhere: the other kind of window or back to the main window.
fn place(store: &Entity<Store>, id: PanelId, placement: Placement, cx: &mut App) {
    store.update(cx, |store, cx| store.change_layout(|layout| layout.place(id, placement), cx));
}

impl EventEmitter<DismissEvent> for WindowMenu {}

impl Focusable for WindowMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WindowMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, store) = (self.id, self.store.clone());
        let detached = self.store.read(cx).layout.window(id).cloned();
        let overlay = overlays() && detached.as_ref().is_some_and(|window| window.overlay);
        let opacity = detached.map_or(1.0, |window| window.opacity);
        let kinds = overlays().then(|| {
            let store = store.clone();
            toggle_group_with(
                "window-kind",
                vec![
                    Toggle { value: Placement::Window, label: t!("layout.short_window").into() },
                    Toggle { value: Placement::Overlay, label: t!("layout.short_overlay").into() },
                ],
                Some(if overlay { Placement::Overlay } else { Placement::Window }),
                ToggleLook { small: true, disabled: false },
                move |kind, _, cx| place(&store, id, kind, cx),
                window,
                cx,
            )
            .aria_label(t!("layout.kind"))
        });
        let slider = overlay.then(|| {
            self.opacity.update(cx, |slider, cx| slider.show(opacity, opacity, false, window, cx));
            div()
                .flex()
                .flex_col()
                .gap(space(1.5))
                .child(div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(format!(
                    "{} · {}",
                    t!("layout.opacity"),
                    percent(opacity)
                )))
                .child(self.opacity.clone())
        });
        // `variant="outline" size="sm"`: `min-h-7 gap-1 rounded-md px-2.5 text-xs`, the icon `size-3.5`.
        let back = outline("window-back", true)
            .min_h(space(7.0))
            .px(space(2.5))
            .rounded(radius::MD)
            .accessibility_label(t!("layout.back_to_main"))
            .on_click(move |_, _, cx| place(&store, id, Placement::Main, cx))
            .child(
                outline_content()
                    .gap(space(1.0))
                    .text(text::XS)
                    .child(icon(Icon::ArrowSquareIn, px(14.0)))
                    .child(t!("layout.back_to_main")),
            );
        popover_panel("window-menu-panel", t!("window.label"), &self.focus, cx)
            .w(space(64.0))
            .children(kinds)
            .children(slider)
            .child(back)
            .test_support()
    }
}
