//! Dropdown menus: at least 160 px wide and, however long their texts are, no wider than 400 px (or the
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

use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::base::{A11yDisabledExt, Align, Placement, Positioner};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, BoxShadow, ClickEvent, Context, DismissEvent, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, MouseButton, MouseDownEvent, Pixels, Render, Role, ScrollHandle,
    SharedString, Subscription, TestSupportExt, Window, canvas, deferred, div, font, point, px, rgb,
};

use super::popover::EDGE;
use super::reveal::{leaving, origin, progress, reveal, zoom_in};
use super::{Tip, TipExt, icon, tracked};
use crate::assets::Icon;
use crate::theme::{DISABLED, StyleExt, color, font as fonts, radius, shadow, space, text};

mod context;
mod trigger;

pub use context::{ContextMenu, context_menu};
use trigger::max_width;
pub(super) use trigger::side_of;
pub use trigger::{MenuExt, MenuTrigger};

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

    /// A short note at the right (`text::XS`, `muted_foreground`): of a submenu's trigger, or of an item without keys.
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
        let hint = item.hint.clone().filter(|_| keys.is_none()).map(|hint| {
            let colour = if selected { rgb(color::FOREGROUND) } else { muted };
            // Where there is little room it gives way, not the label.
            let hint = div().min_w_0().flex_shrink(20.0).truncate().child(hint);
            hint.ml_auto().pl(space(2.0)).text(text::XS).text_color(colour)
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
                .children(hint)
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

#[cfg(test)]
mod tests;
