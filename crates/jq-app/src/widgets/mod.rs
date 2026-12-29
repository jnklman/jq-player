//! Small pieces several regions draw: buttons, fields, menus, dialogs, popovers, tooltips and the like.

mod bar;
mod button;
mod checkbox;
mod color_field;
mod controls;
mod dialog;
mod fader;
mod fields;
mod focus_scroll;
mod fold;
mod inline_icon;
mod key_capture;
mod layer;
mod level_strip;
mod mark_list;
mod measure;
mod menu;
mod midi;
mod number_field;
mod numbers;
mod popover;
mod resize_grip;
mod reveal;
mod rich_text_field;
mod scroll;
mod select;
mod slider;
mod smooth;
mod status;
mod text_input;
mod text_menu;
mod textarea;
mod tooltip;
mod transport;
mod typing;

pub use bar::{Part, bottom_edge_fill, fill_bar, progress_fill};
pub use button::{Button, Colors};
pub use checkbox::{checkbox, checkbox_with};
pub use color_field::{ColorField, parse_hex};
pub use controls::{
    ROW, Toggle, ToggleLook, acts_on_press, button, button_group, by_key, clear_outline,
    clear_outline_content, colour_transition, destructive, eased, field_focus_visible, filled, focus_handle,
    focus_outline, focus_visible, ghost, ghost_with, grouped, icon_button, key_pressed, keyboard_input, link,
    outline, outline_content, outline_icon, pill, pill_button, pointer_pressed, primary, row_keeps, switch,
    switch_field, switch_field_named, toggle_group, toggle_group_with, track_input,
};
pub use dialog::{
    DialogHost, DialogView, WIDTH as DIALOG_WIDTH, any_open as dialog_open, closer, closing_header,
    dialog_body, dialog_body_filled, dialog_box, dialog_description, dialog_footer, dialog_header,
    dialog_header_with, fit_buttons, tall_dialog_box,
};
pub use fader::{FADER, Fader, FaderEvent, fader_keeps};
pub use fields::{field, hint, section_heading, warning};
pub use focus_scroll::{reveal, reveal_focus, scroll_scope, track_focus_moves};
pub use fold::{fold_button, fold_caret, fold_row};
pub use inline_icon::text_with_icon;
pub use key_capture::{CONTEXT as KEY_CAPTURE, KeyCapture, capturing, kbd};
use layer::ring;
pub use layer::{Layered, layered};
pub use level_strip::{LevelStrip, StripLevel, StripLook};
pub use mark_list::{mark_list, with_mark};
pub use measure::{measured_size, measured_width};
pub use menu::{
    ContextMenu, Entries as MenuEntries, Menu, MenuExt, MenuItem, MenuTrigger, SubMenu, context_menu,
};
pub use midi::{learning_note, midi_label};
pub use number_field::{NumberEvent, NumberField, NumberSpec, RUN_GAP, in_step_run, new_step_run, step_run};
pub use numbers::numbers;
pub use popover::{PopoverExt, panel as popover_panel, scrolling_panel};
/// How long a surface takes to open or close, for tests to let it run.
#[cfg(test)]
pub use reveal::DURATION as MOTION;
pub use rich_text_field::{RichTextField, bind_keys as rich_text_keys};
pub use scroll::{HoverBar, HoverBarExt, StickToBottom, native_scrollbar, scroll_area, style_scrollbars};
pub use select::{Choice, folder_input, select, select_or, with_missing};
pub use slider::{SliderField, SliderSpec};
pub use smooth::{Glider, NOTCH, WHEEL_GLIDE, duration_for, pan, smooth_wheel};
pub use status::{Status, spinner, status_dot, status_line};
pub use text_input::{
    TextField, address_only, decibels_only, digits_only, show_placeholder, stepping, text_input, time_only,
};
pub use text_menu::text_menu;
pub use textarea::{text_area, text_area_state};
pub use tooltip::{Side, Tip, TipExt, hide as hide_tips, layer as tip_layer, pinned};
pub use transport::{LEDGE, Look, ledge, ledge_button, sunk, transport_button, transport_hint};
pub use typing::{commit_typing, commit_typing_in_place, sends_on_blur};

use gpui_kit::component::Icon as IconElement;
use gpui_kit::prelude::*;
use gpui_kit::{
    Div, ElementId, Font, FontWeight, Pixels, Role, SharedString, Stateful, TextRun, Window, div, px, rgb,
};

use crate::assets::Icon;
use crate::theme::{StyleExt, color, radius, space};

/// A Phosphor icon of `size` (16 px, or as a rule 1.2 em of the text beside it), as gpui-component's `Icon`: in the
/// text colour around it unless given its own `text_color`.
pub fn icon(icon: Icon, size: Pixels) -> IconElement {
    IconElement::new(icon).size(size)
}

/// An outline badge: semibold 11 px on one line, outlined in its own colour `foreground`; cut off with an ellipsis
/// where it has no room. Its text is a label for accessibility clients.
pub fn badge(id: impl Into<ElementId>, text: impl Into<SharedString>, foreground: u32) -> Stateful<Div> {
    let text: SharedString = text.into();
    badge_box(id, text.clone(), foreground).child(div().truncate().child(text))
}

/// A [`badge`] whose numbers are in the monospaced font ("80 % · +3 st").
pub fn number_badge(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    foreground: u32,
) -> Stateful<Div> {
    let text: SharedString = text.into();
    badge_box(id, text.clone(), foreground).child(div().truncate().child(numbers(text)))
}

/// A [`badge`] with a time after its text in the monospaced font ("Pre-wait left 2.5 s").
pub fn timed_badge(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    time: impl Into<SharedString>,
    foreground: u32,
) -> Stateful<Div> {
    let (text, time): (SharedString, SharedString) = (text.into(), time.into());
    badge_box(id, format!("{text} {time}").into(), foreground)
        .flex()
        .items_center()
        .gap(space(1.0))
        .child(div().min_w_0().truncate().child(text))
        .child(div().flex_none().mono().child(time))
}

fn badge_box(id: impl Into<ElementId>, label: SharedString, foreground: u32) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Label)
        .aria_value(label)
        .min_w_0()
        .flex_none()
        .px(space(1.5))
        .py(px(1.0))
        .rounded(radius::MD)
        .border_1()
        .border_color(rgb(foreground))
        .text_color(rgb(foreground))
        .text_size(px(11.0))
        .line_height(px(11.0 * 20.0 / 14.0))
        .font_weight(FontWeight::SEMIBOLD)
}

/// A caption in the head of a table of keys and MIDI controls: 11 px, upper case and spaced 0.06 em, in
/// `muted_foreground`.
pub fn table_caption(text: &str, window: &Window) -> Div {
    let size = 11.0;
    div().flex().min_w_0().text_color(rgb(color::MUTED_FOREGROUND)).child(tracked(
        &text.to_uppercase(),
        gpui_kit::font(crate::theme::font::SANS),
        px(size),
        px(16.0),
        px(size * 0.06),
        window,
    ))
}

/// Text with `spacing` after every character (letter spacing), which GPUI's text lacks: the text is shaped once
/// (keeping its kerning) and every character drawn where it lands, moved on by the spacing of the ones before it. In
/// `font` at `size`, on a line of `line`; for short labels.
pub fn tracked(text: &str, font: Font, size: Pixels, line: Pixels, spacing: Pixels, window: &Window) -> Div {
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color: rgb(color::FG).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(text.to_owned().into(), size, &[run], None);
    let starts: std::collections::HashMap<usize, Pixels> = shaped
        .runs
        .iter()
        .flat_map(|run| run.glyphs.iter().map(|glyph| (glyph.index, glyph.position.x)))
        .collect();
    let count = text.chars().count();
    let mut last = px(0.0);
    let characters = text.char_indices().enumerate().map(|(i, (at, character))| {
        let start = starts.get(&at).copied().unwrap_or(last);
        last = start;
        div().absolute().top_0().left(start + spacing * i as f32).child(character.to_string())
    });
    let characters: Vec<_> = characters.collect();
    div()
        .relative()
        .flex_none()
        .w(shaped.width + spacing * count as f32)
        .h(line)
        .font(font)
        .text_size(size)
        .line_height(line)
        .children(characters)
}

/// Where the baseline of `text` in semibold `family` at `size` lies in a line of `line`, as GPUI draws it: the font's
/// height centred in the line, the font being the tallest of those the text is shaped with (a character the font lacks,
/// such as "─", comes from a fallback font that may be taller).
pub fn baseline(window: &Window, text: &str, family: &'static str, size: Pixels, line: Pixels) -> Pixels {
    let run = TextRun {
        len: text.len(),
        font: gpui_kit::Font { weight: FontWeight::SEMIBOLD, ..gpui_kit::font(family) },
        color: rgb(color::FG).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(text.to_owned().into(), size, &[run], None);
    (line - shaped.ascent - shaped.descent) / 2.0 + shaped.ascent
}
