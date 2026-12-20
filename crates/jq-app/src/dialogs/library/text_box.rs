//! A text field of the library dialogs, of one line or several, made when it is first drawn and filled again when the
//! dialog shows another text in it.

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Subscription, Window};

use crate::widgets::text_area_state;

pub enum TextBox {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
}

impl TextBox {
    /// A field showing `value`, of several lines if `multiline`; `typed` takes its text on every change.
    pub fn new<V: 'static>(
        multiline: bool,
        value: String,
        placeholder: String,
        typed: impl Fn(&mut V, String, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> (Self, Subscription) {
        if multiline {
            let area = cx.new(|cx| {
                let mut state = text_area_state(window, cx);
                state.set_value(value, window, cx);
                state.set_placeholder(placeholder, window, cx);
                state
            });
            let subscription = cx.subscribe(&area, move |this, area, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = area.read(cx).value().to_string();
                    typed(this, text, cx);
                }
            });
            (Self::Area(area), subscription)
        } else {
            let line = cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(placeholder));
            let subscription = cx.subscribe(&line, move |this, line, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = line.read(cx).value().to_string();
                    typed(this, text, cx);
                }
            });
            (Self::Line(line), subscription)
        }
    }

    /// Shows `value`, leaving the cursor where it is if that is its text already.
    pub fn fill<V: 'static>(
        &self,
        value: String,
        placeholder: String,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        match self {
            Self::Line(line) => line.update(cx, |line, cx| {
                if line.value().as_ref() != value {
                    line.set_value(value, window, cx);
                }
                line.set_placeholder(placeholder, window, cx);
            }),
            Self::Area(area) => area.update(cx, |area, cx| {
                if area.value().as_ref() != value {
                    area.set_value(value, window, cx);
                }
                area.set_placeholder(placeholder, window, cx);
            }),
        }
    }
}
