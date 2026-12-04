//! An icon in the flow of a wrapping text, as an inline `<svg>` in the web UI ("… fields with <LinkSimpleBreak
//! class="inline size-3 align-[-1px]" />.").
//!
//! Built by hand: GPUI's text has no inline elements (its line wrapper knows them, `StyledText` doesn't), and an icon
//! beside the text in a flex row sits after the widest line, not after the last word. So the text keeps a gap
//! for the icon, a figure space and a no-break space (both glue in Unicode's line breaking, so the icon stays with the
//! word or punctuation that follows it), and a canvas over the text paints the icon where the text layout put that
//! gap.

use gpui_kit::component::IconNamed;
use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Hsla, Pixels, SharedString, StyledText, TextLayout, TransformationMatrix, canvas, div, point, px,
    size,
};

use crate::assets::Icon;

/// The gap the icon is painted into: about 0.9 em of `font-sans`, a 12 px icon at `text-xs`.
const GAP: &str = "\u{2007}\u{a0}";

/// `before`, an icon of `icon_size` in `color`, then `after`; wraps like the text around it. The icon is decoration:
/// accessibility clients get the text only.
pub fn text_with_icon(
    before: &str,
    icon: Icon,
    icon_size: Pixels,
    color: Hsla,
    after: &str,
) -> impl IntoElement {
    let at = before.len();
    let text = StyledText::new(SharedString::from(format!("{before}{GAP}{after}")));
    let layout = text.layout().clone();
    div().relative().child(text).child(
        canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                if let Some(bounds) = gap_bounds(&layout, at, icon_size) {
                    let _ =
                        window.paint_svg(bounds, icon.path(), None, TransformationMatrix::unit(), color, cx);
                }
            },
        )
        .absolute()
        .size_full(),
    )
}

/// Where the icon goes: centred in the gap at `at`, on its line.
fn gap_bounds(layout: &TextLayout, at: usize, icon_size: Pixels) -> Option<Bounds<Pixels>> {
    let start = layout.position_for_index(at)?;
    let end = layout.position_for_index(at + GAP.len())?;
    let width = if end.y == start.y { end.x - start.x } else { icon_size };
    let line = layout.line_height();
    // `align-[-1px]`: a hair below the middle of the line.
    let origin = point(start.x + (width - icon_size) / 2.0, start.y + (line - icon_size) / 2.0 + px(0.5));
    Some(Bounds::new(origin, size(icon_size, icon_size)))
}
