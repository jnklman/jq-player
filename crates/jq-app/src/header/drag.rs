//! The window's title bar behaviour for an area without system decorations (the header's first row, the start
//! screen's top strip): everything in it that is no control moves the window, a double click maximizes it (as
//! gpui-component's `TitleBar` does it). On Windows the area is the window's caption (`WindowControlArea::Drag`) and
//! its controls block the pointer from it (`occlude`); elsewhere a press and a move start the window's move, and on
//! Linux a right click opens the window menu.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{Div, MouseButton, MouseDownEvent, MouseMoveEvent, Stateful, Window, WindowControlArea};

/// Whether the left button went down on the area and the window moves with the next motion; one per area.
pub type Moving = Rc<Cell<bool>>;

/// Makes `area` move the window as a title bar does.
pub fn title_bar(area: Stateful<Div>, moving: &Moving) -> Stateful<Div> {
    let (down, motion, out, up) = (moving.clone(), moving.clone(), moving.clone(), moving.clone());
    area.window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, window, _| on_down(e, &down, window))
        .on_mouse_down(MouseButton::Right, |e: &MouseDownEvent, window, _| {
            if cfg!(target_os = "linux") && !window.default_prevented() {
                window.show_window_menu(e.position);
            }
        })
        .on_mouse_down_out(move |_, _, _| out.set(false))
        .on_mouse_move(move |e: &MouseMoveEvent, window, _| {
            if e.pressed_button != Some(MouseButton::Left) {
                motion.set(false);
            } else if motion.replace(false) {
                window.start_window_move();
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, _| up.set(false))
}

fn on_down(e: &MouseDownEvent, moving: &Moving, window: &mut Window) {
    // A control took the press (see `widgets::controls`).
    if window.default_prevented() {
        moving.set(false);
        return;
    }
    if e.click_count == 2 {
        moving.set(false);
        if cfg!(target_os = "macos") {
            // As the system settings say (zoom or minimize).
            window.titlebar_double_click();
        } else {
            window.zoom_window();
        }
    } else {
        moving.set(true);
    }
}
