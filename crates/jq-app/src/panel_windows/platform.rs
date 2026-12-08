//! Making a panel window an overlay and back, which GPUI does not offer (its pop-up windows cannot be resized): on
//! Windows the window's styles are set as Tauri's `set_always_on_top` and `set_skip_taskbar` do, without the system's
//! caption buttons and window edge, which would show through; on X11 the window manager is asked for the "above" and
//! "skip taskbar" states (EWMH `_NET_WM_STATE`, as GTK does for Tauri), through a connection of its own. The window
//! turns transparent, so the panel can let through what lies behind it: the window's background, and gpui-base's
//! `Root`, which gpui-component's root plugin paints in the theme's background over the whole window (the root's own
//! style comes after the plugins', so it wins). On Wayland (and macOS) overlays are not offered ([`super::overlays`]):
//! a Wayland client cannot keep itself above others, as the web UI finds there too.

use gpui_kit::prelude::*;
use gpui_kit::{App, Window, WindowBackgroundAppearance, rgb, transparent_black};

use crate::theme::color;

/// Makes `window` an overlay (above other programs, not in the taskbar, transparent) or a normal window.
pub fn set_overlay(window: &mut Window, overlay: bool, cx: &mut App) {
    #[cfg(windows)]
    windows::set_overlay(window, overlay);
    #[cfg(target_os = "linux")]
    if let Err(error) = x11::set_overlay(window, overlay) {
        eprintln!("could not make the panel window an overlay: {error}");
    }
    window.set_background_appearance(if overlay {
        WindowBackgroundAppearance::Transparent
    } else {
        WindowBackgroundAppearance::Opaque
    });
    gpui_kit::base::Root::update(window, cx, |root, _, cx| {
        root.style().background =
            Some(if overlay { transparent_black().into() } else { rgb(color::BACKGROUND).into() });
        cx.notify();
    });
}

#[cfg(windows)]
pub(super) mod windows {
    use gpui_kit::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{
        DWMNCRP_DISABLED, DWMNCRP_USEWINDOWSTYLE, DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_COLOR_NONE,
        DWMWA_NCRENDERING_POLICY, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOPMOST, IsWindowVisible, SW_HIDE,
        SW_SHOWNA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW,
        SetWindowPos, ShowWindow, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
        WS_SYSMENU,
    };

    /// `style` with `bits` set or cleared.
    fn with(style: isize, bits: u32, on: bool) -> isize {
        if on { style | bits as isize } else { style & !(bits as isize) }
    }

    /// The window's handle.
    pub fn hwnd(window: &Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return None;
        };
        Some(handle.hwnd.get() as HWND)
    }

    pub fn set_overlay(window: &Window, overlay: bool) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        // SAFETY: `hwnd` is the live window GPUI handed out; these calls only change its styles, border and z-order.
        unsafe {
            // A tool window is not in the taskbar.
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let ex_wanted = with(with(ex_style, WS_EX_TOOLWINDOW, overlay), WS_EX_APPWINDOW, !overlay);
            if ex_wanted != ex_style {
                // The taskbar takes a changed style only from a window that is shown anew.
                let visible = IsWindowVisible(hwnd) != 0;
                if visible {
                    ShowWindow(hwnd, SW_HIDE);
                }
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_wanted);
                if visible {
                    ShowWindow(hwnd, SW_SHOWNA);
                }
            }
            // The system draws its caption buttons behind GPUI's content while the window has a system menu, which a
            // see-through window shows; an overlay is never minimized or maximized either.
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let wanted = with(style, WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX, !overlay);
            if wanted != style {
                SetWindowLongPtrW(hwnd, GWL_STYLE, wanted);
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            // The system's frame (shadow, the line it leaves at the top) would stay drawn around the faded panel.
            let policy = if overlay { DWMNCRP_DISABLED } else { DWMNCRP_USEWINDOWSTYLE };
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY as u32,
                &policy as *const i32 as *const _,
                size_of::<i32>() as u32,
            );
            // Windows 11's window edge too (ignored before Windows 11).
            let border = if overlay { DWMWA_COLOR_NONE } else { DWMWA_COLOR_DEFAULT };
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                &border as *const u32 as *const _,
                size_of::<u32>() as u32,
            );
            let after = if overlay { HWND_TOPMOST } else { HWND_NOTOPMOST };
            SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

#[cfg(target_os = "linux")]
mod x11 {
    use gpui_kit::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, MapState, PropMode, Window as XWindow,
    };
    use x11rb::wrapper::ConnectionExt as _;

    type Error = Box<dyn std::error::Error>;

    /// `_NET_WM_STATE`'s actions.
    const REMOVE: u32 = 0;
    const ADD: u32 = 1;
    /// The request comes from an application.
    const SOURCE_APPLICATION: u32 = 1;

    /// The window's X11 id, if it is an X11 window.
    fn window_id(window: &Window) -> Option<XWindow> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
            RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
            _ => None,
        }
    }

    /// Adds or removes `_NET_WM_STATE_ABOVE` and `_NET_WM_STATE_SKIP_TASKBAR`: asked of the window manager while the
    /// window is shown, else written into the property it reads when the window is shown.
    pub fn set_overlay(window: &Window, overlay: bool) -> Result<(), Error> {
        let Some(id) = window_id(window) else { return Ok(()) };
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let atom = |name: &[u8]| -> Result<u32, Error> { Ok(conn.intern_atom(false, name)?.reply()?.atom) };
        let state = atom(b"_NET_WM_STATE")?;
        let above = atom(b"_NET_WM_STATE_ABOVE")?;
        let skip_taskbar = atom(b"_NET_WM_STATE_SKIP_TASKBAR")?;
        let mapped = conn.get_window_attributes(id)?.reply()?.map_state == MapState::VIEWABLE;
        if mapped {
            let action = if overlay { ADD } else { REMOVE };
            let event =
                ClientMessageEvent::new(32, id, state, [action, above, skip_taskbar, SOURCE_APPLICATION, 0]);
            conn.send_event(
                false,
                root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )?;
        } else {
            let current = conn.get_property(false, id, state, AtomEnum::ATOM, 0, 64)?.reply()?;
            let mut atoms: Vec<u32> = current
                .value32()
                .into_iter()
                .flatten()
                .filter(|a| *a != above && *a != skip_taskbar)
                .collect();
            if overlay {
                atoms.extend([above, skip_taskbar]);
            }
            conn.change_property32(PropMode::REPLACE, id, state, AtomEnum::ATOM, &atoms)?;
        }
        conn.flush()?;
        Ok(())
    }
}
