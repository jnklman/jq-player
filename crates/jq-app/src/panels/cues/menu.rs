//! The cue list's context menus. In edit mode, on a cue ([`cue_menu`]): the clipboard, duplicating and deleting as a row
//! of buttons, then the actions of its type, adding above or below, grouping and linking, arming and flagging, and what
//! is done with a cue elsewhere; beside the cues ([`list_menu`]): what concerns the list. Kept short: what the toolbar
//! has at hand (pasting over or linked, grouping a single cue) is left to it.
//! What changes the show goes through [`crate::commands`], as the toolbar's buttons and the keys do. In show mode
//! ([`show_menu`]): the few entries that change nothing that plays, for one cue or, the flags, for the selected ones.

use gpui_kit::{App, ClipboardItem, Context, Entity, Window};
use jq_core::CueName;
use jq_show::{Cue, CueId, CueKind};

use super::entries::{self, ctrl};
use super::toolbar::{add_groups, duplicate_linked, link_selection, unlink};
use crate::assets::Icon;
use crate::commands;
use crate::cue::cue_name;
use crate::dialogs::DialogKind;
use crate::dialogs::waveform::can_open;
use crate::i18n::t;
use crate::store::Store;
use crate::theme::space;
use crate::widgets::{Menu, MenuItem, SubMenu};

/// Where an add submenu puts the new cue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Above,
    Below,
}

/// The menu for the selected cues as the store is now (built each time it opens). What only some cues can do is left
/// out for the others; grouping, linking and unlinking, which the toolbar always has, show where they have something
/// to do.
pub fn cue_menu(menu: Menu, store: &Entity<Store>, cx: &App) -> Menu {
    let now = store.read(cx);
    let Some(show) = now.show.as_ref() else {
        return menu;
    };
    let selected = now.selected();
    let source = now.selection.selected.and_then(|id| show.cue(id));
    // The cue the entries for one cue are for: one selected cue.
    let single = source.filter(|_| selected.len() == 1);
    let has_selection = !selected.is_empty();
    // "Above" needs a cue of the list (or an open group) to go above.
    let in_list = now.selection.selected.is_some_and(|id| show.top_of(id).is_some());
    let grouping = commands::grouping(now);
    let groups = grouping.enabled && (grouping.ungroup || selected.len() > 1);

    let mut menu = menu
        .accessibility_label(t!("cuelist.title"))
        .min_width(space(72.0))
        .buttons(vec![
            entries::copy(has_selection).on_click(run(store, commands::copy)),
            entries::cut(has_selection).on_click(run(store, |store, cx| commands::remove(store, true, cx))),
            paste(store, cx),
            entries::duplicate(now.selection.selected.is_some(), ctrl("D"))
                .on_click(run(store, |store, cx| commands::duplicate(store, false, cx))),
            entries::delete(has_selection)
                .on_click(run(store, |store, cx| commands::remove(store, false, cx))),
        ])
        .separator();
    if let Some(cue) = single
        && let Some(action) = type_action(store, cue, cx)
    {
        menu = menu.item(action);
        // A placeholder's file is its type's action.
        if matches!(cue.kind, CueKind::Sound(_)) && !cue.is_placeholder() {
            menu = menu.item(sound_file(store, cue));
        }
        menu = menu.separator();
    }
    menu = menu
        .submenu_of(entries::add_above(in_list), add_submenu(store, Side::Above, cx))
        .submenu_of(entries::add_below(), add_submenu(store, Side::Below, cx))
        .separator();
    if groups {
        menu = menu.item(entries::group(grouping.ungroup, true).on_click(run(store, commands::toggle_group)));
    }
    if commands::link_source(now).is_some() {
        menu = menu.item(link_selection(store, cx).icon(Icon::LinkSimple));
    }
    if commands::any_linked(now) {
        menu = menu.item(unlink(store, cx).icon(Icon::LinkSimpleBreak));
    }
    if commands::can_link(now) {
        menu = menu.item(duplicate_linked(store, cx).icon(Icon::Link));
    }
    menu = menu
        .item(entries::arm(commands::armed(now), now).on_click(run(store, commands::toggle_armed)))
        .item(entries::flag(commands::flagged(now), now).on_click(run(store, commands::toggle_flag)));
    let to_board = crate::board::can_add_selected(now);
    if single.is_some() || to_board {
        menu = menu.separator();
    }
    // Only a cue of the main list can be loaded at a time.
    if let Some(cue) = single.filter(|cue| show.position(cue.id).is_some()) {
        menu = menu.item(load_at(store, Some(cue.id), cx));
    }
    if to_board {
        menu = menu.item(
            MenuItem::new(t!("cuemenu.to_board"))
                .icon(Icon::SquaresFour)
                .on_click(run(store, crate::board::add_selected)),
        );
    }
    if let Some(cue) = single {
        let id = cue.id;
        if crate::preset_draft::can_save_as_preset(Some(cue)) {
            let store = store.clone();
            menu = menu.item(MenuItem::new(t!("cuemenu.save_preset")).icon(Icon::Books).on_click(
                move |_, cx| {
                    store.update(cx, |store, cx| commands::save_preset_from(store, id, cx));
                },
            ));
        }
        menu = menu.item(copy_id(Some(id)));
    }
    menu
}

/// The menu of the list itself, beside its cues (the empty room below them, the header): adding and pasting where the
/// toolbar does, and what concerns every cue.
pub fn list_menu(menu: Menu, store: &Entity<Store>, cx: &App) -> Menu {
    let has_cues = store.read(cx).show.as_ref().is_some_and(|show| !show.cues().is_empty());
    menu.accessibility_label(t!("cuelist.title"))
        .submenu_of(MenuItem::new(t!("cuemenu.add")).icon(Icon::Plus), add_submenu(store, Side::Below, cx))
        .item(paste(store, cx))
        .separator()
        .item(
            MenuItem::new(t!("cuemenu.select_all"))
                .icon(Icon::Checks)
                .keys(ctrl("A"))
                .disabled(!has_cues)
                .on_click(run(store, commands::select_every_cue)),
        )
        .item(
            MenuItem::new(t!("cuemenu.renumber"))
                .icon(Icon::ListNumbers)
                .disabled(!has_cues)
                .on_click(run(store, commands::renumber)),
        )
}

/// A command without further choices.
fn run(
    store: &Entity<Store>,
    command: fn(&mut Store, &mut Context<Store>),
) -> impl Fn(&mut Window, &mut App) + 'static {
    let store = store.clone();
    move |_, cx| store.update(cx, command)
}

fn paste(store: &Entity<Store>, cx: &App) -> MenuItem {
    let can_paste = store.read(cx).show.as_ref().is_some_and(|show| show.view.can_paste);
    entries::paste(can_paste).on_click(run(store, |store, cx| commands::paste(store, false, cx)))
}

/// The menu in show mode, for the cue `pointed` at, or else (the Menu key) the selected one, named at its top: the
/// waveform of a sound cue (its dialog only plays then), loading at a time, the cue's id, and its flag with the note.
/// With several cues selected and none pointed at beside them it is for them all: their number at its top, and their
/// flags.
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

/// The main action of the cue's type: edit a soundboard button's own group, add items to a playlist, a sound cue's
/// waveform (a placeholder's file), what a cue acts on or goes to. Other types have none.
fn type_action(store: &Entity<Store>, cue: &Cue, cx: &App) -> Option<MenuItem> {
    let id = cue.id;
    match &cue.kind {
        // A group of the list opens and closes there, by its caret; a soundboard button's own group is edited in its
        // dialog.
        CueKind::Group(_) if store.read(cx).show.as_ref().is_some_and(|show| show.top_of(id).is_some()) => {
            None
        }
        CueKind::Group(_) => {
            let store = store.clone();
            Some(MenuItem::new(t!("cuemenu.edit_group")).icon(Icon::PencilSimple).on_click(move |_, cx| {
                store.update(cx, |store, cx| store.open_dialog(DialogKind::Group(id), cx))
            }))
        }
        CueKind::Playlist(_) => {
            let store = store.clone();
            Some(
                MenuItem::new(t!("cuemenu.add_item"))
                    .icon(Icon::Plus)
                    .on_click(move |window, cx| commands::add_to_playlist(&store, id, None, window, cx)),
            )
        }
        CueKind::Sound(_) if cue.is_placeholder() => Some(sound_file(store, cue)),
        CueKind::Sound(_) => Some(waveform(t!("cuemenu.edit_waveform"), store, id, cx)),
        kind if kind.has_targets() => Some(jump_to_target(store, id, cx)),
        _ => None,
    }
}

/// Picks the file of the sound cue `cue`, or another one.
fn sound_file(store: &Entity<Store>, cue: &Cue) -> MenuItem {
    let label = if cue.is_placeholder() { t!("cuemenu.choose_file") } else { t!("cuemenu.replace_file") };
    let (store, cue) = (store.clone(), cue.clone());
    MenuItem::new(label)
        .icon(Icon::Swap)
        .on_click(move |window, cx| commands::replace_sound_file(&store, &cue, window, cx))
}

/// What the type of a soundboard button's own `cue` offers ([`type_action`], and replacing a sound's file), under a
/// separator.
pub fn type_actions(menu: Menu, store: &Entity<Store>, cue: &Cue, cx: &App) -> Menu {
    let Some(action) = type_action(store, cue, cx) else {
        return menu;
    };
    let menu = menu.separator().item(action);
    if matches!(cue.kind, CueKind::Sound(_)) && !cue.is_placeholder() {
        menu.item(sound_file(store, cue))
    } else {
        menu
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
