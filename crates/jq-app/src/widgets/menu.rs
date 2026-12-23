//! Dropdown menus: at least 160 px wide and, however long their texts are, no wider than [`MAX_WIDTH`] (or the
//! field they belong to, where that is wider), an item's text cut off with an ellipsis; [`radius::LG`], bordered in
//! `input` on `popover`, with a large shadow; items of 13 px text with a 16 px icon and a widely tracked `text::XS`
//! shortcut, group headings and labels in medium `text::XS`, 1 px separators, radio and checkbox items with a check
//! at the right, submenus (a trigger with a caret, its entries at its right), and rows of buttons
//! ([`Menu::buttons`]): an icon over a small label each, for the few actions used most.
//!
//! Not gpui-component's `PopupMenu`: it fixes an item's height (1.625 rem), the gap between items (2 px), the separator
//! (2 px thick) and its text size, and an element item keeps at least that height, so no style reaches these metrics.
//! This menu draws every row itself and keeps what the `PopupMenu` brings: the `PopupMenu` key context (Esc, which the
//! window closes it with, is bound there), Up/Down/Enter and Left/Right for submenus, hover highlight, disabled items,
//! roles and labels for accessibility, dismissal by a click outside (also outside the window: it closes when the
//! window is no longer the active one), and the popover of gpui-component around it
//! (anchoring, focus capture and restoration).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use super::Button;
use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::base::{A11yDisabledExt, Align, Placement, Positioner};
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, BoxShadow, ClickEvent, Context, DismissEvent, Div, ElementId, Entity,
    EventEmitter, FocusHandle, Focusable, FontWeight, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    Point, Render, Role, ScrollHandle, SharedString, StyleRefinement, Subscription, TestSupportExt, Window,
    canvas, deferred, div, font, point, px, rgb,
};

use super::popover::{EDGE, room, window_frame};
use super::reveal::{leaving, origin, progress, reveal, zoom_in};
use super::{Tip, TipExt, icon, tracked};
use crate::assets::Icon;
use crate::theme::{DISABLED, StyleExt, color, font as fonts, radius, shadow, space, text};

/// Fills a menu each time it opens (and again for a menu that follows an entity).
type Builder = Rc<dyn Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu>;

/// What a click on an item does, with the window and the app.
type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// An entry a menu can act on (a radio or checkbox item when it has a checked state).
pub struct MenuItem {
    label: SharedString,
    icon: Option<Icon>,
    keys: Option<SharedString>,
    hint: Option<SharedString>,
    dimmed: bool,
    disabled: bool,
    checked: Option<bool>,
    inset: bool,
    item_look: bool,
    destructive: bool,
    keep_open: bool,
    on_click: Option<Handler>,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            keys: None,
            hint: None,
            dimmed: false,
            disabled: false,
            checked: None,
            inset: false,
            item_look: false,
            destructive: false,
            keep_open: false,
            on_click: None,
        }
    }

    /// A 16 px icon in `muted_foreground`, before the label.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The shortcut, right-aligned; empty: none.
    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into()).filter(|keys| !keys.is_empty());
        self
    }

    /// A short note at the right of a submenu's trigger (`text::XS`, `muted_foreground`).
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into()).filter(|hint| !hint.is_empty());
        self
    }

    /// The label in `muted_foreground` (a switched-off panel).
    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }

    /// Faded to [`crate::theme::DISABLED`]: not highlighted, not activated.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// A radio or checkbox item: room for a check at the right, shown when `checked`.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// Lined up with the labels of items with an icon.
    pub fn inset(mut self) -> Self {
        self.inset = true;
        self
    }

    /// A submenu's trigger without an icon that looks like the items around it, not compact as the layout menu's.
    pub fn item_look(mut self) -> Self {
        self.item_look = true;
        self
    }

    /// Label and icon in `destructive`, also while highlighted.
    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }

    /// The menu stays open after a click; a menu that [`Menu::follow`]s the changed state shows it.
    pub fn keep_open(mut self) -> Self {
        self.keep_open = true;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

enum Entry {
    /// A group's heading, further left than the items.
    Heading(SharedString),
    /// A label, indented as the items.
    Label(SharedString),
    Separator,
    Item(MenuItem),
    /// Items side by side, each an icon over its label.
    Buttons(Vec<MenuItem>),
    /// A submenu: its trigger and its entries (never a submenu).
    Sub(MenuItem, Vec<Entry>),
}

/// The entries of a submenu with group headings and separators ([`Menu::submenu_of`]), as the cue list's add
/// submenus have.
#[derive(Default)]
pub struct SubMenu(Vec<Entry>);

impl SubMenu {
    /// A group's heading.
    pub fn heading(mut self, label: impl Into<SharedString>) -> Self {
        self.0.push(Entry::Heading(label.into()));
        self
    }

    pub fn separator(mut self) -> Self {
        self.0.push(Entry::Separator);
        self
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.0.push(Entry::Item(item));
        self
    }
}

/// What a [`Menu`] and a [`SubMenu`] both take, so that the same entries can fill either.
pub trait Entries: Sized {
    /// A group's heading.
    fn heading(self, label: SharedString) -> Self;
    fn separator(self) -> Self;
    fn item(self, item: MenuItem) -> Self;
}

impl Entries for SubMenu {
    fn heading(self, label: SharedString) -> Self {
        SubMenu::heading(self, label)
    }
    fn separator(self) -> Self {
        SubMenu::separator(self)
    }
    fn item(self, item: MenuItem) -> Self {
        SubMenu::item(self, item)
    }
}

impl Entries for Menu {
    fn heading(self, label: SharedString) -> Self {
        Menu::heading(self, label)
    }
    fn separator(self) -> Self {
        Menu::separator(self)
    }
    fn item(self, item: MenuItem) -> Self {
        Menu::item(self, item)
    }
}

/// The open submenu: the entry of its trigger, its highlighted item, and whether the keys move in it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OpenSub {
    entry: usize,
    selected: Option<usize>,
    focused: bool,
}

/// Which item a pointer or key acts on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Main(usize),
    /// A button of a row of them, by the row's entry.
    Button(usize, usize),
    Sub(usize, usize),
}

/// An open menu: its entries, the highlighted one and the focus it takes while open.
pub struct Menu {
    entries: Vec<Entry>,
    selected: Option<usize>,
    /// The highlighted button where the highlighted entry is a row of them.
    column: usize,
    sub: Option<OpenSub>,
    focus_handle: FocusHandle,
    label: Option<SharedString>,
    min_width: Pixels,
    /// Fills it again when something it [`Menu::follow`]s changes.
    builder: Option<Builder>,
    /// Being filled again: `follow` subscribes only the first time.
    refilling: bool,
    follows: Vec<Subscription>,
    /// Where each submenu's trigger was last drawn (by entry), to open its items beside it.
    sub_triggers: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    /// Where the open submenu's items were last drawn: beside the menu, outside its box, so a press there is not
    /// one outside the menu (which would close it before the item's click).
    sub_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The side of its trigger the menu was placed on, and an open submenu beside its trigger: where they slide in
    /// from ([`reveal`]).
    side: Rc<Cell<Placement>>,
    sub_side: Rc<Cell<Placement>>,
    /// How the menu lines up with its trigger: with `side`, where it grows from ([`reveal`]). Submenus and a context
    /// menu line up with their start.
    align: Align,
    /// When the menu opened, and which submenu was opened when, for their [`reveal`].
    opened: Instant,
    /// When it closed (the executor's time): on its way out ([`leaving`]), drawn by its owner and taking no input.
    closing: Option<Instant>,
    revealed_sub: Option<(usize, Instant)>,
    /// Where a menu taller than its room scrolls; also says how tall all of it is.
    scroll: ScrollHandle,
    /// A context menu ([`ContextMenu`]): its submenus' triggers look like its items (icon, 13 px text) and their
    /// entries like the menu (border, large shadow); both only fade in.
    context: bool,
}

impl EventEmitter<DismissEvent> for Menu {}

impl Focusable for Menu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Menu {
    fn empty(focus_handle: FocusHandle) -> Self {
        Self {
            entries: Vec::new(),
            selected: None,
            column: 0,
            sub: None,
            focus_handle,
            label: None,
            min_width: space(40.0),
            builder: None,
            refilling: false,
            follows: Vec::new(),
            sub_triggers: Rc::default(),
            sub_bounds: Rc::default(),
            side: Rc::new(Cell::new(Placement::Bottom)),
            sub_side: Rc::new(Cell::new(Placement::Right)),
            align: Align::Start,
            opened: Instant::now(),
            closing: None,
            revealed_sub: None,
            scroll: ScrollHandle::new(),
            context: false,
        }
    }

    /// The height of all of the menu, scrolled or not, as it was last laid out (zero before).
    fn full_height(&self) -> Pixels {
        self.scroll.bounds().size.height + self.scroll.max_offset().y
    }

    /// A menu as `build` fills it, to put in a window by hand (tests); a dropdown builds its own.
    #[cfg(test)]
    pub fn build(
        window: &mut Window,
        cx: &mut App,
        build: impl Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu + 'static,
    ) -> Entity<Menu> {
        Self::with_builder(Rc::new(build), window, cx)
    }

    fn with_builder(builder: Builder, window: &mut Window, cx: &mut App) -> Entity<Menu> {
        Self::made(builder, false, window, cx)
    }

    /// A context menu's ([`ContextMenu`]): at least 224 px wide, submenus in its look, opening at the pointer's right.
    fn with_builder_context(builder: Builder, window: &mut Window, cx: &mut App) -> Entity<Menu> {
        Self::made(builder, true, window, cx)
    }

    fn made(builder: Builder, context: bool, window: &mut Window, cx: &mut App) -> Entity<Menu> {
        cx.new(|cx| {
            let mut menu = Menu { builder: Some(builder.clone()), context, ..Menu::empty(cx.focus_handle()) };
            if context {
                menu.min_width = space(56.0);
                menu.side = Rc::new(Cell::new(Placement::Right));
            }
            let mut menu = builder(menu, window, cx);
            // A dialog opened over it (a question coming in, a shortcut) closes it, as the focus leaves the menu; see
            // `widgets::dialog`.
            let opened = super::dialog::opened(cx);
            menu.follows.push(super::dialog::observe_opened(cx, move |menu, cx| {
                if super::dialog::opened(cx) != opened {
                    menu.close(cx);
                }
            }));
            // A click outside the window (another program, another of ours) closes it, as one outside it in the window
            // does: the window is no longer the active one.
            menu.follows.push(cx.observe_window_activation(window, |menu, window, cx| {
                if !window.is_window_active() {
                    menu.close(cx);
                }
            }));
            menu
        })
    }

    /// Fills the menu again whenever `entity` changes (the checks of radio items that keep the menu open).
    pub fn follow<T: 'static>(
        mut self,
        entity: &Entity<T>,
        window: &mut Window,
        cx: &mut Context<Menu>,
    ) -> Self {
        if !self.refilling {
            self.follows.push(cx.observe_in(entity, window, |menu, _, window, cx| menu.refill(window, cx)));
        }
        self
    }

    fn refill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(builder) = self.builder.clone() else {
            return;
        };
        let fresh = builder(
            Menu { refilling: true, context: self.context, ..Menu::empty(self.focus_handle.clone()) },
            window,
            cx,
        );
        self.entries = fresh.entries;
        cx.notify();
    }

    /// The menu's accessible name.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// The least width, 160 px unless given (the app menu's 224 px).
    pub fn min_width(mut self, width: Pixels) -> Self {
        self.min_width = width;
        self
    }

    /// A group's heading.
    pub fn heading(mut self, label: impl Into<SharedString>) -> Self {
        self.entries.push(Entry::Heading(label.into()));
        self
    }

    /// A label (indented as the items, where a group heading sits further left).
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.entries.push(Entry::Label(label.into()));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(Entry::Item(item));
        self
    }

    /// A row of `items` side by side, each its icon over its label in small text, with its keys in a tooltip. Up and
    /// Down pass the row as one entry, Left and Right move in it.
    pub fn buttons(mut self, items: Vec<MenuItem>) -> Self {
        self.entries.push(Entry::Buttons(items));
        self
    }

    /// A submenu: `trigger` (its label, hint and dimming) opens `items` at its right.
    pub fn submenu(mut self, trigger: MenuItem, items: Vec<MenuItem>) -> Self {
        self.entries.push(Entry::Sub(trigger, items.into_iter().map(Entry::Item).collect()));
        self
    }

    /// A submenu whose entries have group headings and separators.
    pub fn submenu_of(mut self, trigger: MenuItem, sub: SubMenu) -> Self {
        self.entries.push(Entry::Sub(trigger, sub.0));
        self
    }

    fn selectable(&self, ix: usize) -> bool {
        match self.entries.get(ix) {
            Some(Entry::Item(item)) => !item.disabled,
            Some(Entry::Sub(trigger, _)) => !trigger.disabled,
            Some(Entry::Buttons(items)) => items.iter().any(|item| !item.disabled),
            _ => false,
        }
    }

    /// Which buttons of the row at entry `ix` can be picked; `None` if it is no such row.
    fn button_columns(&self, ix: usize) -> Option<Vec<bool>> {
        match self.entries.get(ix) {
            Some(Entry::Buttons(items)) => Some(items.iter().map(|item| !item.disabled).collect()),
            _ => None,
        }
    }

    /// Moves the highlight inside a row of buttons; `false` where none is highlighted.
    fn step_column(&mut self, forward: bool) -> bool {
        let Some(columns) = self.selected.and_then(|ix| self.button_columns(ix)) else {
            return false;
        };
        if let Some(column) = step(&columns, Some(self.column), forward) {
            self.column = column;
        }
        true
    }

    fn selectable_rows(&self) -> Vec<bool> {
        (0..self.entries.len()).map(|ix| self.selectable(ix)).collect()
    }

    fn sub_entries(&self, entry: usize) -> &[Entry] {
        match self.entries.get(entry) {
            Some(Entry::Sub(_, entries)) => entries,
            _ => &[],
        }
    }

    fn sub_rows(&self, entry: usize) -> Vec<bool> {
        self.sub_entries(entry)
            .iter()
            .map(|entry| matches!(entry, Entry::Item(item) if !item.disabled))
            .collect()
    }

    fn item_at(&self, target: Target) -> Option<&MenuItem> {
        match target {
            Target::Main(ix) => match self.entries.get(ix) {
                Some(Entry::Item(item)) => Some(item),
                _ => None,
            },
            Target::Button(ix, j) => match self.entries.get(ix) {
                Some(Entry::Buttons(items)) => items.get(j),
                _ => None,
            },
            Target::Sub(ix, j) => match self.sub_entries(ix).get(j) {
                Some(Entry::Item(item)) => Some(item),
                _ => None,
            },
        }
    }

    /// Opens the submenu of entry `ix` (if it is one), its first item highlighted when the keys go into it.
    fn open_sub(&mut self, ix: usize, focused: bool) {
        if !matches!(self.entries.get(ix), Some(Entry::Sub(..))) {
            return;
        }
        let selected = if focused { step(&self.sub_rows(ix), None, true) } else { None };
        self.selected = Some(ix);
        self.sub = Some(OpenSub { entry: ix, selected, focused });
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.step_selection(true);
        cx.notify();
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.step_selection(false);
        cx.notify();
    }

    fn step_selection(&mut self, forward: bool) {
        match self.sub {
            Some(OpenSub { entry, selected, focused: true }) => {
                let selected = step(&self.sub_rows(entry), selected, forward);
                self.sub = Some(OpenSub { entry, selected, focused: true });
            }
            _ => {
                self.sub = None;
                self.selected = step(&self.selectable_rows(), self.selected, forward);
                // Into a row of buttons at the one highlighted last, or the next that can be picked.
                if let Some(columns) = self.selected.and_then(|ix| self.button_columns(ix))
                    && columns.get(self.column) != Some(&true)
                {
                    self.step_column(true);
                }
            }
        }
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.step_column(true) {
            cx.notify();
        } else if let Some(ix) = self.selected
            && self.sub.is_none_or(|sub| !sub.focused)
        {
            self.open_sub(ix, true);
            cx.notify();
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if let Some(sub) = self.sub.take() {
            self.selected = Some(sub.entry);
            cx.notify();
        } else if self.step_column(false) {
            cx.notify();
        }
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        match (self.sub, self.selected) {
            (Some(OpenSub { entry, selected: Some(j), focused: true }), _) => {
                self.activate(Target::Sub(entry, j), window, cx)
            }
            (Some(OpenSub { focused: true, .. }), _) => {}
            (_, Some(ix)) if self.button_columns(ix).is_some() => {
                self.activate(Target::Button(ix, self.column), window, cx)
            }
            (_, Some(ix)) => self.activate(Target::Main(ix), window, cx),
            _ => {}
        }
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
    }

    /// Closes it: its owner draws it on its way out ([`Menu::leave`]) as it was, highlight and open submenu included.
    fn close(&mut self, cx: &mut Context<Self>) {
        if self.closing.is_none() {
            cx.emit(DismissEvent);
        }
    }

    /// Starts its way out (`reveal`), from now on taking no input; its owner keeps it while [`Menu::shown`].
    fn leave(&mut self, cx: &mut Context<Self>) {
        self.closing = Some(cx.background_executor().now());
        cx.notify();
    }

    /// Whether a closed menu is still on its way out.
    fn shown(&self, cx: &App) -> bool {
        self.closing.is_none_or(|closing| leaving(closing, cx.background_executor().now(), cx).is_some())
    }

    /// Runs the item's action, then closes the menu unless the item keeps it open; a submenu's trigger opens it.
    fn activate(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing.is_some() {
            return;
        }
        if let Target::Main(ix) = target
            && matches!(self.entries.get(ix), Some(Entry::Sub(..)))
        {
            self.open_sub(ix, true);
            cx.notify();
            return;
        }
        let Some(item) = self.item_at(target).filter(|item| !item.disabled) else {
            return;
        };
        let (handler, keep_open) = (item.on_click.clone(), item.keep_open);
        if let Some(handler) = handler {
            handler(window, cx);
        }
        if keep_open {
            cx.notify();
            return;
        }
        self.close(cx);
    }

    fn on_row_hover(&mut self, target: Target, hovered: bool, window: &Window) {
        if self.closing.is_some() {
            return;
        }
        let keyboard = window.last_input_was_keyboard();
        match target {
            Target::Main(ix) if hovered => {
                if matches!(self.entries.get(ix), Some(Entry::Sub(..))) {
                    if self.sub.is_none_or(|sub| sub.entry != ix) {
                        self.open_sub(ix, false);
                    }
                } else {
                    self.sub = None;
                }
                self.selected = Some(ix);
            }
            Target::Main(ix) => {
                if self.selected == Some(ix) && !keyboard {
                    self.selected = None;
                }
            }
            Target::Button(ix, j) if hovered => {
                self.sub = None;
                self.selected = Some(ix);
                self.column = j;
            }
            Target::Button(ix, j) => {
                if self.selected == Some(ix) && self.column == j && !keyboard {
                    self.selected = None;
                }
            }
            Target::Sub(entry, j) => {
                if let Some(sub) = self.sub.as_mut().filter(|sub| sub.entry == entry) {
                    if hovered {
                        sub.selected = Some(j);
                    } else if sub.selected == Some(j) && !keyboard {
                        sub.selected = None;
                    }
                }
            }
        }
    }

    fn row(
        &self,
        target: Target,
        item: &MenuItem,
        selected: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = selected && !item.disabled;
        let muted = rgb(color::MUTED_FOREGROUND);
        let check = item.checked.is_some();
        // A destructive item's icon takes its colour, not `muted_foreground`.
        let text_colour = if item.destructive { color::DESTRUCTIVE } else { color::FOREGROUND };
        let icon_colour = if item.destructive { rgb(color::DESTRUCTIVE) } else { muted };
        let keys = item.keys.clone().map(|keys| {
            let font = font(fonts::SANS);
            // Widely tracked: 0.1 em.
            let line = tracked(&keys, font, text::XS.size, text::XS.line, text::XS.size * 0.1, window);
            div()
                .flex_none()
                .ml_auto()
                .text_color(if selected { rgb(color::FOREGROUND) } else { muted })
                .child(line)
        });
        let id: ElementId = match target {
            Target::Main(ix) => ("menu-item", ix).into(),
            Target::Button(_, j) => ("menu-button", j).into(),
            Target::Sub(_, j) => ("menu-sub-item", j).into(),
        };
        let row =
            div()
                .id(id)
                .role(Role::MenuItem)
                .aria_label(item.label.clone())
                .aria_selected(selected)
                .relative()
                .flex()
                .items_center()
                .gap(space(2.0))
                .rounded(radius::MD)
                .pl(space(if item.inset { 8.0 } else { 3.0 }))
                .pr(space(if check { 8.0 } else { 3.0 }))
                .py(space(1.5))
                .text_size(px(13.0))
                // 13 px text on 18 px lines (30 px items).
                .line_height(px(18.0))
                .text_color(rgb(text_colour))
                .when(selected, |this| this.bg(rgb(color::ACCENT)))
                .when(item.disabled, |this| this.opacity(DISABLED).cursor_not_allowed())
                .when(!item.disabled, |this| {
                    // Also radio and checkbox items: every item picks.
                    this.cursor_pointer()
                        .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                            this.on_row_hover(target, *hovered, window);
                            cx.notify();
                        }))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            window.prevent_default();
                            this.activate(target, window, cx);
                        }))
                })
                .children(item.icon.map(|glyph| {
                    div().flex().flex_none().text_color(icon_colour).child(icon(glyph, px(16.0)))
                }))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(item.dimmed, |this| this.text_color(muted))
                        .child(item.label.clone()),
                )
                .children(keys)
                .when(item.checked == Some(true), |this| {
                    this.child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right(space(2.0))
                            .flex()
                            .items_center()
                            .text_color(rgb(color::PRIMARY))
                            .child(icon(Icon::Check, px(14.0))),
                    )
                });
        row.a11y_disabled(item.disabled).test_support()
    }

    /// A row of buttons, as wide as the menu: each as wide as its label needs and an equal share of the rest.
    fn button_row(&self, ix: usize, items: &[MenuItem], cx: &mut Context<Self>) -> AnyElement {
        let buttons: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(j, item)| {
                let target = Target::Button(ix, j);
                let selected = self.selected == Some(ix) && self.column == j && !item.disabled;
                let (text_colour, icon_colour) = match (item.destructive, selected) {
                    (true, _) => (color::DESTRUCTIVE, color::DESTRUCTIVE),
                    (false, true) => (color::FOREGROUND, color::FOREGROUND),
                    (false, false) => (color::MUTED_FOREGROUND, color::FOREGROUND),
                };
                // The tooltip's own element: one hears the pointer come and go only once.
                let face = div()
                    .id("face")
                    .relative()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(space(1.0))
                    .px(space(1.0))
                    .py(space(1.5))
                    .children(item.icon.map(|glyph| {
                        div().flex().flex_none().text_color(rgb(icon_colour)).child(icon(glyph, px(18.0)))
                    }))
                    .child(div().whitespace_nowrap().child(item.label.clone()));
                let face = match item.keys.clone() {
                    Some(keys) => face.with_tip(Tip::new(item.label.clone()).keys(keys)),
                    None => face,
                };
                div()
                    .id(("menu-button", j))
                    .role(Role::MenuItem)
                    .aria_label(item.label.clone())
                    .aria_selected(selected)
                    .flex_auto()
                    .min_w(space(12.0))
                    .rounded(radius::MD)
                    .text_size(px(11.0))
                    .line_height(px(14.0))
                    .text_color(rgb(text_colour))
                    .when(selected, |this| this.bg(rgb(color::ACCENT)))
                    .when(item.disabled, |this| this.opacity(DISABLED).cursor_not_allowed())
                    .when(!item.disabled, |this| {
                        this.cursor_pointer()
                            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                                this.on_row_hover(target, *hovered, window);
                                cx.notify();
                            }))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                window.prevent_default();
                                this.activate(target, window, cx);
                            }))
                    })
                    .child(face)
                    .a11y_disabled(item.disabled)
                    .test_support()
            })
            .collect();
        div().id(("menu-buttons", ix)).role(Role::Group).flex().children(buttons).into_any_element()
    }

    /// A submenu's trigger and, while open, its entries beside it (the trigger: label, hint and caret spread over the
    /// row; in a context menu, with an icon or by [`MenuItem::item_look`], an item's look, so it lines up with the items
    /// around it). The entries
    /// open at the trigger's right, 3 px up, and at its left where the window has no room on the right (the layout menu
    /// at the window's right edge): beside the menu, never over it. Taller than the window, they scroll.
    fn sub_row(
        &self,
        ix: usize,
        trigger: &MenuItem,
        entries: &[Entry],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.sub.filter(|sub| sub.entry == ix);
        let highlighted = (self.selected == Some(ix) || open.is_some()) && !trigger.disabled;
        let muted = rgb(color::MUTED_FOREGROUND);
        let placed = self.sub_triggers.borrow().get(&ix).copied();
        let content = open.zip(placed).map(|(sub, trigger_bounds)| {
            let rows: Vec<_> = entries
                .iter()
                .enumerate()
                .map(|(j, entry)| match entry {
                    Entry::Item(item) => self
                        .row(Target::Sub(ix, j), item, sub.selected == Some(j), window, cx)
                        .into_any_element(),
                    Entry::Heading(label) => caption(("menu-sub-heading", j).into(), label, 1.5),
                    Entry::Label(label) => caption(("menu-sub-label", j).into(), label, 3.0),
                    Entry::Separator => separator(("menu-sub-separator", j).into(), entries.get(j + 1)),
                    Entry::Sub(..) | Entry::Buttons(_) => div().into_any_element(),
                })
                .collect();
            let context = self.context;
            let shadows = if context { shadow_2xl() } else { ring_and_shadow_lg() };
            // Painted over everything and out of the menu's clip, beside the trigger.
            let beside = Bounds { origin: trigger_bounds.origin - point(px(0.0), px(3.0)), ..trigger_bounds };
            // Out of the row's flow, which would otherwise make room for it.
            let sub_delta = self.revealed_sub.map_or(1.0, |(_, opened)| progress(opened, Instant::now(), cx));
            let closing = self.closing.map(|closing| leaving(closing, cx.background_executor().now(), cx));
            let side = self.sub_side.clone();
            let placed = side.clone();
            let drawn = self.sub_bounds.clone();
            div().absolute().child(
                deferred(
                    Positioner::side(beside)
                        .placement(Placement::Right)
                        .align(Align::Start)
                        .margin(px(8.0))
                        .on_position(move |position| {
                            placed.set(position.placement.unwrap_or(Placement::Right))
                        })
                        .child(
                            div()
                                .id(("menu-sub", ix))
                                .role(Role::Menu)
                                .aria_label(trigger.label.clone())
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .flex()
                                .flex_col()
                                .min_w(space(if context { 40.0 } else { 24.0 }))
                                .max_w(max_width(window))
                                .max_h(window.viewport_size().height - px(16.0))
                                .overflow_y_scroll()
                                .restrict_scroll_to_axis()
                                .p(space(1.0))
                                .rounded(radius::LG)
                                .when(context, |this| this.border_1().border_color(rgb(color::INPUT)))
                                .bg(rgb(color::POPOVER))
                                .text_color(rgb(color::FOREGROUND))
                                .child(
                                    canvas(move |bounds, _, _| drawn.set(Some(bounds)), |_, _, _, _| {})
                                        .absolute()
                                        .inset_0(),
                                )
                                .children(rows)
                                .map(|this| match closing {
                                    Some(delta) => zoom_in(
                                        this,
                                        origin(side.get(), Align::Start),
                                        &shadows,
                                        delta.unwrap_or(0.0),
                                    ),
                                    None if context => {
                                        zoom_in(this, origin(side.get(), Align::Start), &shadows, sub_delta)
                                    }
                                    None => reveal(this, side.get(), Align::Start, &shadows, sub_delta),
                                })
                                .test_support(),
                        ),
                )
                .with_priority(gpui_kit::base::POPUP_PRIORITY + 2),
            )
        });
        let record = self.sub_triggers.clone();
        let item_look = self.context || trigger.icon.is_some() || trigger.item_look;
        div()
            .id(("menu-sub-trigger", ix))
            .role(Role::MenuItem)
            .aria_label(trigger.label.clone())
            .aria_expanded(open.is_some())
            .aria_selected(highlighted)
            .relative()
            .flex()
            .items_center()
            .rounded(radius::MD)
            .map(|this| {
                if item_look {
                    // The item's look.
                    this.gap(space(2.0))
                        .px(space(3.0))
                        .py(space(1.5))
                        .text_size(px(13.0))
                        .line_height(px(18.0))
                        .when(!trigger.disabled, |this| this.cursor_pointer())
                } else {
                    this.justify_between()
                        .gap(space(6.0))
                        .px(space(1.5))
                        .py(space(1.0))
                        .text(text::SM)
                        .cursor_default()
                }
            })
            .when(highlighted, |this| this.bg(rgb(color::ACCENT)))
            .when(trigger.disabled, |this| this.opacity(DISABLED).cursor_not_allowed())
            .when(!trigger.disabled, |this| {
                this.on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                    this.on_row_hover(Target::Main(ix), *hovered, window);
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.open_sub(ix, false);
                    cx.notify();
                }))
            })
            .children(
                trigger
                    .icon
                    .map(|glyph| div().flex().flex_none().text_color(muted).child(icon(glyph, px(16.0)))),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(trigger.dimmed, |this| this.text_color(muted))
                    .child(trigger.label.clone()),
            )
            .children(
                trigger
                    .hint
                    .clone()
                    .map(|hint| div().flex_none().ml_auto().text(text::XS).text_color(muted).child(hint)),
            )
            .child(
                div()
                    .flex_none()
                    // After a hint, right beside it.
                    .when(!(item_look && trigger.hint.is_some()), |this| this.ml_auto())
                    .flex()
                    .child(icon(Icon::CaretRight, px(16.0))),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        record.borrow_mut().insert(ix, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(content)
            .a11y_disabled(trigger.disabled)
            .test_support()
            .into_any_element()
    }
}

/// A group heading or label, `inset` spacing steps from the left (1.5 and 3): medium `text::XS` in `muted_foreground`.
fn caption(id: ElementId, label: &SharedString, inset: f32) -> AnyElement {
    div()
        .id(id)
        .role(Role::Label)
        .aria_value(label.clone())
        .px(space(inset))
        .py(space(1.0))
        .text(text::XS)
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(label.clone())
        .test_support()
        .into_any_element()
}

/// A 1 px line in `border` across the menu: out to its edges, or where it starts a group under a heading (`next`),
/// as far in as the heading's text.
fn separator(id: ElementId, next: Option<&Entry>) -> AnyElement {
    let inset = if matches!(next, Some(Entry::Heading(_))) { space(1.5) } else { space(-1.0) };
    div().id(id).mx(inset).my(space(1.0)).h(px(1.0)).bg(rgb(color::BORDER)).into_any_element()
}

/// The selectable row after `from` (the first one from `None`), wrapping round; `forward` false goes up.
fn step(selectable: &[bool], from: Option<usize>, forward: bool) -> Option<usize> {
    let count = selectable.len();
    let start = match (from, forward) {
        (Some(ix), _) => ix,
        (None, true) => count.checked_sub(1)?,
        (None, false) => 0,
    };
    (1..=count)
        .map(|offset| if forward { (start + offset) % count } else { (start + count - offset) % count })
        .find(|&ix| selectable[ix])
}

/// The menu's large shadow ([`shadow::xxl`]).
pub(super) fn shadow_2xl() -> Vec<BoxShadow> {
    shadow::xxl()
}

/// A submenu's shadow ([`shadow::lg`]) and 1 px ring in `foreground` at 10 %.
fn ring_and_shadow_lg() -> Vec<BoxShadow> {
    let mut shadows = vec![shadow::ring()];
    shadows.extend(shadow::lg());
    shadows
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // How far the menu and an open submenu are into their opening (`reveal`), from when each was opened.
        let now = Instant::now();
        let open_sub = self.sub.map(|sub| sub.entry);
        if open_sub != self.revealed_sub.map(|(entry, _)| entry) {
            self.revealed_sub = open_sub.map(|entry| (entry, now));
        }
        let delta = progress(self.opened, now, cx);
        let sub_delta = self.revealed_sub.map_or(1.0, |(_, opened)| progress(opened, now, cx));
        // On its way out (no slide), the submenu with it; gone, it draws nothing that takes input.
        let closing =
            self.closing.map(|closing| leaving(closing, cx.background_executor().now(), cx).unwrap_or(0.0));
        if closing == Some(0.0) {
            return div().into_any_element();
        }
        if self.sub.is_none() {
            self.sub_bounds.set(None);
        }
        if delta < 1.0 || sub_delta < 1.0 || closing.is_some() {
            window.request_animation_frame();
        }
        let rows: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| match entry {
                Entry::Heading(label) => caption(("menu-heading", ix).into(), label, 1.5),
                Entry::Label(label) => caption(("menu-label", ix).into(), label, 3.0),
                Entry::Sub(trigger, entries) => self.sub_row(ix, trigger, entries, window, cx),
                Entry::Buttons(items) => self.button_row(ix, items, cx),
                Entry::Separator => separator(("menu-separator", ix).into(), self.entries.get(ix + 1)),
                Entry::Item(item) => {
                    self.row(Target::Main(ix), item, self.selected == Some(ix), window, cx).into_any_element()
                }
            })
            .collect();
        div()
            .id("menu")
            .role(Role::Menu)
            .when_some(self.label.clone(), |this, label| this.aria_label(label))
            .key_context("PopupMenu")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, window, cx| {
                if !this.sub_bounds.get().is_some_and(|sub| sub.contains(&e.position)) {
                    this.cancel(&Cancel, window, cx);
                }
            }))
            // Kept from a popover the menu opened in (a select in a form), which would close on it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .occlude()
            .flex()
            .flex_col()
            .min_w(self.min_width)
            // A dropdown's is that of its place ([`placed`]), which may be as wide as its trigger.
            .when(self.context, |this| this.max_w(max_width(window)))
            // A dropdown's is the room beside its trigger ([`MenuTrigger`]).
            .min_h_0()
            .max_h(window.viewport_size().height - EDGE - EDGE)
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .p(space(1.0))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::INPUT))
            .bg(rgb(color::POPOVER))
            .text_color(rgb(color::FOREGROUND))
            .children(rows)
            .map(|this| match closing {
                Some(delta) => zoom_in(this, origin(self.side.get(), self.align), &shadow_2xl(), delta),
                None if self.context => {
                    zoom_in(this, origin(self.side.get(), self.align), &shadow_2xl(), delta)
                }
                None => reveal(this, self.side.get(), self.align, &shadow_2xl(), delta),
            })
            .test_support()
            .into_any_element()
    }
}

/// The width a menu takes at most: what is longer (the title of a cue) is cut off.
const MAX_WIDTH: Pixels = px(400.0);

/// [`MAX_WIDTH`], less where the window is narrower.
fn max_width(window: &Window) -> Pixels {
    MAX_WIDTH.min(window.viewport_size().width - EDGE - EDGE)
}

/// The gap between a dropdown and its trigger.
const GAP: Pixels = px(4.0);

/// The height a dropdown on `placement`'s side of `trigger` may take: the room on that side, or the other side's
/// where the menu (`full` tall when it was last laid out) fits only there or its own side has next to no room
/// ([`LEAST_ROOM`]). gpui-base's positioner takes the preferred
/// side for a menu that fits its room and the gap (it does not count the gap), else the other side where it fits
/// there; so the other side's room is given only where the menu is taller than that, and the menu then fits there.
/// `None` beside the trigger (left or right), where the menu is only kept inside the window.
fn fitted(placement: Placement, trigger: Bounds<Pixels>, full: Pixels, window: &Window) -> Option<Pixels> {
    let other = match placement {
        Placement::Bottom => Placement::Top,
        Placement::Top => Placement::Bottom,
        Placement::Left | Placement::Right => return None,
    };
    let (height, frame) = (window.viewport_size().height, window_frame(window));
    Some(choose_room(
        room(placement, trigger, GAP, height, frame),
        room(other, trigger, GAP, height, frame),
        full,
    ))
}

/// Less room than this on a menu's own side (about three items) is no room: the menu takes the other side where
/// that has more.
const LEAST_ROOM: Pixels = px(96.0);

/// [`fitted`]'s choice between the room on the menu's own side and on the other.
fn choose_room(own: Pixels, other: Pixels, full: Pixels) -> Pixels {
    let fits_only_there = full > own + GAP && full <= other;
    let none_here = own < LEAST_ROOM && other > own + GAP;
    if fits_only_there || none_here { other } else { own }
}

/// A button that opens a [`Menu`], below it, on the side `anchor` names.
pub trait MenuExt {
    /// `build` fills the menu each time it opens, so it can read the current state.
    fn menu(
        self,
        anchor: Anchor,
        build: impl Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu + 'static,
    ) -> MenuTrigger;
}

impl MenuExt for Button {
    fn menu(
        mut self,
        anchor: Anchor,
        build: impl Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu + 'static,
    ) -> MenuTrigger {
        let id = self.interactivity().element_id.clone().unwrap_or_else(|| 0.into());
        MenuTrigger {
            id: SharedString::from(format!("menu:{id:?}")).into(),
            anchor,
            trigger: self,
            build: Rc::new(build),
            stretch: false,
            fit: false,
        }
    }
}

#[derive(Default)]
struct MenuState {
    menu: Option<Entity<Menu>>,
    /// The menu closed last, while it is on its way out: drawn where it was, outside the popover.
    leaving: Option<Entity<Menu>>,
    /// The trigger's bounds in the last frame.
    trigger: Rc<Cell<Option<Bounds<Pixels>>>>,
}

#[derive(IntoElement)]
pub struct MenuTrigger {
    id: ElementId,
    anchor: Anchor,
    trigger: Button,
    build: Builder,
    stretch: bool,
    fit: bool,
}

impl MenuTrigger {
    /// The menu is at least as wide as the trigger, its own padding and border around that (a select).
    pub fn fit_trigger(mut self) -> Self {
        self.fit = true;
        self
    }

    /// The trigger fills its place (a select in a form).
    pub fn stretch(mut self) -> Self {
        self.stretch = true;
        self
    }

    /// A select one step lower (`space(7)`), to sit in a row of such fields without making it taller.
    pub fn compact(mut self) -> Self {
        self.trigger = self.trigger.min_h(space(7.0));
        self
    }
}

impl RenderOnce for MenuTrigger {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| MenuState::default());
        let build = self.build;
        let (placement, align) = side_of(self.anchor);
        let fit = self.fit;
        let trigger = state.read(cx).trigger.clone();
        let placed_trigger = trigger.clone();
        let kept = state.clone();
        let measured = trigger.clone();
        let popover = Popover::new(SharedString::from(format!("popover:{}", self.id)))
            .appearance(false)
            .overlay_closable(false)
            .anchor(self.anchor)
            .when(self.stretch, |this| {
                this.trigger_style(StyleRefinement::default().w_full().min_w_0().flex_1())
            })
            .trigger(self.trigger)
            .content(move |_, window, cx| {
                // The content closure runs on every frame, the menu is made once per opening.
                let menu = match state.read(cx).menu.clone() {
                    Some(menu) => menu,
                    None => {
                        let menu = Menu::with_builder(build.clone(), window, cx);
                        menu.update(cx, |menu, _| {
                            menu.side.set(placement);
                            menu.align = align;
                        });
                        state.update(cx, |state, _| state.menu = Some(menu.clone()));
                        menu.focus_handle(cx).focus(window, cx);
                        // Held weakly: the subscription lives as long as the menu, which the state owns.
                        let popover = cx.entity().downgrade();
                        let state = state.downgrade();
                        window
                            .subscribe(&menu, cx, move |menu, _: &DismissEvent, window, cx| {
                                if let Some(popover) = popover.upgrade() {
                                    popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                                }
                                let still = !cx.reduce_motion();
                                let _ = state.update(cx, |state, cx| {
                                    if state.menu.as_ref() == Some(&menu) {
                                        state.menu = None;
                                        state.leaving = still.then(|| menu.clone());
                                        cx.notify();
                                    }
                                });
                                menu.update(cx, |menu, cx| menu.leave(cx));
                            })
                            .detach();
                        menu
                    }
                };
                div().children(placed(menu, trigger.get(), placement, align, fit, window, cx))
            });
        // A closed menu on its way out, where it was; gone, it is dropped.
        let leaving = kept.read(cx).leaving.clone();
        let leaving = leaving.filter(|menu| {
            let shown = menu.read(cx).shown(cx);
            if !shown {
                kept.update(cx, |state, _| state.leaving = None);
            }
            shown
        });
        if leaving.is_some() {
            window.request_animation_frame();
        }
        let leaving =
            leaving.and_then(|menu| placed(menu, placed_trigger.get(), placement, align, fit, window, cx));
        // The content is drawn deferred, so this wrapper has the trigger's bounds.
        div()
            .relative()
            .flex()
            .min_w_0()
            .when(self.stretch, |this| this.w_full().flex_1())
            .child(popover)
            .children(leaving)
            .child(
                canvas(move |bounds, _, _| measured.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0(),
            )
    }
}

/// A dropdown's `menu` placed beside its `trigger` (`None` before the trigger was drawn): open, or on its way out; with
/// `fit`, at least as wide as the trigger plus the menu's padding and border ([`MenuTrigger::fit_trigger`]).
///
/// The popover only clamps its content into the window, over the trigger where there is no room on its side. The menu
/// stays on its side and is never taller than the room there, scrolling, unless all of it fits on the other side and
/// not on its own, or its side has next to no room: then it opens there, as a select low in the window does.
fn placed(
    menu: Entity<Menu>,
    trigger: Option<Bounds<Pixels>>,
    placement: Placement,
    align: Align,
    fit: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let bounds = trigger?;
    let full = menu.read(cx).full_height();
    let room = fitted(placement, bounds, full, window);
    let side = menu.read(cx).side.clone();
    // The menu's padding and border on both sides.
    let least = if fit { bounds.size.width + space(2.0) + px(2.0) } else { px(0.0) };
    Some(
        deferred(
            Positioner::side(bounds)
                .placement(placement)
                .align(align)
                .offset(GAP)
                .margin(EDGE)
                .on_position(move |position| side.set(position.placement.unwrap_or(placement)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .when_some(room, |this, room| this.max_h(room))
                        .max_w(max_width(window).max(least))
                        .min_w(least)
                        .child(menu),
                ),
        )
        .with_priority(gpui_kit::base::POPUP_PRIORITY + 1)
        .into_any_element(),
    )
}

/// An area with a context menu (at least 224 px wide unless [`Menu::min_width`] says otherwise): a right click in it
/// opens the menu `build` fills, at the pointer (2 px to its right, its top at the pointer; on the left where the right
/// has no room, kept inside the window). Children see the click first (bubbling), so a row can select itself before the
/// menu reads the selection. As each system's context menus do, it opens on the button's release on Windows and on its
/// press elsewhere; another right click moves it there. Esc, a click outside or a choice close it; the focus goes back
/// where it was unless something else took it meanwhile (a dialog the choice opened, a field clicked). It and its
/// submenus fade in growing from 95 % without a slide, where a dropdown also slides out of its trigger's side; both
/// close fading out shrinking to 95 % (`widgets::reveal`).
#[derive(IntoElement)]
pub struct ContextMenu {
    id: ElementId,
    enabled: bool,
    build: Builder,
    base: Div,
    /// Open at this point this frame ([`ContextMenu::open_at`]).
    open_at: Option<Point<Pixels>>,
    /// Where a right press opens nothing ([`ContextMenu::except`]).
    except: Option<Except>,
}

/// Whether a right press at this point (window coordinates) opens nothing.
type Except = Rc<dyn Fn(Point<Pixels>) -> bool>;

/// A [`ContextMenu`] area; style it and give it its children as a `div`.
pub fn context_menu(
    id: impl Into<ElementId>,
    build: impl Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu + 'static,
) -> ContextMenu {
    ContextMenu {
        id: id.into(),
        enabled: true,
        build: Rc::new(build),
        base: div(),
        open_at: None,
        except: None,
    }
}

impl ContextMenu {
    /// Opens the menu at `at` (window coordinates) as if right-clicked there: the Menu key's way in. Given for one
    /// frame only.
    pub fn open_at(mut self, at: Option<Point<Pixels>>) -> Self {
        self.open_at = at;
        self
    }

    /// Whether a right click opens the menu (`disabled` on the trigger); turned off, an open one closes.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Where in the area a right press opens nothing (`except` gets its place in window coordinates); one already open
    /// closes, as on any press outside it.
    pub fn except(mut self, except: impl Fn(Point<Pixels>) -> bool + 'static) -> Self {
        self.except = Some(Rc::new(except));
        self
    }
}

impl Styled for ContextMenu {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for ContextMenu {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

#[derive(Default)]
struct ContextState {
    /// The open menu and the pointer it opened at.
    menu: Option<(Entity<Menu>, Point<Pixels>)>,
    /// The menu closed last, while it is on its way out, and where it was.
    leaving: Option<(Entity<Menu>, Point<Pixels>)>,
    /// What had the focus before the menu opened.
    restore: Option<FocusHandle>,
    /// A right press in the area while the menu is open: the menu moves there. Until it does (on the release on
    /// Windows) the open one stays, so it never vanishes in between, and its closing on the press (a press outside it)
    /// is ignored.
    moving: bool,
    /// The last right press in the area was where none opens ([`ContextMenu::except`]).
    refused: bool,
}

/// Opens the context menu of `state` at `at`. In place of one already open it is shown at once, without fading in:
/// it looks as if the menu moved there.
fn open_context(
    state: &Entity<ContextState>,
    build: &Builder,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let menu = Menu::with_builder_context(build.clone(), window, cx);
    let open = state.read(cx).menu.is_some();
    if open {
        menu.update(cx, |menu, _| menu.opened = Instant::now() - super::reveal::DURATION);
    }
    // The one before an open menu, not that menu's.
    let restore = if open { state.read(cx).restore.clone() } else { window.focused(cx) };
    state.update(cx, |state, _| {
        *state = ContextState {
            menu: Some((menu.clone(), at)),
            restore,
            moving: false,
            refused: false,
            leaving: state.leaving.take(),
        }
    });
    menu.focus_handle(cx).focus(window, cx);
    let state = state.downgrade();
    let focus = menu.focus_handle(cx);
    let dismissed = menu.downgrade();
    window
        .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
            // A menu replaced by another closes later than the new one opens, and one about to move closes on the
            // press that moves it: both leave the state alone.
            let Some(restore) = state
                .update(cx, |state, cx| {
                    let current = state.menu.as_ref().is_some_and(|(menu, _)| menu.downgrade() == dismissed);
                    (current && !state.moving).then(|| {
                        leave(state, cx);
                        state.restore.take()
                    })
                })
                .ok()
                .flatten()
            else {
                return;
            };
            give_back(restore, focus.clone(), window, cx);
        })
        .detach();
}

/// Closes the open context menu of `state`: it is drawn on its way out until it is gone.
fn leave(state: &mut ContextState, cx: &mut Context<ContextState>) {
    let Some((menu, at)) = state.menu.take() else {
        return;
    };
    menu.update(cx, |menu, cx| menu.leave(cx));
    state.leaving = (!cx.reduce_motion()).then_some((menu, at));
    cx.notify();
}

/// Gives the focus back to `restore` once the closing is done, unless something other than the closed menu (`menu`)
/// took it meanwhile.
fn give_back(restore: Option<FocusHandle>, menu: FocusHandle, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let focused = window.focused(cx);
        if (focused.is_none() || focused.as_ref() == Some(&menu))
            && let Some(restore) = restore
        {
            restore.focus(window, cx);
        }
    });
}

impl RenderOnce for ContextMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| ContextState::default());
        if !self.enabled && state.read(cx).menu.is_some() {
            state.update(cx, |state, _| {
                state.menu = None;
                state.moving = false;
            });
        }
        if let Some(at) = self.open_at.filter(|_| self.enabled) {
            let (state, build) = (state.clone(), self.build.clone());
            // Not while the frame is being built: opening focuses the menu and listens for its closing.
            window.defer(cx, move |window, cx| open_context(&state, &build, at, window, cx));
        }
        let open = state.read(cx).menu.clone();
        let (build, enabled, except) = (self.build, self.enabled, self.except);
        let opener = {
            let state = state.clone();
            move |position: Point<Pixels>, window: &mut Window, cx: &mut App| {
                let refused = state.update(cx, |state, _| std::mem::take(&mut state.refused));
                if enabled && !refused {
                    open_context(&state, &build, position, window, cx);
                }
            }
        };
        let at_pointer = |(menu, at): (Entity<Menu>, Point<Pixels>), cx: &mut App| {
            let side = menu.read(cx).side.clone();
            deferred(
                Positioner::side(Bounds { origin: at, size: gpui_kit::Size::default() })
                    .placement(Placement::Right)
                    .align(Align::Start)
                    .offset(px(2.0))
                    .margin(EDGE)
                    .on_position(move |position| side.set(position.placement.unwrap_or(Placement::Right)))
                    .child(div().flex().flex_col().child(menu)),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY + 1)
        };
        let menu = open.map(|open| at_pointer(open, cx));
        // A closed menu on its way out, where it was; gone, it is dropped.
        let leaving = state.read(cx).leaving.clone().filter(|(menu, _)| {
            let shown = menu.read(cx).shown(cx);
            if !shown {
                state.update(cx, |state, _| state.leaving = None);
            }
            shown
        });
        if leaving.is_some() {
            window.request_animation_frame();
        }
        let leaving = leaving.map(|leaving| at_pointer(leaving, cx));
        // Before the menu hears the press (outside it, a press closes it): the menu is to move, unless none opens
        // there. Not over the menu, which covers the area's hitbox there.
        let marker = state.clone();
        let base = self.base.id(self.id).capture_any_mouse_down(move |e: &MouseDownEvent, _, cx| {
            if enabled && e.button == MouseButton::Right {
                let refused = except.as_ref().is_some_and(|except| except(e.position));
                marker.update(cx, |state, _| {
                    state.refused = refused;
                    state.moving = !refused && state.menu.is_some();
                });
            }
        });
        let base = if cfg!(windows) {
            // Released outside the area, the menu that was to move closes instead.
            let left = state.clone();
            base.on_mouse_up(MouseButton::Right, move |e: &MouseUpEvent, window, cx| {
                opener(e.position, window, cx)
            })
            .on_mouse_up_out(MouseButton::Right, move |_, window, cx| {
                left.update(cx, |state, _| state.refused = false);
                if !left.read(cx).moving {
                    return;
                }
                let (menu, restore) = left.update(cx, |state, cx| {
                    state.moving = false;
                    let menu = state.menu.as_ref().map(|(menu, _)| menu.focus_handle(cx));
                    leave(state, cx);
                    (menu, state.restore.take())
                });
                if let Some(menu) = menu {
                    give_back(restore, menu, window, cx);
                }
            })
        } else {
            base.on_mouse_down(MouseButton::Right, move |e: &MouseDownEvent, window, cx| {
                opener(e.position, window, cx)
            })
        };
        base.children(menu).children(leaving).test_support()
    }
}

/// The side of the trigger a menu or popover opens on and how it lines up with it, from the popover's `anchor` (the menu's own
/// corner: `TopLeft` opens below, left-aligned).
pub(super) fn side_of(anchor: Anchor) -> (Placement, Align) {
    match anchor {
        Anchor::TopLeft => (Placement::Bottom, Align::Start),
        Anchor::TopCenter => (Placement::Bottom, Align::Center),
        Anchor::TopRight => (Placement::Bottom, Align::End),
        Anchor::BottomLeft => (Placement::Top, Align::Start),
        Anchor::BottomCenter => (Placement::Top, Align::Center),
        Anchor::BottomRight => (Placement::Top, Align::End),
        Anchor::LeftCenter => (Placement::Right, Align::Center),
        Anchor::RightCenter => (Placement::Left, Align::Center),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEM: bool = true;
    const NOT: bool = false;

    #[test]
    fn keys_skip_headings_separators_and_disabled_items_and_wrap() {
        // heading, item, disabled item, separator, item
        let rows = [NOT, ITEM, NOT, NOT, ITEM];
        assert_eq!(step(&rows, None, true), Some(1));
        assert_eq!(step(&rows, Some(1), true), Some(4));
        assert_eq!(step(&rows, Some(4), true), Some(1));
        assert_eq!(step(&rows, None, false), Some(4));
        assert_eq!(step(&rows, Some(4), false), Some(1));
        assert_eq!(step(&rows, Some(1), false), Some(4));
        assert_eq!(step(&[NOT, NOT], None, true), None);
        assert_eq!(step(&[], None, true), None);
    }

    struct Host {
        menu: Entity<Menu>,
        /// The menu at the window's right edge, as the layout menu is.
        at_right: bool,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().flex().when(self.at_right, |this| this.justify_end()).child(self.menu.clone())
        }
    }

    /// A label, a submenu of two radio items that keep the menu open, a separator and an item.
    fn host(
        cx: &mut gpui_kit::TestAppContext,
        picked: Rc<std::cell::Cell<usize>>,
    ) -> gpui_kit::WindowHandle<Host> {
        crate::theme::init_test(cx);
        cx.add_window(move |window, cx| {
            let menu = Menu::build(window, cx, move |menu, _, _| {
                let radio = |i: usize| {
                    let picked = picked.clone();
                    MenuItem::new(format!("choice {i}"))
                        .checked(i == 0)
                        .keep_open()
                        .on_click(move |_, _| picked.set(i))
                };
                menu.label("Panels")
                    .submenu(MenuItem::new("Cue list").hint("hidden").dimmed(true), vec![radio(0), radio(1)])
                    .separator()
                    .item(MenuItem::new("Reset"))
            });
            Host { menu, at_right: false }
        })
    }

    /// A closed menu stays drawn on its way out but takes no input, and is gone after its 100 ms.
    #[gpui_kit::test]
    fn a_closed_menu_takes_no_input_on_its_way_out(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let picked = Rc::new(std::cell::Cell::new(0));
        let window = host(cx, picked.clone());
        let menu = window.update(cx, |host, _, _| host.menu.clone()).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            menu.update(cx, |menu, cx| {
                menu.leave(cx);
                menu.activate(Target::Sub(1, 1), window, cx);
                menu.on_row_hover(Target::Main(3), true, window);
                assert_eq!(menu.selected, None, "no highlight follows the pointer");
            });
            assert_eq!(picked.get(), 0, "no item runs");
            window.render_frame(cx);
            assert!(window.try_find("menu").is_some(), "drawn on its way out");
        })
        .unwrap();
        cx.executor().advance_clock(super::super::reveal::DURATION);
        cx.update_window(window.into(), |_, window, cx| {
            assert!(!menu.read(cx).shown(cx));
            window.render_frame(cx);
            assert!(window.try_find("menu").is_none(), "gone");
        })
        .unwrap();
    }

    /// Opens the submenu and gives the bounds of its trigger and its items.
    fn open_submenu(
        cx: &mut gpui_kit::TestAppContext,
        at_right: bool,
    ) -> (gpui_kit::Bounds<Pixels>, gpui_kit::Bounds<Pixels>) {
        use gpui_kit::test::TestWindowExt;
        let window = host(cx, Rc::default());
        // Where it rests, not where its opening slides it from.
        cx.update(|cx| cx.set_reduce_motion(true));
        window.update(cx, |host, _, _| host.at_right = at_right).unwrap();
        let menu = window.update(cx, |host, _, _| host.menu.clone()).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            menu.update(cx, |menu, _| menu.open_sub(1, false));
            window.render_frame(cx);
            (window.find(("menu-sub-trigger", 1usize)).bounds(), window.find(("menu-sub", 1usize)).bounds())
        })
        .unwrap()
    }

    /// The items open beside their trigger: at its right, or at its left where the window has no room on the right;
    /// never over the menu.
    #[gpui_kit::test]
    fn submenus_open_beside_the_menu(cx: &mut gpui_kit::TestAppContext) {
        let (trigger, items) = open_submenu(cx, false);
        assert!(items.left() >= trigger.right(), "at the right: {items:?} beside {trigger:?}");
        assert_eq!(items.top(), trigger.top() - px(3.0), "3 px up (alignOffset)");
        let (trigger, items) = open_submenu(cx, true);
        assert!(items.right() <= trigger.left(), "at the left: {items:?} beside {trigger:?}");
    }

    /// A click on the trigger opens the items, a click on an item picks it.
    #[gpui_kit::test]
    fn submenu_items_take_clicks(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let picked = Rc::new(std::cell::Cell::new(usize::MAX));
        let window = host(cx, picked.clone());
        cx.update(|cx| cx.set_reduce_motion(true));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("menu-sub-trigger", 1usize), cx);
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.click(("menu-sub-item", 1usize), cx);
        })
        .unwrap();
        assert_eq!(picked.get(), 1);
    }

    /// Right opens the submenu with its first item, Down moves in it, Enter picks and keeps it open, Left closes it.
    #[gpui_kit::test]
    fn submenus_follow_the_keys(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let picked = Rc::new(std::cell::Cell::new(usize::MAX));
        let window = host(cx, picked.clone());
        let menu = window.update(cx, |host, _, _| host.menu.clone()).unwrap();
        let frame = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                (
                    window.try_find(("menu-sub", 1usize)).is_some(),
                    window.try_find(("menu-sub-item", 1usize)).is_some(),
                )
            })
            .unwrap()
        };
        assert_eq!(frame(cx), (false, false));
        cx.update_window(window.into(), |_, window, cx| {
            menu.update(cx, |menu, cx| {
                menu.select_down(&SelectDown, window, cx);
                assert_eq!(menu.selected, Some(1), "the label is skipped");
                menu.select_right(&SelectRight, window, cx);
                assert_eq!(menu.sub, Some(OpenSub { entry: 1, selected: Some(0), focused: true }));
                menu.select_down(&SelectDown, window, cx);
                menu.confirm(&Confirm { secondary: false }, window, cx);
            });
        })
        .unwrap();
        assert_eq!(picked.get(), 1);
        assert_eq!(frame(cx), (true, true), "still open after a choice");
        cx.update_window(window.into(), |_, window, cx| {
            menu.update(cx, |menu, cx| {
                menu.select_left(&SelectLeft, window, cx);
                assert_eq!((menu.sub, menu.selected), (None, Some(1)));
                menu.select_down(&SelectDown, window, cx);
                assert_eq!(menu.selected, Some(3), "the separator is skipped");
            });
        })
        .unwrap();
        assert_eq!(frame(cx), (false, false));
    }

    /// A row of buttons is one entry for Up and Down; Left and Right move in it, past what is disabled; Enter and a
    /// click pick a button.
    #[gpui_kit::test]
    fn a_row_of_buttons_follows_the_keys_and_the_pointer(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let picked = Rc::new(std::cell::Cell::new(usize::MAX));
        let window = host(cx, Rc::default());
        let menu = {
            let picked = picked.clone();
            cx.update_window(window.into(), |_, window, cx| {
                Menu::build(window, cx, move |menu, _, _| {
                    let button = |n: usize| {
                        let picked = picked.clone();
                        MenuItem::new(format!("Button {n}"))
                            .icon(Icon::Copy)
                            .keys("Ctrl + C")
                            .keep_open()
                            .on_click(move |_, _| picked.set(n))
                    };
                    menu.buttons(vec![button(0).disabled(true), button(1), button(2)])
                        .separator()
                        .item(MenuItem::new("Below"))
                })
            })
            .unwrap()
        };
        window.update(cx, |host, _, _| host.menu = menu.clone()).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            menu.update(cx, |menu, cx| {
                menu.select_down(&SelectDown, window, cx);
                assert_eq!((menu.selected, menu.column), (Some(0), 1), "past the disabled one");
                menu.select_right(&SelectRight, window, cx);
                assert_eq!((menu.selected, menu.column), (Some(0), 2));
                menu.confirm(&Confirm { secondary: false }, window, cx);
                menu.select_right(&SelectRight, window, cx);
                assert_eq!(menu.column, 1, "round, past the disabled one");
                menu.select_left(&SelectLeft, window, cx);
                assert_eq!(menu.column, 2);
                menu.select_down(&SelectDown, window, cx);
                assert_eq!(menu.selected, Some(2), "the row is one entry");
                menu.select_up(&SelectUp, window, cx);
                assert_eq!((menu.selected, menu.column), (Some(0), 2), "back at the same button");
            });
            assert_eq!(picked.get(), 2);
            window.refresh();
            window.render_frame(cx);
            window.click(("menu-button", 1usize), cx);
            assert_eq!(picked.get(), 1);
            window.click(("menu-button", 0usize), cx);
            assert_eq!(picked.get(), 1, "disabled");
        })
        .unwrap();
    }

    struct TriggerHost {
        at_bottom: bool,
        items: usize,
    }

    impl Render for TriggerHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let items = self.items;
            let trigger = Button::new("trigger").child("Open").menu(Anchor::TopLeft, move |menu, _, _| {
                (0..items).fold(menu, |menu, i| menu.item(MenuItem::new(format!("entry {i}"))))
            });
            div()
                .size_full()
                .flex()
                .flex_col()
                .p(px(20.0))
                .when(self.at_bottom, |this| this.justify_end())
                .child(trigger)
        }
    }

    /// Opens the menu of a trigger at the window's top or bottom and gives the bounds of the trigger, the menu and the
    /// window.
    fn open_menu(
        cx: &mut gpui_kit::TestAppContext,
        at_bottom: bool,
        items: usize,
    ) -> (gpui_kit::Bounds<Pixels>, gpui_kit::Bounds<Pixels>, Pixels) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        // Where it rests, not where its opening slides it from.
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.add_window(move |_, _| TriggerHost { at_bottom, items });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("trigger", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            // The trigger is measured in one frame, the menu placed by it in the next.
            window.render_frame(cx);
            window.render_frame(cx);
            (window.find("trigger").bounds(), window.find("menu").bounds(), window.viewport_size().height)
        })
        .unwrap()
    }

    /// Below the trigger, above it where all of it fits only there; where it fits on neither side, on its own side as
    /// tall as the room there and scrolling, unless that side has next to no room: never over the trigger, always
    /// inside the window.
    #[gpui_kit::test]
    fn a_menu_opens_where_it_has_room(cx: &mut gpui_kit::TestAppContext) {
        let (trigger, menu, _) = open_menu(cx, false, 3);
        assert_eq!(menu.top(), trigger.bottom() + px(4.0), "below: {menu:?} under {trigger:?}");
        assert_eq!(menu.left(), trigger.left());
        let (trigger, menu, _) = open_menu(cx, true, 3);
        assert_eq!(menu.bottom(), trigger.top() - px(4.0), "above: {menu:?} over {trigger:?}");
        let (trigger, menu, height) = open_menu(cx, false, 200);
        assert_eq!(
            menu.top(),
            trigger.bottom() + px(4.0),
            "below, too long for it: {menu:?} under {trigger:?}"
        );
        assert_eq!(menu.bottom(), height - px(8.0), "as tall as the room below: {menu:?}");
        let (trigger, menu, _) = open_menu(cx, true, 200);
        assert_eq!(menu.bottom(), trigger.top() - px(4.0), "above, no room below: {menu:?} over {trigger:?}");
        assert_eq!(menu.top(), px(8.0), "as tall as the room above: {menu:?}");
    }

    /// A click outside the window (it is no longer the active one) closes an open menu.
    #[gpui_kit::test]
    fn a_menu_closes_when_its_window_is_left(cx: &mut gpui_kit::TestAppContext) {
        let _ = open_menu(cx, false, 3);
        let window = cx.windows()[0];
        let shown = |cx: &mut gpui_kit::TestAppContext| {
            use gpui_kit::test::TestWindowExt;
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("menu").is_some()
            })
            .unwrap()
        };
        assert!(shown(cx), "open");
        cx.update_window(window, |_, window, _| window.activate_window()).unwrap();
        cx.run_until_parked();
        assert!(shown(cx), "still open while its window is the active one");
        gpui_kit::VisualTestContext::from_window(window, cx).deactivate_window();
        cx.executor().advance_clock(super::super::reveal::DURATION);
        cx.run_until_parked();
        assert!(!shown(cx), "closed");
    }

    /// A focused field beside an area with a context menu.
    struct ContextHost {
        field: FocusHandle,
    }

    impl Render for ContextHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().flex().child(div().id("field").size(px(20.0)).track_focus(&self.field)).child(
                context_menu("area", |menu, _, _| menu.item(MenuItem::new("One")).item(MenuItem::new("Two")))
                    .flex_1()
                    .h_full(),
            )
        }
    }

    /// A context menu only fades in: it rests where it opens from its first frame on.
    #[gpui_kit::test]
    fn a_context_menu_fades_in_without_sliding(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| ContextHost { field: cx.focus_handle() });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click("area", cx);
        })
        .unwrap();
        let left = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.find("menu").bounds().left()
            })
            .unwrap()
        };
        let opening = left(cx);
        let area = cx.update_window(window.into(), |_, window, _| window.find("area").bounds()).unwrap();
        assert_eq!(opening, area.center().x + px(2.0), "at the pointer's right while it opens");
        std::thread::sleep(super::super::reveal::DURATION * 2);
        assert_eq!(left(cx), opening, "and at rest");
    }

    /// A second right click moves the open menu, already shown, to the new place; the focus it gives back is still
    /// the one from before the first.
    #[gpui_kit::test]
    fn a_second_right_click_moves_the_menu(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| ContextHost { field: cx.focus_handle() });
        let field = window.update(cx, |host, _, _| host.field.clone()).unwrap();
        let area = cx
            .update_window(window.into(), |_, window, cx| {
                field.focus(window, cx);
                window.render_frame(cx);
                window.right_click("area", cx);
                window.render_frame(cx);
                window.find("area").bounds()
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.click_with_options(
                "area",
                gpui_kit::test::ClickOptions::new()
                    .with_button(MouseButton::Right)
                    .with_offset(point(px(10.0), px(10.0))),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let menu = window.find("menu").bounds();
            assert_eq!(menu.origin, area.origin + point(px(12.0), px(10.0)), "moved: {menu:?}");
            window.dispatch_action(Box::new(Cancel), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("menu").is_some(), "on its way out");
            assert!(field.is_focused(window), "back at the field");
        })
        .unwrap();
        cx.executor().advance_clock(super::super::reveal::DURATION);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find("menu").is_none(), "closed");
        })
        .unwrap();
    }

    /// A right click opens the menu with the focus; Esc (the window's `Cancel`, `window_base`) closes it and gives the
    /// focus back to the field that had it.
    #[gpui_kit::test]
    fn a_context_menu_takes_the_focus_and_gives_it_back(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.add_window(|_, cx| ContextHost { field: cx.focus_handle() });
        let field = window.update(cx, |host, _, _| host.field.clone()).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            field.focus(window, cx);
            window.render_frame(cx);
            window.right_click("area", cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("menu").is_some(), "open");
            assert!(!field.is_focused(window), "the menu has the focus");
            window.dispatch_action(Box::new(Cancel), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("menu").is_none(), "closed");
            assert!(field.is_focused(window), "back at the field");
        })
        .unwrap();
    }

    #[test]
    fn a_menu_keeps_its_side_unless_it_fits_only_on_the_other_or_its_own_is_too_small() {
        let (own, other) = (px(200.0), px(400.0));
        assert_eq!(choose_room(own, other, px(150.0)), own, "fits");
        assert_eq!(choose_room(own, other, px(300.0)), other, "fits only on the other side");
        assert_eq!(choose_room(own, other, px(600.0)), own, "fits nowhere");
        assert_eq!(choose_room(own, other, px(0.0)), own, "not laid out yet");
        assert_eq!(choose_room(px(40.0), other, px(600.0)), other, "next to no room");
        assert_eq!(choose_room(px(40.0), px(30.0), px(600.0)), px(40.0), "less on the other side");
    }

    /// A menu opens fading in and sliding out of the trigger's side (`reveal`), and rests where it was placed.
    #[gpui_kit::test]
    fn a_menu_slides_in_and_rests(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let window = host(cx, Rc::default());
        let menu = window.update(cx, |host, _, _| host.menu.clone()).unwrap();
        let top = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.find("menu").bounds().top()
            })
            .unwrap()
        };
        // Just opened (any time from now on counts as the start).
        menu.update(cx, |menu, _| menu.opened = Instant::now() + std::time::Duration::from_secs(60));
        let opening = top(cx);
        // Opened a while ago: at rest.
        menu.update(cx, |menu, _| menu.opened = Instant::now() - super::super::reveal::DURATION * 2);
        let resting = top(cx);
        assert_eq!(opening, resting - px(8.0), "8 px above while it opens");
    }
}
