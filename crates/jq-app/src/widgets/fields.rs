//! The parts of a form round its controls: a labelled field (its caption above it in `text::XS`, `muted_foreground`), a
//! hint, a warning and a section's heading.

use gpui_kit::prelude::*;
use gpui_kit::{Div, IntoElement, SharedString, div, rgb};

use crate::theme::{StyleExt, color, space, text};

/// A field with its label above.
pub fn field(label: impl IntoElement, control: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .items_stretch()
        .gap(space(1.0))
        .text(text::XS)
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(label)
        .child(control)
}

/// A hint under a field (`text::XS`, `muted_foreground`).
pub fn hint(text_: impl Into<SharedString>) -> Div {
    div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(text_.into())
}

/// What is wrong, under the field it is about (`text::XS`, `stop_soft`).
pub fn warning(text_: impl Into<SharedString>) -> Div {
    div().text(text::XS).text_color(rgb(color::STOP_SOFT)).child(text_.into())
}

/// The heading of a section of a form: semibold `text::XS` in `fg_2`, a `line` under it.
pub fn section_heading(title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(rgb(color::LINE))
        .pb(space(1.5))
        .text(text::XS)
        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        .text_color(rgb(color::FG_2))
        .child(title.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::font;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Context, HeadlessAppContext, Pixels, StyledText, TextLayout, Window, px, size};

    const PATH: &str = r"C:\Users\Somebody\Theatre\a-long-name-with-dashes\Bühne-Ost\a folder with spaces\and-more-dashes.jqshow";

    /// The path three times at one width: broken anywhere, as prose, and broken anywhere on two lines at most.
    struct Paths {
        width: Pixels,
        size: Pixels,
        drawn: Vec<TextLayout>,
    }

    impl Render for Paths {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let texts = [(); 3].map(|()| StyledText::new(PATH));
            self.drawn = texts.iter().map(|text| text.layout().clone()).collect();
            let [anywhere, prose, clamped] = texts;
            let line = || div().w(self.width).text_size(self.size);
            div()
                .font_family(font::SANS)
                .child(line().break_all().child(anywhere))
                .child(line().child(prose))
                .child(line().break_all().line_clamp(2).text_ellipsis().child(clamped))
        }
    }

    /// Where the lines of a text begin, but for the first.
    fn breaks(text: &TextLayout) -> Vec<usize> {
        let line = &text.line_layouts()[0];
        line.wrap_boundaries().iter().map(|at| line.runs()[at.run_ix].glyphs[at.glyph_ix].index).collect()
    }

    /// `Styled::break_all` (our patch of GPUI) with the real text widths, which the headless test platform does not have.
    #[test]
    fn a_path_that_breaks_anywhere_fills_its_lines() {
        let mut cx = HeadlessAppContext::new(gpui_kit::platform::current_platform(true).text_system());
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::load_fonts(cx);
        });
        let window = cx
            .open_window(size(px(800.0), px(800.0)), |_, cx| {
                cx.new(|_| Paths { width: px(286.0), size: px(12.0), drawn: Vec::new() })
            })
            .unwrap();
        for (width, size) in [(286.0, 12.0), (286.0, 15.0), (190.0, 12.0)] {
            let (width, size) = (px(width), px(size));
            window
                .update(&mut cx, |paths, _, cx| {
                    (paths.width, paths.size) = (width, size);
                    cx.notify();
                })
                .unwrap();
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
            window
                .update(&mut cx, |paths, _, _| {
                    let [anywhere, prose, clamped] = &paths.drawn[..] else { panic!() };
                    let filled = breaks(anywhere);
                    let line = &anywhere.line_layouts()[0].unwrapped_layout.clone();
                    let mut start = px(0.0);
                    assert!(!filled.is_empty());
                    for at in &filled {
                        let next = at + PATH[*at..].chars().next().unwrap().len_utf8();
                        assert!(line.x_for_index(*at) - start <= width, "a line is too long");
                        assert!(line.x_for_index(next) - start > width, "{:?} had room", &PATH[*at..next]);
                        start = line.x_for_index(*at);
                    }
                    assert!(line.width - start <= width);
                    assert_ne!(breaks(prose), filled);
                    assert_eq!(breaks(clamped), filled[..1]);
                })
                .unwrap();
        }
    }
}
