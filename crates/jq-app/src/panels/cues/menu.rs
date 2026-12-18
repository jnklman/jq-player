//! The cue list's context menu in edit mode: the actions of the type of the one selected cue, adding above or below the
//! selection, the clipboard, grouping, links, loading at a time, the cue's id, select all, renumber and delete. What
//! changes the show goes through [`crate::commands`], as the toolbar's buttons and the keys do.

use gpui_kit::{App, ClipboardItem, Context, Entity, Window};
use jq_show::{Cue, CueKind};

use super::entries::{self, ctrl};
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
    // "Above" needs a cue of the list (or an open group) to go above.
    let in_list = now.selection.selected.is_some_and(|id| show.top_of(id).is_some());
    let on_board = crate::board::can_add_selected(now);
    let grouping = commands::grouping(now);
    let run = |command: fn(&mut Store, &mut Context<Store>)| {
        let store = store.clone();
        move |_: &mut Window, cx: &mut App| store.update(cx, command)
    };

    let mut menu = menu.accessibility_label(t!("cuelist.title"));
    if let Some(cue) = single.clone() {
        menu = type_actions(menu, store, cue, cx);
    }
    menu = menu
        .submenu_of(entries::add_above(in_list), add_submenu(store, Side::Above, cx))
        .submenu_of(entries::add_below(), add_submenu(store, Side::Below, cx))
        .separator()
        .item(entries::copy(has_selection).on_click(run(commands::copy)))
        .item(entries::cut(has_selection).on_click(run(|store, cx| commands::remove(store, true, cx))))
        .item(entries::paste(can_paste).on_click(run(|store, cx| commands::paste(store, false, cx))))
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
            entries::duplicate(now.selection.selected.is_some())
                .on_click(run(|store, cx| commands::duplicate(store, false, cx))),
        )
        .item(entries::group(grouping.ungroup, grouping.enabled).on_click(run(commands::toggle_group)));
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
    .item({
        // A cue of the main list, not one inside a group (the runner refuses a running one with a notice).
        let id = single.as_ref().map(|cue| cue.id).filter(|id| show.position(*id).is_some());
        let store = store.clone();
        MenuItem::new(t!("cuemenu.load_at")).icon(Icon::ClockCountdown).disabled(id.is_none()).on_click(
            move |_: &mut Window, cx: &mut App| {
                if let Some(id) = id {
                    store.update(cx, |store, cx| store.open_dialog(DialogKind::LoadAt(id), cx));
                }
            },
        )
    })
    .item({
        // For OSC (`/cue_id/{id}/…`): it stays when the cue is renumbered.
        let id = single.as_ref().map(|cue| cue.id);
        MenuItem::new(t!("cuemenu.copy_id")).icon(Icon::Copy).disabled(id.is_none()).on_click(
            move |_: &mut Window, cx: &mut App| {
                if let Some(id) = id {
                    cx.write_to_clipboard(ClipboardItem::new_string(id.0.to_string()));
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
    .item(entries::delete(has_selection).on_click(run(|store, cx| commands::remove(store, false, cx))))
}

/// The entries for the type of the one selected cue, then a separator: edit a soundboard button's own group, add items
/// to a playlist, a sound cue's waveform and file. Other types have none (a group of the list opens by its caret).
pub fn type_actions(menu: Menu, store: &Entity<Store>, cue: Cue, cx: &App) -> Menu {
    let id = cue.id;
    let store = store.clone();
    match &cue.kind {
        // A group of the list opens and closes there, by its caret; a soundboard button's own group is edited in its
        // dialog.
        CueKind::Group(_) if store.read(cx).show.as_ref().is_some_and(|show| show.top_of(id).is_some()) => {
            menu
        }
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
fn add_submenu(store: &Entity<Store>, side: Side, cx: &App) -> SubMenu {
    let place = move |store: &Store| match side {
        Side::Above => commands::place_before_selection(store),
        Side::Below => commands::place_after_selection(store),
    };
    let here = place(store.read(cx));
    // A group where groups would nest too deep is disabled.
    let fits = |add| here.is_none_or(|here| commands::fits(store.read(cx), add, here));
    let store = store.clone();
    entries::add_entries(SubMenu::default(), add_groups(), fits, move |adds, window, cx| {
        let Some(place) = place(store.read(cx)) else {
            return;
        };
        match adds {
            Adds::Cue(add) => store.update(cx, |store, cx| commands::add_at(store, add, place, cx)),
            Adds::Files(files) => commands::add_files_at(&store, files, place, window, cx),
            Adds::Library => store.update(cx, |store, cx| commands::open_library_at(store, place, cx)),
        }
    })
}
