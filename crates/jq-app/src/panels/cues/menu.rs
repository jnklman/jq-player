//! The cue list's context menu in edit mode: the actions of the type of the one selected cue, adding above or below the
//! selection, the clipboard, grouping, links, select all, renumber and delete. Every entry goes through
//! [`crate::commands`], as the toolbar's buttons and the keys do.

use gpui_kit::{App, Context, Entity, Window};
use jq_show::{Cue, CueKind};

use super::toolbar::{Adds, add_groups, link_entries};
use crate::assets::Icon;
use crate::commands;
use crate::cue::is_placeholder;
use crate::dialogs::DialogKind;
use crate::dialogs::waveform::can_open;
use crate::i18n::t;
use crate::store::Store;
use crate::widgets::{Menu, MenuItem, SubMenu};

/// Where an add submenu puts the new cue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Above,
    Below,
}

/// The menu as the store is now (built each time it opens).
pub fn cue_menu(menu: Menu, store: &Entity<Store>, cx: &App) -> Menu {
    let now = store.read(cx);
    let Some(show) = now.show.as_ref() else {
        return menu;
    };
    let selected = now.selected();
    let source = now.selection.selected.and_then(|id| show.cue(id));
    // The cue the type's actions are for: one selected cue.
    let single = source.filter(|_| selected.len() == 1).cloned();
    let can_paste = show.view.can_paste;
    let has_selection = !selected.is_empty();
    let has_cues = !show.cues().is_empty();
    // "Above" needs a cue of the main list to go above.
    let in_list = now.selection.selected.is_some_and(|id| show.position(id).is_some());
    let on_board = crate::board::can_add_selected(now);
    let grouping = commands::grouping(now);
    let ctrl = |key: &str| format!("{} + {key}", t!("key.ctrl"));
    let run = |command: fn(&mut Store, &mut Context<Store>)| {
        let store = store.clone();
        move |_: &mut Window, cx: &mut App| store.update(cx, command)
    };

    let mut menu = menu.accessibility_label(t!("cuelist.title"));
    if let Some(cue) = single.clone() {
        menu = type_actions(menu, store, cue, cx);
    }
    menu = menu
        .submenu_of(
            MenuItem::new(t!("cuemenu.add_above")).icon(Icon::ArrowLineUp).disabled(!in_list),
            add_submenu(store, Side::Above),
        )
        .submenu_of(
            MenuItem::new(t!("cuemenu.add_below")).icon(Icon::ArrowLineDown),
            add_submenu(store, Side::Below),
        )
        .separator()
        .item(
            MenuItem::new(t!("cuemenu.copy"))
                .icon(Icon::Copy)
                .keys(ctrl("C"))
                .disabled(!has_selection)
                .on_click(run(commands::copy)),
        )
        .item(
            MenuItem::new(t!("cuemenu.cut"))
                .icon(Icon::Scissors)
                .keys(ctrl("X"))
                .disabled(!has_selection)
                .on_click(run(|store, cx| commands::remove(store, true, cx))),
        )
        .item(
            MenuItem::new(t!("cuemenu.paste"))
                .icon(Icon::Clipboard)
                .keys(ctrl("V"))
                .disabled(!can_paste)
                .on_click(run(|store, cx| commands::paste(store, false, cx))),
        )
        .item(
            MenuItem::new(t!("cuemenu.paste_replace"))
                .inset()
                .disabled(!can_paste || !has_selection)
                .on_click(run(|store, cx| commands::paste_over(store, false, cx))),
        )
        .item(
            MenuItem::new(t!("cuemenu.paste_swap"))
                .inset()
                .disabled(!can_paste || !has_selection)
                .on_click(run(|store, cx| commands::paste_over(store, true, cx))),
        )
        .item(
            MenuItem::new(t!("group.duplicate"))
                .icon(Icon::RowsPlusBottom)
                .disabled(now.selection.selected.is_none())
                .on_click(run(|store, cx| commands::duplicate(store, false, cx))),
        )
        .item(
            MenuItem::new(if grouping.ungroup { t!("cuemenu.ungroup") } else { t!("cuemenu.group") })
                .icon(if grouping.ungroup { Icon::SelectionSlash } else { Icon::SelectionPlus })
                .disabled(!grouping.enabled)
                .on_click(run(commands::toggle_group)),
        );
    let (links, unlink) = link_entries(store, cx);
    let links = links.into_iter().fold(SubMenu::default(), SubMenu::item).separator().item(unlink);
    menu.submenu_of(
        MenuItem::new(t!("cuemenu.link"))
            .icon(Icon::LinkSimple)
            .disabled(now.selection.selected.is_none() && !can_paste),
        links,
    )
    .item(
        MenuItem::new(t!("cuemenu.to_board"))
            .icon(Icon::SquaresFour)
            .disabled(!on_board)
            .on_click(run(crate::board::add_selected)),
    )
    .item({
        let can_save = crate::preset_draft::can_save_as_preset(single.as_ref());
        let (store, id) = (store.clone(), single.as_ref().map(|cue| cue.id));
        MenuItem::new(t!("cuemenu.save_preset")).icon(Icon::Books).disabled(!can_save).on_click(
            move |_: &mut Window, cx: &mut App| {
                if let Some(id) = id {
                    store.update(cx, |store, cx| commands::save_preset_from(store, id, cx));
                }
            },
        )
    })
    .separator()
    .item(
        MenuItem::new(t!("cuemenu.select_all"))
            .icon(Icon::Checks)
            .keys(ctrl("A"))
            .disabled(!has_cues)
            .on_click(run(commands::select_every_cue)),
    )
    .item(
        MenuItem::new(t!("cuemenu.renumber"))
            .icon(Icon::ListNumbers)
            .disabled(!has_cues)
            .on_click(run(commands::renumber)),
    )
    .separator()
    .item(
        MenuItem::new(t!("common.delete"))
            .icon(Icon::Trash)
            .keys(t!("key.delete"))
            .destructive()
            .disabled(!has_selection)
            .on_click(run(|store, cx| commands::remove(store, false, cx))),
    )
}

/// The entries for the type of the one selected cue, then a separator: edit a group, add items to a playlist, a sound
/// cue's waveform and file. Other types have none.
pub fn type_actions(menu: Menu, store: &Entity<Store>, cue: Cue, cx: &App) -> Menu {
    let id = cue.id;
    let store = store.clone();
    match &cue.kind {
        CueKind::Group(_) => menu
            .item(MenuItem::new(t!("cuemenu.edit_group")).icon(Icon::PencilSimple).on_click(move |_, cx| {
                store.update(cx, |store, cx| store.open_dialog(DialogKind::Group(id), cx))
            }))
            .separator(),
        CueKind::Playlist(_) => menu
            .item(
                MenuItem::new(t!("cuemenu.add_item"))
                    .icon(Icon::Plus)
                    .on_click(move |window, cx| commands::add_to_playlist(&store, id, window, cx)),
            )
            .separator(),
        CueKind::Sound(_) => {
            let label =
                if is_placeholder(&cue) { t!("cuemenu.choose_file") } else { t!("cuemenu.replace_file") };
            let waveform = {
                let store = store.clone();
                MenuItem::new(t!("cuemenu.edit_waveform"))
                    .icon(Icon::Waveform)
                    .disabled(!can_open(store.read(cx), id))
                    .on_click(move |_, cx| {
                        store.update(cx, |store, cx| store.open_dialog(DialogKind::Waveform(id), cx))
                    })
            };
            menu.item(waveform)
                .item(
                    MenuItem::new(label)
                        .icon(Icon::Swap)
                        .on_click(move |window, cx| commands::replace_sound_file(&store, &cue, window, cx)),
                )
                .separator()
        }
        _ => menu,
    }
}

/// The add menu for a place beside the selection, taken when an entry is chosen.
fn add_submenu(store: &Entity<Store>, side: Side) -> SubMenu {
    let mut sub = SubMenu::default();
    for (i, (heading, entries)) in add_groups().into_iter().enumerate() {
        if i > 0 {
            sub = sub.separator();
        }
        sub = sub.heading(heading);
        for (label, glyph, adds) in entries {
            let store = store.clone();
            sub = sub.item(MenuItem::new(label).icon(glyph).on_click(move |window, cx| {
                let place = |store: &Store| match side {
                    Side::Above => commands::place_before_selection(store),
                    Side::Below => commands::place_after_selection(store),
                };
                let Some(place) = place(store.read(cx)) else {
                    return;
                };
                match adds {
                    Adds::Cue(add) => store.update(cx, |store, cx| commands::add_at(store, add, place, cx)),
                    Adds::Files(files) => commands::add_files_at(&store, files, place, window, cx),
                    Adds::Library => {
                        store.update(cx, |store, cx| commands::open_library_at(store, place, cx))
                    }
                }
            }));
        }
    }
    sub
}
