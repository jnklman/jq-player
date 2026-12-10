//! A key field: click it, then press the key (with modifiers); the press is taken by the field, not run as a shortcut.
//! Delete removes the key (a fixed key, so nothing is lost). Clicking again or leaving the field cancels. Optionally an
//! × beside it removes the key as well.
//!
//! While a field records, the window's keys act on nothing ([`capturing`]), Esc included: the field takes every press.
//! Tab, Shift+Tab and Ctrl+C, which gpui-base binds for itself, are freed in the field's key context then
//! ([`crate::keys::bind_overlay_keys`]), so they are recorded too.
//!
//! gpui-base's `Button` gives it its role, name, focus and Tab stop; a key's release does not click it, as its press
//! was handled. Its focus ring shows only where Tab brought the focus, as a text field's ([`field_focus_visible`]).

use std::rc::Rc;

use gpui_kit::base::Button as BaseButton;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, EntityId, FocusHandle, Global, KeyDownEvent, SharedString, Subscription, Window, div, px,
    rgb, transparent_black,
};
use gpui_kit::{Corners, Edges};
use jq_show::Chord;

use super::controls::{focus_outline_bordered, scrim};
use super::{field_focus_visible, layered, reveal_focus};
use super::{ghost, icon};
use crate::assets::Icon;
use crate::i18n::t;
use crate::keys::{Press, chord_of, key_parts};
use crate::theme::{StyleExt, alpha, color, font, radius, space, text};

/// The key context of a recording field.
pub const CONTEXT: &str = "KeyCapture";

/// The key field that records, if any: the window's keys then act on nothing.
#[derive(Default)]
struct Capturing(Option<EntityId>);

impl Global for Capturing {}

/// Whether some key field is recording a press.
pub fn capturing(cx: &App) -> bool {
    cx.try_global::<Capturing>().is_some_and(|capturing| capturing.0.is_some())
}

/// The field `id` no longer records. Not another one that has begun to meanwhile: a field hears that it was left only
/// after the click that began it.
fn stop_capturing(id: EntityId, cx: &mut App) {
    if cx.try_global::<Capturing>().is_some_and(|capturing| capturing.0 == Some(id)) {
        cx.set_global(Capturing(None));
    }
}

/// What a [`KeyCapture`] calls with the key pressed, or `None` (Delete, the ×).
type OnChange = Rc<dyn Fn(Option<Chord>, &mut Window, &mut App)>;

pub struct KeyCapture {
    focus: FocusHandle,
    value: Option<Chord>,
    /// The accessible name, e.g. "Hotkey".
    label: SharedString,
    /// Shown without a key; "not set" by default.
    placeholder: Option<SharedString>,
    disabled: bool,
    /// An × beside the field removes the key (besides Delete).
    clearable: bool,
    recording: bool,
    on_change: Option<OnChange>,
    _subscriptions: Vec<Subscription>,
}

impl KeyCapture {
    pub fn new(label: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        // Leaving the field cancels.
        let blur = cx.on_blur(&focus, window, |this, _, cx| this.set_recording(false, cx));
        // A field that goes while recording gives the window its keys back.
        let id = cx.entity_id();
        let release = cx.on_release(move |_, cx| stop_capturing(id, cx));
        Self {
            focus,
            value: None,
            label: label.into(),
            placeholder: None,
            disabled: false,
            clearable: true,
            recording: false,
            on_change: None,
            _subscriptions: vec![blur, release],
        }
    }

    /// The accessible name as of now: set when drawing, it follows the language.
    pub fn set_name(&mut self, name: impl Into<SharedString>, cx: &mut Context<Self>) {
        let name = name.into();
        if self.label != name {
            self.label = name;
            cx.notify();
        }
    }

    /// Calls `handler` with a key pressed or removed; replaces the handler set before. It runs inside this field's
    /// update.
    pub fn on_change(&mut self, handler: impl Fn(Option<Chord>, &mut Window, &mut App) + 'static) {
        self.on_change = Some(Rc::new(handler));
    }

    /// What the field shows: the key, the text without one, whether it can be used and whether it has the ×.
    pub fn show(
        &mut self,
        value: Option<Chord>,
        placeholder: Option<SharedString>,
        disabled: bool,
        clearable: bool,
        cx: &mut Context<Self>,
    ) {
        if disabled && self.recording {
            self.set_recording(false, cx);
        }
        let changed = self.value != value
            || self.placeholder != placeholder
            || self.disabled != disabled
            || self.clearable != clearable;
        self.value = value;
        self.placeholder = placeholder;
        self.disabled = disabled;
        self.clearable = clearable;
        if changed {
            cx.notify();
        }
    }

    #[cfg(test)]
    pub fn recording(&self) -> bool {
        self.recording
    }

    fn set_recording(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.recording == on {
            return;
        }
        self.recording = on;
        if on {
            cx.set_global(Capturing(Some(cx.entity_id())));
        } else {
            stop_capturing(cx.entity_id(), cx);
        }
        cx.notify();
    }

    fn change(&mut self, chord: Option<Chord>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(on_change) = self.on_change.clone() {
            on_change(chord, window, cx);
        }
    }

    /// A press while recording: the key with its modifiers, Delete removes it; a lone modifier waits for the key.
    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.recording {
            return;
        }
        // Its release must not click the field.
        window.prevent_default();
        cx.stop_propagation();
        if e.is_held {
            return;
        }
        let modifiers = &e.keystroke.modifiers;
        let remove = e.keystroke.key == "delete" && !(modifiers.control || modifiers.alt || modifiers.shift);
        let chord = if remove { None } else { chord_of(&Press::of(&e.keystroke)) };
        if !remove && chord.is_none() {
            return;
        }
        self.set_recording(false, cx);
        self.change(chord, window, cx);
    }
}

/// A key cap: monospaced 11 px in `foreground`, bordered in `input`.
pub fn kbd(text: impl Into<SharedString>) -> Kbd {
    Kbd::label(text)
        .outline()
        .bg(transparent_black())
        .rounded(radius::SM)
        .border_color(rgb(color::INPUT))
        .min_w_0()
        .px(space(1.5))
        .py(px(1.0))
        .mono()
        .text_size(px(11.0))
        .line_height(px(16.5))
        .whitespace_nowrap()
        .text_color(rgb(color::FOREGROUND))
}

impl Render for KeyCapture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let recording = self.recording;
        let enabled = !self.disabled;
        // Only where the keyboard brought the focus (Tab): the press the field records is keyboard input too, but a
        // clicked field shows no ring for it.
        let ring = field_focus_visible("key-capture-ring".into(), &self.focus, window, cx);
        let muted = |text_: SharedString| {
            div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(text_)
        };
        let content = if recording {
            muted(t!("keycapture.press").into()).into_any_element()
        } else if let Some(chord) = &self.value {
            div()
                .flex()
                .items_center()
                .gap(space(1.0))
                .children(key_parts(chord).into_iter().map(kbd))
                .into_any_element()
        } else {
            let placeholder = self.placeholder.clone().unwrap_or_else(|| t!("keycapture.none").into());
            muted(placeholder).into_any_element()
        };
        // `space(7)` high, `text::XS`: recording in `primary` on `primary` at 10 %, bordered in `primary`, else a
        // transparent border that turns `input` on `background` under the pointer.
        let field = BaseButton::new("key-capture")
            .accessibility_label(self.label.clone())
            .track_focus(&self.focus)
            .disabled(!enabled)
            .on_click(cx.listener(|this, _, _, cx| {
                let on = !this.recording;
                this.set_recording(on, cx);
            }))
            .relative()
            .flex()
            .flex_grow(1.0)
            .min_w_0()
            .h(space(7.0))
            .justify_start()
            .rounded(radius::MD)
            .border_1()
            .px(space(2.0))
            .text(text::XS)
            .map(|this| {
                if recording {
                    this.border_color(rgb(color::PRIMARY))
                        .bg(alpha(color::PRIMARY, 0.1))
                        .text_color(rgb(color::PRIMARY))
                } else {
                    let foreground = if self.value.is_some() { color::FG } else { color::MUTED_FOREGROUND };
                    this.border_color(transparent_black()).text_color(rgb(foreground)).when(enabled, |this| {
                        this.hover(|style| style.border_color(rgb(color::INPUT)).bg(rgb(color::BACKGROUND)))
                    })
                }
            })
            .map(|this| if enabled { this.cursor_pointer() } else { this.cursor_not_allowed() })
            // The content is cut off inside the box, not the box itself: the focus ring reaches out of it.
            .child(div().flex().items_center().gap(space(1.0)).min_w_0().overflow_hidden().child(content))
            // Its keys are boxes with text on them.
            .when(!enabled, |this| this.child(scrim(Corners::all(radius::MD), Edges::all(px(1.0)))))
            .when(ring, |this| this.child(focus_outline_bordered(radius::MD, 0.0)));
        // Disabled in a layer, for the scrim to cover the border.
        let field = reveal_focus(&self.focus, field);
        let field = if enabled { field.into_any_element() } else { layered(field).into_any_element() };
        let field = div()
            .id("key-capture-field")
            .flex()
            .flex_grow(1.0)
            .min_w_0()
            .when(recording, |this| this.key_context(CONTEXT))
            .on_key_down(cx.listener(Self::on_key))
            .child(field);
        let clear = (self.clearable && self.value.is_some() && !recording).then(|| {
            // A 24 px ghost icon button, the icon 1.2 em of `text::SM`.
            ghost("key-capture-clear", enabled)
                .size(space(6.0))
                .flex_none()
                .rounded(radius::MD)
                .accessibility_label(t!("keycapture.remove", label = self.label.to_string()))
                .child(icon(Icon::X, px(14.0 * 1.2)))
                .on_click(cx.listener(|this, _, window, cx| this.change(None, window, cx)))
        });
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(space(1.0))
            .font_family(font::SANS)
            .child(field)
            .children(clear)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Entity, TestAppContext, WindowHandle};

    use super::*;

    struct Host {
        field: Entity<KeyCapture>,
        got: Rc<RefCell<Vec<Option<Chord>>>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.field.clone())
        }
    }

    fn host(cx: &mut TestAppContext) -> WindowHandle<Host> {
        crate::theme::init_test(cx);
        let window = cx.add_window(|window, cx| {
            let got = Rc::new(RefCell::new(Vec::new()));
            let seen = got.clone();
            let field = cx.new(|cx| {
                let mut field = KeyCapture::new("Hotkey", window, cx);
                field.on_change(move |chord, _, _| seen.borrow_mut().push(chord));
                field
            });
            Host { field, got }
        });
        cx.update_window(window.into(), |_, window, _| window.activate_window()).unwrap();
        window
    }

    fn click(window: WindowHandle<Host>, cx: &mut TestAppContext) {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("key-capture", cx);
            window.render_frame(cx);
        })
        .unwrap();
    }

    fn got(window: WindowHandle<Host>, cx: &mut TestAppContext) -> Vec<Option<Chord>> {
        window.read_with(cx, |host, _| host.got.borrow().clone()).unwrap()
    }

    fn recording(window: WindowHandle<Host>, cx: &mut TestAppContext) -> bool {
        window.read_with(cx, |host, cx| host.field.read(cx).recording()).unwrap()
    }

    #[gpui_kit::test]
    fn a_click_records_the_next_key(cx: &mut TestAppContext) {
        let window = host(cx);
        click(window, cx);
        assert!(recording(window, cx));
        assert!(cx.update(|cx| capturing(cx)), "the window's keys rest");
        cx.simulate_keystrokes(window.into(), "ctrl-shift-f5");
        let chord = got(window, cx)[0].clone().expect("a key");
        assert_eq!((chord.code.as_str(), chord.ctrl, chord.shift, chord.alt), ("F5", true, true, false));
        assert!(!recording(window, cx));
        assert!(!cx.update(|cx| capturing(cx)));
    }

    #[gpui_kit::test]
    fn delete_removes_tab_is_recorded_and_a_second_click_cancels(cx: &mut TestAppContext) {
        let window = host(cx);
        click(window, cx);
        cx.simulate_keystrokes(window.into(), "delete");
        assert_eq!(got(window, cx), vec![None]);
        click(window, cx);
        click(window, cx);
        assert!(!recording(window, cx), "clicked again: cancelled");
        click(window, cx);
        cx.simulate_keystrokes(window.into(), "tab");
        let got = got(window, cx);
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].as_ref().map(|chord| chord.code.as_str()), Some("Tab"), "Tab is recorded too");
    }

    /// Another field clicked while one records: the keys still rest once the first hears that it was left.
    #[gpui_kit::test]
    fn a_field_left_for_another_leaves_the_keys_to_it(cx: &mut TestAppContext) {
        let window = host(cx);
        click(window, cx);
        // A frame as the active window: only such a one tells what lost the focus.
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        let other = window
            .update(cx, |_, window, cx| {
                let other = cx.new(|cx| KeyCapture::new("Other", window, cx));
                other.update(cx, |field, cx| field.set_recording(true, cx));
                window.blur(cx);
                other
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        cx.run_until_parked();
        assert!(!recording(window, cx));
        assert!(cx.update(|cx| capturing(cx)), "the other one records");
        cx.update(|_| drop(other));
        cx.run_until_parked();
        assert!(!cx.update(|cx| capturing(cx)), "gone, it gives the keys back");
    }
}
