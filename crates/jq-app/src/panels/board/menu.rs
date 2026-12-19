//! The soundboard's context menu in edit mode, for what is selected: what an empty cell can hold, a button's actions, a
//! page's. The add entries also open from the panel's add button.

use gpui_kit::{App, Context, Entity, Window};
use jq_show::{ButtonContent, Cue, PageId};

use crate::assets::Icon;
use crate::board::{self, BoardCell, Pick};
use crate::commands::{self, Place};
use crate::i18n::t;
use crate::panels::cues::entries;
use crate::panels::cues::entries::ctrl;
use crate::panels::cues::menu::type_actions;
use crate::panels::cues::toolbar::{Adds, add_groups_at};
use crate::store::Store;
use crate::widgets::{Menu, MenuItem, SubMenu};

/// The menu as the store is now (built each time it opens).
pub fn board_menu(menu: Menu, store: &Entity<Store>, cx: &App) -> Menu {
    let menu = menu.accessibility_label(t!("board.title"));
    let now = store.read(cx);
    match now.board {
        Some(Pick::Button(_)) => button_menu(menu, store, cx),
        Some(Pick::Page(page)) => page_menu(menu, store, page, cx),
        Some(Pick::Cell(..)) => cell_menu(menu, store, cx),
        None => match now.open_page().map(|page| page.id) {
            Some(page) => page_menu(menu, store, page, cx),
            None => menu.item(add_page_item(store)),
        },
    }
}

/// A command without further choices.
fn run(
    store: &Entity<Store>,
    command: impl Fn(&mut Store, &mut Context<Store>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let store = store.clone();
    move |_, cx| store.update(cx, |store, cx| command(store, cx))
}

fn paste_item(store: &Entity<Store>, cx: &App) -> MenuItem {
    let can_paste = store.read(cx).show.as_ref().is_some_and(|show| show.view.can_paste);
    entries::paste(can_paste).on_click(run(store, |store, cx| commands::paste(store, false, cx)))
}

fn cell_menu(menu: Menu, store: &Entity<Store>, cx: &App) -> Menu {
    let Some(at) = store.read(cx).picked_cell() else {
        return menu;
    };
    add_entries(menu.item(paste_item(store, cx)).separator(), store, at, cx)
}

/// What a button at `at` can hold, under the add menu's headings.
pub fn add_entries(menu: Menu, store: &Entity<Store>, at: BoardCell, cx: &App) -> Menu {
    let place = Place::on_board(at);
    let choices =
        store.read(cx).show.as_ref().map(|show| board::action_choices(show, at.page)).unwrap_or_default();
    let fits = |add| commands::fits(store.read(cx), add, place);
    let menu = {
        let store = store.clone();
        entries::add_entries(menu, add_groups_at(place), fits, move |adds, window, cx| match adds {
            Adds::Cue(add) => store.update(cx, |store, cx| commands::add_at(store, add, place, cx)),
            Adds::Files(files) => commands::add_files_at(&store, files, place, window, cx),
            Adds::Library => store.update(cx, |store, cx| commands::open_library_at(store, place, cx)),
        })
    };
    let mut actions = SubMenu::default();
    let mut group = None;
    for choice in choices {
        if group.as_ref() != Some(&choice.heading) {
            if group.is_some() {
                actions = actions.separator();
            }
            actions = actions.heading(choice.heading.clone());
            group = Some(choice.heading);
        }
        let action = choice.action;
        let add = run(store, move |store, cx| board::add_action(store, at, action, cx));
        actions = actions.item(MenuItem::new(choice.name).on_click(add));
    }
    menu.separator().submenu_of(MenuItem::new(t!("board.action")).icon(Icon::CursorClick), actions)
}

fn button_menu(menu: Menu, store: &Entity<Store>, cx: &App) -> Menu {
    let now = store.read(cx);
    let (Some(show), Some((page, button))) = (now.show.as_ref(), now.picked_button()) else {
        return menu;
    };
    let (id, on) = (button.id, page.id);
    let mut menu = menu;
    match &button.content {
        ButtonContent::Cue(cue) => menu = type_actions(menu, store, Cue::clone(cue), cx),
        ButtonContent::Link(link) => {
            let cue = link.cue;
            menu = menu
                .item(
                    MenuItem::new(t!("board.show_in_list"))
                        .icon(Icon::ListNumbers)
                        .disabled(show.cue(cue).is_none())
                        .on_click(run(store, move |store, cx| store.show_cue(cue, cx))),
                )
                .separator();
        }
        ButtonContent::Action(_) => {}
    }
    let mut pages = SubMenu::default();
    for (i, page) in show.pages().iter().enumerate().filter(|(_, page)| page.id != on) {
        let to = page.id;
        let full = page.free_from(jq_show::Cell::new(0, 0)).is_empty();
        pages = pages.item(
            MenuItem::new(super::page_name(page, i))
                .disabled(full)
                .on_click(run(store, move |store, cx| board::move_to_page(store, id, to, cx))),
        );
    }
    let can_save = crate::preset_draft::can_save_as_preset(button.own_cue());
    let own = button.own_cue().map(|cue| cue.id);
    menu.item(entries::copy(button.cue_id().is_some()).on_click(run(store, commands::copy)))
        .item(
            entries::cut(board::can_cut(now))
                .on_click(run(store, |store, cx| commands::remove(store, true, cx))),
        )
        .item(paste_item(store, cx))
        .item(entries::duplicate(true, ctrl("D")).on_click(run(store, board::duplicate)))
        .submenu_of(
            MenuItem::new(t!("board.move_to_page")).icon(Icon::SquaresFour).disabled(show.pages().len() < 2),
            pages,
        )
        .item(entries::arm(commands::armed(now), now).on_click(run(store, commands::toggle_armed)))
        .item(entries::flag(commands::flagged(now), now).on_click(run(store, commands::toggle_flag)))
        .item(MenuItem::new(t!("cuemenu.save_preset")).icon(Icon::Books).disabled(!can_save).on_click(run(
            store,
            move |store, cx| {
                if let Some(id) = own {
                    commands::save_preset_from(store, id, cx);
                }
            },
        )))
        .separator()
        .item(entries::delete(true).on_click(run(store, |store, cx| commands::remove(store, false, cx))))
}

fn add_page_item(store: &Entity<Store>) -> MenuItem {
    MenuItem::new(t!("board.add_page")).icon(Icon::Plus).on_click(run(store, board::add_page))
}

fn page_menu(menu: Menu, store: &Entity<Store>, page: PageId, cx: &App) -> Menu {
    let pages = store.read(cx).show.as_ref().map_or(&[][..], |show| show.pages());
    let at = pages.iter().position(|each| each.id == page);
    let last = pages.len().saturating_sub(1);
    menu.item(add_page_item(store))
        .item(
            MenuItem::new(t!("board.duplicate_page"))
                .icon(Icon::Copy)
                .on_click(run(store, move |store, cx| board::duplicate_page(store, page, cx))),
        )
        .separator()
        .item(
            MenuItem::new(t!("board.page_left"))
                .icon(Icon::ArrowLineLeft)
                .disabled(at.is_none_or(|at| at == 0))
                .on_click(run(store, move |store, cx| board::move_page(store, page, -1, cx))),
        )
        .item(
            MenuItem::new(t!("board.page_right"))
                .icon(Icon::ArrowLineRight)
                .disabled(at.is_none_or(|at| at == last))
                .on_click(run(store, move |store, cx| board::move_page(store, page, 1, cx))),
        )
        .separator()
        .item(
            MenuItem::new(t!("board.delete_page"))
                .icon(Icon::Trash)
                .destructive()
                .on_click(run(store, move |store, cx| board::delete_page(store, page, cx))),
        )
}
