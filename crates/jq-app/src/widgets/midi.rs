//! The pieces of a MIDI learn cell, shared by the inspector's Trigger tab and the settings' keys table: "Press on the
//! controller …" pulsing while a control is being learned (`animate-pulse`), and a learned control short with the
//! full one as tooltip and accessible name (`MidiLabel.svelte`).

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{Animation, AnimationExt, AnyElement, App, ElementId, Role, div, px, rgb};
use jq_show::MidiTrigger;

use super::{Tip, TipExt};
use crate::format::{midi_trigger, midi_trigger_short};
use crate::i18n::t;
use crate::theme::{StyleExt, color, font, text};

/// How long a pulse of "Press on the controller …" takes (`animate-pulse`).
const PULSE: Duration = Duration::from_secs(2);

/// "Press on the controller …" in `truncate text-xs text-primary`, pulsing (down to half and back, still with
/// reduced motion).
pub fn learning_note(id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let press = div()
        .id(id)
        .min_w_0()
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .text(text::XS)
        .text_color(rgb(color::PRIMARY))
        .child(t!("trigger.press_controller"));
    if cx.reduce_motion() {
        return press.into_any_element();
    }
    // `cubic-bezier(0.4, 0, 0.6, 1)`.
    press
        .with_animation("pulse", Animation::new(PULSE).repeat(), |this, progress| {
            let half = if progress < 0.5 { progress * 2.0 } else { (1.0 - progress) * 2.0 };
            this.opacity(1.0 - 0.5 * ease_in_out(half))
        })
        .into_any_element()
}

/// `cubic-bezier(0.4, 0, 0.6, 1)`, Tailwind's pulse timing.
fn ease_in_out(progress: f32) -> f32 {
    gpui_kit::base::Easing::CubicBezier { x1: 0.4, y1: 0.0, x2: 0.6, y2: 1.0 }.sample(progress)
}

/// A learned control, short (`truncate font-mono text-[11.5px] text-fg-2`), the full one as tooltip and name.
pub fn midi_label(id: impl Into<ElementId>, trigger: &MidiTrigger) -> AnyElement {
    let full = midi_trigger(trigger);
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(full.clone())
        .min_w_0()
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .font_family(font::MONO)
        .text_size(px(11.5))
        .text_color(rgb(color::FG_2))
        .child(midi_trigger_short(trigger))
        .with_tip(Tip::new(full))
        .into_any_element()
}
