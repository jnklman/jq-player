//! Dropdown menus as the web UI draws them (`app/src/lib/components/ui/dropdown-menu`): `min-w-40 rounded-lg border
//! border-input bg-popover p-1 shadow-2xl`, items `gap-2 rounded-md px-3 py-1.5 text-[13px]` with a `size-4` icon and
//! a `text-xs tracking-widest` shortcut, group headings `px-1.5 py-1 text-xs font-medium`, labels `px-3 py-1 text-xs
//! font-medium`, separators `-mx-1 my-1 h-px`, radio and checkbox items with a check at the right (`pr-8`),
//! submenus (`SubTrigger` `gap-1.5 rounded-md px-1.5 py-1 text-sm` with a caret, `SubContent` `min-w-24 rounded-lg
//! p-1 shadow-lg ring-1 ring-foreground/10` at its right).
//!
//! Not gpui-component's `PopupMenu`: it fixes an item's height (1.625 rem), the gap between items (2 px), the
//! separator (2 px thick) and its text size, and an element item keeps at least that height, so no style
//! reaches the web UI's metrics. This menu draws every row itself and keeps what the `PopupMenu` brings: the
//! `PopupMenu` key context (Esc, which the window closes it with, is bound there), Up/Down/Enter and Left/Right for
//! submenus, hover highlight, disabled items, roles and labels for accessibility, dismissal by a click outside, and
//! the popover of gpui-component around it (anchoring, focus capture and restoration).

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
    Anchor, AnyElement, App, Bounds, BoxShadow, ClickEvent, Context, DismissEvent, ElementId, Entity,
    EventEmitter, FocusHandle, Focusable, FontWeight, MouseButton, MouseDownEvent, Pixels, Render, Role,
    ScrollHandle, SharedString, StyleRefinement, Subscription, TestSupportExt, Window, canvas, deferred, div,
    font, point, px, rgb,
};

use super::popover::{EDGE, room, window_frame};
use super::reveal::{progress, reveal};
use super::{icon, tracked};
use crate::assets::Icon;
use crate::theme::{DISABLED, StyleExt, color, font as fonts, radius, shadow, space, text};

/// Fills a menu each time it opens (and again for a menu that follows an entity).
type Builder = Rc<dyn Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu>;

/// What a click on an item does, with the window and the app.
type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// An entry a menu can act on (`DropdownMenu.Item`, or a `RadioItem`/`CheckboxItem` when it has a checked state).
pub struct MenuItem {
    label: SharedString,
    icon: Option<Icon>,
    keys: Option<SharedString>,
    hint: Option<SharedString>,
    dimmed: bool,
    disabled: bool,
    checked: Option<bool>,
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
            keep_open: false,
            on_click: None,
        }
    }

    /// A `size-4` icon in `text-muted-foreground`, before the label.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The shortcut (`DropdownMenu.Shortcut`), right-aligned.
    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into());
        self
    }

    /// A short note at the right of a submenu's trigger (`ml-auto text-xs text-muted-foreground`).
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into()).filter(|hint| !hint.is_empty());
        self
    }

    /// The label in `text-muted-foreground` (a switched-off panel).
    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }

    /// `data-disabled:opacity-45`: not highlighted, not activated.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// A radio or checkbox item (`DropdownMenu.RadioItem`, `CheckboxItem`): `pr-8`, with a check at the right when
    /// `checked`.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// The menu stays open after a click (bits-ui's `closeOnSelect={false}`); a menu that [`Menu::follow`]s the
    /// changed state shows it.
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
    /// `DropdownMenu.GroupHeading`.
    Heading(SharedString),
    /// `DropdownMenu.Label`.
    Label(SharedString),
    Separator,
    Item(MenuItem),
    /// A submenu: its trigger and its items.
    Sub(MenuItem, Vec<MenuItem>),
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
    Sub(usize, usize),
}

/// An open menu: its entries, the highlighted one and the focus it takes while open.
pub struct Menu {
    entries: Vec<Entry>,
    selected: Option<usize>,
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
    /// When the menu opened, and which submenu was opened when, for their [`reveal`].
    opened: Instant,
    revealed_sub: Option<(usize, Instant)>,
    /// Where a menu taller than its room scrolls; also says how tall all of it is.
    scroll: ScrollHandle,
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
            opened: Instant::now(),
            revealed_sub: None,
            scroll: ScrollHandle::new(),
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
        cx.new(|cx| {
            let menu = Menu { builder: Some(builder.clone()), ..Menu::empty(cx.focus_handle()) };
            let mut menu = builder(menu, window, cx);
            // A dialog opened over it (a question coming in, a shortcut) closes it, as the focus leaving a bits-ui
            // menu does; see `widgets::dialog`.
            let opened = super::dialog::opened(cx);
            menu.follows.push(super::dialog::observe_opened(cx, move |menu, cx| {
                if super::dialog::opened(cx) != opened {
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
        let fresh = builder(Menu { refilling: true, ..Menu::empty(self.focus_handle.clone()) }, window, cx);
        self.entries = fresh.entries;
        cx.notify();
    }

    /// The menu's accessible name.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// The least width, `min-w-40` unless given (the app menu's `min-w-56`).
    pub fn min_width(mut self, width: Pixels) -> Self {
        self.min_width = width;
        self
    }

    /// A group's heading (`DropdownMenu.GroupHeading`).
    pub fn heading(mut self, label: impl Into<SharedString>) -> Self {
        self.entries.push(Entry::Heading(label.into()));
        self
    }

    /// A label (`DropdownMenu.Label`: `px-3`, where a group heading has `px-1.5`).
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

    /// A submenu (`DropdownMenu.Sub`): `trigger` (its label, hint and dimming) opens `items` at its right.
    pub fn submenu(mut self, trigger: MenuItem, items: Vec<MenuItem>) -> Self {
        self.entries.push(Entry::Sub(trigger, items));
        self
    }

    fn selectable(&self, ix: usize) -> bool {
        match self.entries.get(ix) {
            Some(Entry::Item(item)) => !item.disabled,
            Some(Entry::Sub(trigger, _)) => !trigger.disabled,
            _ => false,
        }
    }

    fn selectable_rows(&self) -> Vec<bool> {
        (0..self.entries.len()).map(|ix| self.selectable(ix)).collect()
    }

    fn sub_items(&self, entry: usize) -> &[MenuItem] {
        match self.entries.get(entry) {
            Some(Entry::Sub(_, items)) => items,
            _ => &[],
        }
    }

    fn sub_rows(&self, entry: usize) -> Vec<bool> {
        self.sub_items(entry).iter().map(|item| !item.disabled).collect()
    }

    fn item_at(&self, target: Target) -> Option<&MenuItem> {
        match target {
            Target::Main(ix) => match self.entries.get(ix) {
                Some(Entry::Item(item)) => Some(item),
                _ => None,
            },
            Target::Sub(ix, j) => self.sub_items(ix).get(j),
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
            }
        }
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if let Some(ix) = self.selected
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
        }
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        match (self.sub, self.selected) {
            (Some(OpenSub { entry, selected: Some(j), focused: true }), _) => {
                self.activate(Target::Sub(entry, j), window, cx)
            }
            (Some(OpenSub { focused: true, .. }), _) => {}
            (_, Some(ix)) => self.activate(Target::Main(ix), window, cx),
            _ => {}
        }
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.sub = None;
        cx.emit(DismissEvent);
    }

    /// Runs the item's action, then closes the menu unless the item keeps it open; a submenu's trigger opens it.
    fn activate(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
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
        self.selected = None;
        self.sub = None;
        cx.emit(DismissEvent);
    }

    fn on_row_hover(&mut self, target: Target, hovered: bool, window: &Window) {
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
        let keys = item.keys.clone().map(|keys| {
            let font = font(fonts::SANS);
            // `tracking-widest`: 0.1 em.
            let line = tracked(&keys, font, text::XS.size, text::XS.line, text::XS.size * 0.1, window);
            div().ml_auto().text_color(if selected { rgb(color::FOREGROUND) } else { muted }).child(line)
        });
        let id: ElementId = match target {
            Target::Main(ix) => ("menu-item", ix).into(),
            Target::Sub(_, j) => ("menu-sub-item", j).into(),
        };
        let row = div()
            .id(id)
            .role(Role::MenuItem)
            .aria_label(item.label.clone())
            .aria_selected(selected)
            .relative()
            .flex()
            .items_center()
            .gap(space(2.0))
            .rounded(radius::MD)
            .pl(space(3.0))
            .pr(space(if check { 8.0 } else { 3.0 }))
            .py(space(1.5))
            .text_size(px(13.0))
            // `text-[13px]` inherits the body's `text-sm` line height factor (20/14 = 18.57 px), which the browser
            // lays out as 18 px lines (measured: 30 px items).
            .line_height(px(18.0))
            .text_color(rgb(color::FOREGROUND))
            .when(selected, |this| this.bg(rgb(color::ACCENT)).text_color(rgb(color::FOREGROUND)))
            .when(item.disabled, |this| this.opacity(DISABLED).cursor_not_allowed())
            .when(!item.disabled, |this| {
                // Also radio and checkbox items, which the web UI leaves at `cursor-default`: every item picks.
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
            .children(
                item.icon
                    .map(|glyph| div().flex().flex_none().text_color(muted).child(icon(glyph, px(16.0)))),
            )
            .child(div().min_w_0().when(item.dimmed, |this| this.text_color(muted)).child(item.label.clone()))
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

    /// A submenu's trigger and, while open, its items beside it (`SubTrigger` in the layout menu's
    /// `justify-between gap-6`: label, hint and caret). Like bits-ui's `SubContent` (`alignOffset={-3}`), the items
    /// open at the trigger's right, 3 px up, and at its left where the window has no room on the right (the layout
    /// menu at the window's right edge): beside the menu, never over it.
    fn sub_row(
        &self,
        ix: usize,
        trigger: &MenuItem,
        items: &[MenuItem],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.sub.filter(|sub| sub.entry == ix);
        let highlighted = (self.selected == Some(ix) || open.is_some()) && !trigger.disabled;
        let muted = rgb(color::MUTED_FOREGROUND);
        let placed = self.sub_triggers.borrow().get(&ix).copied();
        let content = open.zip(placed).map(|(sub, trigger_bounds)| {
            let rows: Vec<_> = items
                .iter()
                .enumerate()
                .map(|(j, item)| {
                    self.row(Target::Sub(ix, j), item, sub.selected == Some(j), window, cx).into_any_element()
                })
                .collect();
            // Painted over everything and out of the menu's clip, beside the trigger.
            let beside = Bounds { origin: trigger_bounds.origin - point(px(0.0), px(3.0)), ..trigger_bounds };
            // Out of the row's flow, which would otherwise make room for it.
            let sub_delta = self.revealed_sub.map_or(1.0, |(_, opened)| progress(opened, Instant::now(), cx));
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
                                .min_w(space(24.0))
                                .p(space(1.0))
                                .rounded(radius::LG)
                                .bg(rgb(color::POPOVER))
                                .text_color(rgb(color::FOREGROUND))
                                .child(
                                    canvas(move |bounds, _, _| drawn.set(Some(bounds)), |_, _, _, _| {})
                                        .absolute()
                                        .inset_0(),
                                )
                                .children(rows)
                                .map(|this| reveal(this, side.get(), &ring_and_shadow_lg(), sub_delta))
                                .test_support(),
                        ),
                )
                .with_priority(gpui_kit::base::POPUP_PRIORITY + 2),
            )
        });
        let record = self.sub_triggers.clone();
        div()
            .id(("menu-sub-trigger", ix))
            .role(Role::MenuItem)
            .aria_label(trigger.label.clone())
            .aria_expanded(open.is_some())
            .aria_selected(highlighted)
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .gap(space(6.0))
            .rounded(radius::MD)
            .px(space(1.5))
            .py(space(1.0))
            .text(text::SM)
            .cursor_default()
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
            .child(div().when(trigger.dimmed, |this| this.text_color(muted)).child(trigger.label.clone()))
            .children(
                trigger.hint.clone().map(|hint| div().ml_auto().text(text::XS).text_color(muted).child(hint)),
            )
            .child(div().ml_auto().flex().child(icon(Icon::CaretRight, px(16.0))))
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

/// `shadow-2xl` ([`shadow::xxl`]).
pub(super) fn shadow_2xl() -> Vec<BoxShadow> {
    shadow::xxl()
}

/// `shadow-lg ring-1 ring-foreground/10`.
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
        if self.sub.is_none() {
            self.sub_bounds.set(None);
        }
        if delta < 1.0 || sub_delta < 1.0 {
            window.request_animation_frame();
        }
        let rows: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| match entry {
                Entry::Heading(label) => div()
                    .id(("menu-heading", ix))
                    .role(Role::Label)
                    .aria_value(label.clone())
                    .px(space(1.5))
                    .py(space(1.0))
                    .text(text::XS)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(label.clone())
                    .test_support()
                    .into_any_element(),
                Entry::Label(label) => div()
                    .id(("menu-label", ix))
                    .role(Role::Label)
                    .aria_value(label.clone())
                    .px(space(3.0))
                    .py(space(1.0))
                    .text(text::XS)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(label.clone())
                    .test_support()
                    .into_any_element(),
                Entry::Sub(trigger, items) => self.sub_row(ix, trigger, items, window, cx),
                Entry::Separator => div()
                    .id(("menu-separator", ix))
                    .mx(space(-1.0))
                    .my(space(1.0))
                    .h(px(1.0))
                    .bg(rgb(color::BORDER))
                    .into_any_element(),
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
            // A dropdown's is the room beside its trigger ([`MenuTrigger`]).
            .min_h_0()
            .max_h(window.viewport_size().height - EDGE - EDGE)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(space(1.0))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::INPUT))
            .bg(rgb(color::POPOVER))
            .text_color(rgb(color::FOREGROUND))
            .children(rows)
            .map(|this| reveal(this, self.side.get(), &shadow_2xl(), delta))
            .test_support()
    }
}

/// The gap between a dropdown and its trigger: `sideOffset={4}`.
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

/// A button that opens a [`Menu`] (`DropdownMenu.Trigger`), below it, on the side `anchor` names.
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
        }
    }
}

#[derive(Default)]
struct MenuState {
    menu: Option<Entity<Menu>>,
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
}

impl MenuTrigger {
    /// The trigger fills its place (`w-full`, a select in a form).
    pub fn stretch(mut self) -> Self {
        self.stretch = true;
        self
    }

    /// A select one step lower (`min-h-7`), to sit in a row of `min-h-7` fields without making it taller.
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
        let trigger = state.read(cx).trigger.clone();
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
                        menu.read(cx).side.set(placement);
                        state.update(cx, |state, _| state.menu = Some(menu.clone()));
                        menu.focus_handle(cx).focus(window, cx);
                        // Held weakly: the subscription lives as long as the menu, which the state owns.
                        let popover = cx.entity().downgrade();
                        let state = state.downgrade();
                        window
                            .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                                if let Some(popover) = popover.upgrade() {
                                    popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                                }
                                let _ = state.update(cx, |state, _| state.menu = None);
                            })
                            .detach();
                        menu
                    }
                };
                // The popover only clamps its content into the window, over the trigger where there is no room on
                // its side. The menu stays on its side and is never taller than the room there, scrolling, unless
                // all of it fits on the other side and not on its own, or its side has next to no room: then it
                // opens there (bits-ui's `avoidCollisions`), as a select low in the window does.
                let Some(bounds) = trigger.get() else {
                    return div();
                };
                let full = menu.read(cx).full_height();
                let room = fitted(placement, bounds, full, window);
                let side = menu.read(cx).side.clone();
                div().child(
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
                                    .child(menu),
                            ),
                    )
                    .with_priority(gpui_kit::base::POPUP_PRIORITY + 1),
                )
            });
        // The content is drawn deferred, so this wrapper has the trigger's bounds.
        div()
            .relative()
            .flex()
            .min_w_0()
            .when(self.stretch, |this| this.w_full().flex_1())
            .child(popover)
            .child(
                canvas(move |bounds, _, _| measured.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0(),
            )
    }
}

/// The side of the trigger a menu opens on and how it lines up with it, from the popover's `anchor` (the menu's own
/// corner: `TopLeft` opens below, left-aligned).
fn side_of(anchor: Anchor) -> (Placement, Align) {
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

    /// Below the trigger, above it where all of it fits only there (bits-ui's `avoidCollisions`); where it fits on
    /// neither side, on its own side as tall as the room there and scrolling, unless that side has next to no room:
    /// never over the trigger, always inside the window.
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
