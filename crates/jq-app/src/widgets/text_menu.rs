//! The context menu of a text field: Cut, Copy, Paste and Select all, in the program's language and drawn as its
//! other menus ([`super::context_menu`]). The web UI leaves text fields the browser's own menu (`lockWebview` lets it
//! through there), which speaks the system's language; gpui-component's input shows a menu of the system's with its
//! own catalogue's texts (no German), so it is turned off and this one takes its place.
//!
//! The items send the input's own actions, so they do what the keys do, and are offered as the input's menu offers
//! them: Cut and Paste only where the text can be changed, Cut and Copy only with a selection (not of a masked text).

use gpui_kit::base::input::{Copy, Cut, InputBaseState, InputModeKind, Paste, SelectAll};
use gpui_kit::prelude::*;
use gpui_kit::{Action, App, ElementId, Entity};

use super::{ContextMenu, MenuItem, context_menu};
use crate::i18n::t;

/// `child`, a text field of `state`, with our context menu in place of the input's own.
pub fn text_menu<M: InputModeKind + 'static>(
    id: impl Into<ElementId>,
    state: &Entity<InputBaseState<M>>,
    child: impl IntoElement,
    cx: &mut App,
) -> ContextMenu {
    state.update(cx, |state, _| state.set_context_menu_enabled(false));
    let state = state.clone();
    context_menu(id, move |menu, _, cx| {
        let can = state.read(cx).context_menu_capabilities();
        let editable = !can.is_disabled() && !can.is_readonly();
        menu.item(item(t!("text_menu.cut"), editable && can.is_copyable(), &state, Cut))
            .item(item(t!("text_menu.copy"), can.is_copyable(), &state, Copy))
            .item(item(t!("text_menu.paste"), editable, &state, Paste))
            .separator()
            .item(item(t!("text_menu.select_all"), true, &state, SelectAll))
    })
    .child(child)
}

/// An item that sends `action` to the input of `state` (focused again first: the menu has the focus while open).
fn item<M: InputModeKind + 'static>(
    label: String,
    enabled: bool,
    state: &Entity<InputBaseState<M>>,
    action: impl Action,
) -> MenuItem {
    let state = state.clone();
    MenuItem::new(label).disabled(!enabled).on_click(move |window, cx| {
        state.update(cx, |state, cx| state.focus(window, cx));
        window.dispatch_action(action.boxed_clone(), cx);
    })
}
