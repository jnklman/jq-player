//! Form controls: a labelled field (its caption above it in `text::XS`, `muted_foreground`), a hint, the checkbox with
//! its label (13 px, `fg_2`), the select, the text input and the number field.
//!
//! The select is the shared dropdown menu ([`super::Menu`]) with radio items (13 px, the check at the right) under a
//! trigger of its own; the menu is at least as wide as the trigger. Inputs are gpui-component's `Input` in the app's
//! field box.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::{A11yDisabledExt, Checkbox as BaseCheckbox};
use gpui_kit::component::Disableable;

use super::{Button, Colors};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, ClickEvent, Context, Corners, Div, Edges, ElementId, Entity, EventEmitter,
    Focusable, Global, IntoElement, MouseButton, Pixels, Role, SharedString, StyleRefinement, Subscription,
    Task, TestSupportExt, TextAlign, Window, div, px, rgb,
};

use super::controls::{clickable, focus_outline_bordered, focus_visible, scrim};
use super::{MenuExt, MenuItem, MenuTrigger, icon, layered, reveal_focus, sends_on_blur, text_menu};
use crate::assets::Icon;
use crate::i18n::t;
use crate::input::{clamp, parse_number, plain_number};
use crate::theme::{StyleExt, color, radius, space, text};

/// A field with its label above.
pub fn field(label: impl IntoElement, control: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .items_stretch()
        .gap(space(1.0))
        .text(text::XS)
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(label)
        .child(control)
}

/// A hint under a field (`text::XS`, `muted_foreground`).
pub fn hint(text_: impl Into<SharedString>) -> Div {
    div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(text_.into())
}

/// What is wrong, under the field it is about (`text::XS`, `stop_soft`).
pub fn warning(text_: impl Into<SharedString>) -> Div {
    div().text(text::XS).text_color(rgb(color::STOP_SOFT)).child(text_.into())
}

/// The heading of a section of a form: semibold `text::XS` in `fg_2`, a `line` under it.
pub fn section_heading(title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(rgb(color::LINE))
        .pb(space(1.5))
        .text(text::XS)
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(rgb(color::FG_2))
        .child(title.into())
}

/// A checkbox with its label, the whole row one control: a 16 px box bordered in `input` on `background`, checked
/// filled with `primary` and a 12 px check; disabled with the box faded (under a [`scrim`]) to [`DISABLED`](crate::theme::DISABLED) and the
/// label as it is, the not-allowed cursor over both. gpui-base's `Checkbox` gives it role, state, name, focus and
/// Enter.
pub fn checkbox(
    id: impl Into<ElementId>,
    checked: bool,
    disabled: bool,
    label: impl Into<SharedString>,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Check {
    let label: SharedString = label.into();
    checkbox_with(id, checked, disabled, label.clone(), label, on_change)
}

/// A [`checkbox`] whose label is `content` (a cue's number and title), `name` its accessible name.
pub fn checkbox_with(
    id: impl Into<ElementId>,
    checked: bool,
    disabled: bool,
    name: impl Into<SharedString>,
    content: impl IntoElement,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Check {
    let id: ElementId = id.into();
    let indicator = div()
        .flex()
        .flex_none()
        .size(space(4.0))
        .items_center()
        .justify_center()
        .rounded(radius::SM)
        .border_1()
        .border_color(rgb(if checked { color::PRIMARY } else { color::INPUT }))
        .bg(rgb(if checked { color::PRIMARY } else { color::BACKGROUND }))
        .text_color(rgb(color::PRIMARY_FOREGROUND))
        .when(checked, |this| this.child(icon(Icon::Check, px(12.0))))
        .when(disabled, |this| this.child(scrim(Corners::all(radius::SM), Edges::all(px(1.0)))));
    let base = BaseCheckbox::new(id.clone())
        .checked(checked)
        .disabled(disabled)
        .accessibility_label(name.into())
        .on_change(move |state, _, window, cx| {
            on_change(state == gpui_kit::base::CheckboxState::Checked, window, cx);
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .flex()
        .items_center()
        .gap(space(2.0))
        .text_size(px(13.0))
        .line_height(px(13.0 * 20.0 / 14.0))
        .text_color(rgb(color::FG_2))
        .map(|this| if disabled { this.cursor_not_allowed() } else { this.cursor_pointer() });
    Check { id, base, indicator, disabled, content: content.into_any_element() }
}

/// The element of [`checkbox`]: gpui-base's, with a focus handle of its own that scrolls it into view
/// ([`reveal_focus`]), and the focus ring around the box (1 px outside its border).
#[derive(IntoElement)]
pub struct Check {
    id: ElementId,
    base: BaseCheckbox,
    indicator: Div,
    disabled: bool,
    content: AnyElement,
}

impl Styled for Check {
    fn style(&mut self) -> &mut gpui_kit::StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Check {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(ElementId::from((self.id, "focus")), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let ring = focus_visible(&focus, window, cx);
        let indicator = self.indicator.when(ring, |this| {
            this.child(focus_outline_bordered(radius::SM, 1.0).id("focus-ring").test_support())
        });
        let indicator =
            if self.disabled { layered(indicator).into_any_element() } else { indicator.into_any_element() };
        reveal_focus(&focus, self.base.track_focus(&focus).child(indicator).child(self.content))
    }
}

/// An entry of a [`select`].
#[derive(Clone)]
pub struct Choice<T> {
    pub value: T,
    pub label: SharedString,
    pub disabled: bool,
    /// The heading of the group it is in: where it differs from the entry's before, a separator and the heading come
    /// first.
    pub heading: Option<SharedString>,
}

impl<T> Choice<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self { value, label: label.into(), disabled: false, heading: None }
    }

    /// In the group under `heading`.
    pub fn under(mut self, heading: impl Into<SharedString>) -> Self {
        self.heading = Some(heading.into());
        self
    }
}

/// The choices with a value they lack (a host no longer offered) kept as a choice of its own, under `label`.
pub fn with_missing<T: PartialEq + Clone>(
    mut choices: Vec<Choice<T>>,
    value: Option<&T>,
    label: impl Into<SharedString>,
) -> Vec<Choice<T>> {
    if let Some(value) = value
        && !choices.iter().any(|choice| choice.value == *value)
    {
        choices.push(Choice::new(value.clone(), label));
    }
    choices
}

/// A select: the chosen entry's label in a trigger of the field box with a 14 px caret at its right, disabled in
/// `fg_2`; a click opens the choices, the chosen one checked; picking one calls `on_change`. `name` is its accessible
/// name. The choices (at least 144 px, and as wide as the trigger) open below the trigger, centred on it and growing
/// from the middle of their top edge; choices with a [heading](Choice::heading) are grouped under it.
pub fn select<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    choices: Vec<Choice<T>>,
    value: &T,
    disabled: bool,
    name: impl Into<SharedString>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> MenuTrigger {
    select_or(id, choices, Some(value), SharedString::default(), disabled, name, on_change)
}

/// A [`select`] whose value may be none of the choices: the trigger shows `placeholder` then, in `muted_foreground`
/// (several cues that differ: "mixed").
pub fn select_or<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    choices: Vec<Choice<T>>,
    value: Option<&T>,
    placeholder: SharedString,
    disabled: bool,
    name: impl Into<SharedString>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> MenuTrigger {
    let name: SharedString = name.into();
    let chosen =
        choices.iter().find(|choice| Some(&choice.value) == value).map(|choice| choice.label.clone());
    let placeholder = chosen.is_none().then_some(placeholder);
    let shown = div()
        .min_w_0()
        .truncate()
        .when(placeholder.is_some(), |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
        .child(chosen.or(placeholder).unwrap_or_default());
    let trigger = field_button(id, name.clone(), disabled, shown, icon(Icon::CaretDown, px(14.0)));
    let value = value.cloned();
    let on_change = Rc::new(on_change);
    trigger
        .menu(Anchor::TopCenter, move |menu, _, _| {
            let mut group: Option<&SharedString> = None;
            choices.iter().enumerate().fold(
                menu.accessibility_label(name.clone()).min_width(space(36.0)),
                |menu, (i, choice)| {
                    let menu = match &choice.heading {
                        Some(heading) if group != Some(heading) => {
                            group = Some(heading);
                            let menu = if i == 0 { menu } else { menu.separator() };
                            menu.heading(heading.clone())
                        }
                        _ => menu,
                    };
                    let on_change = on_change.clone();
                    let picked = choice.value.clone();
                    // The chosen one again changes nothing: a handler that builds the value anew (a control cue's
                    // targets, a jump's mark) would otherwise reset what goes with it.
                    let current = Some(&choice.value) == value.as_ref();
                    menu.item(
                        MenuItem::new(choice.label.clone())
                            .checked(current)
                            .disabled(choice.disabled)
                            .on_click(move |window, cx| {
                                if !current {
                                    on_change(picked.clone(), window, cx);
                                }
                            }),
                    )
                },
            )
        })
        .stretch()
        .fit_trigger()
}

/// A button in the app's field box: `shown` at its left, `glyph` in `muted_foreground` at its right; disabled in
/// `fg_2`.
fn field_button(
    id: impl Into<ElementId>,
    name: SharedString,
    disabled: bool,
    shown: Div,
    glyph: impl IntoElement,
) -> Button {
    Button::new(id)
        .custom(
            Colors::new()
                // Also the border, which the hover keeps.
                .color(rgb(color::INPUT).into())
                .foreground(rgb(if disabled { color::FG_2 } else { color::FOREGROUND }).into())
                .hover(rgb(color::BACKGROUND).into())
                .active(rgb(color::BACKGROUND).into()),
        )
        .accessibility_label(name)
        .disabled(disabled)
        .field()
        .h_auto()
        .min_h(space(8.0))
        .w_full()
        .min_w_0()
        .p_0()
        .rounded(radius::LG)
        .border_1()
        .border_color(rgb(color::INPUT))
        // A custom variant rests at 20 % of its colour and hovers in `hover` with its colour as the border: the fill
        // is set here, so the button looks the same hovered or not.
        .bg(rgb(color::BACKGROUND))
        .font_weight(gpui_kit::FontWeight::NORMAL)
        .cursor_pointer()
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(space(1.5))
                .pl(space(2.5))
                .pr(space(2.0))
                .text(text::SM)
                .child(shown)
                .child(div().flex().flex_none().text_color(rgb(color::MUTED_FOREGROUND)).child(glyph)),
        )
}

/// A folder to choose: its path in the field box, cut off at its start where it has no room, a folder at its right;
/// without one "Choose folder …" in `muted_foreground`. The caller makes a click open the picker. `name` is what the
/// folder is for; its accessible name says the path too.
pub fn folder_input(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    dir: Option<&std::path::Path>,
) -> Button {
    let path = dir.map(|dir| dir.display().to_string());
    let name: SharedString = match &path {
        Some(path) => format!("{}: {path}", name.into()).into(),
        None => name.into(),
    };
    let shown = div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis_start()
        .when(path.is_none(), |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
        .child(path.unwrap_or_else(|| t!("input.choose_folder")));
    field_button(id, name, false, shown, icon(Icon::FolderOpen, px(16.0)))
}

/// The box of a text input, the app's field box: at least `space(8)` high and full width, [`radius::LG`], bordered in
/// `input` on `background`, `text::SM`; disabled in `fg_2`. Style it like any element; see [`TextBox`].
pub fn text_input(state: &Entity<InputState>, disabled: bool) -> TextBox {
    TextBox {
        state: state.clone(),
        disabled,
        readonly: false,
        bordered: true,
        style: StyleRefinement::default(),
        label: None,
        suffix: None,
    }
}

/// A text input: gpui-component's `Input` while it can be changed; while disabled, a still box in the input's look
/// with its value (or placeholder) in it.
///
/// Built by hand for the disabled state: gpui-base draws a disabled input's text, placeholder and suffix at half their
/// alpha, which no colour given to it can undo, where a disabled field only turns its text `fg_2` (a locked inspector
/// or dialog reads at full strength). The still box is not focusable, its text not selectable, the not-allowed cursor
/// over it, announced as a disabled text input.
#[derive(IntoElement)]
pub struct TextBox {
    state: Entity<InputState>,
    disabled: bool,
    /// Focusable and selectable, not changeable (`readonly`).
    readonly: bool,
    /// The input's border and focus border (off: neither).
    bordered: bool,
    style: StyleRefinement,
    label: Option<SharedString>,
    suffix: Option<AnyElement>,
}

impl Styled for TextBox {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl TextBox {
    /// The accessible name.
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Read-only: it looks and focuses as an input, but its text cannot be changed.
    pub fn readonly(mut self, readonly: bool) -> Self {
        self.readonly = readonly;
        self
    }

    /// Without the border and its focus colour (a filter that is part of its panel).
    pub fn bordered(mut self, bordered: bool) -> Self {
        self.bordered = bordered;
        self
    }

    /// What goes at the box's right end (a number field's arrows and unit).
    pub fn suffix(mut self, suffix: impl IntoElement) -> Self {
        self.suffix = Some(suffix.into_any_element());
        self
    }
}

impl RenderOnce for TextBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if !self.disabled {
            let focus = self.state.focus_handle(cx);
            let key = ("text-box-focus", self.state.entity_id().as_u64());
            let ring = super::controls::field_focus_visible(key.into(), &focus, window, cx);
            // The box's place in the layout goes to the menu round it, the rest to the input, which fills it.
            let (outer, inner) = split_layout(self.style);
            let tall = outer.size.height.is_some();
            let mut input = Input::new(&self.state)
                .readonly(self.readonly)
                .bordered(self.bordered)
                .focus_bordered(ring && self.bordered)
                .map(|this| if tall { this.h_full() } else { this.h(space(8.0)) })
                .w_full()
                .rounded(radius::LG)
                .px(space(2.5))
                // The text is centred anyway; with the input's own padding a low box would grow to hold it.
                .py_0()
                .min_h_0()
                .bg(rgb(color::BACKGROUND))
                .text_size(text::SM.size);
            input.style().refine(&inner);
            let input = match self.label {
                Some(label) => input.aria_label(label),
                None => input,
            };
            let input = match self.suffix {
                Some(suffix) => input.suffix(suffix).into_any_element(),
                None => input.into_any_element(),
            };
            let mut menu = text_menu(("text-menu", self.state.entity_id().as_u64()), &self.state, input, cx)
                .flex()
                .flex_col()
                .w_full();
            menu.style().refine(&outer);
            return reveal_focus(&focus, menu).into_any_element();
        }
        let state = self.state.read(cx);
        let value = state.value();
        let shown = if value.is_empty() { state.presentation().placeholder().clone() } else { value.clone() };
        let mut still = div()
            .id(("text-box", self.state.entity_id().as_u64()))
            .role(Role::TextInput)
            .when_some(self.label, |this, label| this.aria_label(label))
            .aria_value(value.clone())
            .flex()
            .items_center()
            .h(space(8.0))
            .w_full()
            .overflow_hidden()
            .rounded(radius::LG)
            .when(self.bordered, |this| this.border_1().border_color(rgb(color::INPUT)))
            .px(space(2.5))
            .bg(rgb(color::BACKGROUND))
            .text_size(text::SM.size)
            .whitespace_nowrap()
            .cursor_not_allowed();
        still.style().refine(&self.style);
        still
            // Disabled, `fg_2` wins over the field's own colour (the cue number's `primary`).
            .text_color(rgb(color::FG_2))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    // The placeholder in the sans font, `text::XS`, `dim`.
                    .when(value.is_empty(), |this| {
                        this.font_family(crate::theme::font::SANS).text(text::XS).text_color(rgb(color::DIM))
                    })
                    .child(shown),
            )
            .children(self.suffix)
            .a11y_disabled(true)
            .test_support()
            .into_any_element()
    }
}

/// A field for a whole number written as it is typed: only digits can be typed into `state`. With [`stepping`] round
/// its box, Up and Down step it.
pub fn digits_only(state: InputState) -> InputState {
    state.validate(|text_, _| text_.chars().all(|c| c.is_ascii_digit()))
}

/// A field for a time (seconds or minutes, `m:ss`, `h:mm:ss`): only what can become one can be typed into `state`
/// ([`time_typeable`]).
pub fn time_only(state: InputState) -> InputState {
    state.validate(|text_, _| time_typeable(text_))
}

/// Whether `text` can be typed into a time field on the way to a time: digits, up to two colons and, after the last
/// of them, one decimal sign (`.` or `,`).
fn time_typeable(text_: &str) -> bool {
    let (mut colons, mut decimal_sign) = (0, false);
    text_.trim().chars().all(|c| match c {
        ':' => {
            colons += 1;
            colons <= 2 && !decimal_sign
        }
        '.' | ',' => !std::mem::replace(&mut decimal_sign, true),
        _ => c.is_ascii_digit(),
    })
}

/// A field for an IPv4 address or a range of them (`10.0.0.0/24`): only what can become one can be typed into `state`
/// ([`address_typeable`]).
pub fn address_only(state: InputState) -> InputState {
    state.validate(|text_, _| address_typeable(text_))
}

/// Whether `text` can be typed into an address field on the way to an address or a range: digits, up to three dots
/// and, after the last of them, one slash. Numbers too large are let through, or deleting a dot could be refused.
fn address_typeable(text_: &str) -> bool {
    let (mut dots, mut slash) = (0, false);
    text_.trim().chars().all(|c| match c {
        '.' => {
            dots += 1;
            dots <= 3 && !slash
        }
        '/' => !std::mem::replace(&mut slash, true),
        _ => c.is_ascii_digit(),
    })
}

/// A field for a level in dB: only what can become a number of either sign can be typed into `state`.
pub fn decibels_only(state: InputState) -> InputState {
    state.validate(|text_, _| typeable(text_, &NumberSpec::default()))
}

/// The placeholder of `input` as of now: set when drawing rather than when the input is made, it follows the language.
/// It says what the empty field stands for ("off", "mixed", another language's text), never an example; what a field
/// takes belongs in a [`hint`]. Only a search field, which has no label, names itself there.
pub fn show_placeholder(
    input: &Entity<InputState>,
    placeholder: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let placeholder = placeholder.into();
    if *input.read(cx).presentation().placeholder() != placeholder {
        input.update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
    }
}

/// `field`, the box of a [`digits_only`] `state`, stepped by one with Up and Down within `min..=max` as a browser's
/// number input is (an empty one from 0). A step is announced as the input's own change, so what writes the typed
/// text writes it too.
pub fn stepping(state: &Entity<InputState>, min: u32, max: Option<u32>, field: impl IntoElement) -> Div {
    let state = state.clone();
    div().key_context(NUMBER_FIELD).w_full().child(field).on_key_down(
        move |e: &gpui_kit::KeyDownEvent, window, cx| {
            if e.keystroke.modifiers.modified() {
                return;
            }
            let direction = match e.keystroke.key.as_str() {
                "up" => 1,
                "down" => -1,
                _ => return,
            };
            window.prevent_default();
            cx.stop_propagation();
            let next = stepped(&state.read(cx).value(), direction, min, max);
            state.update(cx, |input, cx| {
                input.set_value(next.to_string(), window, cx);
                cx.emit(InputEvent::Change);
            });
        },
    )
}

/// The number the digits `typed` come to a step of `direction` further, within `min..=max`. Digits too many for a
/// number count as the largest.
fn stepped(typed: &str, direction: i64, min: u32, max: Option<u32>) -> i64 {
    let typed = if typed.is_empty() { 0 } else { typed.parse().unwrap_or(i64::MAX) };
    typed.saturating_add(direction).clamp(i64::from(min), max.map_or(i64::MAX, i64::from).max(i64::from(min)))
}

/// `style` parted into where the box goes in the layout (size, flex, margin) and the rest.
fn split_layout(mut style: StyleRefinement) -> (StyleRefinement, StyleRefinement) {
    let outer = StyleRefinement {
        size: std::mem::take(&mut style.size),
        min_size: std::mem::take(&mut style.min_size),
        max_size: std::mem::take(&mut style.max_size),
        margin: std::mem::take(&mut style.margin),
        flex_grow: style.flex_grow.take(),
        flex_shrink: style.flex_shrink.take(),
        flex_basis: style.flex_basis.take(),
        align_self: style.align_self.take(),
        ..StyleRefinement::default()
    };
    (outer, style)
}

/// A text input whose entry is sent when it is left or Enter is pressed (only a changed text). The text shown follows
/// [`TextField::show`] while the field is not being typed in. For a field kept in a keyed state, as the inspector's
/// rows keep theirs.
pub struct TextField {
    input: Entity<InputState>,
    /// The accessible name.
    name: SharedString,
    /// The text from outside.
    value: String,
    disabled: bool,
    mono: bool,
    /// `text::XS` instead of the input's `text::SM`.
    small: bool,
    readonly: bool,
    placeholder: SharedString,
    /// The text last put into the input (a different one was typed and not yet committed).
    synced: String,
    on_change: Option<Rc<TextHandler>>,
    _subscription: Subscription,
}

/// What a [`TextField`] calls with a changed text.
type TextHandler = dyn Fn(String, &mut Window, &mut App);

impl TextField {
    pub fn new(name: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        Self::with_input(name, input, window, cx)
    }

    /// A field for a time, which takes only what can become one ([`time_only`]).
    pub fn time(name: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| time_only(InputState::new(window, cx)));
        Self::with_input(name, input, window, cx)
    }

    fn with_input(
        name: impl Into<SharedString>,
        input: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription =
            cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.commit(window, cx);
                    window.blur(cx);
                }
                _ if sends_on_blur(input.entity_id(), event, Self::commit, cx) => {
                    this.commit(window, cx);
                    this.follow(window, cx);
                }
                _ => {}
            });
        Self {
            input,
            name: name.into(),
            value: String::new(),
            disabled: false,
            mono: false,
            small: false,
            readonly: false,
            placeholder: SharedString::default(),
            synced: String::new(),
            on_change: None,
            _subscription: subscription,
        }
    }

    /// The accessible name as of now: set when drawing, it follows the language.
    pub fn set_name(&mut self, name: impl Into<SharedString>, cx: &mut Context<Self>) {
        let name = name.into();
        if self.name != name {
            self.name = name;
            cx.notify();
        }
    }

    /// Calls `handler` with a changed text; replaces the handler set before. It runs inside this field's update.
    pub fn on_change(&mut self, handler: impl Fn(String, &mut Window, &mut App) + 'static) {
        self.on_change = Some(Rc::new(handler));
    }

    /// The placeholder and whether the text is in the monospaced font.
    pub fn configure(
        &mut self,
        placeholder: impl Into<SharedString>,
        mono: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = placeholder.into();
        if self.placeholder != placeholder {
            self.placeholder = placeholder.clone();
            self.input.update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
        }
        if mono != self.mono {
            self.mono = mono;
            cx.notify();
        }
    }

    /// A read-only field in `text::XS` (a file's path): it can be focused and its text selected and copied.
    pub fn read_only_small(&mut self, cx: &mut Context<Self>) {
        if !(self.readonly && self.small) {
            self.readonly = true;
            self.small = true;
            cx.notify();
        }
    }

    /// The text from outside, shown unless the field is being typed in.
    pub fn show(&mut self, text_: &str, disabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.value = text_.to_owned();
        if disabled != self.disabled {
            self.disabled = disabled;
            cx.notify();
        }
        self.follow(window, cx);
    }

    /// Puts the text from outside into the input, unless the field is being typed in.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.input.read(cx).value();
        if self.input.focus_handle(cx).is_focused(window) || current.as_ref() != self.synced {
            return;
        }
        if current.as_ref() != self.value {
            self.synced = self.value.clone();
            self.input.update(cx, |input, cx| input.set_value(self.value.clone(), window, cx));
        }
    }

    /// Sends what was typed. Nothing typed sends nothing, also when the text from outside changed meanwhile.
    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().to_string();
        if typed == self.synced {
            return;
        }
        self.synced = typed.clone();
        if typed != self.value {
            self.value = typed.clone();
            if let Some(handler) = self.on_change.clone() {
                handler(typed, window, cx);
            }
        }
    }
}

impl Render for TextField {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w_full().child(
            text_input(&self.input, self.disabled)
                .readonly(self.readonly)
                .aria_label(self.name.clone())
                .when(self.mono, |this| this.font_family(crate::theme::font::MONO))
                .when(self.small, |this| this.text_size(text::XS.size)),
        )
    }
}

/// What a [`NumberField`] says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumberEvent {
    /// A new value, clamped and rounded as the field says; `None`: emptied (only an optional field).
    Changed(Option<f64>),
}

/// The bounds of a [`NumberField`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NumberSpec {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: f64,
    pub integer: bool,
    /// Emptying it sends `None`; otherwise it puts the value back.
    pub optional: bool,
}

impl NumberSpec {
    /// Whether a number below zero can be entered.
    fn negative(&self) -> bool {
        self.min.is_none_or(|min| min < 0.0)
    }
}

/// Whether `text` can be typed into a field of `spec` on the way to a number: digits, a minus at the start where the
/// field takes numbers below zero, one decimal sign (`.` or `,`) where it takes fractions.
fn typeable(text_: &str, spec: &NumberSpec) -> bool {
    let text_ = text_.trim();
    let unsigned = match text_.strip_prefix(['-', '\u{2212}']) {
        Some(rest) if spec.negative() => rest,
        Some(_) => return false,
        None => text_,
    };
    let mut decimal_signs = 0;
    unsigned.chars().all(|c| {
        if c == '.' || c == ',' {
            decimal_signs += 1;
            !spec.integer && decimal_signs == 1
        } else {
            c.is_ascii_digit()
        }
    })
}

/// The number a placeholder stands for, where it shows one (a playlist item's default "100", "±0"); a step from an
/// empty field starts there.
fn placeholder_number(placeholder: &str) -> Option<f64> {
    parse_number(placeholder.trim().trim_start_matches('±'))
}

/// What an entry `text` in a field of `spec` that showed `value` comes to: `Ok(new value)` to send (clamped, rounded),
/// `Err(text)` to show again.
pub fn commit(text_: &str, value: Option<f64>, spec: &NumberSpec) -> Result<Option<f64>, String> {
    let shown = || value.map(plain_number).unwrap_or_default();
    match parse_number(text_) {
        None if spec.optional && text_.trim().is_empty() => Ok(None),
        None => Err(shown()),
        Some(parsed) => {
            let next = clamp(if spec.integer { parsed.round() } else { parsed }, spec.min, spec.max);
            Ok(Some(next))
        }
    }
}

/// The longest pause between two steps of a field that still belong together.
const RUN_GAP: Duration = Duration::from_secs(1);

/// How long a step arrow is held before it steps again, as a browser's number input does.
const HOLD_DELAY: Duration = Duration::from_millis(400);
/// The pause between the steps of a held arrow after the first repeat.
const HOLD_REPEAT: Duration = Duration::from_millis(50);

/// The run of quick steps the change being sent belongs to (see [`step_run`]).
#[derive(Default)]
struct StepRun {
    current: Option<u64>,
    /// The last id given to a run.
    last: u64,
}

impl Global for StepRun {}

/// While a [`NumberField`] says it was stepped (Up, Down, its arrows): the id of the run of quick steps that step
/// belongs to. What is changed under the same id counts as one step of the undo history.
pub fn step_run(cx: &App) -> Option<u64> {
    cx.try_global::<StepRun>().and_then(|run| run.current)
}

/// A new run of quick steps, for steps that are not a [`NumberField`]'s (the step keys on the selected cue).
pub fn new_step_run(cx: &mut App) -> u64 {
    let runs = cx.default_global::<StepRun>();
    runs.last += 1;
    runs.last
}

/// Sets what [`step_run`] gives and returns what it gave before (to set again after), for a change only sent once
/// something else has answered.
pub fn set_step_run(run: Option<u64>, cx: &mut App) -> Option<u64> {
    std::mem::replace(&mut cx.default_global::<StepRun>().current, run)
}

/// The key context round a [`NumberField`]'s input: Up and Down are freed from the input there
/// (`keys::bind_overlay_keys`), so the field steps with them.
pub const NUMBER_FIELD: &str = "NumberField";

/// A number field: an input that takes only what can become a number ([`typeable`]), whose entry is sent when it is
/// left or Enter is pressed (clamped to `min`/`max`, rounded with `integer`; anything not a number puts the value
/// back), and the step arrows at its right while it is hovered or focused, which step on press and again and again while
/// held ([`NumberField::hold`]); Up and Down step it as the arrows do,
/// sending at once, quick steps in a row as one run ([`step_run`]); an empty one steps from what it stands for
/// ([`NumberField::step_from`]) or the number its placeholder shows. The value shown follows [`NumberField::show`]
/// while the field is not being typed in.
pub struct NumberField {
    input: Entity<InputState>,
    spec: NumberSpec,
    /// The accessible name.
    name: SharedString,
    value: Option<f64>,
    disabled: bool,
    hovered: bool,
    /// After the number, where the arrows are while the field is not focused.
    unit: Option<SharedString>,
    /// Without a unit, the value in the monospaced font at `text::XS` (a mark's time).
    mono: bool,
    /// Without arrows ([`NumberField::set_narrow`]).
    narrow: bool,
    placeholder: SharedString,
    /// Where a step from the empty field starts when its placeholder shows no number (see [`NumberField::step_from`]).
    origin: Option<f64>,
    /// The spec as the input's check of what is typed reads it ([`typeable`]).
    typing: Rc<Cell<NumberSpec>>,
    /// Another height than `space(8)` (`space(7)` for a small one).
    height: Option<Pixels>,
    /// The text last put into the input (a different one was typed and not yet committed).
    synced: String,
    /// The run of steps under way and when the last one was.
    run: Option<(u64, Instant)>,
    /// While a step arrow is held: what steps it again and again (see [`NumberField::hold`]).
    held: Option<Task<()>>,
    /// Called with every change besides the event (set by [`NumberField::on_change`]).
    on_change: Option<Rc<NumberHandler>>,
    _subscription: Subscription,
}

/// What a [`NumberField`] calls with a change.
type NumberHandler = dyn Fn(Option<f64>, &mut Window, &mut App);

impl EventEmitter<NumberEvent> for NumberField {}

impl NumberField {
    pub fn new(
        name: impl Into<SharedString>,
        spec: NumberSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let typing = Rc::new(Cell::new(spec));
        let check = typing.clone();
        let input =
            cx.new(|cx| InputState::new(window, cx).validate(move |text_, _| typeable(text_, &check.get())));
        let subscription =
            cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.commit(window, cx);
                    window.blur(cx);
                }
                _ if sends_on_blur(input.entity_id(), event, Self::commit, cx) => {
                    this.commit(window, cx);
                    this.follow(window, cx);
                }
                // Emptied or no longer empty: the placeholder's font (see `render`).
                InputEvent::Change => cx.notify(),
                _ => {}
            });
        Self {
            input,
            spec,
            name: name.into(),
            value: None,
            disabled: false,
            hovered: false,
            unit: None,
            mono: false,
            narrow: false,
            placeholder: SharedString::default(),
            origin: None,
            typing,
            height: None,
            synced: String::new(),
            run: None,
            held: None,
            on_change: None,
            _subscription: subscription,
        }
    }

    /// The accessible name as of now: set when drawing, it follows the language.
    pub fn set_name(&mut self, name: impl Into<SharedString>, cx: &mut Context<Self>) {
        let name = name.into();
        if self.name != name {
            self.name = name;
            cx.notify();
        }
    }

    /// Calls `handler` with each change (for a field kept in a keyed state, which has no subscriber); replaces the
    /// handler set before. It runs inside this field's update.
    pub fn on_change(&mut self, handler: impl Fn(Option<f64>, &mut Window, &mut App) + 'static) {
        self.on_change = Some(Rc::new(handler));
    }

    /// Bounds, unit and placeholder as of now (they may follow the edited cues: a mixed value is optional).
    pub fn configure(
        &mut self,
        spec: NumberSpec,
        unit: Option<SharedString>,
        placeholder: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.spec = spec;
        self.typing.set(spec);
        if unit != self.unit {
            self.unit = unit;
            let align = if self.unit.is_some() { TextAlign::Right } else { TextAlign::Left };
            self.input.update(cx, |input, cx| input.set_text_align(align, cx));
            cx.notify();
        }
        if self.placeholder != placeholder {
            self.placeholder = placeholder.clone();
            self.input.update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
        }
    }

    /// What an empty field stands for, where its placeholder says it in words ("file end": the file's length): a step
    /// from the empty field starts there. Set when drawing, with the placeholder.
    pub fn step_from(&mut self, origin: Option<f64>) {
        self.origin = origin;
    }

    /// Another height than `space(8)` (e.g. `space(7)`).
    pub fn set_height(&mut self, height: Pixels) {
        self.height = Some(height);
    }

    /// The value in the monospaced font at `text::XS` (a field without a unit).
    pub fn set_mono(&mut self, mono: bool, cx: &mut Context<Self>) {
        if self.mono != mono {
            self.mono = mono;
            cx.notify();
        }
    }

    /// For a narrow place: no arrows and no room for them, the number in the middle. The keys still step it.
    pub fn set_narrow(&mut self, cx: &mut Context<Self>) {
        self.narrow = true;
        self.input.update(cx, |input, cx| input.set_text_align(TextAlign::Center, cx));
    }

    fn changed(&mut self, next: Option<f64>, window: &mut Window, cx: &mut Context<Self>) {
        self.value = next;
        cx.emit(NumberEvent::Changed(next));
        if let Some(handler) = self.on_change.clone() {
            handler(next, window, cx);
        }
    }

    /// The text in the field and its placeholder.
    #[cfg(test)]
    pub fn shown_text(&self, cx: &App) -> (SharedString, SharedString) {
        (self.input.read(cx).value(), self.placeholder.clone())
    }

    /// Takes the focus, its text selected (to type over it).
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// Whether the field is being typed in.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    /// The value from the show, shown unless the field is being typed in; `disabled` takes the arrows away.
    pub fn show(&mut self, value: Option<f64>, disabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.value = value;
        if disabled != self.disabled {
            self.disabled = disabled;
            cx.notify();
        }
        self.follow(window, cx);
    }

    /// Puts the value into the input. Not while the field is typed in, nor while what was typed waits for the field's
    /// blur, which comes after the frame that drew the field without the focus.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.input.read(cx).value();
        if self.input.focus_handle(cx).is_focused(window) || current.as_ref() != self.synced {
            return;
        }
        let text_ = self.value.map(plain_number).unwrap_or_default();
        if current.as_ref() != text_ {
            self.synced = text_.clone();
            self.input.update(cx, |input, cx| input.set_value(text_, window, cx));
        }
    }

    /// Sends what was typed. Nothing typed sends nothing, also when the value changed meanwhile.
    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().to_string();
        if typed == self.synced {
            return;
        }
        match commit(&typed, self.value, &self.spec) {
            Ok(next) => {
                let text_ = next.map(plain_number).unwrap_or_default();
                self.synced = text_.clone();
                if text_ != typed {
                    self.input.update(cx, |input, cx| input.set_value(text_, window, cx));
                }
                if next != self.value {
                    self.run = None;
                    self.changed(next, window, cx);
                }
            }
            Err(text_) => {
                self.synced = text_.clone();
                self.input.update(cx, |input, cx| input.set_value(text_, window, cx));
            }
        }
    }

    /// A step arrow: as the arrow keys of a number input, then sent.
    fn step_by(&mut self, direction: f64, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().to_string();
        let from = parse_number(&typed)
            .or(self.value)
            .or(self.origin)
            .or_else(|| placeholder_number(&self.placeholder))
            .unwrap_or(0.0);
        let next = clamp(from + direction * self.spec.step, self.spec.min, self.spec.max);
        let next = parse_number(&plain_number(next)).unwrap_or(next);
        self.synced = plain_number(next);
        self.input.update(cx, |input, cx| input.set_value(plain_number(next), window, cx));
        if Some(next) != self.value {
            let now = cx.background_executor().now();
            let run = match self.run {
                Some((run, last)) if now.saturating_duration_since(last) <= RUN_GAP => run,
                _ => new_step_run(cx),
            };
            self.run = Some((run, now));
            let before = set_step_run(Some(run), cx);
            self.changed(Some(next), window, cx);
            set_step_run(before, cx);
        }
    }

    /// A step arrow pressed: one step at once, then, held for [`HOLD_DELAY`], one every [`HOLD_REPEAT`] until it is
    /// let go ([`NumberField::release`]). The steps are one run, so one step of the undo history.
    fn hold(&mut self, direction: f64, window: &mut Window, cx: &mut Context<Self>) {
        self.step_by(direction, window, cx);
        self.held = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(HOLD_DELAY).await;
            while this.update_in(cx, |this, window, cx| this.step_by(direction, window, cx)).is_ok() {
                cx.background_executor().timer(HOLD_REPEAT).await;
            }
        }));
    }

    /// A held step arrow let go (or gone): it steps no more.
    fn release(&mut self) {
        self.held = None;
    }

    fn arrow(&self, direction: f64, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, glyph, label) = if direction > 0.0 {
            ("increase", Icon::CaretUp, t!("input.increase"))
        } else {
            ("decrease", Icon::CaretDown, t!("input.decrease"))
        };
        clickable(
            div()
                .id(id)
                .role(gpui_kit::Role::Button)
                .aria_label(label)
                .flex()
                .h(space(3.5))
                .w(space(4.0))
                .items_center()
                .justify_center()
                .rounded(radius::SM)
                .text_color(rgb(color::MUTED_FOREGROUND))
                .hover(|style| style.bg(rgb(color::ACCENT)).text_color(rgb(color::FG)))
                .child(icon(glyph, px(12.0))),
        )
        // The pointer steps on press and keeps stepping while held; a click from the keyboard or assistive
        // technology steps once.
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.hold(direction, window, cx);
            }),
        )
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.release()))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.release()))
        .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
            cx.stop_propagation();
            if !matches!(e, ClickEvent::Mouse(_)) {
                this.step_by(direction, window, cx);
            }
        }))
    }
}

impl Render for NumberField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.input.focus_handle(cx).is_focused(window);
        // With a unit the arrows take its place while the field has the focus; without, they show on hover too.
        let shows_arrows =
            !self.disabled && !self.narrow && (focused || (self.hovered && self.unit.is_none()));
        if !shows_arrows {
            // Gone, the arrow would never hear that it was let go.
            self.release();
        }
        // They lie over the unit, which keeps its width: the number stays where it is.
        let arrows = shows_arrows.then(|| {
            let arrows = div().flex().flex_col().child(self.arrow(1.0, cx)).child(self.arrow(-1.0, cx));
            let over = div().flex().items_center().justify_center();
            over.when(self.unit.is_some(), |this| this.absolute().inset_0()).child(arrows)
        });
        let unit = self.unit.clone().map(|unit| {
            div()
                .pr(space(0.5))
                .text(text::XS)
                .text_color(rgb(color::DIM))
                .whitespace_nowrap()
                .when(shows_arrows, |this| this.invisible())
                .child(unit)
        });
        // A `space(1)` gap after the text, then the cell of the unit and the arrows, centred.
        let suffix = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .min_w(space(4.0))
            .ml(space(1.0));
        div()
            .id("number-field")
            .key_context(NUMBER_FIELD)
            .w_full()
            .on_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, window, cx| {
                let direction = match e.keystroke.key.as_str() {
                    "up" => 1.0,
                    "down" => -1.0,
                    _ => return,
                };
                if this.disabled || e.keystroke.modifiers.modified() {
                    return;
                }
                window.prevent_default();
                cx.stop_propagation();
                this.step_by(direction, window, cx);
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            .child(
                text_input(&self.input, self.disabled)
                    .aria_label(self.name.clone())
                    .pr(space(1.0))
                    .when_some(self.height, |this, height| this.h(height))
                    .when(self.unit.is_some(), |this| {
                        // The value monospaced at 13 px; empty, the placeholder in the sans font at `text::XS`
                        // (gpui-base draws a placeholder in the input's own font, and "unchanged" in the mono would run
                        // into the unit).
                        let this = this.text_right();
                        if self.input.read(cx).value().is_empty() {
                            this.text(text::XS)
                        } else {
                            this.mono().text_size(px(13.0))
                        }
                    })
                    .when(self.mono && self.unit.is_none(), |this| this.mono().text(text::XS))
                    .map(|this| {
                        if self.narrow {
                            // The element's own alignment wins over the input's.
                            this.px(space(1.0)).text_center()
                        } else {
                            this.suffix(suffix.children(unit).children(arrows))
                        }
                    }),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_clamped_rounded_or_put_back() {
        let spec =
            NumberSpec { min: Some(-40.0), max: Some(-6.0), step: 1.0, integer: true, optional: false };
        assert_eq!(commit("-14,4", Some(-14.0), &spec), Ok(Some(-14.0)));
        assert_eq!(commit("0", Some(-14.0), &spec), Ok(Some(-6.0)));
        assert_eq!(commit("-99", Some(-14.0), &spec), Ok(Some(-40.0)));
        assert_eq!(commit("abc", Some(-14.0), &spec), Err("-14".into()));
        assert_eq!(commit("", Some(-14.0), &spec), Err("-14".into()));
        let optional = NumberSpec { optional: true, ..spec };
        assert_eq!(commit(" ", Some(-14.0), &optional), Ok(None));
    }

    #[test]
    fn a_missing_value_stays_a_choice() {
        let choices = vec![Choice::new(String::new(), "Default"), Choice::new("ALSA".to_owned(), "ALSA")];
        assert_eq!(with_missing(choices.clone(), Some(&"ALSA".to_owned()), "gone").len(), 2);
        let kept = with_missing(choices, Some(&"JACK".to_owned()), "JACK (gone)");
        assert_eq!(kept.last().map(|choice| choice.label.as_ref()), Some("JACK (gone)"));
    }

    struct Checks;

    impl Render for Checks {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            super::super::track_input(window, cx);
            div()
                .p(px(20.0))
                .child(checkbox("box", true, false, "Box", |_, _, _| {}))
                .child(super::super::outline("after", true).child("B"))
        }
    }

    /// The arrows take the unit's place without moving the number.
    #[gpui_kit::test]
    fn the_number_stays_where_it_is_when_the_arrows_come(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        for unit in ["dB", "s", "semitones"] {
            let window = cx.add_window(|window, cx| {
                let mut field = NumberField::new("Level", NumberSpec::default(), window, cx);
                field.configure(NumberSpec::default(), Some(unit.into()), "".into(), window, cx);
                field.show(Some(-12.5), false, window, cx);
                field
            });
            let mut number = |focus: bool| {
                if focus {
                    window.update(cx, |field, window, cx| field.focus(window, cx)).unwrap();
                }
                for _ in 0..2 {
                    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
                    cx.run_until_parked();
                }
                window
                    .update(cx, |field, window, cx| {
                        assert_eq!(field.input.focus_handle(cx).is_focused(window), focus);
                        field.input.read(cx).range_to_bounds(&(0..1)).unwrap()
                    })
                    .unwrap()
            };
            let before = number(false);
            assert_eq!(number(true), before, "{unit}");
        }
    }

    /// A box is as high as it is told to be, however low.
    #[gpui_kit::test]
    fn a_low_field_keeps_its_height(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        for height in [20.0, 26.0, 28.0, 32.0] {
            let window = cx.add_window(|window, cx| {
                let mut field = NumberField::new("Level", NumberSpec::default(), window, cx);
                field.set_height(px(height));
                field
            });
            let input = window.update(cx, |field, _, _| ("input", field.input.entity_id())).unwrap();
            let drawn = cx
                .update_window(window.into(), |_, window, cx| {
                    window.render_frame(cx);
                    window.find(input).bounds().size.height
                })
                .unwrap();
            assert_eq!(drawn, px(height));
        }
    }

    /// Tab brings the checkbox's ring round its box (16 px, 1 px border, the ring 1 px outside it), and only while it
    /// has the focus.
    #[gpui_kit::test]
    fn a_checkbox_shows_its_ring_round_the_box(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|_| Checks);
            gpui_kit::base::Root::new(view, window, cx)
        });
        let ring = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.within("box").try_find("focus-ring").map(|ring| ring.bounds())
            })
            .unwrap()
        };
        assert_eq!(ring(cx), None);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press("tab", cx);
        })
        .unwrap();
        let bounds = ring(cx).expect("Tab rings the checkbox");
        assert_eq!(bounds.size, gpui_kit::size(px(22.0), px(22.0)));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press("tab", cx);
        })
        .unwrap();
        assert_eq!(ring(cx), None, "the focus moved on");
    }

    struct Picker;

    impl Render for Picker {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let choices = vec![Choice::new(1, "One"), Choice::new(2, "Two")];
            div().size_full().p(px(40.0)).child(
                div()
                    .w(px(320.0))
                    .child(select("picker", choices, &1, false, "Picker", |_, _, _| {}).stretch()),
            )
        }
    }

    /// A select's choices open below it centred on it, so they grow from the middle of their top edge, and at least as
    /// wide as it: the trigger's width inside their padding and border.
    #[gpui_kit::test]
    fn a_selects_choices_open_centred_below_it(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.add_window(|_, _| Picker);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("picker", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let (trigger, menu) = (window.find("picker").bounds(), window.find("menu").bounds());
            assert_eq!(
                menu.size.width,
                trigger.size.width + px(10.0),
                "as wide as the trigger inside: {menu:?}"
            );
            assert!(
                (menu.center().x - trigger.center().x).abs() < px(1.0),
                "centred: {menu:?} under {trigger:?}"
            );
            assert!(menu.top() > trigger.bottom(), "below it");
        })
        .unwrap();
    }

    struct LongPicker(gpui_kit::Pixels);

    impl Render for LongPicker {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let choices = vec![Choice::new(1, "One"), Choice::new(2, "A very long title ".repeat(40))];
            div().size_full().p(px(40.0)).child(div().w(self.0).child(select(
                "picker",
                choices,
                &1,
                false,
                "Picker",
                |_, _, _| {},
            )))
        }
    }

    /// A very long choice is cut off: the list gets no wider than 400 px, or than its field where that is wider, and
    /// its items stay one line high.
    #[gpui_kit::test]
    fn a_long_choice_does_not_widen_the_list(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        for (field, width) in [(200.0, 400.0), (600.0, 610.0)] {
            let window = cx.add_window(move |_, _| LongPicker(px(field)));
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click("picker", cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                let (menu, item) =
                    (window.find("menu").bounds(), window.find(("menu-item", 1usize)).bounds());
                assert_eq!(menu.size.width, px(width), "under a field of {field}");
                assert_eq!(item.size.width, px(width - 10.0));
                assert_eq!(item.size.height, px(30.0));
            })
            .unwrap();
        }
    }

    struct Recorder(Rc<std::cell::RefCell<Vec<i32>>>);

    impl Render for Recorder {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let picked = self.0.clone();
            let choices = vec![Choice::new(1, "One"), Choice::new(2, "Two")];
            div().size_full().p(px(40.0)).child(div().w(px(320.0)).child(select(
                "picker",
                choices,
                &1,
                false,
                "Picker",
                move |value, _, _| picked.borrow_mut().push(value),
            )))
        }
    }

    /// Picking the chosen one again changes nothing; another one is passed on.
    #[gpui_kit::test]
    fn picking_the_chosen_one_again_changes_nothing(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        let picked = Rc::new(std::cell::RefCell::new(Vec::new()));
        let window = cx.add_window({
            let picked = picked.clone();
            move |window, cx| {
                let view = cx.new(|_| Recorder(picked));
                gpui_kit::base::Root::new(view, window, cx)
            }
        });
        for item in [0usize, 1] {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click("picker", cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                window.click(("menu-item", item), cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
        assert_eq!(*picked.borrow(), vec![2]);
    }

    struct Stepper(Entity<NumberField>);

    impl Render for Stepper {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(200.0)).child(self.0.clone())
        }
    }

    /// Up and Down step a focused number field and send it at once, within its bounds; with a modifier they don't.
    #[gpui_kit::test]
    fn up_and_down_step_a_number_field(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let spec = NumberSpec { min: Some(0.0), max: Some(2.0), step: 1.0, integer: true, optional: false };
        let (view, window) = cx.add_window_view(|window, cx| {
            let field = cx.new(|cx| {
                let mut field = NumberField::new("Channels", spec, window, cx);
                field.on_change(move |value, _, _| seen.borrow_mut().push(value));
                field.show(Some(1.0), false, window, cx);
                field
            });
            Stepper(field)
        });
        let field = window.read_entity(&view, |view, _| view.0.clone());
        window.update(|window, cx| field.update(cx, |field, cx| field.focus(window, cx)));
        for key in ["up", "up", "down", "ctrl-down"] {
            window.update(|window, cx| {
                window.render_frame(cx);
                window.press(key, cx);
            });
        }
        assert_eq!(*sent.borrow(), vec![Some(2.0), Some(1.0)], "the second Up stops at the maximum");
    }

    /// Quick steps in a row are one run, also the other way; a pause or an entry typed in between begins another.
    #[gpui_kit::test]
    fn quick_steps_are_one_run(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        crate::theme::init_test(cx);
        let runs = Rc::new(RefCell::new(Vec::new()));
        let seen = runs.clone();
        let spec = NumberSpec { step: 1.0, ..NumberSpec::default() };
        let (view, window) = cx.add_window_view(|window, cx| {
            let field = cx.new(|cx| {
                let mut field = NumberField::new("Level", spec, window, cx);
                field.on_change(move |_, _, cx| seen.borrow_mut().push(step_run(cx)));
                field.show(Some(0.0), false, window, cx);
                field
            });
            Stepper(field)
        });
        let field = window.read_entity(&view, |view, _| view.0.clone());
        for (direction, pause) in [(1.0, 0), (1.0, 900), (-1.0, 900), (1.0, 1100)] {
            window.executor().advance_clock(Duration::from_millis(pause));
            window.update(|window, cx| field.update(cx, |field, cx| field.step_by(direction, window, cx)));
        }
        window.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.input.update(cx, |input, cx| input.set_value("7", window, cx));
                field.commit(window, cx);
                field.step_by(1.0, window, cx);
            });
            assert_eq!(step_run(cx), None, "only while it is said");
        });
        assert_eq!(*runs.borrow(), vec![Some(1), Some(1), Some(1), Some(2), None, Some(3)]);
    }

    /// A held arrow steps at once, again after a pause, then quickly, all in one run, until it is let go.
    #[gpui_kit::test]
    fn a_held_arrow_keeps_stepping(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let spec = NumberSpec { step: 1.0, ..NumberSpec::default() };
        let (view, window) = cx.add_window_view(|window, cx| {
            let field = cx.new(|cx| {
                let mut field = NumberField::new("Level", spec, window, cx);
                field.on_change(move |value, _, cx| seen.borrow_mut().push((value, step_run(cx))));
                field.show(Some(0.0), false, window, cx);
                field
            });
            Stepper(field)
        });
        let field = window.read_entity(&view, |view, _| view.0.clone());
        let values = || sent.borrow().iter().map(|(value, _)| value.unwrap()).collect::<Vec<_>>();
        // Focused, so the arrows are shown (gone, they would be let go).
        window.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.focus(window, cx);
                field.hold(1.0, window, cx);
            });
        });
        assert_eq!(values(), vec![1.0], "the first step on the press");
        window.executor().advance_clock(HOLD_DELAY - Duration::from_millis(1));
        window.run_until_parked();
        assert_eq!(values(), vec![1.0]);
        window.executor().advance_clock(Duration::from_millis(1) + HOLD_REPEAT * 2);
        window.run_until_parked();
        assert_eq!(values(), vec![1.0, 2.0, 3.0, 4.0]);
        window.update(|_, cx| field.update(cx, |field, _| field.release()));
        window.executor().advance_clock(HOLD_DELAY * 4);
        window.run_until_parked();
        assert_eq!(values(), vec![1.0, 2.0, 3.0, 4.0], "let go, it steps no more");
        assert!(sent.borrow().iter().all(|(_, run)| *run == sent.borrow()[0].1), "one run");
    }

    struct Boxes {
        name: Entity<InputState>,
        empty: Entity<InputState>,
    }

    impl Render for Boxes {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(text_input(&self.name, true).aria_label("Name"))
                .child(text_input(&self.empty, true).aria_label("Empty"))
        }
    }

    /// A disabled text input is a still box: announced as a disabled text input with its value, the placeholder shown
    /// where it is empty, nothing to focus.
    #[gpui_kit::test]
    fn a_disabled_input_is_a_still_box(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::{TestQueryExt, TestWindowExt};
        crate::theme::init_test(cx);
        let window = cx.add_window(|window, cx| Boxes {
            name: cx.new(|cx| InputState::new(window, cx).default_value("Show")),
            empty: cx.new(|cx| InputState::new(window, cx).placeholder("none")),
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let name = window.find_by_label("Name");
            assert_eq!(
                (name.role(), name.disabled(), name.value()),
                (Some(Role::TextInput), Some(true), Some("Show"))
            );
            assert_eq!(window.find_by_label("Empty").value(), Some(""));
            assert!(window.focused(cx).is_none());
        })
        .unwrap();
    }

    /// `commit_typing` sends what the focused field holds at once, before the blur reaches it, and leaves it; the
    /// blur then sends nothing more (the backend has not answered yet, so the field would send the same text again).
    /// A field left the usual way still sends on its blur.
    #[gpui_kit::test]
    fn commit_typing_sends_before_the_blur_and_only_once(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::<String>::new()));
        let seen = sent.clone();
        let window = cx.add_window(|window, cx| {
            let mut field = TextField::new("Title", window, cx);
            field.on_change(move |text_, _, _| seen.borrow_mut().push(text_));
            field.show("Cue", false, window, cx);
            field
        });
        // Focus events need an active window.
        cx.update_window(window.into(), |_, window, _| window.activate_window()).unwrap();
        let type_in = |text_: &'static str, cx: &mut gpui_kit::TestAppContext| {
            window.update(cx, |field, window, cx| field.input.focus_handle(cx).focus(window, cx)).unwrap();
            // The frame that tells the input it has the focus.
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
            cx.run_until_parked();
            window
                .update(cx, |field, window, cx| {
                    field.input.update(cx, |input, cx| input.set_value(text_, window, cx));
                })
                .unwrap();
        };
        type_in("Intro", cx);
        cx.update_window(window.into(), |_, window, cx| {
            crate::widgets::commit_typing(window, cx);
            assert_eq!(*sent.borrow(), ["Intro"], "sent before the blur");
            window.render_frame(cx);
            assert!(window.focused(cx).is_none());
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(*sent.borrow(), ["Intro"], "the blur sends nothing more");
        // Nothing typed into: nothing to send, and the next blur is the field's own again.
        cx.update_window(window.into(), |_, window, cx| crate::widgets::commit_typing(window, cx)).unwrap();
        type_in("Outro", cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.blur(cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(*sent.borrow(), ["Intro", "Outro"]);
    }

    /// A whole-number field takes digits only; Up and Down step it within its limits, announced as changes.
    #[gpui_kit::test]
    fn a_whole_number_field_takes_digits_and_steps(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::test::TestWindowExt;

        struct Port {
            input: Entity<InputState>,
            seen: Rc<RefCell<Vec<String>>>,
            _changes: Subscription,
        }
        impl gpui_kit::Render for Port {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                stepping(&self.input, 1, Some(3), text_input(&self.input, false))
            }
        }
        crate::theme::init_test(cx);
        let window = cx.add_window(|window, cx| {
            let input = cx.new(|cx| digits_only(InputState::new(window, cx)));
            let seen = Rc::new(RefCell::new(Vec::new()));
            let record = seen.clone();
            let _changes = cx.subscribe(&input, move |_, input, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    record.borrow_mut().push(input.read(cx).value().to_string());
                }
            });
            input.update(cx, |input, cx| input.focus(window, cx));
            Port { input, seen, _changes }
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.activate_window();
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        for key in ["2", "x", "up", "up", "up", "down"] {
            cx.update_window(window.into(), |_, window, cx| {
                let mut stroke = gpui_kit::Keystroke::parse(key).unwrap();
                if key.len() == 1 {
                    stroke.key_char = Some(key.to_owned());
                }
                window.dispatch_keystroke(stroke, cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
        let seen = window.update(cx, |port, _, _| port.seen.borrow().clone()).unwrap();
        assert_eq!(seen, ["2", "3", "3", "3", "2"], "no letter; up to 3 at most");
    }

    /// A right click opens our menu in the program's language (not the input's own); its items act on the field.
    #[gpui_kit::test]
    fn a_text_field_has_our_context_menu(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|window, cx| {
            let mut field = TextField::new("Title", window, cx);
            field.show("Intro", false, window, cx);
            field
        });
        cx.update_window(window.into(), |_, window, _| window.activate_window()).unwrap();
        let id = window.update(cx, |field, _, _| ("text-menu", field.input.entity_id().as_u64())).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(id, cx);
            window.render_frame(cx);
            window.render_frame(cx);
            assert_eq!(window.find(("menu-item", 1usize)).label(), Some(t!("text_menu.copy").as_str()));
            assert_eq!(window.find(("menu-item", 1usize)).disabled(), Some(true), "nothing selected to copy");
            window.click(("menu-item", 4usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        let selected = window.update(cx, |field, _, cx| field.input.read(cx).selected_value()).unwrap();
        assert_eq!(selected.as_ref(), "Intro", "Select all");
    }

    /// A save sends what the focused field holds and leaves the focus in it: its blur sends nothing more, unless more
    /// was typed after the save.
    #[gpui_kit::test]
    fn a_save_sends_the_field_and_leaves_the_focus_in_it(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::<String>::new()));
        let seen = sent.clone();
        let window = cx.add_window(|window, cx| {
            let mut field = TextField::new("Title", window, cx);
            field.on_change(move |text_, _, _| seen.borrow_mut().push(text_));
            field.show("", false, window, cx);
            field
        });
        cx.update_window(window.into(), |_, window, _| window.activate_window()).unwrap();
        window.update(cx, |field, window, cx| field.input.focus_handle(cx).focus(window, cx)).unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        cx.run_until_parked();
        let save_then_leave = |typed: &'static str, cx: &mut gpui_kit::TestAppContext| {
            // Typed, then saved with a later key: the input's events of the typing come first.
            cx.update_window(window.into(), |_, window, cx| window.input(typed, cx)).unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                crate::widgets::commit_typing_in_place(window, cx);
                window.render_frame(cx);
                assert!(window.focused(cx).is_some(), "the field keeps the focus");
            })
            .unwrap();
            cx.run_until_parked();
        };
        save_then_leave("Intro", cx);
        assert_eq!(*sent.borrow(), ["Intro"]);
        // Typed on after the save: the blur sends it.
        cx.update_window(window.into(), |_, window, cx| window.input(" 2", cx)).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.blur(cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(*sent.borrow(), ["Intro", "Intro 2"]);
        // Saved and left without typing: nothing more.
        window.update(cx, |field, window, cx| field.input.focus_handle(cx).focus(window, cx)).unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        cx.run_until_parked();
        save_then_leave("!", cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.blur(cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(*sent.borrow(), ["Intro", "Intro 2", "Intro 2!"]);
    }

    /// A focused field nothing was typed into sends nothing when it is left, though its value changed meanwhile: it
    /// shows the new one.
    #[gpui_kit::test]
    fn a_field_left_untouched_follows_the_value(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::test::TestWindowExt;

        struct Both {
            text: Entity<TextField>,
            number: Entity<NumberField>,
        }
        impl Render for Both {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(px(200.0)).child(self.text.clone()).child(self.number.clone())
            }
        }
        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::<String>::new()));
        let (texts, numbers) = (sent.clone(), sent.clone());
        let window = cx.add_window(|window, cx| Both {
            text: cx.new(|cx| {
                let mut field = TextField::new("Title", window, cx);
                field.on_change(move |text_, _, _| texts.borrow_mut().push(text_));
                field.show("Old", false, window, cx);
                field
            }),
            number: cx.new(|cx| {
                let spec = NumberSpec { step: 1.0, ..NumberSpec::default() };
                let mut field = NumberField::new("Time", spec, window, cx);
                field.on_change(move |value, _, _| numbers.borrow_mut().push(format!("{value:?}")));
                field.show(Some(2.0), false, window, cx);
                field
            }),
        });
        cx.update_window(window.into(), |_, window, _| window.activate_window()).unwrap();
        let (text_, number) =
            window.update(cx, |both, _, _| (both.text.clone(), both.number.clone())).unwrap();
        let inputs =
            [text_.read_with(cx, |f, _| f.input.clone()), number.read_with(cx, |f, _| f.input.clone())];
        let frame = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
            cx.run_until_parked();
        };
        for (input, title, time) in [(&inputs[0], "New", 3.0), (&inputs[1], "Newer", 4.0)] {
            cx.update_window(window.into(), |_, window, cx| input.focus_handle(cx).focus(window, cx))
                .unwrap();
            frame(cx);
            cx.update_window(window.into(), |_, window, cx| {
                text_.update(cx, |field, cx| field.show(title, false, window, cx));
                number.update(cx, |field, cx| field.show(Some(time), false, window, cx));
                window.blur(cx);
            })
            .unwrap();
            frame(cx);
        }
        assert!(sent.borrow().is_empty(), "nothing was typed: {:?}", sent.borrow());
        let shown = inputs.map(|input| input.read_with(cx, |input, _| input.value().to_string()));
        assert_eq!(shown, ["Newer", "4"]);
    }

    /// A number field takes digits; a minus only at the start and only where it goes below zero; one decimal sign
    /// only where it takes fractions.
    #[test]
    fn typing_takes_only_what_can_become_a_number() {
        let signed = NumberSpec { step: 0.1, ..NumberSpec::default() };
        let whole = NumberSpec { min: Some(0.0), step: 1.0, integer: true, ..NumberSpec::default() };
        for text_ in ["", "-", "\u{2212}", "-1", "1.", ",5", "-0,25", " 3 "] {
            assert!(typeable(text_, &signed), "{text_:?}");
        }
        for text_ in ["a", "1a", "1-", "--1", "1.2.3", "1,2.3", "1e3", "+1", "∞"] {
            assert!(!typeable(text_, &signed), "{text_:?}");
        }
        assert!(typeable("42", &whole));
        for text_ in ["-", "-1", "1.5", "1,"] {
            assert!(!typeable(text_, &whole), "{text_:?}");
        }
        let above_minus_one = NumberSpec { min: Some(-1.0), ..signed };
        assert!(typeable("-0.5", &above_minus_one));
    }

    /// A time field takes digits, up to two colons and one decimal sign after them; every time shown can be typed.
    #[test]
    fn typing_takes_only_what_can_become_a_time() {
        for text_ in ["", "90", "1:", "1:30", "1:00:00", ":30", "12,5", "1:05.25", "1:00:00,5", " 3 "] {
            assert!(time_typeable(text_), "{text_:?}");
        }
        for text_ in ["a", "1m", "-5", "\u{2212}5", "+1", "1e3", "1:2:3:4", "1.2.3", "1,5:30", "1 30"] {
            assert!(!time_typeable(text_), "{text_:?}");
        }
        for secs in [0.0, 12.5, 65.25, 3600.5, 360_000.0] {
            assert!(time_typeable(&crate::input::time_text(secs)), "{secs}");
            assert!(time_typeable(&crate::format::watch_time(secs)), "{secs}");
        }
    }

    /// What cannot be part of a time is not typed at all.
    #[test]
    fn an_address_field_takes_what_can_become_an_address() {
        for text_ in ["", "1", "10.", "10.0.0.5", " 10.0.0.5 ", "10.0.0.0/", "10.0.0.0/24", "10..5", "1010.0"]
        {
            assert!(address_typeable(text_), "{text_:?}");
        }
        for text_ in
            ["x", "-1", "10,0", "10.0.0.5.", "10.0.0.0/2/4", "10.0.0/2.4", "10.0.0.5 10.0.0.6", "::1"]
        {
            assert!(!address_typeable(text_), "{text_:?}");
        }
    }

    #[gpui_kit::test]
    fn a_time_field_takes_only_times(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|window, cx| TextField::time("At", window, cx));
        cx.update_window(window.into(), |_, window, cx| {
            window.activate_window();
            window.render_frame(cx);
        })
        .unwrap();
        window
            .update(cx, |field, window, cx| field.input.update(cx, |input, cx| input.focus(window, cx)))
            .unwrap();
        for key in ["1", "x", "-", ":", "3", "0", ",", ":", "5"] {
            cx.update_window(window.into(), |_, window, cx| {
                let mut stroke = gpui_kit::Keystroke::parse(key).unwrap();
                stroke.key_char = Some(key.to_owned());
                window.dispatch_keystroke(stroke, cx);
            })
            .unwrap();
        }
        let typed = window.update(cx, |field, _, cx| field.input.read(cx).value().to_string()).unwrap();
        assert_eq!(typed, "1:30,5");
    }

    /// A placeholder that shows a number gives it; one in words gives none.
    #[test]
    fn a_placeholder_may_stand_for_a_number() {
        assert_eq!(placeholder_number("100"), Some(100.0));
        assert_eq!(placeholder_number("±0"), Some(0.0));
        assert_eq!(placeholder_number("-0,5"), Some(-0.5));
        assert_eq!(placeholder_number("file end"), None);
        assert_eq!(placeholder_number(""), None);
    }

    /// Letters and signs the field does not take are not typed at all; an empty field steps from its placeholder.
    #[gpui_kit::test]
    fn a_number_field_takes_only_numbers_and_steps_from_its_placeholder(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let spec = NumberSpec { min: Some(50.0), max: Some(150.0), step: 1.0, integer: true, optional: true };
        let (view, window) = cx.add_window_view(|window, cx| {
            let field = cx.new(|cx| {
                let mut field = NumberField::new("Rate", spec, window, cx);
                field.on_change(move |value, _, _| seen.borrow_mut().push(value));
                field.configure(spec, Some("%".into()), "100".into(), window, cx);
                field.show(None, false, window, cx);
                field
            });
            Stepper(field)
        });
        let field = window.read_entity(&view, |view, _| view.0.clone());
        window.update(|window, cx| field.update(cx, |field, cx| field.focus(window, cx)));
        window.update(|window, cx| {
            window.render_frame(cx);
            window.press("up", cx);
        });
        assert_eq!(*sent.borrow(), vec![Some(101.0)], "from the 100 shown, not from 0");
        window.update(|window, cx| {
            field.update(cx, |field, cx| field.input.update(cx, |input, cx| input.set_value("", window, cx)));
        });
        for key in ["8", "x", "-", ".", "0"] {
            window.update(|window, cx| {
                let mut stroke = gpui_kit::Keystroke::parse(key).unwrap();
                stroke.key_char = Some(key.to_owned());
                window.dispatch_keystroke(stroke, cx);
            });
        }
        let typed = window.update(|_, cx| field.read(cx).input.read(cx).value().to_string());
        assert_eq!(typed, "80", "no letter, minus or decimal sign in a whole number from 50");
    }

    /// An empty end field that says "file end" steps from the file's length; a value typed in or shown comes first.
    #[gpui_kit::test]
    fn an_empty_field_steps_from_what_it_stands_for(cx: &mut gpui_kit::TestAppContext) {
        use std::cell::RefCell;

        crate::theme::init_test(cx);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let spec = NumberSpec { min: Some(0.0), step: 0.1, optional: true, ..NumberSpec::default() };
        let (view, window) = cx.add_window_view(|window, cx| {
            let field = cx.new(|cx| {
                let mut field = NumberField::new("End", spec, window, cx);
                field.on_change(move |value, _, _| seen.borrow_mut().push(value));
                field.configure(spec, Some("s".into()), "file end".into(), window, cx);
                field.step_from(Some(12.5));
                field.show(None, false, window, cx);
                field
            });
            Stepper(field)
        });
        let field = window.read_entity(&view, |view, _| view.0.clone());
        window.update(|window, cx| field.update(cx, |field, cx| field.step_by(-1.0, window, cx)));
        window.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.show(Some(3.0), false, window, cx);
                field.step_by(1.0, window, cx);
            })
        });
        assert_eq!(*sent.borrow(), vec![Some(12.4), Some(3.1)]);
    }

    /// Digits too many for a number step within the limits too.
    #[test]
    fn a_step_stays_within_the_limits() {
        assert_eq!(stepped("9223372036854775807", 1, 0, None), i64::MAX);
        assert_eq!(stepped("99999999999999999999", -1, 1, Some(65535)), 65535);
        assert_eq!(stepped("", -1, 1, Some(65535)), 1);
        assert_eq!(stepped("7", 1, 0, None), 8);
    }
}
