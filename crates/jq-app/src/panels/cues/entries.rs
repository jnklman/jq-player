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
use crate::theme::{color, space};
use crate::widgets::{
    Layered, Menu, MenuEntries, MenuExt, MenuItem, Tip, TipExt, button_group, grouped, icon, outline,
    outline_icon,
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
/// side), each with the cue list's icon in `muted_foreground`. `ids` names the three buttons; `brief` leaves out their
/// names, which their tooltips then say.
pub fn add_buttons(
    ids: [&'static str; 3],
    enabled: bool,
    brief: bool,
    sound: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    volume: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    anchor: Anchor,
    more: impl Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu + 'static,
) -> Layered {
    let muted =
        |glyph: Icon| div().flex().text_color(rgb(color::MUTED_FOREGROUND)).child(icon(glyph, px(15.6)));
    let labelled = |id: &'static str, glyph: Icon, label: String| {
        if brief {
            outline(id, enabled)
                .min_h(space(8.0))
                .px(space(2.0))
                .accessibility_label(label)
                .child(muted(glyph))
        } else {
            outline(id, enabled).labelled_with(muted(glyph), label)
        }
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
        .when(brief, |this| this.with_tip(Tip::new(t!("toolbar.more"))))
        .menu(anchor, more);
    button_group(vec![sound.into_any_element(), volume.into_any_element(), more.into_any_element()])
}

/// A command of the store without further choices.
pub type Command = fn(&mut Store, &mut Context<Store>);

/// The clipboard buttons of a toolbar ([`clipboard_buttons`]): what each does, and whether it has something to do.
pub struct Clipboard {
    /// The ids of copy, cut, paste, more, duplicate and delete.
    pub ids: [&'static str; 6],
    pub copy: (bool, Command),
    pub cut: (bool, Command),
    pub paste: Command,
    pub paste_linked: Command,
    /// Whether what is selected can be replaced with the clipboard, read when the menu opens.
    pub can_replace: fn(&Store) -> bool,
    pub replace: Command,
    pub swap: Command,
    pub duplicate: (bool, Command),
    pub delete: (bool, Command),
}

/// Copy, cut, paste with a menu of more ways to paste, duplicate and delete as one group.
pub fn clipboard_buttons(store: &Entity<Store>, buttons: Clipboard, cx: &App) -> Layered {
    let can_paste = store.read(cx).can_paste();
    let [copy, cut, paste, more, duplicate, delete] = buttons.ids;
    let button =
        |at: usize, id: &'static str, glyph: Icon, label: String, keys: String, (enabled, command)| {
            let store = store.clone();
            let command: Command = command;
            grouped(outline_icon(id, glyph, enabled), at, 6)
                .accessibility_label(label.clone())
                .with_tip(Tip::new(label).keys(keys))
                .on_click(move |_, _, cx| store.update(cx, command))
                .into_any_element()
        };
    let ways = {
        let store = store.clone();
        let Clipboard { paste_linked, can_replace, replace, swap, .. } = buttons;
        grouped(outline_icon(more, Icon::CaretDown, can_paste), 3, 6)
            .accessibility_label(t!("toolbar.more_paste"))
            .with_tip(Tip::new(t!("toolbar.more_paste")))
            .menu(Anchor::TopLeft, move |menu, _, cx| {
                let over = |label: String, command: Command| {
                    MenuItem::new(label).disabled(!can_replace(store.read(cx))).on_click(run(&store, command))
                };
                menu.accessibility_label(t!("toolbar.more_paste"))
                    .item(
                        MenuItem::new(t!("cuemenu.paste_linked"))
                            .keys(ctrl_shift("V"))
                            .on_click(run(&store, paste_linked)),
                    )
                    .item(over(t!("cuemenu.paste_replace"), replace))
                    .item(over(t!("cuemenu.paste_swap"), swap))
            })
    };
    button_group(vec![
        button(0, copy, Icon::Copy, t!("cuemenu.copy"), ctrl("C"), buttons.copy),
        button(1, cut, Icon::Scissors, t!("cuemenu.cut"), ctrl("X"), buttons.cut),
        button(2, paste, Icon::Clipboard, t!("cuemenu.paste"), ctrl("V"), (can_paste, buttons.paste)),
        ways.into_any_element(),
        button(4, duplicate, Icon::RowsPlusBottom, t!("group.duplicate"), ctrl("D"), buttons.duplicate),
        button(5, delete, Icon::Trash, t!("common.delete"), t!("key.delete"), buttons.delete),
    ])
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

/// "Paste" by `command`: into the list, or onto the soundboard.
pub fn paste_by(store: &Entity<Store>, command: Command, cx: &App) -> MenuItem {
    paste(store.read(cx).can_paste()).on_click(run(store, command))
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
