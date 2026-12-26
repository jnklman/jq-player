//! The fields of effects' values: a slider with the value beside it for one cue or bus, a number for several cues; and
//! what a cue or bus plays now where that is not what is saved.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, SharedString, TestSupportExt, Window, div, rgb};
use jq_show::{EffectType, EffectValue};

use super::super::edit::Shared;
use crate::effects::values::{ValueField, value_text};
use crate::i18n::t;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{NumberField, NumberSpec, SliderField};

/// Takes a value; the flag says that it is still being dragged.
pub(in super::super) type WriteValue = Rc<dyn Fn(f64, bool, &mut App)>;

/// A field for a value of an effect.
pub(in super::super) struct ValueControl {
    /// Tells it apart in its view.
    pub key: String,
    /// The accessible name.
    pub name: String,
    pub value: EffectValue,
    /// Of the effect.
    pub kind: EffectType,
    pub now: Shared<f64>,
    /// What a double click puts it back to.
    pub reset: f64,
    /// Several cues: a number, as nothing is dragged in them together.
    pub several: bool,
    pub locked: bool,
}

impl ValueControl {
    pub(in super::super) fn draw(self, write: WriteValue, window: &mut Window, cx: &mut App) -> AnyElement {
        if self.several { self.number(write, window, cx) } else { self.slider(write, window, cx) }
    }

    fn slider(self, write: WriteValue, window: &mut Window, cx: &mut App) -> AnyElement {
        let field = ValueField::within(self.value, self.kind);
        let now = self.now.shown().unwrap_or(self.reset);
        let (name, reset) = (SharedString::from(self.name), self.reset);
        // Made anew where a double click goes elsewhere (a band of another shape).
        let key = ElementId::Name(format!("{}-{reset}", self.key).into());
        let slider = window.use_keyed_state(key, cx, |window, cx| {
            SliderField::mapped(
                name.clone(),
                field.slider(reset),
                field.mapping(),
                field.number(),
                window,
                cx,
            )
        });
        slider.update(cx, |slider, cx| {
            slider.set_name(name, cx);
            let (live, commit, typed) = (write.clone(), write.clone(), write);
            slider.on_change(move |shown, _, cx| live(field.saved(field.dragged(shown)), true, cx));
            slider.on_commit(move |shown, _, cx| commit(field.saved(field.dragged(shown)), false, cx));
            slider.on_number(move |shown, _, cx| typed(field.saved(shown), false, cx), cx);
            slider.number(field.number(), field.unit(), window, cx);
            slider.format(move |shown| field.text(field.saved(field.dragged(shown))));
            slider.show(field.shown(now), field.shown(now), self.locked, window, cx);
        });
        let typing = slider.read(cx).is_typing();
        let read = (!typing).then(|| {
            div()
                .flex_none()
                .w(space(16.0))
                .text(text::XS)
                .mono()
                .text_color(rgb(color::FG_2))
                .whitespace_nowrap()
                .child(field.text(now))
        });
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(space(2.0))
            .children(read)
            .child(div().flex_1().min_w_0().child(slider))
            .into_any_element()
    }

    fn number(self, write: WriteValue, window: &mut Window, cx: &mut App) -> AnyElement {
        let field = ValueField::within(self.value, self.kind);
        let mixed = self.now.is_mixed();
        let spec = NumberSpec { optional: mixed, ..field.number() };
        let placeholder = if mixed { t!("field.mixed").into() } else { SharedString::default() };
        let number = super::super::rows::number_field(&self.key, self.name.into(), window, cx);
        number.update(cx, |number: &mut NumberField, cx| {
            number.on_change(move |shown, _, cx| {
                // Left empty, each cue keeps its own.
                if let Some(shown) = shown {
                    write(field.saved(shown), false, cx);
                }
            });
            number.configure(spec, field.unit(), placeholder, window, cx);
            number.show(self.now.shown().map(|now| field.shown(now)), self.locked, window, cx);
        });
        div().w(space(28.0)).child(number).into_any_element()
    }
}

/// "now 2.5 kHz": what is heard while an effect cue has moved a value.
pub(super) fn now_value(value: EffectValue, now: f64) -> AnyElement {
    now_line(format!("effect-now-{value:?}"), value_text(value, now))
}

/// "now …" in the colour of what plays.
pub(super) fn now_line(id: String, what: String) -> AnyElement {
    let told: SharedString = t!("effects.now", value = what).into();
    div()
        .id(ElementId::Name(id.into()))
        .role(gpui_kit::Role::Label)
        .aria_label(told.clone())
        .text(text::XS)
        .text_color(rgb(color::GO))
        .child(told)
        .test_support()
        .into_any_element()
}
