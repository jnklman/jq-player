use std::rc::Rc;
use std::time::Instant;

use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::{Anchor, Context, Entity, FocusHandle, MouseButton, Pixels, Render, Window, div, point, px};

use super::context::context_menu;
use super::trigger::choose_room;
use super::*;
use crate::assets::Icon;
use crate::widgets::Button;

const ITEM: bool = true;
const NOT: bool = false;

#[test]
fn keys_skip_headings_separators_and_disabled_items_and_wrap() {
    // heading, item, disabled item, separator, item
    let rows = [NOT, ITEM, NOT, NOT, ITEM];
    assert_eq!(step(&rows, None, true), Some(1));
    assert_eq!(step(&rows, Some(1), true), Some(4));
    assert_eq!(step(&rows, Some(4), true), Some(1));
    assert_eq!(step(&rows, None, false), Some(4));
    assert_eq!(step(&rows, Some(4), false), Some(1));
    assert_eq!(step(&rows, Some(1), false), Some(4));
    assert_eq!(step(&[NOT, NOT], None, true), None);
    assert_eq!(step(&[], None, true), None);
}

struct Host {
    menu: Entity<Menu>,
    /// The menu at the window's right edge, as the layout menu is.
    at_right: bool,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().when(self.at_right, |this| this.justify_end()).child(self.menu.clone())
    }
}

/// A label, a submenu of two radio items that keep the menu open, a separator and an item.
fn host(
    cx: &mut gpui_kit::TestAppContext,
    picked: Rc<std::cell::Cell<usize>>,
) -> gpui_kit::WindowHandle<Host> {
    crate::theme::init_test(cx);
    cx.add_window(move |window, cx| {
        let menu = Menu::build(window, cx, move |menu, _, _| {
            let radio = |i: usize| {
                let picked = picked.clone();
                MenuItem::new(format!("choice {i}"))
                    .checked(i == 0)
                    .keep_open()
                    .on_click(move |_, _| picked.set(i))
            };
            menu.label("Panels")
                .submenu(MenuItem::new("Cue list").hint("hidden").dimmed(true), vec![radio(0), radio(1)])
                .separator()
                .item(MenuItem::new("Reset"))
        });
        Host { menu, at_right: false }
    })
}

/// A closed menu stays drawn on its way out but takes no input, and is gone after its 100 ms.
#[gpui_kit::test]
fn a_closed_menu_takes_no_input_on_its_way_out(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    let picked = Rc::new(std::cell::Cell::new(0));
    let window = host(cx, picked.clone());
    let menu = window.update(cx, |host, _, _| host.menu.clone()).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        menu.update(cx, |menu, cx| {
            menu.leave(cx);
            menu.activate(Target::Sub(1, 1), window, cx);
            menu.on_row_hover(Target::Main(3), true, window);
            assert_eq!(menu.selected, None, "no highlight follows the pointer");
        });
        assert_eq!(picked.get(), 0, "no item runs");
        window.render_frame(cx);
        assert!(window.try_find("menu").is_some(), "drawn on its way out");
    })
    .unwrap();
    cx.executor().advance_clock(super::super::reveal::DURATION);
    cx.update_window(window.into(), |_, window, cx| {
        assert!(!menu.read(cx).shown(cx));
        window.render_frame(cx);
        assert!(window.try_find("menu").is_none(), "gone");
    })
    .unwrap();
}

/// Opens the submenu and gives the bounds of its trigger and its items.
fn open_submenu(
    cx: &mut gpui_kit::TestAppContext,
    at_right: bool,
) -> (gpui_kit::Bounds<Pixels>, gpui_kit::Bounds<Pixels>) {
    use gpui_kit::test::TestWindowExt;
    let window = host(cx, Rc::default());
    // Where it rests, not where its opening slides it from.
    cx.update(|cx| cx.set_reduce_motion(true));
    window.update(cx, |host, _, _| host.at_right = at_right).unwrap();
    let menu = window.update(cx, |host, _, _| host.menu.clone()).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        menu.update(cx, |menu, _| menu.open_sub(1, false));
        window.render_frame(cx);
        (window.find(("menu-sub-trigger", 1usize)).bounds(), window.find(("menu-sub", 1usize)).bounds())
    })
    .unwrap()
}

/// The items open beside their trigger: at its right, or at its left where the window has no room on the right;
/// never over the menu.
#[gpui_kit::test]
fn submenus_open_beside_the_menu(cx: &mut gpui_kit::TestAppContext) {
    let (trigger, items) = open_submenu(cx, false);
    assert!(items.left() >= trigger.right(), "at the right: {items:?} beside {trigger:?}");
    assert_eq!(items.top(), trigger.top() - px(3.0), "3 px up (alignOffset)");
    let (trigger, items) = open_submenu(cx, true);
    assert!(items.right() <= trigger.left(), "at the left: {items:?} beside {trigger:?}");
}

/// A click on the trigger opens the items, a click on an item picks it.
#[gpui_kit::test]
fn submenu_items_take_clicks(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    let picked = Rc::new(std::cell::Cell::new(usize::MAX));
    let window = host(cx, picked.clone());
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("menu-sub-trigger", 1usize), cx);
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.click(("menu-sub-item", 1usize), cx);
    })
    .unwrap();
    assert_eq!(picked.get(), 1);
}

/// Right opens the submenu with its first item, Down moves in it, Enter picks and keeps it open, Left closes it.
#[gpui_kit::test]
fn submenus_follow_the_keys(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    let picked = Rc::new(std::cell::Cell::new(usize::MAX));
    let window = host(cx, picked.clone());
    let menu = window.update(cx, |host, _, _| host.menu.clone()).unwrap();
    let frame = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            (
                window.try_find(("menu-sub", 1usize)).is_some(),
                window.try_find(("menu-sub-item", 1usize)).is_some(),
            )
        })
        .unwrap()
    };
    assert_eq!(frame(cx), (false, false));
    cx.update_window(window.into(), |_, window, cx| {
        menu.update(cx, |menu, cx| {
            menu.select_down(&SelectDown, window, cx);
            assert_eq!(menu.selected, Some(1), "the label is skipped");
            menu.select_right(&SelectRight, window, cx);
            assert_eq!(menu.sub, Some(OpenSub { entry: 1, selected: Some(0), focused: true }));
            menu.select_down(&SelectDown, window, cx);
            menu.confirm(&Confirm { secondary: false }, window, cx);
        });
    })
    .unwrap();
    assert_eq!(picked.get(), 1);
    assert_eq!(frame(cx), (true, true), "still open after a choice");
    cx.update_window(window.into(), |_, window, cx| {
        menu.update(cx, |menu, cx| {
            menu.select_left(&SelectLeft, window, cx);
            assert_eq!((menu.sub, menu.selected), (None, Some(1)));
            menu.select_down(&SelectDown, window, cx);
            assert_eq!(menu.selected, Some(3), "the separator is skipped");
        });
    })
    .unwrap();
    assert_eq!(frame(cx), (false, false));
}

/// A row of buttons is one entry for Up and Down; Left and Right move in it, past what is disabled; Enter and a
/// click pick a button.
#[gpui_kit::test]
fn a_row_of_buttons_follows_the_keys_and_the_pointer(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    let picked = Rc::new(std::cell::Cell::new(usize::MAX));
    let window = host(cx, Rc::default());
    let menu = {
        let picked = picked.clone();
        cx.update_window(window.into(), |_, window, cx| {
            Menu::build(window, cx, move |menu, _, _| {
                let button = |n: usize| {
                    let picked = picked.clone();
                    MenuItem::new(format!("Button {n}"))
                        .icon(Icon::Copy)
                        .keys("Ctrl + C")
                        .keep_open()
                        .on_click(move |_, _| picked.set(n))
                };
                menu.buttons(vec![button(0).disabled(true), button(1), button(2)])
                    .separator()
                    .item(MenuItem::new("Below"))
            })
        })
        .unwrap()
    };
    window.update(cx, |host, _, _| host.menu = menu.clone()).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        menu.update(cx, |menu, cx| {
            menu.select_down(&SelectDown, window, cx);
            assert_eq!((menu.selected, menu.column), (Some(0), 1), "past the disabled one");
            menu.select_right(&SelectRight, window, cx);
            assert_eq!((menu.selected, menu.column), (Some(0), 2));
            menu.confirm(&Confirm { secondary: false }, window, cx);
            menu.select_right(&SelectRight, window, cx);
            assert_eq!(menu.column, 1, "round, past the disabled one");
            menu.select_left(&SelectLeft, window, cx);
            assert_eq!(menu.column, 2);
            menu.select_down(&SelectDown, window, cx);
            assert_eq!(menu.selected, Some(2), "the row is one entry");
            menu.select_up(&SelectUp, window, cx);
            assert_eq!((menu.selected, menu.column), (Some(0), 2), "back at the same button");
        });
        assert_eq!(picked.get(), 2);
        window.refresh();
        window.render_frame(cx);
        window.click(("menu-button", 1usize), cx);
        assert_eq!(picked.get(), 1);
        window.click(("menu-button", 0usize), cx);
        assert_eq!(picked.get(), 1, "disabled");
    })
    .unwrap();
}

struct TriggerHost {
    at_bottom: bool,
    items: usize,
}

impl Render for TriggerHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let items = self.items;
        let trigger = Button::new("trigger").child("Open").menu(Anchor::TopLeft, move |menu, _, _| {
            (0..items).fold(menu, |menu, i| menu.item(MenuItem::new(format!("entry {i}"))))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(20.0))
            .when(self.at_bottom, |this| this.justify_end())
            .child(trigger)
    }
}

/// Opens the menu of a trigger at the window's top or bottom and gives the bounds of the trigger, the menu and the
/// window.
fn open_menu(
    cx: &mut gpui_kit::TestAppContext,
    at_bottom: bool,
    items: usize,
) -> (gpui_kit::Bounds<Pixels>, gpui_kit::Bounds<Pixels>, Pixels) {
    use gpui_kit::test::TestWindowExt;
    crate::theme::init_test(cx);
    // Where it rests, not where its opening slides it from.
    cx.update(|cx| cx.set_reduce_motion(true));
    let window = cx.add_window(move |_, _| TriggerHost { at_bottom, items });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("trigger", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        // The trigger is measured in one frame, the menu placed by it in the next.
        window.render_frame(cx);
        window.render_frame(cx);
        (window.find("trigger").bounds(), window.find("menu").bounds(), window.viewport_size().height)
    })
    .unwrap()
}

/// Below the trigger, above it where all of it fits only there; where it fits on neither side, on its own side as
/// tall as the room there and scrolling, unless that side has next to no room: never over the trigger, always
/// inside the window.
#[gpui_kit::test]
fn a_menu_opens_where_it_has_room(cx: &mut gpui_kit::TestAppContext) {
    let (trigger, menu, _) = open_menu(cx, false, 3);
    assert_eq!(menu.top(), trigger.bottom() + px(4.0), "below: {menu:?} under {trigger:?}");
    assert_eq!(menu.left(), trigger.left());
    let (trigger, menu, _) = open_menu(cx, true, 3);
    assert_eq!(menu.bottom(), trigger.top() - px(4.0), "above: {menu:?} over {trigger:?}");
    let (trigger, menu, height) = open_menu(cx, false, 200);
    assert_eq!(menu.top(), trigger.bottom() + px(4.0), "below, too long for it: {menu:?} under {trigger:?}");
    assert_eq!(menu.bottom(), height - px(8.0), "as tall as the room below: {menu:?}");
    let (trigger, menu, _) = open_menu(cx, true, 200);
    assert_eq!(menu.bottom(), trigger.top() - px(4.0), "above, no room below: {menu:?} over {trigger:?}");
    assert_eq!(menu.top(), px(8.0), "as tall as the room above: {menu:?}");
}

/// A click outside the window (it is no longer the active one) closes an open menu.
#[gpui_kit::test]
fn a_menu_closes_when_its_window_is_left(cx: &mut gpui_kit::TestAppContext) {
    let _ = open_menu(cx, false, 3);
    let window = cx.windows()[0];
    let shown = |cx: &mut gpui_kit::TestAppContext| {
        use gpui_kit::test::TestWindowExt;
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("menu").is_some()
        })
        .unwrap()
    };
    assert!(shown(cx), "open");
    cx.update_window(window, |_, window, _| window.activate_window()).unwrap();
    cx.run_until_parked();
    assert!(shown(cx), "still open while its window is the active one");
    gpui_kit::VisualTestContext::from_window(window, cx).deactivate_window();
    cx.executor().advance_clock(super::super::reveal::DURATION);
    cx.run_until_parked();
    assert!(!shown(cx), "closed");
}

/// A focused field beside an area with a context menu.
struct ContextHost {
    field: FocusHandle,
}

impl Render for ContextHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().child(div().id("field").size(px(20.0)).track_focus(&self.field)).child(
            context_menu("area", |menu, _, _| menu.item(MenuItem::new("One")).item(MenuItem::new("Two")))
                .flex_1()
                .h_full(),
        )
    }
}

/// A context menu only fades in: it rests where it opens from its first frame on.
#[gpui_kit::test]
fn a_context_menu_fades_in_without_sliding(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    crate::theme::init_test(cx);
    let window = cx.add_window(|_, cx| ContextHost { field: cx.focus_handle() });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click("area", cx);
    })
    .unwrap();
    let left = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.find("menu").bounds().left()
        })
        .unwrap()
    };
    let opening = left(cx);
    let area = cx.update_window(window.into(), |_, window, _| window.find("area").bounds()).unwrap();
    assert_eq!(opening, area.center().x + px(2.0), "at the pointer's right while it opens");
    std::thread::sleep(super::super::reveal::DURATION * 2);
    assert_eq!(left(cx), opening, "and at rest");
}

/// A second right click moves the open menu, already shown, to the new place; the focus it gives back is still
/// the one from before the first.
#[gpui_kit::test]
fn a_second_right_click_moves_the_menu(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    crate::theme::init_test(cx);
    let window = cx.add_window(|_, cx| ContextHost { field: cx.focus_handle() });
    let field = window.update(cx, |host, _, _| host.field.clone()).unwrap();
    let area = cx
        .update_window(window.into(), |_, window, cx| {
            field.focus(window, cx);
            window.render_frame(cx);
            window.right_click("area", cx);
            window.render_frame(cx);
            window.find("area").bounds()
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.click_with_options(
            "area",
            gpui_kit::test::ClickOptions::new()
                .with_button(MouseButton::Right)
                .with_offset(point(px(10.0), px(10.0))),
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let menu = window.find("menu").bounds();
        assert_eq!(menu.origin, area.origin + point(px(12.0), px(10.0)), "moved: {menu:?}");
        window.dispatch_action(Box::new(Cancel), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("menu").is_some(), "on its way out");
        assert!(field.is_focused(window), "back at the field");
    })
    .unwrap();
    cx.executor().advance_clock(super::super::reveal::DURATION);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("menu").is_none(), "closed");
    })
    .unwrap();
}

/// A right click opens the menu with the focus; Esc (the window's `Cancel`, `window_base`) closes it and gives the
/// focus back to the field that had it.
#[gpui_kit::test]
fn a_context_menu_takes_the_focus_and_gives_it_back(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    crate::theme::init_test(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let window = cx.add_window(|_, cx| ContextHost { field: cx.focus_handle() });
    let field = window.update(cx, |host, _, _| host.field.clone()).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        field.focus(window, cx);
        window.render_frame(cx);
        window.right_click("area", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("menu").is_some(), "open");
        assert!(!field.is_focused(window), "the menu has the focus");
        window.dispatch_action(Box::new(Cancel), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("menu").is_none(), "closed");
        assert!(field.is_focused(window), "back at the field");
    })
    .unwrap();
}

#[test]
fn a_menu_keeps_its_side_unless_it_fits_only_on_the_other_or_its_own_is_too_small() {
    let (own, other) = (px(200.0), px(400.0));
    assert_eq!(choose_room(own, other, px(150.0)), own, "fits");
    assert_eq!(choose_room(own, other, px(300.0)), other, "fits only on the other side");
    assert_eq!(choose_room(own, other, px(600.0)), own, "fits nowhere");
    assert_eq!(choose_room(own, other, px(0.0)), own, "not laid out yet");
    assert_eq!(choose_room(px(40.0), other, px(600.0)), other, "next to no room");
    assert_eq!(choose_room(px(40.0), px(30.0), px(600.0)), px(40.0), "less on the other side");
}

/// A menu opens fading in and sliding out of the trigger's side (`reveal`), and rests where it was placed.
#[gpui_kit::test]
fn a_menu_slides_in_and_rests(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    let window = host(cx, Rc::default());
    let menu = window.update(cx, |host, _, _| host.menu.clone()).unwrap();
    let top = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.find("menu").bounds().top()
        })
        .unwrap()
    };
    // Just opened (any time from now on counts as the start).
    menu.update(cx, |menu, _| menu.opened = Instant::now() + std::time::Duration::from_secs(60));
    let opening = top(cx);
    // Opened a while ago: at rest.
    menu.update(cx, |menu, _| menu.opened = Instant::now() - super::super::reveal::DURATION * 2);
    let resting = top(cx);
    assert_eq!(opening, resting - px(8.0), "8 px above while it opens");
}
