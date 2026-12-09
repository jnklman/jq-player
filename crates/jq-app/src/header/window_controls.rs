//! The window's buttons in place of the system title bar (`WindowControls.svelte`): minimize, maximize/restore,
//! close; grey dots that take their colour and glyph under the pointer (no tooltips, as in the web UI).

use std::rc::Rc;

use gpui_kit::TestSupportExt;
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, ElementId, Entity, SharedString, Window, WindowControlArea, div, px, rgb};

use crate::assets::Icon;
use crate::i18n::t;
use crate::shows;
use crate::store::Store;
use crate::theme::{color, radius, space};
use crate::widgets::{button, icon};

/// What a window button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowButton {
    Minimize,
    /// Maximize, or restore a maximized window.
    Zoom,
    Close,
}

impl WindowButton {
    pub const ALL: [WindowButton; 3] = [WindowButton::Minimize, WindowButton::Zoom, WindowButton::Close];

    /// Background under the pointer and glyph colour.
    fn colors(self) -> (u32, u32) {
        match self {
            WindowButton::Minimize => (color::WIN_MIN, color::WIN_MIN_FG),
            WindowButton::Zoom => (color::WIN_MAX, color::WIN_MAX_FG),
            WindowButton::Close => (color::WIN_CLOSE, color::WIN_CLOSE_FG),
        }
    }

    fn glyph(self, maximized: bool) -> Icon {
        match self {
            WindowButton::Minimize => Icon::Minus,
            WindowButton::Zoom if maximized => Icon::ArrowsInSimple,
            WindowButton::Zoom => Icon::ArrowsOutSimple,
            WindowButton::Close => Icon::X,
        }
    }

    /// The name for accessibility clients (`aria-label`).
    fn label(self, maximized: bool) -> String {
        match self {
            WindowButton::Minimize => t!("window.minimize"),
            WindowButton::Zoom if maximized => t!("window.restore"),
            WindowButton::Zoom => t!("window.maximize"),
            WindowButton::Close => t!("common.close"),
        }
    }

    /// What it is to Windows, which handles a press on it as on its own caption buttons (the drag area around it
    /// would take the press otherwise).
    fn area(self) -> WindowControlArea {
        match self {
            WindowButton::Minimize => WindowControlArea::Min,
            WindowButton::Zoom => WindowControlArea::Max,
            WindowButton::Close => WindowControlArea::Close,
        }
    }

    /// Closing runs `close`. On Windows the system handles a press on the caption buttons and the close comes as the
    /// window's own (`on_window_should_close`), which runs the same.
    fn run(self, close: &Close, window: &mut Window, cx: &mut App) {
        match self {
            WindowButton::Minimize => window.minimize_window(),
            WindowButton::Zoom => window.zoom_window(),
            WindowButton::Close => close(window, cx),
        }
    }
}

/// What the close button does.
pub type Close = Rc<dyn Fn(&mut Window, &mut App)>;

/// `ml-4 flex items-center gap-2`; each button `size-4 rounded-full bg-dim p-0`, `tabindex="-1"`, on hover its colour
/// and its glyph (`size-2.5`, `opacity-0 group-hover:opacity-100` in `text-win-*-fg`). Each button keeps whether the
/// pointer is over it: gpui-component's `Icon` takes its colour while laid out, before GPUI knows the hovered
/// group, so the glyph is drawn only while hovered rather than faded in by a group hover.
pub fn window_controls(store: &Entity<Store>, maximized: bool, window: &mut Window, cx: &mut App) -> Div {
    // Closing asks first where it would interrupt something ([`shows::quit`]).
    let store = store.clone();
    let close: Close = Rc::new(move |window, cx| shows::quit(&store, window, cx));
    controls(&WindowButton::ALL, maximized, close, window, cx)
}

/// The window buttons `buttons` (a panel window's overlay has only its close button), `close` closing the window.
pub fn controls(
    buttons: &[WindowButton],
    maximized: bool,
    close: Close,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    div().ml(space(4.0)).flex().items_center().gap(space(2.0)).children(buttons.iter().map(|&kind| {
        let (hover, glyph_color) = kind.colors();
        let id = SharedString::from(format!("window-{kind:?}"));
        let hovered =
            window.use_keyed_state(ElementId::Name(format!("{id}-hovered").into()), cx, |_, _| false);
        let shown = *hovered.read(cx);
        button(ElementId::Name(id), color::FG, Some(hover))
            .size(space(4.0))
            .rounded(radius::FULL)
            .bg(rgb(color::DIM))
            .tab_stop(false)
            .accessibility_label(kind.label(maximized))
            .window_control_area(kind.area())
            .occlude()
            .on_hover(move |now, _, cx| {
                hovered.update(cx, |hovered, cx| {
                    *hovered = *now;
                    cx.notify();
                });
            })
            .on_click({
                let close = close.clone();
                move |_, window, cx| kind.run(&close, window, cx)
            })
            .when(shown, |this| {
                this.child(
                    div()
                        .id(("window-glyph", kind as usize))
                        .child(icon(kind.glyph(maximized), px(10.0)).text_color(rgb(glyph_color)))
                        .test_support(),
                )
            })
    }))
}
