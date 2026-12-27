//! A panel in a window of its own: the panel's own view, made anew for the window, whose title row is the window's
//! title bar ([`crate::panels::frame::set_chrome`]) with the window menu and the window's buttons (an overlay has only
//! ×, as it is not in the taskbar). The keys work as in the main window; the keys that pick a file and saving run there
//! ([`crate::root::run_in_main`]), as do dialogs (the main window comes to the front for them). A question asked while this
//! window has the keyboard is asked here. Notices show in the main window only.
//!
//! What kind of window it is and its opacity are read from the layout. An overlay lets through what lies behind it by
//! its opacity, panel and content alike; it turns solid while the pointer is in the window, except while the window
//! menu is open, whose slider shows the opacity it sets: the change fades in 300 ms. An overlay has neither the
//! system's shadow nor its edge, so it draws an edge of its own that fades less ([`overlay_edge`]). Moving or
//! resizing the window is
//! kept in the layout; closing it hides the panel, which the layout menu shows again (the window menu puts it back
//! into the main window).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::{Transition, transition};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, Entity, KeyDownEvent, Pixels, Subscription, Window, div, px, rgb};

use super::{menu, overlays, title};
use crate::dialogs::{self, Take};
use crate::header::window_controls::{Close, WindowButton, controls};
use crate::layout::Placement;
use crate::panels::{self, PanelId, frame};
use crate::redundancy::RedundancyBar;
use crate::store::{Store, StoreEvent};
use crate::theme::{StyleExt, color, font, text};
use crate::widgets::{commit_typing, eased};
use crate::window_base::WindowBase;

/// How long the overlay's opacity fades.
const FADE: Duration = Duration::from_millis(300);

/// The width of each of the overlay edge's two lines.
const EDGE: Pixels = px(1.0);

/// How much of the overlay's fading its edge follows: at the lowest opacity the edge keeps 60 %.
const EDGE_FADE: f32 = 0.4;

/// An overlay's edge, which fades only a little with the window's `opacity`, so the window stands out from what lies
/// behind it: a line in `canvas` outside, one in `win_edge` inside it, in the window's padding. One of the two stands out
/// against a dark window behind it (the program's own) and the other against a light one. Square, as an overlay's
/// corners are.
fn overlay_edge(opacity: f32) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .opacity(1.0 - EDGE_FADE * (1.0 - opacity))
        .border(EDGE)
        .border_color(rgb(color::CANVAS))
        .child(div().size_full().border(EDGE).border_color(rgb(color::WIN_EDGE)))
}

pub struct PanelWindow {
    store: Entity<Store>,
    id: PanelId,
    base: WindowBase,
    panel: AnyView,
    /// Which part this computer has beside another one; never faded with an overlay.
    redundancy: Entity<RedundancyBar>,
    /// The window menu is open.
    menu_open: Rc<Cell<bool>>,
    /// The window's title as last set.
    title: String,
    _subscriptions: Vec<Subscription>,
}

/// Closes the panel (the window's ×): it is hidden until the layout menu shows it again. What its focused field holds
/// is sent first.
fn close_panel(store: &Entity<Store>, id: PanelId, window: &mut Window, cx: &mut App) {
    commit_typing(window, cx);
    store.update(cx, |store, cx| store.change_layout(|layout| layout.place(id, Placement::Hidden), cx));
}

/// Whether panel `id`'s window is an overlay now.
fn overlay(store: &Store, id: PanelId) -> bool {
    overlays() && store.layout.window(id).is_some_and(|window| window.overlay)
}

impl PanelWindow {
    pub fn new(store: Entity<Store>, id: PanelId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let base = WindowBase::new(&store, false, window, cx);
        let panel = panels::view(id, &store, window, cx);
        let redundancy = cx.new(|cx| RedundancyBar::new(store.clone(), base.dialogs.clone(), false, cx));
        let menu_open = Rc::new(Cell::new(false));
        let window_id = window.window_handle().window_id();
        let chrome: frame::Chrome = {
            let (store, open) = (store.clone(), menu_open.clone());
            Rc::new(move |window, cx| {
                let buttons: &[WindowButton] =
                    if overlay(store.read(cx), id) { &[WindowButton::Close] } else { &WindowButton::ALL };
                let closing = store.clone();
                let close: Close = Rc::new(move |window, cx| close_panel(&closing, id, window, cx));
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(menu::window_menu(&store, id, open.clone()))
                    .child(controls(buttons, window.is_maximized(), close, window, cx))
                    .into_any_element()
            })
        };
        frame::set_chrome(window_id, Some(chrome), cx);
        // Alt+F4, the system's caption button, the window manager: the panel is hidden, which closes the window.
        let closing = store.clone();
        window.on_window_should_close(cx, move |window, cx| {
            close_panel(&closing, id, window, cx);
            false
        });
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&store, window, |this, store, event: &StoreEvent, window, cx| match event {
                StoreEvent::Ask if window.is_window_active() => {
                    dialogs::ask_waiting(store, &this.base.dialogs, Take::Questions, window, cx);
                }
                StoreEvent::ShowReplaced => dialogs::show_replaced(&this.base.dialogs, window, cx),
                _ => {}
            }),
            cx.observe_window_bounds(window, |this, window, cx| this.moved(window, cx)),
            cx.on_release(move |_, cx| frame::set_chrome(window_id, None, cx)),
        ];
        Self {
            store,
            id,
            base,
            panel,
            redundancy,
            menu_open,
            title: title(id),
            _subscriptions: subscriptions,
        }
    }

    /// The operator moved or resized the window: kept in the layout (a maximized window keeps its place before).
    fn moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = window.window_bounds().get_bounds();
        let rect = [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height]
            .map(|value| f64::from(f32::from(value)));
        let id = self.id;
        self.store
            .update(cx, |store, cx| store.change_layout_later(|layout| layout.window_moved(id, rect), cx));
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.base.on_key(&self.store, e, window, cx) {
            commit_typing(window, cx);
            crate::root::run_in_main(key, cx);
        }
    }
}

impl Render for PanelWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        WindowBase::track(window, cx);
        // The panel's name follows the language.
        let title = title(self.id);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let store = self.store.read(cx);
        let overlay = overlay(store, self.id);
        let stored = store.layout.window(self.id).map_or(1.0, |window| window.opacity) as f32;
        let menu = self.menu_open.get();
        // The window's own hover, which the system reports for the title row (the window's caption) as well; an
        // element's hover hears nothing there, so it would miss the pointer leaving or coming back through it.
        let hovered = window.is_window_hovered();
        let target = if !overlay || (hovered && !menu) { 1.0 } else { stored };
        // The slider's changes show at once.
        let fade = if menu { Transition::new(Duration::ZERO) } else { eased(FADE) };
        let opacity = transition("overlay-opacity", target, fade, window, cx);
        let layers = self.base.layers(&self.store, overlay, window, cx);
        div()
            .id("panel-window")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .when(!overlay, |this| this.bg(rgb(color::BACKGROUND)))
            .text_color(rgb(color::FOREGROUND))
            .font_family(font::SANS)
            .text(text::SM)
            .track_focus(&self.base.focus)
            .capture_key_down(cx.listener(Self::on_key))
            .capture_key_up(cx.listener(|this, e, _, cx| this.base.on_key_up(&this.store, e, cx)))
            .when(overlay, |this| this.p(EDGE * 2.0))
            .child(self.redundancy.clone())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .opacity(opacity)
                    .child(self.panel.clone()),
            )
            .when(overlay, |this| this.child(overlay_edge(opacity)))
            .children(layers)
    }
}
