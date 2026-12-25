//! What every list of cues offers the same way (the cue list, the soundboard, the group dialog): the add menu's entries
//! under their headings, the add buttons, and the menu entries that edit the picked cues. Each caller says when one is
//! disabled and what it does; the label, icon and keys are the same everywhere.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{Anchor, App, ClickEvent, Context, ElementId, Entity, Window, div, px, rgb};
use jq_core::keys::ControlAction;
use jq_show::CueId;

use super::toolbar::{AddEntry, Adds};
use crate::assets::Icon;
use crate::commands::{self, Add};
use crate::i18n::t;
use crate::keys::shortcut;
use crate::store::Store;
use crate::theme::color;
use crate::widgets::{
    Layered, Menu, MenuEntries, MenuExt, MenuItem, Tip, TipExt, button_group, grouped, icon, outline,
};

/// "Ctrl + `key`", as a menu item shows its keys.
pub fn ctrl(key: &str) -> String {
    format!("{} + {key}", t!("key.ctrl"))
}

/// "Ctrl + Shift + `key`".
pub fn ctrl_shift(key: &str) -> String {
    format!("{} + {} + {key}", t!("key.ctrl"), t!("key.shift"))
}

/// A command without further choices, as an entry's click.
pub fn run(
    store: &Entity<Store>,
    command: impl Fn(&mut Store, &mut Context<Store>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let store = store.clone();
    move |_, cx| store.update(cx, |store, cx| command(store, cx))
}

/// The add entries of `groups` under their headings, separated, each with its icon, in a menu or a submenu. A cue that
/// `fits` says would not fit there (a group nested too deep) is disabled; choosing one calls `pick`.
pub fn add_entries<M: MenuEntries>(
    mut menu: M,
    groups: Vec<(String, Vec<AddEntry>)>,
    fits: impl Fn(Add) -> bool,
    pick: impl Fn(Adds, &mut Window, &mut App) + 'static,
) -> M {
    let pick = Rc::new(pick);
    for (i, (heading, entries)) in groups.into_iter().enumerate() {
        if i > 0 {
            menu = menu.separator();
        }
        menu = menu.heading(heading.into());
        for (label, glyph, adds) in entries {
            let fits = match adds {
                Adds::Cue(add) => fits(add),
                _ => true,
            };
            let pick = pick.clone();
            menu = menu.item(
                MenuItem::new(label)
                    .icon(glyph)
                    .disabled(!fits)
                    .on_click(move |window, cx| pick(adds, window, cx)),
            );
        }
    }
    menu
}

/// The add buttons as one group: a sound cue, a volume cue, and "More" (the add menu `more`, opening on the `anchor`
/// side), each with the cue list's icon in `muted_foreground`. `ids` names the three buttons.
pub fn add_buttons(
    ids: [&'static str; 3],
    enabled: bool,
    sound: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    volume: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    anchor: Anchor,
    more: impl Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu + 'static,
) -> Layered {
    let muted =
        |glyph: Icon| div().flex().text_color(rgb(color::MUTED_FOREGROUND)).child(icon(glyph, px(15.6)));
    let labelled = |id: &'static str, glyph: Icon, label: String| {
        outline(id, enabled).labelled_with(muted(glyph), label)
    };
    let [sound_id, volume_id, more_id] = ids;
    let sound = grouped(labelled(sound_id, Icon::Waveform, t!("type.sound")), 0, 3)
        .with_tip(Tip::new(t!("toolbar.add_sound_tip")))
        .on_click(sound);
    let volume = grouped(labelled(volume_id, Icon::SpeakerHigh, t!("control.volume")), 1, 3)
        .with_tip(Tip::new(t!("toolbar.add_volume_tip")))
        .on_click(volume);
    let more = grouped(labelled(more_id, Icon::Plus, t!("toolbar.more")), 2, 3)
        .child(icon(Icon::CaretDown, px(15.6)))
        .menu(anchor, more);
    button_group(vec![sound.into_any_element(), volume.into_any_element(), more.into_any_element()])
}

/// A group's caret: shows its cues under it or hides them (`toggle`), a ghost button with the caret pointing right
/// (closed) or down (open). Its click is the caret's alone, never the row's.
pub fn group_caret(
    id: impl Into<ElementId>,
    open: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = if open { t!("cuemenu.close_group") } else { t!("cuemenu.open_group") };
    crate::widgets::ghost(id, true)
        .size(px(super::chains::CARET))
        .flex_none()
        .rounded(crate::theme::radius::SM)
        .accessibility_label(label.clone())
        .on_click(move |e, window, cx| {
            cx.stop_propagation();
            toggle(e, window, cx);
        })
        .child(div().flex().child(icon(if open { Icon::CaretDown } else { Icon::CaretRight }, px(12.0))))
        .with_tip(Tip::new(label))
}

/// "Add above", whose entries are `Menu::submenu_of`'s.
pub fn add_above(enabled: bool) -> MenuItem {
    MenuItem::new(t!("cuemenu.add_above")).icon(Icon::ArrowLineUp).disabled(!enabled)
}

/// "Add below", whose entries are `Menu::submenu_of`'s.
pub fn add_below() -> MenuItem {
    MenuItem::new(t!("cuemenu.add_below")).icon(Icon::ArrowLineDown)
}

pub fn copy(enabled: bool) -> MenuItem {
    MenuItem::new(t!("cuemenu.copy")).icon(Icon::Copy).keys(ctrl("C")).disabled(!enabled)
}

pub fn cut(enabled: bool) -> MenuItem {
    MenuItem::new(t!("cuemenu.cut")).icon(Icon::Scissors).keys(ctrl("X")).disabled(!enabled)
}

pub fn paste(enabled: bool) -> MenuItem {
    MenuItem::new(t!("cuemenu.paste")).icon(Icon::Clipboard).keys(ctrl("V")).disabled(!enabled)
}

/// "Paste" where the selection is: after the selected cues, on the soundboard's cell.
pub fn paste_here(store: &Entity<Store>, cx: &App) -> MenuItem {
    paste(store.read(cx).can_paste()).on_click(run(store, |store, cx| commands::paste(store, false, cx)))
}

/// Saves the cue `id` as a preset of a library.
pub fn save_preset(store: &Entity<Store>, id: CueId) -> MenuItem {
    MenuItem::new(t!("cuemenu.save_preset"))
        .icon(Icon::Books)
        .on_click(run(store, move |store, cx| commands::save_preset_from(store, id, cx)))
}

/// "Duplicate"; `keys`: its shortcut where the list has one.
pub fn duplicate(enabled: bool, keys: String) -> MenuItem {
    MenuItem::new(t!("group.duplicate")).icon(Icon::RowsPlusBottom).keys(keys).disabled(!enabled)
}

/// "Duplicate linked": the copy shares the settings of its original.
pub fn duplicate_linked(enabled: bool) -> MenuItem {
    MenuItem::new(t!("cuemenu.duplicate_linked")).keys(ctrl_shift("D")).disabled(!enabled)
}

/// "Disarm", or "Arm" when one of the cues it is for is disarmed; disabled without such a cue (`now`:
/// [`crate::commands::armed`]).
pub fn arm(now: Option<bool>, store: &Store) -> MenuItem {
    let label = if now == Some(false) { t!("cuemenu.arm") } else { t!("cuemenu.disarm") };
    MenuItem::new(label)
        .icon(if now == Some(false) { Icon::Power } else { Icon::Prohibit })
        .keys(shortcut(store, ControlAction::ToggleArmed))
        .disabled(now.is_none())
}

/// "Flag", or "Remove flag" when all the cues it is for have one; disabled without a cue (`now`:
/// [`crate::commands::flagged`]).
pub fn flag(now: Option<bool>, store: &Store) -> MenuItem {
    let label = if now == Some(true) { t!("cuemenu.unflag") } else { t!("cuemenu.flag") };
    MenuItem::new(label)
        .icon(if now == Some(true) { Icon::Flag } else { Icon::FlagFill })
        .keys(shortcut(store, ControlAction::ToggleFlag))
        .disabled(now.is_none())
}

/// Selects what the cue acts on or goes to.
pub fn jump_to_target(enabled: bool, store: &Store) -> MenuItem {
    MenuItem::new(t!("action.jump_to_target"))
        .icon(Icon::Crosshair)
        .keys(shortcut(store, ControlAction::JumpToTarget))
        .disabled(!enabled)
}

/// "Group", or "Ungroup" when the picked cues are one group (`ungroup`).
pub fn group(ungroup: bool, enabled: bool) -> MenuItem {
    MenuItem::new(if ungroup { t!("cuemenu.ungroup") } else { t!("cuemenu.group") })
        .icon(if ungroup { Icon::SelectionSlash } else { Icon::SelectionPlus })
        .disabled(!enabled)
}

pub fn delete(enabled: bool) -> MenuItem {
    MenuItem::new(t!("common.delete"))
        .icon(Icon::Trash)
        .keys(t!("key.delete"))
        .destructive()
        .disabled(!enabled)
}
