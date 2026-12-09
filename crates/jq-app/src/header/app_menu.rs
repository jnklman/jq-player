//! The menu behind the app name: everything about switching shows. Its entries: new show, open, save, save as, about,
//! quit.
//!
//! Open and Quit are [`crate::shows`]' flows (asking first where leaving the show would interrupt something); New show,
//! Save as and About open their dialogs.

use crate::widgets::Button;
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, Entity, FontWeight, WeakEntity, div, img, px, rgb};

use super::Header;
use crate::assets::{APP_ICON, Icon};
use crate::dialogs::DialogKind;
use crate::i18n::t;
use crate::shows;
use crate::store::Store;
use crate::theme::{color, radius, space};
use crate::widgets::{MenuExt, MenuItem, MenuTrigger, Side, Tip, TipExt, button};

/// What the menu offers, from the show's state.
#[derive(Debug, PartialEq, Eq)]
pub struct AppMenuState {
    /// A show is being picked or opened (`ui.openingShow`): no new show, open or save as meanwhile.
    pub opening: bool,
    /// The show is being saved as a new one (`ui.savingAs`).
    pub saving_as: bool,
    /// Show mode: no "save as" (`locked`).
    pub show_mode: bool,
}

impl AppMenuState {
    pub fn of(store: &Store) -> Self {
        Self {
            opening: store.opening,
            saving_as: store.saving_as,
            show_mode: store.show.as_ref().is_some_and(|show| show.view.settings.show_mode),
        }
    }

    pub fn save_as_enabled(&self) -> bool {
        !self.show_mode && !self.opening
    }
}

/// The trigger, icon and "jQ Player" (on `hover` while hovered), and its menu, aligned to the trigger's start.
pub fn app_menu(header: WeakEntity<Header>, store: Entity<Store>) -> MenuTrigger {
    trigger().menu(Anchor::TopLeft, move |menu, _, cx| {
        let now = AppMenuState::of(store.read(cx));
        let ctrl = t!("key.ctrl");
        let open_label = if now.opening { t!("appmenu.opening") } else { t!("appmenu.open") };
        let save_as_label = if now.saving_as { t!("appmenu.saving") } else { t!("appmenu.save_as") };
        let save_header = header.clone();
        let (new_store, open_store, save_as_store, about_store, quit_store) =
            (store.clone(), store.clone(), store.clone(), store.clone(), store.clone());
        menu.min_width(space(56.0))
            .accessibility_label(t!("appmenu.label"))
            .item(
                MenuItem::new(t!("appmenu.new_show"))
                    .icon(Icon::FilePlus)
                    .keys(format!("{ctrl} + N"))
                    .disabled(now.opening)
                    .on_click(move |_, cx| {
                        new_store.update(cx, |store, cx| store.open_dialog(DialogKind::NewShow, cx))
                    }),
            )
            .item(
                MenuItem::new(open_label)
                    .icon(Icon::FolderOpen)
                    .keys(format!("{ctrl} + O"))
                    .disabled(now.opening)
                    .on_click(move |window, cx| shows::open_show(&open_store, window, cx)),
            )
            .separator()
            .item(
                MenuItem::new(t!("common.save")).icon(Icon::FloppyDisk).keys(format!("{ctrl} + S")).on_click(
                    move |window, cx| {
                        let _ = save_header.update(cx, |header, cx| header.save(window, cx));
                    },
                ),
            )
            .item(
                MenuItem::new(save_as_label)
                    .icon(if now.show_mode { Icon::Lock } else { Icon::FloppyDiskBack })
                    .keys(format!("{ctrl} + {} + S", t!("key.shift")))
                    .disabled(!now.save_as_enabled())
                    .on_click(move |_, cx| {
                        save_as_store.update(cx, |store, cx| store.open_dialog(DialogKind::SaveAs, cx))
                    }),
            )
            .separator()
            .item(MenuItem::new(t!("about.title")).icon(Icon::Info).on_click(move |_, cx| {
                about_store.update(cx, |store, cx| store.open_dialog(DialogKind::About, cx))
            }))
            .item(
                MenuItem::new(t!("leave.quit"))
                    .icon(Icon::Power)
                    .on_click(move |window, cx| shows::quit(&quit_store, window, cx)),
            )
    })
}

fn trigger() -> Button {
    button("app-menu", color::FG, Some(color::HOVER))
        .accessibility_label(t!("appmenu.label"))
        .flex_none()
        .ml(space(-1.5))
        .rounded(radius::MD)
        .with_tip(Tip::new(t!("appmenu.tip")).side(Side::Bottom))
        .child(
            div()
                .flex()
                .items_center()
                .gap(space(2.5))
                .px(space(1.5))
                .py(space(0.5))
                .child(img(APP_ICON).size(space(6.0)).flex_none())
                .child(
                    // The product name, not a text of the catalogs.
                    div()
                        .flex()
                        .items_baseline()
                        .gap(space(1.0))
                        .text_size(px(15.0))
                        .line_height(px(15.0))
                        .child(div().font_weight(FontWeight::EXTRA_BOLD).child("jQ"))
                        .child(div().text_color(rgb(color::FG_2)).child("Player")),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ShowModel, View};
    use jq_backend::channel::Backend;

    #[test]
    fn save_as_waits_for_an_opening_show_and_edit_mode() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut store = Store::new(Backend::new(tx), Some(ShowModel::new(View::default())));
        assert!(AppMenuState::of(&store).save_as_enabled());
        store.opening = true;
        assert!(!AppMenuState::of(&store).save_as_enabled(), "a show is being opened");
        store.opening = false;
        store.show.as_mut().unwrap().view.settings.show_mode = true;
        assert!(!AppMenuState::of(&store).save_as_enabled(), "locked in show mode");
    }
}
