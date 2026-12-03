//! Dropdown menus as the web UI draws them (`app/src/lib/components/ui/dropdown-menu`): `min-w-40 rounded-lg border
//! border-input bg-popover p-1 shadow-2xl`, items `gap-2 rounded-md px-3 py-1.5 text-[13px]` with a `size-4` icon and
//! a `text-xs tracking-widest` shortcut, group headings `px-1.5 py-1 text-xs font-medium`, separators `-mx-1 my-1 h-px`.
//!
//! Not gpui-component's `PopupMenu`: it fixes an item's height (1.625 rem), the gap between items (2 px), the
//! separator (2 px thick) and its text size, and an element item keeps at least that height, so no style
//! reaches the web UI's metrics. This menu draws every row itself and keeps what the `PopupMenu` brings: the
//! `PopupMenu` key context (Esc, which the window closes it with, is bound there), Up/Down/Enter, hover
//! highlight, disabled items, roles and labels for accessibility, dismissal by a click outside, and the popover
//! of gpui-component around it (anchoring, focus capture and restoration).

use std::rc::Rc;

use gpui_kit::base::A11yDisabledExt;
use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectUp};
use gpui_kit::component::button::Button;
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, App, BoxShadow, ClickEvent, Context, DismissEvent, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, MouseButton, Render, Role, SharedString, TestSupportExt, Window, div, font, point,
    px, rgb,
};

use super::{icon, tracked};
use crate::assets::Icon;
use crate::theme::{StyleExt, alpha, color, font as fonts, radius, space, text};

/// Fills a menu each time it opens.
type Builder = Rc<dyn Fn(Menu, &mut Window, &mut Context<Menu>) -> Menu>;

/// What a click on an item does, with the window and the app.
type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// An entry a menu can act on (`DropdownMenu.Item`, or a `RadioItem` when it has a checked state).
pub struct MenuItem {
    label: SharedString,
    icon: Option<Icon>,
    keys: Option<SharedString>,
    disabled: bool,
    checked: Option<bool>,
    on_click: Option<Handler>,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: label.into(), icon: None, keys: None, disabled: false, checked: None, on_click: None }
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

    /// `data-disabled:opacity-45`: not highlighted, not activated.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// A radio item (`DropdownMenu.RadioItem`): `pr-8`, with a check at the right when `checked`.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

enum Entry {
    Heading(SharedString),
    Separator,
    Item(MenuItem),
}

/// An open menu: its entries, the highlighted one and the focus it takes while open.
pub struct Menu {
    entries: Vec<Entry>,
    selected: Option<usize>,
    focus_handle: FocusHandle,
    label: Option<SharedString>,
}

impl EventEmitter<DismissEvent> for Menu {}

impl Focusable for Menu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Menu {
    /// A menu as `build` fills it, to put in a window by hand (tests); a dropdown builds its own.
    pub fn build(
        window: &mut Window,
        cx: &mut App,
        build: impl FnOnce(Menu, &mut Window, &mut Context<Menu>) -> Menu,
    ) -> Entity<Menu> {
        cx.new(|cx| {
            build(
                Menu { entries: Vec::new(), selected: None, focus_handle: cx.focus_handle(), label: None },
                window,
                cx,
            )
        })
    }

    /// The menu's accessible name.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// A group's heading (`DropdownMenu.GroupHeading`).
    pub fn heading(mut self, label: impl Into<SharedString>) -> Self {
        self.entries.push(Entry::Heading(label.into()));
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

    fn selectable(&self, ix: usize) -> bool {
        matches!(self.entries.get(ix), Some(Entry::Item(item)) if !item.disabled)
    }

    fn selectable_rows(&self) -> Vec<bool> {
        (0..self.entries.len()).map(|ix| self.selectable(ix)).collect()
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.selected = step(&self.selectable_rows(), self.selected, true);
        cx.notify();
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.selected = step(&self.selectable_rows(), self.selected, false);
        cx.notify();
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.selected {
            self.activate(ix, window, cx);
        }
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = None;
        cx.emit(DismissEvent);
    }

    /// Runs the item's action, then closes the menu.
    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Entry::Item(item)) = self.entries.get(ix).filter(|_| self.selectable(ix)) else {
            return;
        };
        if let Some(handler) = item.on_click.clone() {
            handler(window, cx);
        }
        self.selected = None;
        cx.emit(DismissEvent);
    }

    fn row(&self, ix: usize, item: &MenuItem, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected == Some(ix) && !item.disabled;
        let muted = rgb(color::MUTED_FOREGROUND);
        let radio = item.checked.is_some();
        let keys = item.keys.clone().map(|keys| {
            let font = font(fonts::SANS);
            // `tracking-widest`: 0.1 em.
            let line = tracked(&keys, font, text::XS.size, text::XS.line, text::XS.size * 0.1, window);
            div().ml_auto().text_color(if selected { rgb(color::FOREGROUND) } else { muted }).child(line)
        });
        let row = div()
            .id(("menu-item", ix))
            .role(Role::MenuItem)
            .aria_label(item.label.clone())
            .aria_selected(selected)
            .relative()
            .flex()
            .items_center()
            .gap(space(2.0))
            .rounded(radius::MD)
            .pl(space(3.0))
            .pr(space(if radio { 8.0 } else { 3.0 }))
            .py(space(1.5))
            .text_size(px(13.0))
            // `text-[13px]` inherits the body's `text-sm` line height factor (20/14 = 18.57 px), which the browser
            // lays out as 18 px lines (measured: 30 px items).
            .line_height(px(18.0))
            .text_color(rgb(color::FOREGROUND))
            .when(selected, |this| this.bg(rgb(color::ACCENT)).text_color(rgb(color::FOREGROUND)))
            .when(item.disabled, |this| this.opacity(0.45).cursor_not_allowed())
            .when(!item.disabled, |this| {
                this.when(radio, |this| this.cursor_default())
                    .when(!radio, |this| this.cursor_pointer())
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        if *hovered {
                            this.selected = Some(ix);
                        } else if this.selected == Some(ix) && !window.last_input_was_keyboard() {
                            this.selected = None;
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                        this.activate(ix, window, cx);
                    }))
            })
            .children(
                item.icon
                    .map(|glyph| div().flex().flex_none().text_color(muted).child(icon(glyph, px(16.0)))),
            )
            .child(div().min_w_0().child(item.label.clone()))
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

/// `shadow-2xl`: `0 25px 50px -12px rgb(0 0 0 / 25%)`.
fn shadow_2xl() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: alpha(0x000000, 0.25),
        offset: point(px(0.0), px(25.0)),
        blur_radius: px(50.0),
        spread_radius: px(-12.0),
        inset: false,
    }]
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                Entry::Separator => div()
                    .id(("menu-separator", ix))
                    .mx(space(-1.0))
                    .my(space(1.0))
                    .h(px(1.0))
                    .bg(rgb(color::BORDER))
                    .into_any_element(),
                Entry::Item(item) => self.row(ix, item, window, cx).into_any_element(),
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
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.cancel(&Cancel, window, cx)))
            .occlude()
            .flex()
            .flex_col()
            .min_w(space(40.0))
            .max_h(window.viewport_size().height - px(16.0))
            .overflow_y_scroll()
            .p(space(1.0))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::INPUT))
            .bg(rgb(color::POPOVER))
            .text_color(rgb(color::FOREGROUND))
            .shadow(shadow_2xl())
            .children(rows)
            .test_support()
    }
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
        }
    }
}

#[derive(Default)]
struct MenuState {
    menu: Option<Entity<Menu>>,
}

#[derive(IntoElement)]
pub struct MenuTrigger {
    id: ElementId,
    anchor: Anchor,
    trigger: Button,
    build: Builder,
}

impl RenderOnce for MenuTrigger {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| MenuState::default());
        let build = self.build;
        Popover::new(SharedString::from(format!("popover:{}", self.id)))
            .appearance(false)
            .overlay_closable(false)
            .anchor(self.anchor)
            .trigger(self.trigger)
            .content(move |_, window, cx| {
                // The content closure runs on every frame, the menu is made once per opening.
                if let Some(menu) = state.read(cx).menu.clone() {
                    return menu;
                }
                let build = build.clone();
                let menu = Menu::build(window, cx, move |menu, window, cx| build(menu, window, cx));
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
            })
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
}
