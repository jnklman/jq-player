//! The cue list's actions in its title row: in show mode the count of cues and scenes; in edit mode adding, the
//! clipboard, links, grouping and renumbering. Both end with the "Go to" field and the selection mode. Every button
//! goes through [`crate::commands`], so it does what its shortcut does. Sound and playlist cues are added from the
//! system's file picker ([`commands::add_files`]), cues from a cue library in the library dialog
//! ([`commands::open_library`]).

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, Context, Div, Entity, Focusable, IntoElement, Pixels, SharedString,
    Subscription, Window, canvas, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_core::SelectionMode;
use jq_core::keys::ControlAction;
use jq_show::{ControlKind, CueKind};

use crate::assets::Icon;
use crate::commands::{self, Add, Files, Place};
use crate::cue::cue_label;
use crate::i18n::t;
use crate::keys::bound_keys;
use crate::layout::Mode;
use crate::store::{Store, StoreEvent};
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    Layered, Menu, MenuExt, MenuItem, Tip, TipExt, field_focus_visible, grouped, icon, layered, outline,
    outline_content, outline_icon, pinned, show_placeholder,
};

/// The selection modes in the picker's order, with their names.
const MODES: [(SelectionMode, &str); 4] = [
    (SelectionMode::Separate, "selmode.separate"),
    (SelectionMode::PlayheadFollows, "selmode.playhead_follows"),
    (SelectionMode::SelectionFollows, "selmode.selection_follows"),
    (SelectionMode::Linked, "selmode.linked"),
];

fn mode_name(mode: SelectionMode) -> String {
    MODES
        .iter()
        .find(|(each, _)| *each == mode)
        .map_or_else(String::new, |(_, key)| crate::i18n::translate(key, &[]))
}

/// The control cues of the add menu, in its order.
const CONTROLS: [(ControlKind, &str, Icon); 9] = [
    (ControlKind::StartStop, "control.start_stop", Icon::Power),
    (ControlKind::Pause, "control.pause", Icon::Pause),
    (ControlKind::Volume, "control.volume", Icon::SpeakerHigh),
    (ControlKind::Pan, "control.pan", Icon::ArrowsLeftRight),
    (ControlKind::Rate, "control.rate", Icon::Gauge),
    (ControlKind::Position, "control.position", Icon::SkipForward),
    (ControlKind::ExitLoop, "control.exit_loop", Icon::SignOut),
    (ControlKind::Reset, "control.reset", Icon::ArrowCounterClockwise),
    (ControlKind::Stopwatch, "control.stopwatch", Icon::Timer),
];

/// What an entry of the add menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Adds {
    /// Adds the cue straight away.
    Cue(Add),
    /// Picks files first (sound, playlist).
    Files(Files),
    /// Opens the library dialog.
    Library,
}

/// An entry of the add menu: its name, icon and what it does.
pub(crate) type AddEntry = (String, Icon, Adds);

/// The add menu: heading, then its entries with icon.
pub(crate) fn add_groups() -> Vec<(String, Vec<AddEntry>)> {
    let entry = |key: &str, glyph: Icon, adds: Adds| (crate::i18n::translate(key, &[]), glyph, adds);
    vec![
        (
            t!("add.audio"),
            vec![
                entry("add.sound", Icon::Waveform, Adds::Files(Files::Sounds)),
                entry("add.placeholder", Icon::FileDashed, Adds::Cue(Add::Placeholder)),
                entry("add.playlist", Icon::Playlist, Adds::Files(Files::Playlist)),
            ],
        ),
        (
            t!("add.control"),
            CONTROLS
                .iter()
                .filter(|(kind, _, _)| *kind != ControlKind::Stopwatch)
                .map(|&(kind, key, glyph)| entry(key, glyph, Adds::Cue(Add::Control(kind))))
                .collect(),
        ),
        (
            t!("add.flow"),
            vec![
                entry("add.scene", Icon::FilmSlate, Adds::Cue(Add::Scene)),
                entry("add.wait", Icon::Hourglass, Adds::Cue(Add::Wait)),
                entry("add.group", Icon::Stack, Adds::Cue(Add::Group)),
                entry("add.goto", Icon::ArrowElbowDownRight, Adds::Cue(Add::GoTo)),
                entry("add.stopwatch", Icon::Timer, Adds::Cue(Add::Control(ControlKind::Stopwatch))),
            ],
        ),
        (
            t!("add.external"),
            vec![
                entry("add.osc", Icon::Broadcast, Adds::Cue(Add::Osc)),
                entry("add.midi", Icon::PianoKeysBold, Adds::Cue(Add::Midi)),
            ],
        ),
        // Opens the library dialog for the place.
        (t!("add.library_group"), vec![entry("add.library", Icon::Books, Adds::Library)]),
    ]
}

/// [`add_groups`] without what can't be added at `place`, and without the groups that leaves empty.
pub(crate) fn add_groups_at(place: Place) -> Vec<(String, Vec<AddEntry>)> {
    let mut groups = add_groups();
    for (_, entries) in &mut groups {
        entries.retain(|(_, _, adds)| !matches!(adds, Adds::Cue(add) if !commands::can_add(*add, place)));
    }
    groups.retain(|(_, entries)| !entries.is_empty());
    groups
}

/// The count in show mode: cues without the scene markers, "in N scenes" if there are any.
pub fn count_text(list: &[jq_show::Cue]) -> String {
    let scenes = list.iter().filter(|cue| matches!(cue.kind, CueKind::Scene(_))).count();
    let cues = t!("status.cues", count = list.len() - scenes);
    if scenes == 0 { cues } else { format!("{cues} {}", t!("toolbar.in_scenes", count = scenes)) }
}

pub struct Toolbar {
    store: Entity<Store>,
    goto: Entity<InputState>,
    /// The number typed names no cue: the field is marked and says so until it changes or loses the focus.
    missing: bool,
    /// Where the field was drawn, for its message.
    field: Rc<Cell<Bounds<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

impl Toolbar {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // No context menu: the input's own speaks only its catalogue's languages, and a cue number needs none.
        let goto = cx.new(|cx| InputState::new(window, cx).context_menu(false));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&goto, window, Self::on_input),
            cx.subscribe_in(&store, window, |this, _, event, window, cx| {
                if *event == StoreEvent::FocusGoto {
                    // Quietly (no tooltip), everything selected to type over.
                    this.goto.update(cx, |goto, cx| {
                        goto.focus(window, cx);
                        goto.select_all(window, cx);
                    });
                }
            }),
        ];
        Self { store, goto, missing: false, field: Rc::default(), _subscriptions: subscriptions }
    }

    fn on_input(
        &mut self,
        goto: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.missing = false;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                let number = goto.read(cx).value().to_string();
                // Nothing typed names no cue, but is no mistake either.
                if number.trim().is_empty() {
                    return;
                }
                let found = self.store.update(cx, |store, cx| store.goto_cue(&number, cx));
                self.missing = !found;
                if found {
                    // A found cue leaves the field; a missing one keeps it, selected, to correct.
                    window.blur(cx);
                } else {
                    goto.update(cx, |goto, cx| goto.select_all(window, cx));
                }
                cx.notify();
            }
            InputEvent::Blur => {
                self.missing = false;
                goto.update(cx, |goto, cx| goto.set_value("", window, cx));
                cx.notify();
            }
            InputEvent::Focus => {}
        }
    }

    /// The "Go to" field; `ring`: whether it shows its focus ring ([`field_focus_visible`]).
    fn goto_field(&self, ring: bool, cx: &App) -> AnyElement {
        let store = self.store.read(cx);
        let keys =
            store.show.as_ref().map(|show| bound_keys(&show.view.settings.keys, &[ControlAction::FocusGoto]));
        let number = self.goto.read(cx).value().trim().to_owned();
        let field = self.field.clone();
        let input = Input::new(&self.goto)
            .focus_bordered(ring)
            .aria_label(t!("goto.tip"))
            .h(space(8.0))
            .w(space(20.0))
            .rounded(radius::LG)
            .px(space(2.5))
            .bg(rgb(color::BACKGROUND))
            .text_size(text::SM.size)
            .when(self.missing, |this| this.border_color(rgb(color::DESTRUCTIVE)));
        let mut tip = Tip::new(t!("goto.tip"));
        if let Some(keys) = keys.filter(|keys| !keys.is_empty()) {
            tip = tip.keys(keys);
        }
        div()
            .id("goto")
            .relative()
            .child(input)
            .child(
                canvas(move |bounds, _, _| field.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .when(!self.missing, |this| this.with_tip(tip))
            .when(self.missing, |this| {
                this.child(pinned(self.field.get(), &Tip::new(t!("goto.missing", number = number))))
            })
            .into_any_element()
    }

    fn mode_picker(&self, cx: &App) -> AnyElement {
        let current = self.store.read(cx).selection_mode();
        let name = mode_name(current);
        let store = self.store.clone();
        outline_icon("selection-mode", Icon::CursorClick, true)
            .accessibility_label(name.clone())
            .with_tip(Tip::new(name))
            .menu(Anchor::TopRight, move |menu, _, cx| {
                let current = store.read(cx).selection_mode();
                MODES.iter().fold(menu.accessibility_label(mode_name(current)), |menu, &(mode, key)| {
                    let store = store.clone();
                    menu.item(
                        MenuItem::new(crate::i18n::translate(key, &[])).checked(mode == current).on_click(
                            move |_, cx| {
                                store.read(cx).send(|reply| Request::SetSelectionMode(mode, reply), cx)
                            },
                        ),
                    )
                })
            })
            .into_any_element()
    }

    /// The edit mode's buttons.
    fn edit_buttons(&self, cx: &App) -> Vec<AnyElement> {
        let store = self.store.read(cx);
        let Some(show) = store.show.as_ref() else {
            return Vec::new();
        };
        let has_selection = !store.selected().is_empty();
        let can_paste = show.view.can_paste;
        let has_selected = store.selection.selected.is_some();
        let grouping = commands::grouping(store);
        let ctrl = |key: &str| format!("{} + {key}", t!("key.ctrl"));
        let run = |command: fn(&mut Store, &mut Context<Store>)| {
            let store = self.store.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| store.update(cx, command)
        };
        let muted =
            |glyph: Icon| div().flex().text_color(rgb(color::MUTED_FOREGROUND)).child(icon(glyph, px(15.6)));
        let labelled = |id: &'static str, glyph: Icon, label: String, enabled: bool| {
            outline(id, enabled).child(outline_content().child(muted(glyph)).child(label))
        };
        let square = |id: &'static str, glyph: Icon, label: String, keys: Option<String>, enabled: bool| {
            let mut tip = Tip::new(label.clone());
            if let Some(keys) = keys {
                tip = tip.keys(keys);
            }
            outline_icon(id, glyph, enabled).accessibility_label(label).with_tip(tip)
        };

        // Adding.
        let sound = grouped(labelled("add-sound", Icon::Waveform, t!("type.sound"), true), 0, 3)
            .with_tip(Tip::new(t!("toolbar.add_sound_tip")))
            .on_click({
                let store = self.store.clone();
                move |_, window, cx| commands::add_files(&store, Files::Sounds, window, cx)
            });
        let volume = grouped(labelled("add-volume", Icon::SpeakerHigh, t!("control.volume"), true), 1, 3)
            .with_tip(Tip::new(t!("toolbar.add_volume_tip")))
            .on_click({
                let store = self.store.clone();
                move |_, _, cx| {
                    store.update(cx, |store, cx| commands::add(store, Add::Control(ControlKind::Volume), cx))
                }
            });
        let more = {
            let store = self.store.clone();
            grouped(labelled("add-more", Icon::Plus, t!("toolbar.more"), true), 2, 3)
                .child(icon(Icon::CaretDown, px(15.6)))
                .menu(Anchor::TopRight, move |menu, _, _| add_menu(menu, &store))
        };
        let adding =
            button_group(vec![sound.into_any_element(), volume.into_any_element(), more.into_any_element()]);

        // The clipboard.
        let paste_more = {
            let store = self.store.clone();
            grouped(
                outline_icon("paste-more", Icon::CaretDown, can_paste)
                    .accessibility_label(t!("toolbar.more_paste"))
                    .with_tip(Tip::new(t!("toolbar.more_paste"))),
                3,
                6,
            )
            .menu(Anchor::TopLeft, move |menu, _, cx| {
                let has_selection = !store.read(cx).selected().is_empty();
                let over = |swap: bool| {
                    let store = store.clone();
                    move |_: &mut Window, cx: &mut App| {
                        store.update(cx, |store, cx| commands::paste_over(store, swap, cx))
                    }
                };
                menu.accessibility_label(t!("toolbar.more_paste"))
                    .item(
                        MenuItem::new(t!("cuemenu.paste_replace"))
                            .disabled(!has_selection)
                            .on_click(over(false)),
                    )
                    .item(
                        MenuItem::new(t!("cuemenu.paste_swap")).disabled(!has_selection).on_click(over(true)),
                    )
            })
        };
        let clipboard = button_group(vec![
            grouped(square("copy", Icon::Copy, t!("cuemenu.copy"), Some(ctrl("C")), has_selection), 0, 6)
                .on_click(run(commands::copy))
                .into_any_element(),
            grouped(square("cut", Icon::Scissors, t!("cuemenu.cut"), Some(ctrl("X")), has_selection), 1, 6)
                .on_click(run(|store, cx| commands::remove(store, true, cx)))
                .into_any_element(),
            grouped(square("paste", Icon::Clipboard, t!("cuemenu.paste"), Some(ctrl("V")), can_paste), 2, 6)
                .on_click(run(|store, cx| commands::paste(store, false, cx)))
                .into_any_element(),
            paste_more.into_any_element(),
            grouped(
                square("duplicate", Icon::RowsPlusBottom, t!("group.duplicate"), None, has_selected),
                4,
                6,
            )
            .on_click(run(|store, cx| commands::duplicate(store, false, cx)))
            .into_any_element(),
            grouped(
                square("delete", Icon::Trash, t!("common.delete"), Some(t!("key.delete")), has_selection),
                5,
                6,
            )
            .on_click(run(|store, cx| commands::remove(store, false, cx)))
            .into_any_element(),
        ]);

        // Links and groups.
        let link = {
            let store = self.store.clone();
            grouped(
                outline_icon("link", Icon::LinkSimple, has_selected || can_paste)
                    .accessibility_label(t!("cuemenu.link"))
                    .with_tip(Tip::new(t!("cuemenu.link"))),
                0,
                2,
            )
            .menu(Anchor::TopRight, move |menu, _, cx| link_menu(menu, &store, cx))
        };
        let group_label = if grouping.ungroup { t!("cuemenu.ungroup") } else { t!("cuemenu.group") };
        let group_icon = if grouping.ungroup { Icon::SelectionSlash } else { Icon::SelectionPlus };
        let linking = button_group(vec![
            link.into_any_element(),
            grouped(square("group", group_icon, group_label, None, grouping.enabled), 1, 2)
                .on_click(run(commands::toggle_group))
                .into_any_element(),
        ]);
        let renumber =
            square("renumber", Icon::ListNumbers, t!("cuemenu.renumber"), None, !show.cues().is_empty())
                .on_click(run(commands::renumber));
        vec![
            adding.into_any_element(),
            divider().into_any_element(),
            clipboard.into_any_element(),
            linking.into_any_element(),
            renumber.into_any_element(),
            divider().into_any_element(),
        ]
    }
}

/// Buttons sharing their borders, painted in a layer so that each one's focus ring is drawn above
/// its neighbours ([`layered`]).
fn button_group(buttons: Vec<AnyElement>) -> Layered {
    layered(div().flex().items_stretch().children(buttons))
}

/// A vertical divider, 20 px high, in `line_strong`.
fn divider() -> Div {
    div().mx(space(1.0)).w(px(1.0)).h(space(5.0)).bg(rgb(color::LINE_STRONG))
}

fn add_menu(menu: Menu, store: &Entity<Store>) -> Menu {
    let mut menu = menu.accessibility_label(t!("toolbar.more"));
    for (i, (heading, entries)) in add_groups().into_iter().enumerate() {
        if i > 0 {
            menu = menu.separator();
        }
        menu = menu.heading(heading);
        for (label, glyph, adds) in entries {
            let store = store.clone();
            menu = menu.item(MenuItem::new(label).icon(glyph).on_click(move |window, cx| match adds {
                Adds::Cue(add) => store.update(cx, |store, cx| commands::add(store, add, cx)),
                Adds::Files(files) => commands::add_files(&store, files, window, cx),
                Adds::Library => store.update(cx, commands::open_library),
            }));
        }
    }
    menu
}

fn link_menu(menu: Menu, store: &Entity<Store>, cx: &App) -> Menu {
    let (links, unlink) = link_entries(store, cx);
    links.into_iter().fold(menu.accessibility_label(t!("cuemenu.link")), Menu::item).separator().item(unlink)
}

/// The link menu's entries (the toolbar's menu, the cue menu's submenu): linking the selection, duplicating and pasting
/// linked; then, after a separator, unlinking.
pub(crate) fn link_entries(store: &Entity<Store>, cx: &App) -> (Vec<MenuItem>, MenuItem) {
    let now = store.read(cx);
    let source = now
        .selection
        .selected
        .and_then(|id| now.show.as_ref()?.cue(id))
        .map_or_else(|| "–".to_owned(), cue_label);
    let can_link_selection = commands::link_source(now).is_some();
    let can_duplicate = commands::can_link(now);
    let can_paste = now.show.as_ref().is_some_and(|show| show.view.can_paste);
    let any_linked = commands::any_linked(now);
    let run = |command: fn(&mut Store, &mut Context<Store>)| {
        let store = store.clone();
        move |_: &mut Window, cx: &mut App| store.update(cx, command)
    };
    let paste_keys = format!("{} + {} + V", t!("key.ctrl"), t!("key.shift"));
    (
        vec![
            MenuItem::new(t!("cuemenu.link_selection", cue = source))
                .disabled(!can_link_selection)
                .on_click(run(commands::link)),
            MenuItem::new(t!("cuemenu.duplicate_linked"))
                .disabled(!can_duplicate)
                .on_click(run(|store, cx| commands::duplicate(store, true, cx))),
            MenuItem::new(t!("cuemenu.paste_linked"))
                .keys(paste_keys)
                .disabled(!can_paste)
                .on_click(run(|store, cx| commands::paste(store, true, cx))),
        ],
        MenuItem::new(t!("cuemenu.unlink")).disabled(!any_linked).on_click(run(commands::unlink)),
    )
}

impl Render for Toolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        show_placeholder(&self.goto, t!("goto.placeholder"), window, cx);
        let focus = self.goto.focus_handle(cx);
        let goto_ring = field_focus_visible("goto-focus".into(), &focus, window, cx);
        let store = self.store.read(cx);
        let Some(show) = store.show.as_ref() else {
            return div().into_any_element();
        };
        let trailing = div()
            .flex()
            .items_center()
            .gap(space(1.5))
            .child(self.goto_field(goto_ring, cx))
            .child(self.mode_picker(cx));
        if show.mode() == Mode::Edit {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(space(1.5))
                .children(self.edit_buttons(cx))
                .child(trailing)
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(space(3.0))
                .child(
                    div()
                        .text(text::XS)
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(SharedString::from(count_text(show.cues()))),
                )
                .child(trailing)
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext};
    use jq_backend::channel::Backend;

    use super::*;
    use crate::model::{ShowModel, View};

    /// The "Go to" field, made once, reads as the language now is.
    #[gpui_kit::test]
    fn the_field_follows_the_language(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(View::default()))));
        let texts = crate::i18n::testing::follows_the_language(cx, |window, cx| {
            Toolbar::new(store.clone(), window, cx)
        });
        assert!(texts.contains(&format!("placeholder: {}", t!("goto.placeholder"))), "{texts:?}");
    }

    /// Enter marks a number no cue has, but does nothing in a field left empty.
    #[gpui_kit::test]
    fn enter_in_an_empty_field_is_no_mistake(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(View::default()))));
        let window = cx.add_window({
            let store = store.clone();
            |window, cx| Toolbar::new(store, window, cx)
        });
        store.update(cx, |_, cx| cx.emit(StoreEvent::FocusGoto));
        cx.run_until_parked();
        let mut enter = |typed: &str| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                if !typed.is_empty() {
                    window.input(typed, cx);
                }
                window.press("enter", cx);
            })
            .unwrap();
            cx.run_until_parked();
            window
                .update(cx, |bar, window, cx| (bar.missing, bar.goto.focus_handle(cx).is_focused(window)))
                .unwrap()
        };
        assert_eq!(enter(""), (false, true));
        assert_eq!(enter("  "), (false, true));
        assert_eq!(enter("9"), (true, true));
    }

    /// The add menu has all its groups and entries, also those that pick files or open a dialog.
    #[test]
    fn add_menu_has_every_entry_of_the_web_ui() {
        let groups = add_groups();
        let counts: Vec<usize> = groups.iter().map(|(_, entries)| entries.len()).collect();
        assert_eq!(counts, [3, 8, 5, 2, 1]);
        let pickers: Vec<&str> = groups
            .iter()
            .flat_map(|(_, entries)| entries)
            .filter(|(_, _, adds)| matches!(adds, Adds::Files(_) | Adds::Library))
            .map(|(label, _, _)| label.as_str())
            .collect();
        assert_eq!(pickers.len(), 3, "sound, playlist and the library: {pickers:?}");
    }
}
