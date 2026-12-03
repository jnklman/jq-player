//! The layout menu (`layout/LayoutMenu.svelte`): per panel a submenu of where it is (in the main window, in a window
//! of its own, as an overlay, switched off), "edit layout" and "reset layout", for the current mode's layout. A
//! choice is stored at once with the machine settings (`SetLayout`); the menu stays open and follows it.
//!
//! Panel windows are not ported: their two choices are disabled (a panel the web UI put in a window shows as such
//! and can be brought back). Moving panels is not ported either: "edit layout" does nothing yet.

use gpui_kit::{Anchor, App, Entity};
use jq_backend::backend::Request;

use crate::assets::Icon;
use crate::i18n::t;
use crate::layout::{Layout, Mode, Placement, default_layout, stored_with};
use crate::panels::PanelId;
use crate::store::Store;
use crate::widgets::{MenuExt, MenuItem, MenuTrigger, Side, Tip, TipExt, pill_button};

/// A placement's name in the submenu.
fn label(placement: Placement) -> String {
    match placement {
        Placement::Main => t!("layout.in_main"),
        Placement::Window => t!("layout.own_window"),
        Placement::Overlay => t!("layout.overlay_long"),
        Placement::Hidden => t!("layout.hidden"),
    }
}

/// A placement as noted beside the panel's name (none for the main window).
fn short(placement: Placement) -> String {
    match placement {
        Placement::Main => String::new(),
        Placement::Window => t!("layout.short_window"),
        Placement::Overlay => t!("layout.short_overlay"),
        Placement::Hidden => t!("layout.short_hidden"),
    }
}

/// Whether a choice can be made: not a panel window (not ported), and the main window keeps a panel.
pub fn choice_enabled(layout: &Layout, id: PanelId, choice: Placement) -> bool {
    let window = matches!(choice, Placement::Window | Placement::Overlay);
    !window && (choice == Placement::Main || layout.can_leave(id))
}

/// Stores the current mode's layout changed by `change`, if it changed anything.
fn change_layout(store: &Entity<Store>, change: impl FnOnce(&mut Layout) -> bool, cx: &mut App) {
    let store = store.read(cx);
    let Some(show) = store.show.as_ref() else {
        return;
    };
    let mut layout = store.layout.clone();
    if change(&mut layout) {
        let stored = stored_with(show.view.settings.layout.as_ref(), show.mode(), &layout);
        store.send(|reply| Request::SetLayout(Some(stored), reply), cx);
    }
}

/// The round button and its menu (`align="end"`).
pub fn layout_menu(store: Entity<Store>, cx: &App) -> MenuTrigger {
    pill_button("layout", Icon::Layout, cx)
        .accessibility_label(t!("layout.view"))
        .with_tip(Tip::new(t!("layout.view")).side(Side::Bottom))
        .menu(Anchor::TopRight, move |menu, window, cx| {
            let menu = menu.follow(&store, window, cx);
            let current = store.read(cx);
            let mode = current.show.as_ref().map_or(Mode::Show, |show| show.mode());
            let layout = current.layout.clone();
            let mode_name = match mode {
                Mode::Show => t!("layout.show_mode"),
                Mode::Edit => t!("layout.editing"),
            };
            let menu = menu
                .accessibility_label(t!("layout.view"))
                .label(format!("{} · {mode_name}", t!("layout.panels")));
            let menu = PanelId::ALL.into_iter().fold(menu, |menu, id| {
                let placement = layout.placement(id);
                let choices = Placement::ALL
                    .into_iter()
                    .map(|choice| {
                        let store = store.clone();
                        MenuItem::new(label(choice))
                            .checked(choice == placement)
                            .disabled(!choice_enabled(&layout, id, choice))
                            .keep_open()
                            .on_click(move |_, cx| {
                                change_layout(&store, |layout| layout.place(id, choice), cx);
                            })
                    })
                    .collect();
                menu.submenu(
                    MenuItem::new(id.title()).dimmed(placement == Placement::Hidden).hint(short(placement)),
                    choices,
                )
            });
            let reset = store.clone();
            menu.separator()
                // Moving panels is not ported.
                .item(MenuItem::new(t!("layout.edit")).checked(false).keep_open())
                .item(MenuItem::new(t!("layout.reset")).on_click(move |_, cx| {
                    change_layout(
                        &reset,
                        |layout| {
                            let fresh = default_layout(mode);
                            let changed = *layout != fresh;
                            *layout = fresh;
                            changed
                        },
                        cx,
                    );
                }))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::panel;

    #[test]
    fn windows_wait_and_the_last_panel_stays() {
        let layout = default_layout(Mode::Show);
        assert!(choice_enabled(&layout, PanelId::Cues, Placement::Hidden));
        assert!(!choice_enabled(&layout, PanelId::Cues, Placement::Window));
        assert!(!choice_enabled(&layout, PanelId::Cues, Placement::Overlay));
        let lone = Layout { root: panel(PanelId::Cues), hidden: Vec::new(), windows: Vec::new() };
        assert!(!choice_enabled(&lone, PanelId::Cues, Placement::Hidden));
        assert!(choice_enabled(&lone, PanelId::Cues, Placement::Main));
    }
}
