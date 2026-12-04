//! The menu behind the app name (`AppMenu.svelte`): everything about switching shows. Its entries in the web UI's
//! order: new show, open, save, save as, about, quit.
//!
//! Open picks a file with the system's picker; it and Quit are disabled while replacing or closing the show would
//! ask first (unsaved changes, show mode, running cues; the `LeaveDialog` is not ported). New show and Save as ask
//! where and how (`QuestionDialog`), About opens its dialog: none of these is ported, the entries do nothing yet.

use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, App, Entity, FontWeight, WeakEntity, div, img, px, rgb};

use super::Header;
use crate::assets::{APP_ICON, Icon};
use crate::i18n::t;
use crate::shows::store_asks_first;
use crate::store::Store;
use crate::theme::{color, radius, space};
use crate::widgets::{MenuExt, MenuItem, MenuTrigger, Side, Tip, TipExt, button};

/// What the menu offers, from the header's and the show's state.
#[derive(Debug, PartialEq, Eq)]
pub struct AppMenuState {
    /// A show is being picked or opened (`ui.openingShow`).
    pub opening: bool,
    /// Show mode: no "save as" (`locked`).
    pub show_mode: bool,
    /// Replacing or closing the show would ask first.
    pub asks_first: bool,
}

impl AppMenuState {
    pub fn of(store: &Store, opening: bool) -> Self {
        Self {
            opening,
            show_mode: store.show.as_ref().is_some_and(|show| show.view.settings.show_mode),
            asks_first: store_asks_first(store),
        }
    }

    pub fn open_enabled(&self) -> bool {
        !self.opening && !self.asks_first
    }

    pub fn quit_enabled(&self) -> bool {
        !self.asks_first
    }
}

/// The trigger, icon and "jQ Player" (`-ml-1.5 flex shrink-0 items-center gap-2.5 rounded-md px-1.5 py-0.5
/// hover:bg-hover`), and its menu (`align="start" class="min-w-56"`).
pub fn app_menu(header: WeakEntity<Header>, store: Entity<Store>, cx: &App) -> MenuTrigger {
    trigger(cx).menu(Anchor::TopLeft, move |menu, _, cx| {
        let opening = header.upgrade().is_some_and(|header| header.read(cx).opening);
        let now = AppMenuState::of(store.read(cx), opening);
        let ctrl = t!("key.ctrl");
        let open_label = if now.opening { t!("appmenu.opening") } else { t!("appmenu.open") };
        let (open_header, save_header) = (header.clone(), header.clone());
        menu.min_width(space(56.0))
            .accessibility_label(t!("appmenu.label"))
            .item(
                // Asks where and how (`QuestionDialog`): not ported.
                MenuItem::new(t!("appmenu.new_show"))
                    .icon(Icon::FilePlus)
                    .keys(format!("{ctrl} + N"))
                    .disabled(now.opening),
            )
            .item(
                MenuItem::new(open_label)
                    .icon(Icon::FolderOpen)
                    .keys(format!("{ctrl} + O"))
                    .disabled(!now.open_enabled())
                    .on_click(move |window, cx| {
                        let _ = open_header.update(cx, |header, cx| header.open_show(window, cx));
                    }),
            )
            .separator()
            .item(
                MenuItem::new(t!("common.save")).icon(Icon::FloppyDisk).keys(format!("{ctrl} + S")).on_click(
                    move |_, cx| {
                        let _ = save_header.update(cx, |header, cx| header.save(cx));
                    },
                ),
            )
            .item(
                // Asks where and whether the media are copied (`QuestionDialog`): not ported.
                MenuItem::new(t!("appmenu.save_as"))
                    .icon(if now.show_mode { Icon::Lock } else { Icon::FloppyDiskBack })
                    .keys(format!("{ctrl} + {} + S", t!("key.shift")))
                    .disabled(now.show_mode || now.opening),
            )
            .separator()
            // The About dialog is not ported.
            .item(MenuItem::new(t!("about.title")).icon(Icon::Info))
            .item(
                MenuItem::new(t!("leave.quit"))
                    .icon(Icon::Power)
                    .disabled(!now.quit_enabled())
                    .on_click(|_, cx| cx.quit()),
            )
    })
}

fn trigger(cx: &App) -> Button {
    button("app-menu", color::FG, Some(color::HOVER), cx)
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
    fn open_and_quit_wait_for_the_leave_dialog() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut store = Store::new(Backend::new(tx), Some(ShowModel::new(View::default())));
        let now = AppMenuState::of(&store, false);
        assert!(now.open_enabled() && now.quit_enabled() && !now.show_mode);
        assert!(!AppMenuState::of(&store, true).open_enabled(), "a show is being opened");
        store.show.as_mut().unwrap().view.dirty = true;
        let now = AppMenuState::of(&store, false);
        assert!(!now.open_enabled() && !now.quit_enabled(), "unsaved changes are never dropped");
    }
}
