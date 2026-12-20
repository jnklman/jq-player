//! The inspector of what is selected on the soundboard and is no cue of its own: a button that starts a cue of the
//! list ([`link_fields`](BoardBody::link_fields)) or does an action, an empty cell (what can go there) and a page (grid,
//! how it is opened). A button and a page have their colour and name on top, as a cue has; a button's own cue has the
//! fields of every cue ([`super::body`]).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Context, Div, ElementId, Entity, FontWeight, MouseButton, Pixels, ScrollHandle,
    SharedString, Subscription, TestSupportExt, Window, canvas, div, px, rgb,
};
use jq_backend::session::{BoardOp, EditOp, LearnTarget};
use jq_show::{BoardAction, BoardPage, ButtonAction, ButtonContent, ButtonId, ButtonLink, CueId, PageId};

use super::goto::cue_choices;
use super::header::color_swatch;
use super::rows::{FieldGroup, FieldRow, Rows, Setter, groups, number_field, small_button, warning};
use super::trigger_tab::{Keys, keys_row, learning, midi_learn, shared_with};
use crate::assets::Icon;
use crate::board::{self, BoardCell, Pick};
use crate::commands::{self, Add, Place};
use crate::control::{type_color, type_title};
use crate::i18n::t;
use crate::input::{parse_time, time_text};
use crate::layout::Mode;
use crate::model::ShowModel;
use crate::panels::board::{menu, page_name};
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{
    Choice, ColorField, HoverBar, MenuExt, NumberSpec, PopoverExt, TextField, Toggle, ToggleLook, badge,
    hint, icon, outline, outline_content, parse_hex, scroll_scope, select, select_or, smooth_wheel,
    toggle_group_with, with_missing,
};

/// The panel's padding on both sides together.
const PADDING: Pixels = px(32.0);

/// What is edited, as the fields show it.
#[derive(Clone, Debug, PartialEq)]
enum Subject {
    Link(ButtonId, ButtonLink),
    Action(ButtonId, ButtonAction),
    Page(BoardPage),
    Cell(BoardCell),
}

impl Subject {
    fn of(store: &Store, pick: Pick) -> Option<Self> {
        let show = &store.show.as_ref()?.view.show;
        match pick {
            Pick::Cell(page, cell) => Some(Self::Cell(BoardCell { page: Some(page), cell })),
            Pick::Page(page) => show.page(page).cloned().map(Self::Page),
            Pick::Button(id) => match &show.button(id)?.content {
                ButtonContent::Link(link) => Some(Self::Link(id, link.clone())),
                ButtonContent::Action(action) => Some(Self::Action(id, action.clone())),
                ButtonContent::Cue(_) => None,
            },
        }
    }

    /// The edit that brings the show to it; a cell has none.
    fn op(&self) -> Option<EditOp> {
        let op = match self.clone() {
            Self::Link(button, link) => BoardOp::SetLink { button, link },
            Self::Action(button, action) => BoardOp::SetAction { button, action },
            Self::Page(page) => BoardOp::SetPage { page },
            Self::Cell(_) => return None,
        };
        Some(EditOp::Board(op))
    }

    fn learns(&self) -> Option<LearnTarget> {
        match self {
            Self::Link(button, _) | Self::Action(button, _) => Some(LearnTarget::Button { button: *button }),
            Self::Page(page) => Some(LearnTarget::Page { page: page.id }),
            Self::Cell(_) => None,
        }
    }
}

type Change = Box<dyn FnOnce(&mut Subject)>;

/// Writes into the subject of the body it was made for.
type Write = Rc<dyn Fn(Change, &mut App)>;

/// A change to a link.
fn link(change: impl FnOnce(&mut ButtonLink) + 'static) -> Change {
    Box::new(move |subject| {
        if let Subject::Link(_, link) = subject {
            change(link)
        }
    })
}

/// A change to a button that does an action.
fn action(change: impl FnOnce(&mut ButtonAction) + 'static) -> Change {
    Box::new(move |subject| {
        if let Subject::Action(_, action) = subject {
            change(action)
        }
    })
}

/// A change to what a button that loads a cue at a time loads (its cue, its time, whether it plays at once).
fn load(change: impl FnOnce(&mut CueId, &mut f64, &mut bool) + 'static) -> Change {
    action(move |own| {
        if let BoardAction::LoadAt { cue, secs, start } = &mut own.action {
            change(cue, secs, start);
        }
    })
}

/// A change to a page.
fn page(change: impl FnOnce(&mut BoardPage) + 'static) -> Change {
    Box::new(move |subject| {
        if let Subject::Page(page) = subject {
            change(page)
        }
    })
}

/// An empty text is none.
fn some_text(text_: String) -> Option<String> {
    Some(text_.trim().to_owned()).filter(|text_| !text_.is_empty())
}

/// A change to the page a button that opens one opens.
fn opens(change: impl FnOnce(&mut PageId) + 'static) -> Change {
    action(move |own| {
        if let BoardAction::OpenPage(page) = &mut own.action {
            change(page);
        }
    })
}

/// The actions a button on `own` (its page) can do, for a select, under the headings of their groups.
fn action_choices(show: &ShowModel, own: Option<PageId>) -> Vec<Choice<BoardAction>> {
    board::action_choices(show, own)
        .into_iter()
        .map(|choice| Choice::new(choice.action, choice.name).under(choice.heading))
        .collect()
}

/// The box of the head, over the fields.
fn head() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .px(space(4.0))
        .pt(space(3.0))
        .pb(space(2.5))
        .border_b_1()
        .border_color(rgb(color::LINE))
}

pub struct BoardBody {
    store: Entity<Store>,
    pick: Pick,
    /// The subject as the show has it.
    current: Option<Subject>,
    /// What the fields edit: `current` with the changes sent but not yet in the show.
    draft: Option<Subject>,
    locked: bool,
    scroll: ScrollHandle,
    bar: HoverBar,
    width: Option<Pixels>,
    _subscriptions: Vec<Subscription>,
}

impl BoardBody {
    /// For `pick`, which is not a button's own cue.
    pub fn new(store: Entity<Store>, pick: Pick, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&store, |this, _, cx| this.refresh(cx)),
            // A body that goes ends a learn for its button or page.
            cx.on_release(|this, cx| {
                let target = this.current.as_ref().and_then(Subject::learns);
                if target.is_some() && learning(this.store.read(cx)) == target {
                    midi_learn(&this.store, None, cx);
                }
            }),
        ];
        let mut body = Self {
            store,
            pick,
            current: None,
            draft: None,
            locked: false,
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            width: None,
            _subscriptions: subscriptions,
        };
        body.refresh(cx);
        body
    }

    /// Follows the show; keeps the last when the subject is gone (the body about to go).
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        self.locked = store.show.as_ref().is_some_and(|show| show.mode() == Mode::Show);
        let now = Subject::of(store, self.pick);
        if now.is_some() && now != self.current {
            self.draft.clone_from(&now);
            self.current = now;
        }
        cx.notify();
    }

    fn set(&mut self, change: Change, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        change(draft);
        // It may be gone when a field commits as the body goes.
        let (Some(op), true) = (draft.op(), Subject::of(self.store.read(cx), self.pick).is_some()) else {
            return;
        };
        let this = cx.entity().downgrade();
        let refused = move |_: &mut Store, cx: &mut Context<Store>| {
            let _ = this.update(cx, |body, cx| {
                body.draft.clone_from(&body.current);
                cx.notify();
            });
        };
        self.store.update(cx, |store, cx| store.edit_or(op, |_, _| {}, refused, cx));
        cx.notify();
    }

    fn writer(cx: &Context<Self>) -> Write {
        let this = cx.entity().downgrade();
        Rc::new(move |change, cx| {
            let _ = this.update(cx, |body, cx| body.set(change, cx));
        })
    }

    /// A text field that is sent when it is left.
    #[allow(clippy::too_many_arguments)]
    fn text_field(
        &self,
        key: &'static str,
        name: String,
        value: &str,
        placeholder: String,
        on_change: impl Fn(String, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<TextField> {
        self.field_of(TextField::new, key, name, value, placeholder, on_change, window, cx)
    }

    /// A field as [`Self::text_field`], made by `make` the first time it is drawn.
    #[allow(clippy::too_many_arguments)]
    fn field_of(
        &self,
        make: fn(String, &mut Window, &mut Context<TextField>) -> TextField,
        key: &'static str,
        name: String,
        value: &str,
        placeholder: String,
        on_change: impl Fn(String, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<TextField> {
        let field = window.use_keyed_state(ElementId::Name(key.into()), cx, {
            let name = name.clone();
            move |window, cx| make(name, window, cx)
        });
        field.update(cx, |field, cx| {
            field.set_name(name, cx);
            field.on_change(move |text_, _, cx| on_change(text_, cx));
            field.configure(placeholder, false, window, cx);
            field.show(value, self.locked, window, cx);
        });
        field
    }

    /// The fields of a button that starts a cue of the list.
    fn link_fields(
        &self,
        id: ButtonId,
        own: &ButtonLink,
        write: &Write,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<FieldGroup> {
        let (cue, choices, shared) = {
            let store = self.store.read(cx);
            let Some(show) = store.show.as_ref() else {
                return Vec::new();
            };
            let cue = show.cue(own.cue).cloned();
            let mut choices = cue_choices(show, |cue| !cue.is_scene());
            if cue.is_none() {
                choices.insert(0, Choice::new(own.cue, t!("board.cue_deleted")));
            }
            let shared = shared_with(store, own.hotkey.as_ref(), None, |other| other.button == Some(id));
            (cue, choices, shared)
        };
        let set = write.clone();
        let target = select(
            "board-link-cue",
            choices,
            &own.cue,
            self.locked,
            t!("board.starts"),
            move |next: CueId, _, cx| set(link(move |link| link.cue = next), cx),
        );
        let store = self.store.clone();
        let listed = own.cue;
        let show_in_list = small_button("board-show-in-list", t!("board.show_in_list"), cue.is_some())
            .on_click(move |_, _, cx| store.update(cx, |store, cx| store.show_cue(listed, cx)));
        let starts = FieldRow::new(t!("board.starts"))
            .child(target)
            .children(cue.is_none().then(|| warning(t!("board.cue_deleted_hint"))))
            .child(div().flex().child(show_in_list));
        let (hotkey, midi) = (write.clone(), write.clone());
        let keys = Keys {
            target: LearnTarget::Button { button: id },
            hotkey: own.hotkey.clone(),
            midi: own.midi_trigger,
            shared,
            locked: self.locked,
            set_hotkey: Rc::new(move |next, cx| hotkey(link(move |link| link.hotkey = next), cx)),
            forget_midi: Rc::new(move |cx| midi(link(|link| link.midi_trigger = None), cx)),
        };
        let keys = keys_row(keys, &self.store, window, cx);
        vec![
            FieldGroup::new(t!("board.button")).row(starts),
            FieldGroup::new(t!("trigger.keys"))
                .row(FieldRow::bare().child(keys).child(hint(t!("board.link_keys_hint")))),
        ]
    }

    /// The fields of a button that does an action.
    fn action_fields(
        &self,
        id: ButtonId,
        own: &ButtonAction,
        write: &Write,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<FieldGroup> {
        let (choices, shared) = {
            let store = self.store.read(cx);
            let Some(show) = store.show.as_ref() else {
                return Vec::new();
            };
            let on = board::find_button(&show.view.show, id).map(|(page, _)| page.id);
            let mut choices = action_choices(show, on);
            // A load at a time and a page opening are one choice each, whatever they load or open.
            if let Some(same) = choices.iter_mut().find(|choice| board::same_choice(choice.value, own.action))
            {
                same.value = own.action;
            }
            let choices = with_missing(choices, Some(&own.action), board::action_name(own.action, show));
            let shared = shared_with(store, own.hotkey.as_ref(), None, |other| other.button == Some(id));
            (choices, shared)
        };
        let set = write.clone();
        let does = FieldRow::new(t!("board.action")).child(select(
            "board-action",
            choices,
            &own.action,
            self.locked,
            t!("board.action"),
            move |next: BoardAction, _, cx| set(action(move |action| action.action = next), cx),
        ));
        let (hotkey, midi) = (write.clone(), write.clone());
        let keys = Keys {
            target: LearnTarget::Button { button: id },
            hotkey: own.hotkey.clone(),
            midi: own.midi_trigger,
            shared,
            locked: self.locked,
            set_hotkey: Rc::new(move |next, cx| hotkey(action(move |action| action.hotkey = next), cx)),
            forget_midi: Rc::new(move |cx| midi(action(|action| action.midi_trigger = None), cx)),
        };
        let keys = keys_row(keys, &self.store, window, cx);
        let mut more = self.load_rows(own.action, write, window, cx);
        more.extend(self.page_rows(own.action, write, cx));
        let button = more.into_iter().fold(FieldGroup::new(t!("board.action")).row(does), FieldGroup::row);
        vec![button, FieldGroup::new(t!("trigger.keys")).row(FieldRow::bare().child(keys))]
    }

    /// What a button that loads a cue at a time loads, and when; none for another action.
    fn load_rows(&self, own: BoardAction, write: &Write, window: &mut Window, cx: &mut App) -> Vec<FieldRow> {
        let BoardAction::LoadAt { cue, secs, start } = own else {
            return Vec::new();
        };
        let Some(show) = self.store.read(cx).show.as_ref() else {
            return Vec::new();
        };
        let exists = board::loadable(show, cue).is_some();
        let mut choices = cue_choices(show, |cue| !cue.is_scene());
        if !exists {
            choices.insert(0, Choice::new(cue, t!("board.cue_deleted")));
        }
        let set = write.clone();
        let target = select(
            "board-load-cue",
            choices,
            &cue,
            self.locked,
            t!("board.loads"),
            move |next: CueId, _, cx| set(load(move |cue, _, _| *cue = next), cx),
        );
        let loads = FieldRow::new(t!("board.loads"))
            .child(target)
            .children((!exists).then(|| warning(t!("board.load_deleted_hint"))));
        let set = write.clone();
        let time = self.field_of(
            TextField::time,
            "board-load-time",
            t!("board.load_time"),
            &time_text(secs),
            String::new(),
            move |text_, cx| {
                // Anything but a time keeps the one it has.
                if let Some(next) = parse_time(&text_) {
                    set(load(move |_, secs, _| *secs = next), cx);
                }
            },
            window,
            cx,
        );
        let at = FieldRow::new(t!("board.load_time")).child(time).child(hint(t!("board.load_time_hint")));
        let set = write.clone();
        let items = vec![
            Toggle { value: false, label: t!("load_at.load").into() },
            Toggle { value: true, label: t!("load_at.start").into() },
        ];
        let look = ToggleLook { small: true, disabled: self.locked };
        let starts = toggle_group_with(
            "toggle-board-load-start",
            items,
            Some(start),
            look,
            move |next, _, cx| set(load(move |_, _, start| *start = next), cx),
            window,
            cx,
        )
        .aria_label(t!("board.load_press"));
        let pressed = FieldRow::new(t!("board.load_press"))
            .child(div().flex().child(starts))
            .child(hint(t!("board.load_at_hint")));
        vec![loads, at, pressed]
    }

    /// The page a button that opens one opens; none for another action.
    fn page_rows(&self, own: BoardAction, write: &Write, cx: &App) -> Vec<FieldRow> {
        let BoardAction::OpenPage(target) = own else {
            return Vec::new();
        };
        let Some(show) = self.store.read(cx).show.as_ref() else {
            return Vec::new();
        };
        let pages = show.pages().iter().enumerate();
        let mut choices: Vec<_> = pages.map(|(i, page)| Choice::new(page.id, page_name(page, i))).collect();
        let exists = show.view.show.page(target).is_some();
        if !exists {
            choices.insert(0, Choice::new(target, t!("board.page_deleted")));
        }
        let set = write.clone();
        let page = select(
            "board-open-page",
            choices,
            &target,
            self.locked,
            t!("board.opens"),
            move |next: PageId, _, cx| set(opens(move |page| *page = next), cx),
        );
        let row = FieldRow::new(t!("board.opens"))
            .child(page)
            .children((!exists).then(|| warning(t!("board.open_deleted_hint"))));
        vec![row]
    }

    /// What can go into an empty cell: the add buttons, a cue of the list to start, and an action.
    fn cell_fields(&self, at: BoardCell, cx: &App) -> Vec<FieldGroup> {
        let place = Place::on_board(at);
        // With the icon the add menu has for it.
        let labelled = |glyph: Icon, label: String| {
            let glyph = div()
                .flex()
                .flex_none()
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(icon(glyph, px(16.0)));
            outline_content().child(glyph).child(label)
        };
        let store = self.store.clone();
        let sound = outline("board-add-sound", !self.locked)
            .accessibility_label(t!("type.sound"))
            .on_click(move |_, window, cx| {
                commands::add_files_at(&store, commands::Files::Sounds, place, window, cx)
            })
            .child(labelled(Icon::Waveform, t!("type.sound")));
        let store = self.store.clone();
        let placeholder = outline("board-add-placeholder", !self.locked)
            .accessibility_label(t!("board.add_placeholder"))
            .on_click(move |_, _, cx| {
                store.update(cx, |store, cx| commands::add_at(store, Add::Placeholder, place, cx))
            })
            .child(labelled(Icon::FileDashed, t!("board.add_placeholder")));
        let store = self.store.clone();
        let more =
            outline("board-add-more", !self.locked)
                .accessibility_label(t!("toolbar.more"))
                .child(labelled(Icon::Plus, t!("toolbar.more")).child(
                    div().text_color(rgb(color::MUTED_FOREGROUND)).child(icon(Icon::CaretDown, px(14.0))),
                ))
                .menu(Anchor::TopLeft, move |menu, _, cx| {
                    menu::add_entries(menu.accessibility_label(t!("toolbar.more")), &store, at, cx)
                });
        let add = div().flex().flex_wrap().gap(space(1.5)).child(sound).child(placeholder).child(more);
        let choices = self
            .store
            .read(cx)
            .show
            .as_ref()
            .map(|show| cue_choices(show, |cue| !cue.is_scene()))
            .unwrap_or_default();
        let none = choices.is_empty();
        let store = self.store.clone();
        let listed = select_or(
            "board-cell-cue",
            choices,
            None,
            t!("board.choose_cue").into(),
            self.locked || none,
            t!("board.start_listed"),
            move |cue: CueId, _, cx| store.update(cx, |store, cx| board::add_link(store, at, cue, cx)),
        );
        let actions =
            self.store.read(cx).show.as_ref().map(|show| action_choices(show, at.page)).unwrap_or_default();
        let store = self.store.clone();
        let does = select_or(
            "board-cell-action",
            actions,
            None,
            t!("board.choose_action").into(),
            self.locked,
            t!("board.action"),
            move |action: BoardAction, _, cx| {
                store.update(cx, |store, cx| board::add_action(store, at, action, cx))
            },
        );
        vec![
            FieldGroup::new(t!("board.own_sound"))
                .row(FieldRow::bare().child(add).child(hint(t!("board.own_sound_hint")))),
            FieldGroup::new(t!("board.start_listed"))
                .row(FieldRow::bare().child(listed).child(hint(t!("board.start_listed_hint")))),
            FieldGroup::new(t!("board.action")).row(FieldRow::bare().child(does)),
        ]
    }

    /// The settings of a page below its head.
    fn page_fields(
        &self,
        own: &BoardPage,
        write: &Write,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<FieldGroup> {
        let least = own.least_size();
        let mut size = |key: &'static str, label: String, value: u8, least: u8, most: u8, rows: bool| {
            let field = number_field(key, label.into(), window, cx);
            let set = write.clone();
            field.update(cx, |field, cx| {
                field.on_change(move |next, _, cx| {
                    if let Some(next) = next {
                        let next = next as u8;
                        set(page(move |page| if rows { page.rows = next } else { page.columns = next }), cx)
                    }
                });
                let spec = NumberSpec {
                    min: Some(least.into()),
                    max: Some(most.into()),
                    step: 1.0,
                    integer: true,
                    optional: false,
                };
                field.configure(spec, None, SharedString::default(), window, cx);
                field.show(Some(value.into()), self.locked, window, cx);
            });
            div().w(space(20.0)).child(field)
        };
        let columns =
            size("board-columns", t!("board.columns"), own.columns, least.0, BoardPage::MAX_COLUMNS, false);
        let rows = size("board-rows", t!("board.rows"), own.rows, least.1, BoardPage::MAX_ROWS, true);
        let grid = div()
            .flex()
            .items_center()
            .gap(space(2.0))
            .text(text::arbitrary(13.0))
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(columns)
            .child("×")
            .child(rows);
        let (hotkey, midi) = (write.clone(), write.clone());
        let shared = shared_with(self.store.read(cx), own.hotkey.as_ref(), Some(own.id), |_| false);
        let keys = Keys {
            target: LearnTarget::Page { page: own.id },
            hotkey: own.hotkey.clone(),
            midi: own.midi_trigger,
            shared,
            locked: self.locked,
            set_hotkey: Rc::new(move |next, cx| hotkey(page(move |page| page.hotkey = next), cx)),
            forget_midi: Rc::new(move |cx| midi(page(|page| page.midi_trigger = None), cx)),
        };
        let keys = keys_row(keys, &self.store, window, cx);
        vec![
            FieldGroup::new(t!("board.grid"))
                .row(FieldRow::bare().child(grid).child(hint(t!("board.grid_hint")))),
            FieldGroup::new(t!("board.open_page"))
                .row(FieldRow::bare().child(keys).child(hint(t!("board.page_keys_hint")))),
        ]
    }

    /// The head of a page or a button, as a cue's: its colour and name, and below them `kind` and `at` (where it is).
    #[allow(clippy::too_many_arguments)]
    fn named_head(
        &self,
        name: Entity<TextField>,
        value: Option<String>,
        set_color: impl Fn(Option<String>, &mut App) + 'static,
        kind: AnyElement,
        at: Option<String>,
    ) -> AnyElement {
        let (locked, set) = (self.locked, Rc::new(set_color));
        let swatch = color_swatch(value.as_deref().and_then(parse_hex), locked).popover(
            Anchor::TopLeft,
            move |window, cx| {
                let (value, set) = (value.clone(), set.clone());
                cx.new(|cx| ColorField::new(value, false, locked, move |next, cx| set(next, cx), window, cx))
            },
        );
        head()
            .gap(space(2.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space(2.0))
                    .child(swatch)
                    .child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).child(name)),
            )
            // As high as the script field beside a cue's badge, which puts the badge where a cue has it.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space(2.0))
                    .h(space(7.0))
                    .text(text::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(kind)
                    .children(at.map(|at| div().min_w_0().truncate().child(at))),
            )
            .into_any_element()
    }

    /// The head of a page.
    fn page_header(&self, own: &BoardPage, write: &Write, window: &mut Window, cx: &mut App) -> AnyElement {
        let index = {
            let show = self.store.read(cx).show.as_ref();
            show.and_then(|show| show.pages().iter().position(|each| each.id == own.id)).unwrap_or_default()
        };
        let set = write.clone();
        let name = self.text_field(
            "board-page-name",
            t!("board.page_name"),
            &own.name,
            t!("board.page_number", number = index + 1),
            move |text_, cx| set(page(move |page| page.name = text_.trim().to_owned()), cx),
            window,
            cx,
        );
        let set = write.clone();
        let kind = badge("board-type", t!("board.page"), color::MUTED_FOREGROUND).test_support();
        self.named_head(
            name,
            own.color.clone(),
            move |next, cx| set(page(move |page| page.color = next), cx),
            kind.into_any_element(),
            None,
        )
    }

    /// The head of a button that starts a cue of the list: its label (the cue's title when it has none) as its name.
    fn link_header(
        &self,
        id: ButtonId,
        own: &ButtonLink,
        write: &Write,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let (title, kind, at) = {
            let show = self.store.read(cx).show.as_ref();
            let cue = show.and_then(|show| show.cue(own.cue));
            let kind = match cue {
                Some(cue) => badge("board-type", type_title(&cue.kind), type_color(&cue.kind)),
                None => badge("board-type", t!("board.cue_deleted"), color::MUTED_FOREGROUND),
            };
            (cue.map(|cue| cue.title.clone()).unwrap_or_default(), kind, self.place_of(id, cx))
        };
        let set = write.clone();
        let label = self.text_field(
            "board-link-label",
            t!("board.label"),
            own.label.as_deref().unwrap_or_default(),
            title,
            move |text_, cx| set(link(move |link| link.label = some_text(text_)), cx),
            window,
            cx,
        );
        let set = write.clone();
        self.named_head(
            label,
            own.color.clone(),
            move |next, cx| set(link(move |link| link.color = next), cx),
            kind.test_support().into_any_element(),
            at,
        )
    }

    /// The head of a button that does an action: its label (the action's name when it has none) as its name.
    fn action_header(
        &self,
        id: ButtonId,
        own: &ButtonAction,
        write: &Write,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let name = self.store.read(cx).show.as_ref().map(|show| board::action_name(own.action, show));
        let set = write.clone();
        let label = self.text_field(
            "board-action-label",
            t!("board.label"),
            own.label.as_deref().unwrap_or_default(),
            name.unwrap_or_default(),
            move |text_, cx| set(action(move |action| action.label = some_text(text_)), cx),
            window,
            cx,
        );
        let set = write.clone();
        let kind = badge("board-type", t!("board.action"), color::MUTED_FOREGROUND).test_support();
        self.named_head(
            label,
            own.color.clone(),
            move |next, cx| set(action(move |action| action.color = next), cx),
            kind.into_any_element(),
            self.place_of(id, cx),
        )
    }

    /// Where a button is: its page.
    fn place_of(&self, id: ButtonId, cx: &App) -> Option<String> {
        let show = self.store.read(cx).show.as_ref()?;
        let (page, _) = board::find_button(&show.view.show, id)?;
        let index = show.pages().iter().position(|each| each.id == page.id)?;
        Some(t!("board.page_of", page = page_name(page, index)))
    }

    /// The head: what is selected, and where.
    fn header(&self, subject: &Subject, write: &Write, window: &mut Window, cx: &mut App) -> AnyElement {
        let at = match subject {
            Subject::Page(page) => return self.page_header(page, write, window, cx),
            Subject::Link(id, link) => return self.link_header(*id, link, write, window, cx),
            Subject::Action(id, own) => return self.action_header(*id, own, write, window, cx),
            Subject::Cell(at) => at,
        };
        let store = self.store.read(cx);
        let pages = store.show.as_ref().map_or(&[][..], |show| show.pages());
        let place = at.page.and_then(|id| {
            let mut pages = pages.iter().enumerate();
            pages
                .find(|(_, page)| page.id == id)
                .map(|(i, page)| t!("board.page_of", page = page_name(page, i)))
        });
        head()
            .gap(space(1.5))
            .child(
                div()
                    .id("board-subject")
                    .truncate()
                    .text(text::SM)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("board.empty_cell", column = at.cell.column + 1, row = at.cell.row + 1))
                    .test_support(),
            )
            .children(
                place.map(|place| div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(place)),
            )
            .into_any_element()
    }
}

impl Render for BoardBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(subject) = self.draft.clone() else {
            return div().into_any_element();
        };
        let write = Self::writer(cx);
        let rows = Rows {
            narrow: self.width.is_some_and(|width| Rows::narrow_at(width - PADDING)),
            linked: false,
            locked: self.locked,
            // Its rows write through `write`, not into a cue.
            setter: Setter::new(|_, _, _| {}, |_| None),
            reveal: None,
            places: Rc::new(RefCell::new(HashMap::new())),
        };
        let found = match &subject {
            Subject::Link(id, link) => self.link_fields(*id, link, &write, window, cx),
            Subject::Action(id, own) => self.action_fields(*id, own, &write, window, cx),
            Subject::Cell(at) => self.cell_fields(*at, cx),
            Subject::Page(page) => self.page_fields(page, &write, window, cx),
        };
        let header = self.header(&subject, &write, window, cx);
        let this = cx.entity().downgrade();
        let measure = canvas(
            move |bounds, window, cx| {
                let width = bounds.size.width;
                let _ = this.update(cx, |this, _| {
                    if this.width != Some(width) {
                        this.width = Some(width);
                        // `notify` does nothing while drawing.
                        window.request_animation_frame();
                    }
                });
            },
            |_, _, _, _| {},
        );
        let panel = div().flex().flex_col().px(space(4.0)).pb(space(4.0)).children(groups(found, &rows, cx));
        let scroller = scroll_scope(
            &self.scroll,
            div()
                .id("board-inspector-scroll")
                .size_full()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&self.scroll)
                .child(panel),
        );
        let area = div()
            .id("board-inspector-area")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(measure.absolute().top_0().left_0().size_full())
            .child(smooth_wheel("board-inspector-wheel", &self.scroll))
            .child(scroller)
            .children(self.bar.scrollbar(&self.scroll, Instant::now()))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.bar.hover(*hovered, cx)))
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| this.bar.press(true, cx)))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.bar.press(false, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.bar.press(false, cx)));
        div().flex().flex_col().flex_1().min_h_0().child(header).child(area).into_any_element()
    }
}
