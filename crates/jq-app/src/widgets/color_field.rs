//! A cue colour (`app/src/components/fields/ColorField.svelte`), the content of the popover under a colour swatch:
//! "Color" over the colour as it is, "none" (clears it, disabled without a colour unless the cues differ) and
//! "mixed" where several cues differ.
//!
//! The web UI picks the colour with `<input type="color">`, i.e. the system's colour dialog, which GPUI does not
//! have. gpui-component's `ColorPicker` is a popover of its own (a popover in a popover) with English-only texts
//! ("Palette", "Hue", …), so the field shows a palette of swatches (gpui-base's `ColorSwatch`: radio role, the hex
//! value as its name, activation) and a text field for any `#rrggbb` itself. A click on a swatch sends at once (one
//! edit, one undo step), as the web UI's dialog does once a colour is settled on.

use std::rc::Rc;

use gpui_kit::base::ColorSwatch;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Hsla, Rgba, ScrollHandle,
    SharedString, Subscription, Window, div, hsla, px, rgb,
};

use super::popover::scrolling_panel;
use super::{field, hint, outline, outline_content, text_input};
use crate::i18n::t;
use crate::theme::{color, radius, space};

/// What the field calls with a new colour (`None`: none).
type OnChange = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;

/// The palette's hues (degrees) and lightnesses: muted enough for a cue row's background in the dark list.
const HUES: [f32; 10] = [0.0, 25.0, 45.0, 90.0, 150.0, 185.0, 210.0, 240.0, 275.0, 320.0];
const LIGHTNESS: [f32; 4] = [0.25, 0.35, 0.47, 0.6];
const GREYS: [f32; 10] = [0.08, 0.14, 0.2, 0.28, 0.36, 0.45, 0.55, 0.66, 0.78, 0.9];

/// `#rrggbb` of a colour.
pub fn hex_of(color: Hsla) -> String {
    let rgba = Rgba::from(color);
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", channel(rgba.r), channel(rgba.g), channel(rgba.b))
}

/// The colour of `#rrggbb` (or `rrggbb`, `#rgb`); `None` for anything else.
pub fn parse_hex(text: &str) -> Option<Hsla> {
    let digits = text.trim().trim_start_matches('#');
    let value = match digits.len() {
        6 => u32::from_str_radix(digits, 16).ok()?,
        3 => {
            let short = u32::from_str_radix(digits, 16).ok()?;
            let spread = |shift: u32| ((short >> shift) & 0xf) * 0x11;
            (spread(8) << 16) | (spread(4) << 8) | spread(0)
        }
        _ => return None,
    };
    Some(rgb(value).into())
}

/// The palette, row by row.
fn palette() -> Vec<Vec<Hsla>> {
    let mut rows: Vec<Vec<Hsla>> = LIGHTNESS
        .iter()
        .map(|&lightness| HUES.iter().map(|&hue| hsla(hue / 360.0, 0.5, lightness, 1.0)).collect())
        .collect();
    rows.push(GREYS.iter().map(|&lightness| hsla(0.0, 0.0, lightness, 1.0)).collect());
    rows
}

/// The field, made each time its popover opens.
pub struct ColorField {
    focus: FocusHandle,
    /// Where there is less room than the palette takes.
    scroll: ScrollHandle,
    /// The colour shown; follows what this field sent.
    value: Option<String>,
    mixed: bool,
    disabled: bool,
    hex: Entity<InputState>,
    on_change: OnChange,
    _subscription: Subscription,
}

impl EventEmitter<DismissEvent> for ColorField {}

impl Focusable for ColorField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ColorField {
    /// `value` of the cues (`None`: none), `mixed` where several differ; `disabled` in show mode.
    pub fn new(
        value: Option<String>,
        mixed: bool,
        disabled: bool,
        on_change: impl Fn(Option<String>, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shown = value.clone().unwrap_or_default();
        let hex = cx.new(|cx| InputState::new(window, cx).default_value(shown));
        let subscription = cx.subscribe_in(&hex, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.typed(window, cx);
            }
        });
        Self {
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            value,
            mixed,
            disabled,
            hex,
            on_change: Rc::new(on_change),
            _subscription: subscription,
        }
    }

    fn send(&mut self, next: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled || (next == self.value && !self.mixed) {
            return;
        }
        self.value = next.clone();
        self.mixed = false;
        let shown = next.clone().unwrap_or_default();
        if self.hex.read(cx).value().as_ref() != shown {
            self.hex.update(cx, |hex, cx| hex.set_value(shown, window, cx));
        }
        (self.on_change)(next, window, cx);
        cx.notify();
    }

    /// The text field was left or Enter pressed: a colour typed is sent, anything else is put back.
    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.hex.read(cx).value().to_string();
        match parse_hex(&typed) {
            Some(color) => self.send(Some(hex_of(color)), window, cx),
            None => {
                let shown = self.value.clone().unwrap_or_default();
                if typed != shown {
                    self.hex.update(cx, |hex, cx| hex.set_value(shown, window, cx));
                }
            }
        }
    }
}

impl Render for ColorField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.value.as_deref().and_then(parse_hex);
        // `h-8 w-15 rounded-lg border border-line-strong bg-canvas p-0.5`, the colour inside (`#14171b` for none).
        let shown = div()
            .id("color-shown")
            .flex_none()
            .h(space(8.0))
            .w(space(15.0))
            .p(space(0.5))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::LINE_STRONG))
            .bg(rgb(color::CANVAS))
            .child(
                div()
                    .size_full()
                    .rounded(radius::SM)
                    .bg(chosen.filter(|_| !self.mixed).unwrap_or_else(|| rgb(color::PANEL).into())),
            );
        let none = outline("color-none", !self.disabled && (self.mixed || self.value.is_some()), cx)
            .accessibility_label(t!("keycapture.none"))
            .on_click(cx.listener(|this, _, window, cx| this.send(None, window, cx)))
            .child(outline_content().child(t!("keycapture.none")));
        let row = div()
            .flex()
            .items_center()
            .gap(space(2.0))
            .child(shown)
            .child(none)
            .when(self.mixed, |this| this.child(hint(t!("field.mixed"))));
        let this = cx.entity().downgrade();
        let swatches: Vec<_> = palette()
            .into_iter()
            .enumerate()
            .map(|(row_at, colors)| {
                div().flex().gap(space(1.0)).children(colors.into_iter().enumerate().map(|(i, color)| {
                    let hex = hex_of(color);
                    let selected = !self.mixed && self.value.as_deref() == Some(hex.as_str());
                    let target = this.clone();
                    ColorSwatch::new(("color-swatch", row_at * HUES.len() + i), color)
                        .selected(selected)
                        .disabled(self.disabled)
                        .tab_stop(false)
                        .size(px(20.0))
                        .rounded(radius::SM)
                        .bg(color)
                        .border_1()
                        .border_color(if selected {
                            rgb(color::FG).into()
                        } else {
                            Hsla::transparent_black()
                        })
                        .when(!self.disabled, |this| {
                            this.cursor_pointer().hover(|style| style.border_color(rgb(color::FG_2)))
                        })
                        .on_click(move |color, _, window, cx| {
                            let _ = target.update(cx, |this, cx| this.send(Some(hex_of(color)), window, cx));
                        })
                }))
            })
            .collect();
        let label: SharedString = t!("field.color").into();
        let content = [
            field(label.clone(), row).into_any_element(),
            div().flex().flex_col().gap(space(1.0)).children(swatches).into_any_element(),
            text_input(&self.hex, self.disabled)
                .aria_label(label.clone())
                .font_family(crate::theme::font::MONO)
                .into_any_element(),
        ];
        scrolling_panel("color-field", label, &self.focus, &self.scroll, content, cx).w_auto()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_go_to_hex_and_back() {
        let red = parse_hex("#ff0000").unwrap();
        assert_eq!(hex_of(red), "#ff0000");
        assert_eq!(parse_hex("5b4a8a").map(hex_of).as_deref(), Some("#5b4a8a"));
        assert_eq!(parse_hex("#abc").map(hex_of).as_deref(), Some("#aabbcc"));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("blue"), None);
        // Every swatch reads back as itself.
        for color in palette().into_iter().flatten() {
            assert_eq!(parse_hex(&hex_of(color)).map(hex_of), Some(hex_of(color)));
        }
    }
}
