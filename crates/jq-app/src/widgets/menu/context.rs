//! A menu opened by a right click where the pointer is ([`context_menu`]).

use std::rc::Rc;
use std::time::Instant;

use gpui_kit::base::{Align, Placement, Positioner};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, DismissEvent, Div, ElementId, Entity, FocusHandle, Focusable,
    MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, StyleRefinement, TestSupportExt, Window,
    deferred, div, px,
};

use super::{Builder, Menu};
use crate::widgets::popover::EDGE;
use crate::widgets::reveal;

/// An area with a context menu (at least 224 px wide unless [`Menu::min_width`] says otherwise): a right click in it
/// opens the menu `build` fills, at the pointer (2 px to its right, its top at the pointer; on the left where the right
/// has no room, kept inside the window). Children see the click first (bubbling), so a row can select itself before the
/// menu reads the selection. As each system's context menus do, it opens on the button's release on Windows and on its
/// press elsewhere; another right click moves it there. Esc, a click outside or a choice close it; the focus goes back
/// where it was unless something else took it meanwhile (a dialog the choice opened, a field clicked). It and its
/// submenus fade in growing from 95 % without a slide, where a dropdown also slides out of its trigger's side; both
/// close fading out shrinking to 95 % (`widgets::reveal`).
#[derive(IntoElement)]
pub struct ContextMenu {
    id: ElementId,
    enabled: bool,
    build: Builder,
    base: Div,
    /// Open at this point this frame ([`ContextMenu::open_at`]).
    open_at: Option<Point<Pixels>>,
    /// Where a right press opens nothing ([`ContextMenu::except`]).
    except: Option<Except>,
}

/// Whether a right press at this point (window coordinates) opens nothing.
type Except = Rc<dyn Fn(Point<Pixels>) -> bool>;

/// A [`ContextMenu`] area; style it and give it its children as a `div`.
pub fn context_menu(
    id: impl Into<ElementId>,
    build: impl Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu + 'static,
) -> ContextMenu {
    ContextMenu {
        id: id.into(),
        enabled: true,
        build: Rc::new(build),
        base: div(),
        open_at: None,
        except: None,
    }
}

impl ContextMenu {
    /// Opens the menu at `at` (window coordinates) as if right-clicked there: the Menu key's way in. Given for one
    /// frame only.
    pub fn open_at(mut self, at: Option<Point<Pixels>>) -> Self {
        self.open_at = at;
        self
    }

    /// Whether a right click opens the menu (`disabled` on the trigger); turned off, an open one closes.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Where in the area a right press opens nothing (`except` gets its place in window coordinates); one already open
    /// closes, as on any press outside it.
    pub fn except(mut self, except: impl Fn(Point<Pixels>) -> bool + 'static) -> Self {
        self.except = Some(Rc::new(except));
        self
    }
}

impl Styled for ContextMenu {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for ContextMenu {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

#[derive(Default)]
struct ContextState {
    /// The open menu and the pointer it opened at.
    menu: Option<(Entity<Menu>, Point<Pixels>)>,
    /// The menu closed last, while it is on its way out, and where it was.
    leaving: Option<(Entity<Menu>, Point<Pixels>)>,
    /// What had the focus before the menu opened.
    restore: Option<FocusHandle>,
    /// A right press in the area while the menu is open: the menu moves there. Until it does (on the release on
    /// Windows) the open one stays, so it never vanishes in between, and its closing on the press (a press outside it)
    /// is ignored.
    moving: bool,
    /// The last right press in the area was where none opens ([`ContextMenu::except`]).
    refused: bool,
}

/// Opens the context menu of `state` at `at`. In place of one already open it is shown at once, without fading in:
/// it looks as if the menu moved there.
fn open_context(
    state: &Entity<ContextState>,
    build: &Builder,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let menu = Menu::with_builder_context(build.clone(), window, cx);
    let open = state.read(cx).menu.is_some();
    if open {
        menu.update(cx, |menu, _| menu.opened = Instant::now() - reveal::DURATION);
    }
    // The one before an open menu, not that menu's.
    let restore = if open { state.read(cx).restore.clone() } else { window.focused(cx) };
    state.update(cx, |state, _| {
        *state = ContextState {
            menu: Some((menu.clone(), at)),
            restore,
            moving: false,
            refused: false,
            leaving: state.leaving.take(),
        }
    });
    menu.focus_handle(cx).focus(window, cx);
    let state = state.downgrade();
    let focus = menu.focus_handle(cx);
    let dismissed = menu.downgrade();
    window
        .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
            // A menu replaced by another closes later than the new one opens, and one about to move closes on the
            // press that moves it: both leave the state alone.
            let Some(restore) = state
                .update(cx, |state, cx| {
                    let current = state.menu.as_ref().is_some_and(|(menu, _)| menu.downgrade() == dismissed);
                    (current && !state.moving).then(|| {
                        leave(state, cx);
                        state.restore.take()
                    })
                })
                .ok()
                .flatten()
            else {
                return;
            };
            give_back(restore, focus.clone(), window, cx);
        })
        .detach();
}

/// Gives the focus back to the open menu of `state` once the press that opened it is over: what lies around the area
/// (the window itself) takes the focus on that press after the menu has, which then heard no key, and Esc was a panic.
/// It goes back there when the menu closes, as if the press had moved it before the menu opened.
fn keep_focus(state: &Entity<ContextState>, window: &mut Window, cx: &mut App) {
    let Some(menu) = state.read(cx).menu.as_ref().map(|(menu, _)| menu.focus_handle(cx)) else {
        return;
    };
    let focused = window.focused(cx);
    if focused.as_ref() != Some(&menu) {
        state.update(cx, |state, _| state.restore = focused);
        menu.focus(window, cx);
    }
}

/// Closes the open context menu of `state`: it is drawn on its way out until it is gone.
fn leave(state: &mut ContextState, cx: &mut Context<ContextState>) {
    let Some((menu, at)) = state.menu.take() else {
        return;
    };
    menu.update(cx, |menu, cx| menu.leave(cx));
    state.leaving = (!cx.reduce_motion()).then_some((menu, at));
    cx.notify();
}

/// Gives the focus back to `restore` once the closing is done, unless something other than the closed menu (`menu`)
/// took it meanwhile.
fn give_back(restore: Option<FocusHandle>, menu: FocusHandle, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let focused = window.focused(cx);
        if (focused.is_none() || focused.as_ref() == Some(&menu))
            && let Some(restore) = restore
        {
            restore.focus(window, cx);
        }
    });
}

impl RenderOnce for ContextMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| ContextState::default());
        if !self.enabled && state.read(cx).menu.is_some() {
            state.update(cx, |state, _| {
                state.menu = None;
                state.moving = false;
            });
        }
        if let Some(at) = self.open_at.filter(|_| self.enabled) {
            let (state, build) = (state.clone(), self.build.clone());
            // Not while the frame is being built: opening focuses the menu and listens for its closing.
            window.defer(cx, move |window, cx| open_context(&state, &build, at, window, cx));
        }
        let open = state.read(cx).menu.clone();
        let (build, enabled, except) = (self.build, self.enabled, self.except);
        let opener = {
            let state = state.clone();
            move |position: Point<Pixels>, window: &mut Window, cx: &mut App| {
                let refused = state.update(cx, |state, _| std::mem::take(&mut state.refused));
                if enabled && !refused {
                    open_context(&state, &build, position, window, cx);
                }
            }
        };
        let at_pointer = |(menu, at): (Entity<Menu>, Point<Pixels>), cx: &mut App| {
            let side = menu.read(cx).side.clone();
            deferred(
                Positioner::side(Bounds { origin: at, size: gpui_kit::Size::default() })
                    .placement(Placement::Right)
                    .align(Align::Start)
                    .offset(px(2.0))
                    .margin(EDGE)
                    .on_position(move |position| side.set(position.placement.unwrap_or(Placement::Right)))
                    .child(div().flex().flex_col().child(menu)),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY + 1)
        };
        let menu = open.map(|open| at_pointer(open, cx));
        // A closed menu on its way out, where it was; gone, it is dropped.
        let leaving = state.read(cx).leaving.clone().filter(|(menu, _)| {
            let shown = menu.read(cx).shown(cx);
            if !shown {
                state.update(cx, |state, _| state.leaving = None);
            }
            shown
        });
        if leaving.is_some() {
            window.request_animation_frame();
        }
        let leaving = leaving.map(|leaving| at_pointer(leaving, cx));
        // Before the menu hears the press (outside it, a press closes it): the menu is to move, unless none opens
        // there. Not over the menu, which covers the area's hitbox there.
        let marker = state.clone();
        let base = self.base.id(self.id).capture_any_mouse_down(move |e: &MouseDownEvent, _, cx| {
            if enabled && e.button == MouseButton::Right {
                let refused = except.as_ref().is_some_and(|except| except(e.position));
                marker.update(cx, |state, _| {
                    state.refused = refused;
                    state.moving = !refused && state.menu.is_some();
                });
            }
        });
        let base = if cfg!(windows) {
            // Released outside the area, the menu that was to move closes instead.
            let left = state.clone();
            base.on_mouse_up(MouseButton::Right, move |e: &MouseUpEvent, window, cx| {
                opener(e.position, window, cx)
            })
            .on_mouse_up_out(MouseButton::Right, move |_, window, cx| {
                left.update(cx, |state, _| state.refused = false);
                if !left.read(cx).moving {
                    return;
                }
                let (menu, restore) = left.update(cx, |state, cx| {
                    state.moving = false;
                    let menu = state.menu.as_ref().map(|(menu, _)| menu.focus_handle(cx));
                    leave(state, cx);
                    (menu, state.restore.take())
                });
                if let Some(menu) = menu {
                    give_back(restore, menu, window, cx);
                }
            })
        } else {
            let state = state.clone();
            base.on_mouse_down(MouseButton::Right, move |e: &MouseDownEvent, window, cx| {
                opener(e.position, window, cx);
                let state = state.clone();
                window.defer(cx, move |window, cx| keep_focus(&state, window, cx));
            })
        };
        base.children(menu).children(leaving).test_support()
    }
}
