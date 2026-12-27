//! Keys (GO, hotkeys) only reach the program while one of its windows has the keyboard focus. While none has it and the
//! setting asks for it (`focus_warning`), every window gets a thick red edge and the main window says so at its bottom.
//!
//! The program's focus is the set of its active windows ([`AppFocus`]). Moving the focus from one of its windows to
//! another loses it for a moment, so a loss only counts once it has lasted [`SETTLE`]; a window's own focus counts at
//! once.

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, FontWeight, Global, Role, TestSupportExt, Window, WindowId, deferred, div, px, rgb,
};

use crate::assets::Icon;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, shadow, space, text};
use crate::widgets::icon;

/// How long the program's focus must stay lost to count.
pub const SETTLE: Duration = Duration::from_millis(50);

/// Above everything else of the window: menus, dialogs, tooltips, notices, a dragged row.
const PRIORITY: usize = 1000;

/// The program's windows that have the keyboard focus, and whether the program has it, as settled.
pub struct AppFocus {
    active: HashSet<WindowId>,
    focused: bool,
    /// Counts changes; only the last one's settling counts.
    generation: u64,
}

impl Default for AppFocus {
    fn default() -> Self {
        Self { active: HashSet::new(), focused: true, generation: 0 }
    }
}

impl Global for AppFocus {}

impl AppFocus {
    /// Notes a change; returns its generation.
    fn set(&mut self, window: WindowId, active: bool) -> u64 {
        if active {
            self.active.insert(window);
        } else {
            self.active.remove(&window);
        }
        self.generation += 1;
        self.generation
    }

    /// The program's focus once change `generation` has settled: `true` if it changed.
    fn settle(&mut self, generation: u64) -> bool {
        let now = !self.active.is_empty();
        if generation != self.generation || now == self.focused {
            return false;
        }
        self.focused = now;
        true
    }
}

/// Window `id` gained or lost the keyboard focus (`active`), or closed (`false`). A gain counts at once, a loss of the
/// program's focus once it has settled; the windows are drawn anew then.
pub fn changed(id: WindowId, active: bool, cx: &mut App) {
    let generation = cx.default_global::<AppFocus>().set(id, active);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(SETTLE).await;
        cx.update(|cx| {
            if cx.default_global::<AppFocus>().settle(generation) {
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

/// Whether a window of the program has the keyboard focus; a loss counts once it has settled, a gain at once.
pub fn focused(cx: &App) -> bool {
    cx.try_global::<AppFocus>().is_none_or(|focus| focus.focused || !focus.active.is_empty())
}

/// Whether the program warns while the keys don't reach it: a show is open, the setting asks for it, and this computer
/// is in control (on another the keys would do nothing either).
pub fn warns(store: &Store) -> bool {
    store.operated() && store.show.as_ref().is_some_and(|show| show.view.settings.focus_warning)
}

/// Whether `window` warns that the keys don't reach the program: a show is open, the setting asks for it, and neither
/// this window nor (settled) any other of the program's has the keyboard focus.
pub fn lost(store: &Store, window: &Window, cx: &App) -> bool {
    let focused = cx.try_global::<AppFocus>().is_none_or(|focus| focus.focused);
    warns(store) && !window.is_window_active() && !focused
}

/// What goes over the window while the focus is lost: the red edge (4 px in `stop`, inside the window, rounded as
/// Windows 11 rounds the window, square while maximized, for a panel's overlay, which has square corners, and
/// elsewhere, where the window has square corners) and, in the main window, the box at the bottom.
pub fn layer(warning: bool, overlay: bool, window: &Window) -> AnyElement {
    let corner = if cfg!(windows) && !overlay && !window.is_maximized() { px(8.0) } else { px(0.0) };
    let edge = div().absolute().inset_0().rounded(corner).border(px(4.0)).border_color(rgb(color::STOP));
    deferred(
        div()
            .id("no-focus")
            .absolute()
            .inset_0()
            .child(edge)
            .when(warning, |this| this.child(warning_box()))
            .test_support(),
    )
    .with_priority(PRIORITY)
    .into_any_element()
}

/// The warning box, 20 px above the bottom in the middle, bordered in `stop` on `stop_bg`, announced as an alert: the
/// title (extra bold `text::XL2`) after the 24 px icon in `stop_soft`, the text in semibold `text::SM`. No listener, so
/// the pointer goes through.
fn warning_box() -> impl IntoElement {
    let title = t!("app.no_focus");
    let explained = t!("app.no_focus_text");
    div().absolute().left_0().right_0().bottom(space(5.0)).flex().justify_center().child(
        div()
            .id("no-focus-warning")
            .role(Role::Alert)
            .aria_label(format!("{title} {explained}"))
            .flex()
            .flex_col()
            .items_center()
            .gap(space(2.0))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::STOP))
            .bg(rgb(color::STOP_BG))
            .px(space(4.0))
            .py(space(2.0))
            .text_color(rgb(color::FG))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .shadow(shadow::lg())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space(2.0))
                    .text(text::XL2)
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child(icon(Icon::WarningFill, space(6.0)).text_color(rgb(color::STOP_SOFT)))
                    .child(title),
            )
            .child(div().text(text::SM).child(explained))
            .test_support(),
    )
}

/// On Windows the system draws the window's edge: it turns red with ours, and back to the system's colour, or none for
/// an overlay (see `panel_windows::platform`).
#[cfg(windows)]
pub fn set_border(window: &Window, alert: bool, overlay: bool) {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_COLOR_NONE, DwmSetWindowAttribute,
    };
    /// `--color-stop` as COLORREF, 0x00BBGGRR.
    const STOP: u32 = ((color::STOP & 0xff) << 16) | (color::STOP & 0xff00) | (color::STOP >> 16);
    let Some(hwnd) = crate::panel_windows::hwnd(window) else {
        return;
    };
    let border = match (alert, overlay) {
        (true, _) => STOP,
        (false, true) => DWMWA_COLOR_NONE,
        (false, false) => DWMWA_COLOR_DEFAULT,
    };
    // SAFETY: `hwnd` is the live window GPUI handed out; this only sets its border colour, a u32 of the size given.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            std::ptr::from_ref(&border).cast(),
            size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(windows))]
pub fn set_border(_: &Window, _: bool, _: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loss_counts_once_settled_a_move_between_windows_not_at_all() {
        let (main, panel) = (WindowId::from(1), WindowId::from(2));
        let mut focus = AppFocus::default();
        let first = focus.set(main, true);
        assert!(!focus.settle(first), "focused from the start");
        // The focus moves to the panel window: lost for a moment, then back.
        let lost = focus.set(main, false);
        let moved = focus.set(panel, true);
        assert!(!focus.settle(lost), "a later change came");
        assert!(!focus.settle(moved), "still focused");
        // Another program takes it.
        let gone = focus.set(panel, false);
        assert!(focus.settle(gone));
        assert!(!focus.focused);
        assert!(!focus.settle(gone), "reported once");
        // A window that closes has no focus.
        focus.set(main, true);
        let closed = focus.set(main, false);
        assert!(!focus.settle(closed), "unchanged: still lost");
    }
}
