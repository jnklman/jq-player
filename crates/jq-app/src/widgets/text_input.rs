//! The text input, gpui-component's `Input` in the app's field box, what may be typed into one, and the text field,
//! which sends its entry when it is left.

use std::rc::Rc;

use gpui_kit::base::A11yDisabledExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, Focusable, IntoElement, Role, SharedString, StyleRefinement,
    Subscription, TestSupportExt, Window, div, rgb,
};

use super::number_field::{NUMBER_FIELD, NumberSpec, typeable};
use super::{reveal_focus, sends_on_blur, text_menu};
use crate::theme::{StyleExt, color, radius, space, text};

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
/// takes belongs in a [`hint`](super::hint). Only a search field, which has no label, names itself there.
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
    tidy: Option<Rc<Tidy>>,
    _subscription: Subscription,
}

/// What a [`TextField`] calls with a changed text.
type TextHandler = dyn Fn(String, &mut Window, &mut App);

/// How a [`TextField`] writes what was typed; `None`: not at all.
type Tidy = dyn Fn(&str) -> Option<String>;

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
            tidy: None,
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

    /// Has `tidy` say how an entry is written before it is sent; one it gives nothing for is not sent, and the text from
    /// outside is put back.
    pub fn tidy(&mut self, tidy: impl Fn(&str) -> Option<String> + 'static) {
        self.tidy = Some(Rc::new(tidy));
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
        let tidied = self.tidy.as_ref().map(|tidy| tidy(&typed));
        let sent = tidied.as_ref().is_none_or(Option::is_some);
        let text_ = tidied.map_or_else(|| typed.clone(), |tidy| tidy.unwrap_or_else(|| self.value.clone()));
        if text_ != typed {
            self.input.update(cx, |input, cx| input.set_value(text_.clone(), window, cx));
        }
        self.synced = text_.clone();
        if !sent {
            return;
        }
        let typed = text_;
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

#[cfg(test)]
mod tests {
    use gpui_kit::px;

    use super::super::NumberField;
    use super::*;
    use crate::i18n::t;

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

    /// Digits too many for a number step within the limits too.
    #[test]
    fn a_step_stays_within_the_limits() {
        assert_eq!(stepped("9223372036854775807", 1, 0, None), i64::MAX);
        assert_eq!(stepped("99999999999999999999", -1, 1, Some(65535)), 65535);
        assert_eq!(stepped("", -1, 1, Some(65535)), 1);
        assert_eq!(stepped("7", 1, 0, None), 8);
    }
}
