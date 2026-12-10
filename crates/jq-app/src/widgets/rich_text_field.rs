//! A multi-line text with simple formatting: a formatting bar and the editor, which shows the formats as you type, the
//! markers faint ([`crate::rich_text`]). Like a textarea, the text is sent when the field loses the focus, and only
//! when it changed.
//!
//! The editor is gpui-component's `Textarea` (text, undo history, pasting as plain text, input methods, soft wrap) with
//! the formats as its text decorations, laid out again on every change; bold and italic runs wrap where they are drawn.
//! Its own frame is off (`appearance(false)`): gpui-component's input draws its focus border on every focus and cannot
//! be told otherwise, so the box around it draws the app's field box and its ring only where the keyboard brought the
//! focus, as on the other text fields. The padding is the editor's own at its default size, inside its scroll area. The
//! grip in its corner makes the box taller ([`super::resize_grip`]), never shorter than it starts; the height lasts as
//! long as the field.
//!
//! Tab and Shift+Tab move the focus on, as in every other field, instead of typing a tab: gpui-component binds Tab to
//! `IndentInline` in its inputs, which a multi-line one takes; the editor's own key context binds them to
//! [`NextControl`]/[`PreviousControl`] ([`bind_keys`]), which hand on to gpui-base Root's Tab, keeping a dialog's
//! focus trap.

use std::rc::Rc;
use std::time::Instant;

use gpui_kit::base::{A11yDisabledExt, SelectableText};
use gpui_kit::component::input::{InputEvent, TextDecoration, Textarea, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton, Pixels, Role, ScrollHandle,
    SharedString, Subscription, TestSupportExt, Window, div, px, rgb,
};

use super::controls::{field_focus_visible, focus_outline_bordered};
use super::resize_grip::{Resizable, resize_grip};
use super::{HoverBar, Tip, TipExt, grouped, icon, layered, outline, sends_on_blur, smooth_wheel};
use super::{reveal_focus, text_menu};
use crate::assets::Icon;
use crate::i18n::t;
use crate::rich_text::{Format, editor_highlights, toggle_format};
use crate::theme::{color, radius, space, text};

gpui_kit::actions!(rich_text, [NextControl, PreviousControl]);

/// The key context around the editor.
const CONTEXT: &str = "RichTextField";

/// Binds Tab and Shift+Tab in the editor to moving the focus (after `gpui_kit::init`, whose bindings these outrank).
pub fn bind_keys(cx: &mut App) {
    let input = format!("{CONTEXT} > Input");
    cx.bind_keys([
        gpui_kit::KeyBinding::new("tab", NextControl, Some(&input)),
        gpui_kit::KeyBinding::new("shift-tab", PreviousControl, Some(&input)),
    ]);
}

/// Runs gpui-base Root's action `name` (its Tab or Shift+Tab), which moves the focus within an open dialog's trap.
fn move_focus(name: &str, window: &mut Window, cx: &mut App) {
    if let Ok(action) = cx.build_action(name, None) {
        window.dispatch_action(action, cx);
    }
}

/// What a [`RichTextField`] calls with a changed text.
type TextHandler = dyn Fn(String, &mut Window, &mut App);

/// The formats in the bar's order, with their icons.
const FORMATS: [(Format, Icon); 4] = [
    (Format::Bold, Icon::TextB),
    (Format::Italic, Icon::TextItalic),
    (Format::Underline, Icon::TextUnderline),
    (Format::Strike, Icon::TextStrikethrough),
];

/// A format's name (`richtext.*`).
fn format_name(format: Format) -> String {
    match format {
        Format::Bold => t!("richtext.bold"),
        Format::Italic => t!("richtext.italic"),
        Format::Underline => t!("richtext.underline"),
        Format::Strike => t!("richtext.strike"),
    }
}

/// A format's keys as the tooltip shows them (Ctrl + B, I, U and Ctrl + Shift + X).
fn format_keys(format: Format) -> String {
    let ctrl = t!("key.ctrl");
    match format {
        Format::Bold => format!("{ctrl} + B"),
        Format::Italic => format!("{ctrl} + I"),
        Format::Underline => format!("{ctrl} + U"),
        Format::Strike => format!("{ctrl} + {} + X", t!("key.shift")),
    }
}

/// The format a key press switches, if any: Ctrl (or Cmd) with the letter typed, no Alt.
pub fn format_shortcut(event: &KeyDownEvent) -> Option<Format> {
    let modifiers = &event.keystroke.modifiers;
    if !(modifiers.control || modifiers.platform) || modifiers.alt {
        return None;
    }
    let letter = event.keystroke.key.to_lowercase();
    if modifiers.shift {
        return (letter == "x").then_some(Format::Strike);
    }
    match letter.as_str() {
        "b" => Some(Format::Bold),
        "i" => Some(Format::Italic),
        "u" => Some(Format::Underline),
        _ => None,
    }
}

/// The field, kept in a keyed state by the region that shows it. [`RichTextField::show`] gives it its text,
/// placeholder and whether it is disabled; [`RichTextField::on_change`] what to do with a changed text.
pub struct RichTextField {
    editor: Entity<TextareaState>,
    /// The accessible name (the tab's name in the inspector).
    name: SharedString,
    placeholder: SharedString,
    disabled: bool,
    /// The text last sent or shown from outside (a different one was typed and not yet sent).
    committed: String,
    on_change: Option<Rc<TextHandler>>,
    /// The disabled paragraph's scroll position and scrollbar.
    scroll: ScrollHandle,
    bar: HoverBar,
    /// The box's height, as the grip leaves it.
    size: Resizable,
    _subscription: Subscription,
}

impl RichTextField {
    pub fn new(name: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx));
        let subscription =
            cx.subscribe_in(&editor, window, |this, editor, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.decorate(cx),
                _ if sends_on_blur(editor.entity_id(), event, Self::commit, cx) => this.commit(window, cx),
                _ => {}
            });
        Self {
            editor,
            name: name.into(),
            placeholder: SharedString::default(),
            disabled: false,
            committed: String::new(),
            on_change: None,
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            size: Resizable::new(HEIGHT, HEIGHT),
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

    /// Calls `handler` with a changed text when the field is left; replaces the handler set before. It runs inside
    /// this field's update.
    pub fn on_change(&mut self, handler: impl Fn(String, &mut Window, &mut App) + 'static) {
        self.on_change = Some(Rc::new(handler));
    }

    /// The text from outside (another cue's, or this one's after a change), shown with a fresh undo history unless
    /// the field holds a text not sent yet; the placeholder; whether it is disabled.
    pub fn show(
        &mut self,
        value: &str,
        placeholder: impl Into<SharedString>,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = placeholder.into();
        if self.placeholder != placeholder {
            self.placeholder = placeholder.clone();
            self.editor.update(cx, |editor, cx| editor.set_placeholder(placeholder, window, cx));
        }
        if disabled != self.disabled {
            self.disabled = disabled;
            self.editor.update(cx, |editor, cx| editor.set_readonly(disabled, cx));
            // Disabled, the field shows its text as a paragraph (see `render`); an entry not sent yet goes now.
            if disabled && self.editor.focus_handle(cx).contains_focused(window, cx) {
                window.blur(cx);
            }
            cx.notify();
        }
        let current = self.editor.read(cx).value();
        if current.as_ref() == value {
            self.committed = value.to_owned();
            return;
        }
        if current.as_ref() != self.committed {
            return;
        }
        self.committed = value.to_owned();
        self.editor.update(cx, |editor, cx| editor.set_value(value.to_owned(), window, cx));
        // Another text starts at its top in the paragraph too.
        self.scroll.set_offset(gpui_kit::Point::default());
        self.decorate(cx);
    }

    /// Lays the formats out again for the text as it is now.
    fn decorate(&mut self, cx: &mut Context<Self>) {
        let value = self.editor.read(cx).value();
        let decorations = editor_highlights(&value)
            .into_iter()
            .map(|(range, style)| TextDecoration::new(range, style))
            .collect();
        self.editor.update(cx, |editor, cx| editor.set_decorations(decorations, cx));
    }

    /// Sends the text if it changed since it was last sent or shown.
    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.editor.read(cx).value().to_string();
        if current == self.committed {
            return;
        }
        self.committed = current.clone();
        if let Some(handler) = self.on_change.clone() {
            handler(current, window, cx);
        }
    }

    /// Switches `format` for the selection as one undo step and keeps the focus in the editor.
    fn apply(&mut self, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        self.editor.update(cx, |editor, cx| {
            let value = editor.value();
            let range = editor.selected_range();
            let change = toggle_format(&value, range.start, range.end, format);
            editor.set_selected_range(change.from..change.to, cx);
            editor.replace(change.text, window, cx);
            editor.set_selected_range(change.start..change.end, cx);
            editor.focus(window, cx);
        });
        self.decorate(cx);
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = FORMATS.len();
        let buttons = FORMATS.iter().enumerate().map(|(at, &(format, glyph))| {
            let name = format_name(format);
            let id = SharedString::from(format!("richtext-{}", format_key(format)));
            let this = cx.entity().downgrade();
            // A 28 px icon button in `text::BASE`; the group rounds its last button's outer corners.
            let button = outline(id, !self.disabled)
                .size(space(7.0))
                .p_0()
                .rounded(radius::MD)
                .when(at + 1 == count, |this| this.rounded_r(radius::LG))
                .child(icon(glyph, px(19.2)))
                .accessibility_label(name.clone())
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |field, cx| field.apply(format, window, cx));
                });
            grouped(button, at, count).with_tip(Tip::new(name).keys(format_keys(format)))
        });
        // In a layer, so that each button's focus ring is drawn above its neighbours.
        layered(
            div()
                .id("richtext-formatting")
                .role(Role::Group)
                .aria_label(t!("richtext.formatting"))
                .flex()
                .items_stretch()
                .children(buttons),
        )
    }
}

/// A format's key in element ids.
fn format_key(format: Format) -> &'static str {
    match format {
        Format::Bold => "bold",
        Format::Italic => "italic",
        Format::Underline => "underline",
        Format::Strike => "strike",
    }
}

impl Focusable for RichTextField {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

/// The editor's height, also the least the grip leaves it: it only makes the box taller.
const HEIGHT: Pixels = px(288.0);

impl RichTextField {
    /// The disabled field's text: a paragraph in place of the editor, as it shows the text (markers faint) in `fg_2`,
    /// with the editor's padding, scrolling where it is longer than the box (with the hover scrollbar of a scroll area,
    /// [`HoverBar`], and the gliding wheel). It can be selected and copied, but takes no focus and shows no caret.
    /// Announced as a disabled text input with the text as its value, as the still box of a disabled text input
    /// ([`super::text_input`]).
    fn paragraph(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let value = self.editor.read(cx).value();
        let content = if value.is_empty() {
            // The placeholder in `dim`.
            div().text_color(rgb(color::DIM)).child(self.placeholder.clone()).into_any_element()
        } else {
            SelectableText::new("rich-text-paragraph-text", value.clone())
                .highlights(editor_highlights(&value))
                .into_any_element()
        };
        let text_ = div()
            .id("rich-text-paragraph-scroll")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .px(space(2.5))
            .py(space(2.0))
            .text_size(text::SM.size)
            .line_height(text::SM.line)
            .text_color(rgb(color::FG_2))
            .cursor_text()
            .child(content);
        div()
            .id("rich-text-paragraph")
            .role(Role::TextInput)
            .aria_label(self.name.clone())
            .aria_value(value.clone())
            .relative()
            .size_full()
            .overflow_hidden()
            .child(smooth_wheel("rich-text-paragraph-wheel", &self.scroll))
            .child(text_)
            .children(self.bar.scrollbar(&self.scroll, Instant::now()))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.bar.hover(*hovered, cx)))
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| this.bar.press(true, cx)))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.bar.press(false, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.bar.press(false, cx)))
            .a11y_disabled(true)
            .test_support()
    }
}

impl Render for RichTextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.editor.focus_handle(cx);
        let key = ("rich-text-focus", self.editor.entity_id().as_u64());
        let ring = !self.disabled && field_focus_visible(key.into(), &focus, window, cx);
        let this = cx.entity().downgrade();
        let content = if self.disabled {
            self.paragraph(cx).into_any_element()
        } else {
            let editor = Textarea::new(&self.editor)
                .appearance(false)
                .aria_label(self.name.clone())
                .size_full()
                .text_size(text::SM.size)
                .line_height(text::SM.line)
                .text_color(rgb(color::FOREGROUND));
            text_menu(("rich-text-menu", self.editor.entity_id().as_u64()), &self.editor, editor, cx)
                .size_full()
                .into_any_element()
        };
        let frame = div()
            .id(SharedString::from(format!("rich-text-{}", self.name)))
            .relative()
            .w_full()
            .min_w_0()
            .h(self.size.height)
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::INPUT))
            .bg(rgb(color::BACKGROUND))
            .key_context(CONTEXT)
            .on_action(|_: &NextControl, window, cx| move_focus("root::Tab", window, cx))
            .on_action(|_: &PreviousControl, window, cx| move_focus("root::TabPrev", window, cx))
            // The formatting keys, before the editor sees them.
            .capture_key_down(move |event, window, cx| {
                let Some(format) = format_shortcut(event) else { return };
                cx.stop_propagation();
                let _ = this.update(cx, |field, cx| field.apply(format, window, cx));
            })
            .child(content)
            .when(ring, |this| this.child(focus_outline_bordered(radius::LG, 1.0)))
            .child(resize_grip(
                "rich-text-grip",
                &cx.entity(),
                |this: &mut Self| &mut this.size,
                self.size.dragging(),
            ))
            .test_support();
        div().flex().flex_col().gap(space(2.0)).child(self.bar(cx)).child(reveal_focus(&focus, frame))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::Keystroke;

    use super::*;

    fn press(key: &'static str) -> Option<Format> {
        format_shortcut(&KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held: false,
            prefer_character_input: false,
        })
    }

    #[test]
    fn the_formatting_keys() {
        assert_eq!(press("ctrl-b"), Some(Format::Bold));
        assert_eq!(press("ctrl-i"), Some(Format::Italic));
        assert_eq!(press("ctrl-u"), Some(Format::Underline));
        assert_eq!(press("ctrl-shift-x"), Some(Format::Strike));
        assert_eq!(press("ctrl-x"), None);
        assert_eq!(press("ctrl-shift-b"), None);
        assert_eq!(press("ctrl-alt-b"), None);
        assert_eq!(press("b"), None);
    }

    /// The field with a control after it.
    struct Host {
        field: Entity<RichTextField>,
        after: FocusHandle,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(self.field.clone())
                .child(div().id("after").test_support().track_focus(&self.after).w(px(10.0)).h(px(10.0)))
        }
    }

    /// Tab leaves the editor for the next control and types nothing; Shift+Tab comes back.
    #[gpui_kit::test]
    fn tab_moves_the_focus_on(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let host = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |window, cx| {
                let field = cx.new(|cx| RichTextField::new("Notes", window, cx));
                field.update(cx, |field, cx| field.show("Text", "", false, window, cx));
                cx.new(|cx| Host { field, after: cx.focus_handle().tab_stop(true) })
            })
        });
        cx.run_until_parked();
        use std::future::Future as _;
        let mut host = std::pin::pin!(host);
        let std::task::Poll::Ready(Ok((window, view))) =
            host.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        else {
            panic!("the window did not open");
        };
        let (editor, after) = cx.update(|cx| {
            let host = view.read(cx);
            (host.field.read(cx).editor.clone(), host.after.clone())
        });
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            editor.focus_handle(cx).focus(window, cx);
            window.render_frame(cx);
            window.press("tab", cx);
        })
        .unwrap();
        // Root's Tab runs on a later turn (`dispatch_action`).
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(after.is_focused(window), "the next control has the focus");
            window.press("shift-tab", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(editor.focus_handle(cx).is_focused(window), "back in the editor");
        })
        .unwrap();
        assert_eq!(cx.update(|cx| editor.read(cx).value().to_string()), "Text", "no tab typed");
    }

    /// A disabled field shows its text as a paragraph, announced as a disabled text input, and gives up the focus
    /// it had (no caret); enabled again, the editor is back.
    #[gpui_kit::test]
    fn a_disabled_field_is_a_paragraph(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|window, cx| RichTextField::new("Notes", window, cx));
        window
            .update(cx, |field, window, cx| {
                field.show("**Cue**", "", false, window, cx);
                field.editor.focus_handle(cx).focus(window, cx);
            })
            .unwrap();
        window.update(cx, |field, window, cx| field.show("**Cue**", "", true, window, cx)).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let paragraph = window.find("rich-text-paragraph");
            assert_eq!(
                (paragraph.role(), paragraph.disabled(), paragraph.value()),
                (Some(Role::TextInput), Some(true), Some("**Cue**"))
            );
            assert!(window.focused(cx).is_none());
        })
        .unwrap();
        window.update(cx, |field, window, cx| field.show("**Cue**", "", false, window, cx)).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("rich-text-paragraph").is_none());
        })
        .unwrap();
    }
}
