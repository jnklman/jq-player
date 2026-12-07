//! The footer (`app/src/components/Footer.svelte`): files being copied in, the search for missing files, the media
//! folder with its menu, and whether all media are found.
//!
//! Differences: the folder's name is underlined solid (GPUI has no dotted underline), the menu is the shared
//! dropdown menu (content-wide, 30 px items) where the web UI has a `w-56` popover of buttons. "Relink …" needs the relink dialog, which is not ported: the link
//! is there and does nothing.

use gpui_kit::prelude::*;
use gpui_kit::{Anchor, Context, Entity, Render, SharedString, TestSupportExt, Window, div, px, rgb};

use crate::assets::Icon;
use crate::dialogs::DialogKind;
use crate::i18n::t;
use crate::layout::Mode;
use crate::media::{self, can_change_folder, copying, missing_files};
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{MenuExt, MenuItem, Side, Tip, TipExt, button};

pub struct Footer {
    store: Entity<Store>,
}

impl Footer {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }

    /// The folder's name, which opens the menu (`Popover.Trigger`).
    fn folder(&self, root: SharedString, foreground: u32) -> impl IntoElement {
        let store = self.store.clone();
        let name = t!("footer.media_folder_named", name = root);
        let group: SharedString = "media-folder".into();
        button("media-folder", foreground, None)
            .group(group.clone())
            .rounded(radius::SM)
            .accessibility_label(name)
            .child(
                div()
                    .id("media-folder-name")
                    .text(text::XS)
                    .underline()
                    .group_hover(group, |style| style.text_color(rgb(color::FG)))
                    .child(root),
            )
            .with_tip(Tip::new(t!("footer.media_tip")).side(Side::Top))
            .menu(Anchor::BottomRight, move |menu, _, cx| {
                let (can_choose, exists) = {
                    let now = store.read(cx);
                    (can_change_folder(now), now.show.as_ref().is_some_and(|show| show.view.media_dir_exists))
                };
                let item = |label: String, glyph: Icon| MenuItem::new(label).icon(glyph);
                let (choose, open, rescan) = (store.clone(), store.clone(), store.clone());
                menu.accessibility_label(t!("footer.media_label"))
                    .item(
                        item(t!("footer.choose_folder"), Icon::FolderOpen)
                            .disabled(!can_choose)
                            .on_click(move |window, cx| media::choose_folder(&choose, window, cx)),
                    )
                    .item(
                        item(t!("footer.open_in_manager"), Icon::ArrowSquareOut)
                            .disabled(!exists)
                            .on_click(move |_, cx| media::open_folder(&open, cx)),
                    )
                    .item(
                        item(t!("footer.rescan"), Icon::ArrowClockwise)
                            .on_click(move |_, cx| media::rescan(&rescan, cx)),
                    )
            })
    }

    /// The `link` button after the status (`variant="link"`), opening the relink dialog (`relinkMissing`).
    fn relink(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let group: SharedString = "relink".into();
        let label = t!("footer.relink");
        button("relink", color::PRIMARY, None)
            .group(group.clone())
            .rounded(radius::XS)
            .accessibility_label(label.clone())
            .on_click(cx.listener(|this, _, _, cx| {
                this.store.update(cx, |store, cx| store.open_dialog(DialogKind::Relink, cx))
            }))
            .child(
                div()
                    .id("relink-label")
                    .text(text::XS)
                    .group_hover(group, |style| style.underline())
                    .child(label),
            )
    }
}

/// The text after the folder's name: what is wrong with the media, or that nothing is.
fn status(exists: bool, has_show: bool, missing: usize) -> String {
    if has_show && !exists {
        t!("footer.folder_not_found")
    } else if missing > 0 {
        t!("footer.files_missing", count = missing)
    } else {
        t!("footer.all_found")
    }
}

impl Render for Footer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (copy, searching, root, exists, has_show, missing, edit) = {
            let store = self.store.read(cx);
            let show = store.show.as_ref();
            (
                copying(store),
                store.state.searching,
                show.map(|show| show.view.show.media_root.clone()).unwrap_or_default(),
                show.is_some_and(|show| show.view.media_dir_exists),
                show.is_some(),
                show.map_or(0, |show| missing_files(show).len()),
                show.is_some_and(|show| show.mode() == Mode::Edit),
            )
        };
        // Red when files or the folder are missing (also without a show, whose folder does not exist).
        let problem = missing > 0 || !exists;
        let foreground = if problem { color::STOP_SOFT } else { color::MUTED_FOREGROUND };
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(space(4.0))
            .border_t_1()
            .border_color(rgb(color::LINE))
            .bg(rgb(color::PANEL))
            .px(space(5.0))
            .py(space(2.5))
            .text(text::XS)
            .text_color(rgb(color::MUTED_FOREGROUND))
            .when_some(copy, |this, (count, percent)| {
                this.child(
                    div()
                        .id("copying")
                        .child(format!("{} {percent} %", t!("footer.copying", count = count)))
                        .test_support(),
                )
            })
            .when(searching, |this| {
                this.child(div().id("searching").child(t!("footer.searching")).test_support())
            })
            .child(
                div()
                    .id("media-status")
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .text_color(rgb(foreground))
                    .child(t!("footer.media_folder"))
                    .child(self.folder(root.into(), foreground))
                    .child(format!("· {}", status(exists, has_show, missing))),
            )
            .when(missing > 0 && edit && !searching, |this| this.child(self.relink(cx)))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext};
    use jq_backend::channel::Backend;
    use jq_show::{Cue, CueKind, Show, SoundCue};

    use super::*;
    use crate::model::{CueInfo, Import, ShowModel, View};

    fn model(exists: bool, missing: bool, show_mode: bool) -> ShowModel {
        let cue = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        let mut view = View {
            media_dir: "/show/media".into(),
            media_dir_exists: exists,
            show: Show { cues: vec![cue.clone()], media_root: "media".into(), ..Show::default() },
            ..View::default()
        };
        view.settings.show_mode = show_mode;
        view.cue_info.insert(cue.id, CueInfo { missing, ..CueInfo::default() });
        ShowModel::new(view)
    }

    fn footer(cx: &mut TestAppContext, model: ShowModel) -> (gpui_kit::WindowHandle<Footer>, Entity<Store>) {
        crate::theme::init_test(cx);
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(model)));
        let window = cx.add_window({
            let store = store.clone();
            |_, cx| Footer::new(store, cx)
        });
        (window, store)
    }

    fn has(cx: &mut TestAppContext, window: gpui_kit::WindowHandle<Footer>, id: &'static str) -> bool {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    }

    #[test]
    fn the_status_names_what_is_wrong_first() {
        assert_eq!(status(false, true, 3), t!("footer.folder_not_found"));
        assert_eq!(status(true, true, 1), t!("footer.files_missing", count = 1));
        assert_eq!(status(true, true, 2), t!("footer.files_missing", count = 2));
        assert_eq!(status(true, true, 0), t!("footer.all_found"));
        assert_eq!(status(false, false, 0), t!("footer.all_found"));
    }

    #[gpui_kit::test]
    fn the_relink_link_shows_for_missing_files_in_edit_mode_only(cx: &mut TestAppContext) {
        let (window, store) = footer(cx, model(true, true, false));
        assert!(has(cx, window, "relink"));
        assert!(!has(cx, window, "searching"));
        store.update(cx, |store, cx| {
            store.state.searching = true;
            cx.notify();
        });
        assert!(!has(cx, window, "relink"));
        assert!(has(cx, window, "searching"));
        let (window, _) = footer(cx, model(true, true, true));
        assert!(!has(cx, window, "relink"));
        let (window, _) = footer(cx, model(true, false, false));
        assert!(!has(cx, window, "relink"));
    }

    #[gpui_kit::test]
    fn copying_shows_while_files_come_in(cx: &mut TestAppContext) {
        let (window, store) = footer(cx, model(true, false, false));
        assert!(!has(cx, window, "copying"));
        store.update(cx, |store, cx| {
            store.state.imports = vec![Import { file: "a.wav".into(), progress: 0.5 }];
            cx.notify();
        });
        assert!(has(cx, window, "copying"));
    }

    /// The folder's name opens a menu of three entries; the folder can only be changed in edit mode, and only an
    /// existing folder can be opened.
    #[gpui_kit::test]
    fn the_menu_offers_what_the_state_allows(cx: &mut TestAppContext) {
        for (show_mode, exists, choose, open) in
            [(false, true, true, true), (true, true, false, true), (false, false, true, false)]
        {
            let (window, _) = footer(cx, model(exists, false, show_mode));
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click("media-folder", cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let enabled = |ix: usize| window.find(("menu-item", ix)).disabled() != Some(true);
                assert_eq!((enabled(0), enabled(1), enabled(2)), (choose, open, true));
                assert_eq!(
                    window.find(("menu-item", 1usize)).label(),
                    Some(t!("footer.open_in_manager").as_str())
                );
            })
            .unwrap();
        }
    }
}
