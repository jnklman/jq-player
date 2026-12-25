//! The group dialog's menus: the context menu of the picked cues (a right click on the list) and the add menu above
//! the list. Both add with the cue list's add menu ([`add_groups_at`]) at a place in the group; a group is disabled where
//! groups would nest too deep ([`commands::fits`]).

use gpui_kit::{App, WeakEntity, Window};

use super::GroupDialog;
use crate::commands::{self, Adding, Place};
use crate::i18n::t;
use crate::panels::cues::entries;
use crate::panels::cues::toolbar::{Adds, add_groups_at};
use crate::widgets::{Menu, MenuEntries, SubMenu};

/// What can be added at `place`, with the cue list's icons, each going there and becoming picked.
fn add_entries<M: MenuEntries>(menu: M, dialog: &WeakEntity<GroupDialog>, place: Place, cx: &App) -> M {
    let Some(store) = dialog.upgrade().map(|dialog| dialog.read(cx).store.clone()) else {
        return menu;
    };
    let fits = |add| commands::fits(store.read(cx), add, place);
    let dialog = dialog.clone();
    entries::add_entries(menu, add_groups_at(place), fits, move |adds, window, cx| {
        let _ = dialog.update(cx, |dialog, cx| match adds {
            Adds::Cue(add) => dialog.add_at(Adding::Cue(add), place, window, cx),
            Adds::Files(files) => dialog.add_at(Adding::Files(files), place, window, cx),
            Adds::Library => dialog.add_from_library(Some(place), cx),
        });
    })
}

/// The add menu above the list: after the picked cue, in its list (else at the end of the group).
pub(super) fn add_menu(menu: Menu, dialog: &WeakEntity<GroupDialog>, cx: &App) -> Menu {
    let menu = menu.accessibility_label(t!("toolbar.more"));
    let Some(place) = dialog.upgrade().map(|dialog| dialog.read(cx).new_place(cx)) else {
        return menu;
    };
    add_entries(menu, dialog, place, cx)
}

/// The context menu of the picked cues: add above and below the selected one (at the end of the group with none),
/// copy, cut, paste, duplicate, group or ungroup, delete. Locked in show mode.
pub(super) fn context_menu(menu: Menu, dialog: &WeakEntity<GroupDialog>, cx: &App) -> Menu {
    let menu = menu.accessibility_label(t!("group.cues_label"));
    let Some(entity) = dialog.upgrade() else {
        return menu;
    };
    let this = entity.read(cx);
    let picked = this.picked(cx);
    let has_picked = !this.picked_outer(cx).is_empty();
    let can_paste = this.store.read(cx).can_paste();
    let grouping = this.grouping(cx);
    let end = Place::in_group(this.group, this.cues(cx).len());
    let (above, below) = match picked {
        Some(picked) => {
            (Place::in_group(picked.parent, picked.at), Place::in_group(picked.parent, picked.at + 1))
        }
        None => (end, end),
    };
    let run = |command: fn(&mut GroupDialog, &mut Window, &mut gpui_kit::Context<GroupDialog>)| {
        let dialog = dialog.clone();
        move |window: &mut Window, cx: &mut App| {
            let _ = dialog.update(cx, |dialog, cx| command(dialog, window, cx));
        }
    };
    menu.submenu_of(entries::add_above(picked.is_some()), add_entries(SubMenu::default(), dialog, above, cx))
        .submenu_of(entries::add_below(), add_entries(SubMenu::default(), dialog, below, cx))
        .separator()
        .item(entries::copy(has_picked).on_click(run(|dialog, _, cx| dialog.copy(cx))))
        .item(entries::cut(has_picked).on_click(run(|dialog, _, cx| dialog.remove(true, cx))))
        .item(entries::paste(can_paste).on_click(run(|dialog, _, cx| dialog.paste(cx))))
        .item(
            entries::duplicate(picked.is_some(), String::new())
                .on_click(run(|dialog, window, cx| dialog.duplicate(window, cx))),
        )
        .item(
            entries::group(grouping == Some(true), grouping.is_some())
                .on_click(run(|dialog, _, cx| dialog.toggle_group(cx))),
        )
        .separator()
        .item(entries::delete(has_picked).on_click(run(|dialog, _, cx| dialog.remove(false, cx))))
}
