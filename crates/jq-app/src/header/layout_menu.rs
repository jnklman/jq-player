//! The layout menu: per panel a submenu of where it is (in the main window, in a window of its own, as an overlay,
//! switched off), "edit layout" and "reset layout", for the current mode's layout, and full screen. A choice is stored
//! at once with the machine settings (`SetLayout`); the menu stays open and follows it. "Edit layout" lets the panels
//! be moved by their titles ([`workspace::set_editing`]).
//!
//! Where overlays are not offered ([`panel_windows::overlays`]), the overlay choice is left out and an overlay of
//! the layout shows as the normal window it opens as.

use gpui_kit::{Anchor, App, Entity};
use jq_core::keys::ControlAction;

use crate::assets::Icon;
use crate::i18n::t;
use crate::keys::shortcut;
use crate::layout::{Layout, Mode, Placement, default_layout};
use crate::panel_windows;
use crate::panels::PanelId;
use crate::store::Store;
use crate::widgets::{MenuExt, MenuItem, MenuTrigger, Side, Tip, TipExt, pill_button};
use crate::workspace;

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

/// Whether a choice can be made: the main window keeps a panel.
pub fn choice_enabled(layout: &Layout, id: PanelId, choice: Placement) -> bool {
    choice == Placement::Main || layout.can_leave(id)
}

/// The choices offered: without overlays, not that one.
fn choices() -> impl Iterator<Item = Placement> {
    Placement::ALL.into_iter().filter(|choice| *choice != Placement::Overlay || panel_windows::overlays())
}

/// Where the panel shows as being: without overlays, an overlay of the layout opens as a normal window.
fn shown(layout: &Layout, id: PanelId) -> Placement {
    match layout.placement(id) {
        Placement::Overlay if !panel_windows::overlays() => Placement::Window,
        placement => placement,
    }
}

/// Stores the current mode's layout changed by `change`, if it changed anything.
fn change_layout(store: &Entity<Store>, change: impl FnOnce(&mut Layout) -> bool, cx: &mut App) {
    store.update(cx, |store, cx| store.change_layout(change, cx));
}

/// The round button and its menu, lined up with the button's end.
pub fn layout_menu(store: Entity<Store>) -> MenuTrigger {
    pill_button("layout", Icon::Layout)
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
                let placement = shown(&layout, id);
                let choices = choices()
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
            let full_screen = shortcut(store.read(cx), ControlAction::FullScreen);
            let reset = store.clone();
            menu.separator()
                .item(
                    MenuItem::new(t!("layout.full_screen"))
                        .keys(full_screen)
                        .checked(window.is_fullscreen())
                        .on_click(|window, _| window.toggle_fullscreen()),
                )
                .item(
                    MenuItem::new(t!("layout.edit"))
                        .checked(workspace::editing(cx))
                        .on_click(|_, cx| workspace::set_editing(!workspace::editing(cx), cx)),
                )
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
    fn the_last_panel_stays() {
        let layout = default_layout(Mode::Show);
        assert!(choice_enabled(&layout, PanelId::Cues, Placement::Hidden));
        assert!(choice_enabled(&layout, PanelId::Cues, Placement::Window));
        assert!(choice_enabled(&layout, PanelId::Cues, Placement::Overlay));
        let lone = Layout { root: panel(PanelId::Cues), ..default_layout(Mode::Show) };
        assert!(!choice_enabled(&lone, PanelId::Cues, Placement::Hidden));
        assert!(!choice_enabled(&lone, PanelId::Cues, Placement::Window));
        assert!(choice_enabled(&lone, PanelId::Cues, Placement::Main));
    }

    #[test]
    fn an_overlay_is_offered_only_where_there_are_overlays() {
        let mut layout = default_layout(Mode::Show);
        layout.place(PanelId::Active, Placement::Overlay);
        let expected = if panel_windows::overlays() { Placement::Overlay } else { Placement::Window };
        assert_eq!(shown(&layout, PanelId::Active), expected);
        assert_eq!(choices().any(|choice| choice == Placement::Overlay), panel_windows::overlays());
    }
}
