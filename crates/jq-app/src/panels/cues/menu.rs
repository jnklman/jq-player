//! The cue list's context menus. In edit mode ([`cue_menu`]): the actions of the type of the one selected
//! cue, adding above or below the selection, the clipboard, grouping, links, arming and flagging, loading at a time,
//! the cue's id, select all, renumber and delete. What changes the show goes through [`crate::commands`], as the
//! toolbar's buttons and the keys do. In show mode ([`show_menu`]): the few entries that change nothing that plays,
//! for one cue or, the flags, for the selected ones.

use gpui_kit::{App, ClipboardItem, Context, Entity, Window};
use jq_core::CueName;
use jq_show::{Cue, CueId, CueKind};

use super::entries::{self, ctrl};
use super::toolbar::{add_groups, link_entries};
use crate::assets::Icon;
use crate::commands;
use crate::dialogs::DialogKind;
use crate::dialogs::waveform::can_open;
use crate::i18n::t;
use crate::problems::cue_name;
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
            entries::duplicate(now.selection.selected.is_some(), ctrl("D"))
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
    .separator()
    .item(entries::arm(commands::armed(now), now).on_click(run(commands::toggle_armed)))
    .item(entries::flag(commands::flagged(now), now).on_click(run(commands::toggle_flag)))
    .separator()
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
    .item(load_at(store, single.as_ref().map(|cue| cue.id), cx))
    .item(copy_id(single.as_ref().map(|cue| cue.id)))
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

/// The menu in show mode, for the cue `pointed` at, or else the selected one, named at its top: the waveform of a sound
/// cue (its dialog only plays then), loading at a time, the cue's id, and its flag with the note. With several cues
/// selected and none pointed at beside them it is for them all: their number at its top, and their flags.
pub fn show_menu(menu: Menu, store: &Entity<Store>, pointed: Option<CueId>, cx: &App) -> Menu {
    let now = store.read(cx);
    let Some(show) = now.show.as_ref() else {
        return menu;
    };
    let selected = now.selected();
    let several = selected.len() > 1 && pointed.is_none_or(|id| selected.contains(&id));
    let cue = pointed.or(now.selection.selected).filter(|_| !several).and_then(|id| show.cue(id));
    let id = cue.map(|cue| cue.id);
    let flagged = if several { now.selected_outer() } else { id.into_iter().collect() };
    let mut menu = menu.accessibility_label(t!("cuelist.title"));
    if several {
        menu = menu.label(t!("status.cues", count = selected.len()));
    }
    if let Some(cue) = cue {
        menu = menu.label(cue_name(&CueName::of(cue)));
        if matches!(cue.kind, CueKind::Sound(_)) {
            menu = menu.item(waveform(t!("cuemenu.show_waveform"), store, cue.id, cx));
        }
        if cue.kind.has_targets() {
            menu = menu.item(jump_to_target(store, cue.id, cx));
        }
    }
    menu.item(load_at(store, id, cx))
        .item(copy_id(id))
        .separator()
        .item(toggle_flag(store, flagged.clone(), cx))
        .item(MenuItem::new(t!("cuemenu.flag_note")).inset().disabled(flagged.is_empty()).on_click({
            let store = store.clone();
            move |_, cx| store.update(cx, |store, cx| commands::note_flags(store, &flagged, cx))
        }))
}

/// Flags the cues `ids`, or takes their flags off if all have one.
fn toggle_flag(store: &Entity<Store>, ids: Vec<CueId>, cx: &App) -> MenuItem {
    let now = store.read(cx);
    let flagged = commands::all_flagged_of(now, &ids);
    let store = store.clone();
    entries::flag(flagged, now)
        .on_click(move |_, cx| store.update(cx, |store, cx| commands::toggle_flag_of(store, &ids, cx)))
}

/// Opens the waveform of the sound cue `id`.
fn waveform(label: String, store: &Entity<Store>, id: CueId, cx: &App) -> MenuItem {
    let can = can_open(store.read(cx), id);
    let store = store.clone();
    MenuItem::new(label)
        .icon(Icon::Waveform)
        .disabled(!can)
        .on_click(move |_, cx| store.update(cx, |store, cx| store.open_dialog(DialogKind::Waveform(id), cx)))
}

/// Selects what the cue `id` acts on or goes to.
fn jump_to_target(store: &Entity<Store>, id: CueId, cx: &App) -> MenuItem {
    let now = store.read(cx);
    let can = now.show.as_ref().is_some_and(|show| !commands::targets_of(show, id).is_empty());
    let store = store.clone();
    entries::jump_to_target(can, now)
        .on_click(move |_, cx| store.update(cx, |store, cx| commands::jump_to_target(store, id, cx)))
}

/// Asks for a time to load `cue` at: a cue of the main list, not one inside a group (the runner refuses a running one
/// with a notice).
fn load_at(store: &Entity<Store>, cue: Option<CueId>, cx: &App) -> MenuItem {
    let show = store.read(cx).show.as_ref();
    let id = cue.filter(|id| show.is_some_and(|show| show.position(*id).is_some()));
    let store = store.clone();
    MenuItem::new(t!("cuemenu.load_at")).icon(Icon::ClockCountdown).disabled(id.is_none()).on_click(
        move |_, cx| {
            if let Some(id) = id {
                store.update(cx, |store, cx| store.open_dialog(DialogKind::LoadAt(id), cx));
            }
        },
    )
}

/// Copies the id of `cue` for OSC (`/cue_id/{id}/…`): it stays when the cue is renumbered.
fn copy_id(cue: Option<CueId>) -> MenuItem {
    MenuItem::new(t!("cuemenu.copy_id")).icon(Icon::Copy).disabled(cue.is_none()).on_click(move |_, cx| {
        if let Some(id) = cue {
            cx.write_to_clipboard(ClipboardItem::new_string(id.0.to_string()));
        }
    })
}

/// The entries for the type of the one selected cue, then a separator: edit a soundboard button's own group, add items
/// to a playlist, a sound cue's waveform and file, what a cue acts on or goes to. Other types have none (a group of the
/// list opens by its caret).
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
                    .on_click(move |window, cx| commands::add_to_playlist(&store, id, None, window, cx)),
            )
            .separator(),
        CueKind::Sound(_) => {
            let label =
                if cue.is_placeholder() { t!("cuemenu.choose_file") } else { t!("cuemenu.replace_file") };
            let waveform = waveform(t!("cuemenu.edit_waveform"), &store, id, cx);
            menu.item(waveform)
                .item(
                    MenuItem::new(label)
                        .icon(Icon::Swap)
                        .on_click(move |window, cx| commands::replace_sound_file(&store, &cue, window, cx)),
                )
                .separator()
        }
        kind if kind.has_targets() => menu.item(jump_to_target(&store, id, cx)).separator(),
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
        if let Some(place) = place(store.read(cx)) {
            adds.add_at(&store, place, window, cx);
        }
    })
}
