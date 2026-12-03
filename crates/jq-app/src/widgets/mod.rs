//! Small pieces several regions draw, modelled on the web UI's shadcn components (`app/src/lib/components/ui`).

mod controls;
mod menu;
mod scroll;
mod tooltip;
mod transport;

pub use controls::{
    Toggle, button, grouped, icon_button, outline, outline_icon, pill, pill_button, switch, toggle_group,
};
pub use menu::{Menu, MenuExt, MenuItem};
pub use scroll::{HoverBar, style_scrollbars};
pub use tooltip::{Side, Tip, TipExt, layer as tip_layer, pinned};
pub use transport::{Look, transport_button, transport_hint};

use gpui_kit::component::Icon as IconElement;
use gpui_kit::prelude::*;
use gpui_kit::{
    Div, ElementId, Font, FontWeight, Pixels, Role, SharedString, Stateful, TextRun, Window, div, px,
    relative, rgb,
};

use crate::assets::Icon;
use crate::theme::{color, radius, space};

/// A Phosphor icon of `size` (`class="size-4"`: 16 px; without a class the web UI draws them at 1.2 em), as
/// gpui-component's `Icon`: in the text colour around it (`currentColor`) unless given its own `text_color`.
pub fn icon(icon: Icon, size: Pixels) -> IconElement {
    IconElement::new(icon).size(size)
}

/// A progress bar (`bar` in `app/src/lib/ui.ts`): a track with a fill of `fraction` in `fill`. Not
/// gpui-component's `Progress`, whose track is its fill colour at 20 % (the web UI's is `bg-line`) and whose fill
/// eases to each new value (the web UI's follows the playhead).
pub fn progress(fraction: f64, fill: u32) -> impl IntoElement {
    div().h(px(6.0)).w_full().overflow_hidden().rounded(radius::FULL).bg(rgb(color::LINE)).child(
        div().h_full().rounded(radius::FULL).bg(rgb(fill)).w(relative(fraction.clamp(0.0, 1.0) as f32)),
    )
}

/// An outline badge (`badge.svelte`, `variant="outline"`): `rounded-md border border-current px-1.5 py-px
/// text-[11px] font-semibold whitespace-nowrap`, in `foreground`; cut off with an ellipsis where it has no room. Its
/// text is a label for accessibility clients.
pub fn badge(id: impl Into<ElementId>, text: impl Into<SharedString>, foreground: u32) -> Stateful<Div> {
    let text: SharedString = text.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_value(text.clone())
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
        .child(div().truncate().child(text))
}

/// Text with `spacing` after every character, as CSS's `letter-spacing` (`tracking-[2px]`), which GPUI's text lacks:
/// the text is shaped once (keeping its kerning) and every character drawn where it lands, moved on by the spacing
/// of the ones before it. In `font` at `size`, on a line of `line`; for short labels.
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

/// `m:ss.d`, like the web UI's `fmtClock`.
pub fn clock(secs: f64) -> SharedString {
    let tenths = (secs.max(0.0) * 10.0).floor() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_shows_minutes_seconds_and_tenths() {
        assert_eq!(clock(0.0), "0:00.0");
        assert_eq!(clock(-3.0), "0:00.0");
        assert_eq!(clock(83.47), "1:23.4");
        assert_eq!(clock(3600.0), "60:00.0");
    }
}
