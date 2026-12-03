//! Form controls as the web UI's forms draw them: a labelled field (`field` in `lib/ui.ts`: `flex flex-col
//! items-stretch gap-1 text-xs text-muted-foreground`), a hint (`hint`), the checkbox with its label (`check`:
//! `flex items-center gap-2 text-[13px] text-fg-2`; `checkbox.svelte`), the select (`SimpleSelect.svelte` over
//! `select-trigger.svelte`), the text input (`input.svelte`) and the number field (`fields/NumberField.svelte`).
//!
//! The select is the shared dropdown menu ([`super::Menu`]) with radio items under a trigger drawn as shadcn's: the
//! menu has shadcn's select metrics (`py-1.5 pr-8 pl-3 text-[13px]` items with the check at the right), only its
//! width is the menu's `min-w-40`, not the trigger's. Inputs are gpui-component's `Input` in the web UI's box.

use std::rc::Rc;

use gpui_kit::base::Checkbox as BaseCheckbox;
use gpui_kit::component::Disableable;
use gpui_kit::component::FocusableExt as _;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, App, Context, Div, ElementId, Entity, EventEmitter, Focusable, IntoElement, MouseButton,
    SharedString, Subscription, TextAlign, Window, div, px, rgb,
};

use super::controls::clickable;
use super::{MenuExt, MenuItem, MenuTrigger, icon};
use crate::assets::Icon;
use crate::i18n::t;
use crate::input::{clamp, parse_number, plain_number};
use crate::theme::{StyleExt, color, radius, space, text};

/// A field with its label above (`<Label class={field}>`).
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

/// A hint under a field (`hint`: `text-xs text-muted-foreground`).
pub fn hint(text_: impl Into<SharedString>) -> Div {
    div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(text_.into())
}

/// A checkbox with its label, the whole row one control (as the web UI's `<Label class={check}>` around it):
/// `size-4 rounded-sm border border-input bg-background`, checked `border-primary bg-primary` with a `size-3` check,
/// disabled at 60 %. gpui-base's `Checkbox` gives it role, state, name, focus and Enter.
pub fn checkbox(
    id: impl Into<ElementId>,
    checked: bool,
    disabled: bool,
    label: impl Into<SharedString>,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> BaseCheckbox {
    let label: SharedString = label.into();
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
        .when(disabled, |this| this.opacity(0.6))
        .when(checked, |this| this.child(icon(Icon::Check, px(12.0))));
    BaseCheckbox::new(id)
        .checked(checked)
        .disabled(disabled)
        .accessibility_label(label.clone())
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
        .when(!disabled, |this| this.cursor_pointer())
        .child(indicator)
        .child(label)
}

/// An entry of a [`select`] (`Option` of `lib/options.ts`).
#[derive(Clone)]
pub struct Choice<T> {
    pub value: T,
    pub label: SharedString,
    pub disabled: bool,
}

impl<T> Choice<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self { value, label: label.into(), disabled: false }
    }
}

/// `withMissing`: a value the choices lack (a host no longer offered) is kept as a choice of its own, under `label`.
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

/// A select (`SimpleSelect`): the chosen entry's label in a trigger `min-h-8 w-full justify-between gap-1.5
/// rounded-lg border border-input bg-background pr-2 pl-2.5 text-sm` with a `size-3.5` caret, disabled in `text-fg-2`;
/// a click opens the choices, the chosen one checked; picking one calls `on_change`. `name` is its accessible name.
pub fn select<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    choices: Vec<Choice<T>>,
    value: &T,
    disabled: bool,
    name: impl Into<SharedString>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> MenuTrigger {
    select_or(id, choices, Some(value), SharedString::default(), disabled, name, on_change, cx)
}

/// A [`select`] whose value may be none of the choices (`value=""`): the trigger shows `placeholder` then, in
/// `text-muted-foreground` (several cues that differ: "mixed").
#[allow(clippy::too_many_arguments)]
pub fn select_or<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    choices: Vec<Choice<T>>,
    value: Option<&T>,
    placeholder: SharedString,
    disabled: bool,
    name: impl Into<SharedString>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> MenuTrigger {
    let name: SharedString = name.into();
    let chosen =
        choices.iter().find(|choice| Some(&choice.value) == value).map(|choice| choice.label.clone());
    let placeholder = chosen.is_none().then_some(placeholder);
    let trigger = Button::new(id)
        .focus_ring(super::controls::keyboard_input(cx))
        .custom(
            ButtonCustomVariant::new(cx)
                // Also the border, which the hover keeps.
                .color(rgb(color::INPUT).into())
                .foreground(rgb(if disabled { color::FG_2 } else { color::FOREGROUND }).into())
                .hover(rgb(color::BACKGROUND).into())
                .active(rgb(color::BACKGROUND).into()),
        )
        .accessibility_label(name.clone())
        .disabled(disabled)
        .h_auto()
        .min_h(space(8.0))
        .w_full()
        .min_w_0()
        .p_0()
        .rounded(radius::LG)
        .border_1()
        .border_color(rgb(color::INPUT))
        // A custom variant rests at 20 % of its colour and hovers in `hover` with its colour as the border: the fill
        // is set here, so the trigger looks the same hovered or not (no `hover:` in `SimpleSelect`).
        .bg(rgb(color::BACKGROUND))
        .font_weight(gpui_kit::FontWeight::NORMAL)
        .when(!disabled, |this| this.cursor_pointer())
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
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(placeholder.is_some(), |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
                        .child(chosen.or(placeholder).unwrap_or_default()),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(icon(Icon::CaretDown, px(14.0))),
                ),
        );
    let value = value.cloned();
    let on_change = Rc::new(on_change);
    trigger
        .menu(Anchor::TopLeft, move |menu, _, _| {
            choices.iter().fold(menu.accessibility_label(name.clone()), |menu, choice| {
                let on_change = on_change.clone();
                let picked = choice.value.clone();
                menu.item(
                    MenuItem::new(choice.label.clone())
                        .checked(Some(&choice.value) == value.as_ref())
                        .disabled(choice.disabled)
                        .on_click(move |window, cx| on_change(picked.clone(), window, cx)),
                )
            })
        })
        .stretch()
}

/// The box of a text input (`input.svelte`): `min-h-8 w-full rounded-lg border border-input bg-background px-2.5
/// text-sm`, disabled in `text-fg-2`.
pub fn text_input(state: &Entity<InputState>, disabled: bool) -> Input {
    Input::new(state)
        .disabled(disabled)
        .h(space(8.0))
        .w_full()
        .rounded(radius::LG)
        .px(space(2.5))
        .bg(rgb(color::BACKGROUND))
        .text_size(text::SM.size)
        .when(disabled, |this| this.text_color(rgb(color::FG_2)))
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

/// What an entry `text` in a field of `spec` that showed `value` comes to (`NumberField.svelte`'s `change`):
/// `Ok(new value)` to send (clamped, rounded), `Err(text)` to show again.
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

/// A number field (`NumberField.svelte` with `input.svelte`'s `type="number"`): an input whose entry is sent when
/// it is left or Enter is pressed (clamped to `min`/`max`, rounded with `integer`; anything not a number puts the
/// value back), and the step arrows at its right while it is hovered or focused. The value shown follows
/// [`NumberField::show`] while the field is not being typed in.
pub struct NumberField {
    input: Entity<InputState>,
    spec: NumberSpec,
    /// The accessible name.
    name: SharedString,
    value: Option<f64>,
    disabled: bool,
    hovered: bool,
    /// After the number, where the arrows are while the field is not focused (`unit`).
    unit: Option<SharedString>,
    placeholder: SharedString,
    /// The text last put into the input (a different one was typed and not yet committed).
    synced: String,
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
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscription =
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.commit(window, cx);
                    window.blur(cx);
                }
                InputEvent::Blur => this.commit(window, cx),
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
            placeholder: SharedString::default(),
            synced: String::new(),
            on_change: None,
            _subscription: subscription,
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

    fn changed(&mut self, next: Option<f64>, window: &mut Window, cx: &mut Context<Self>) {
        self.value = next;
        cx.emit(NumberEvent::Changed(next));
        if let Some(handler) = self.on_change.clone() {
            handler(next, window, cx);
        }
    }

    /// The value from the show, shown unless the field is being typed in; `disabled` takes the arrows away.
    pub fn show(&mut self, value: Option<f64>, disabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.value = value;
        if disabled != self.disabled {
            self.disabled = disabled;
            cx.notify();
        }
        // Not while typed in, nor while what was typed waits for the field's blur, which comes after the frame that
        // drew the field without the focus.
        let current = self.input.read(cx).value();
        if self.input.focus_handle(cx).is_focused(window) || current.as_ref() != self.synced {
            return;
        }
        let text_ = value.map(plain_number).unwrap_or_default();
        if current.as_ref() != text_ {
            self.synced = text_.clone();
            self.input.update(cx, |input, cx| input.set_value(text_, window, cx));
        }
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().to_string();
        match commit(&typed, self.value, &self.spec) {
            Ok(next) => {
                let text_ = next.map(plain_number).unwrap_or_default();
                self.synced = text_.clone();
                if text_ != typed {
                    self.input.update(cx, |input, cx| input.set_value(text_, window, cx));
                }
                if next != self.value {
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
        let from = parse_number(&typed).or(self.value).unwrap_or(0.0);
        let next = clamp(from + direction * self.spec.step, self.spec.min, self.spec.max);
        let next = parse_number(&plain_number(next)).unwrap_or(next);
        self.synced = plain_number(next);
        self.input.update(cx, |input, cx| input.set_value(plain_number(next), window, cx));
        if Some(next) != self.value {
            self.changed(Some(next), window, cx);
        }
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
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.step_by(direction, window, cx);
        }))
    }
}

impl Render for NumberField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.input.focus_handle(cx).is_focused(window);
        // With a unit the arrows take its place while the field has the focus; without, they show on hover too.
        let shows_arrows = !self.disabled && (focused || (self.hovered && self.unit.is_none()));
        let arrows = shows_arrows
            .then(|| div().flex().flex_col().child(self.arrow(1.0, cx)).child(self.arrow(-1.0, cx)));
        let unit = self.unit.clone().filter(|_| !shows_arrows).map(|unit| {
            div().pr(space(0.5)).text(text::XS).text_color(rgb(color::DIM)).whitespace_nowrap().child(unit)
        });
        let suffix = div().flex().flex_none().items_center().justify_center().min_w(space(4.0));
        div()
            .id("number-field")
            .w_full()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.hovered = *hovered;
                cx.notify();
            }))
            .child(
                text_input(&self.input, self.disabled)
                    .aria_label(self.name.clone())
                    .pr(space(1.0))
                    .when(self.unit.is_some(), |this| this.mono().text_size(px(13.0)))
                    .suffix(suffix.children(arrows).children(unit)),
            )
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
}
