//! The look of the web UI (`app/src/styles.css`, `@theme`): its palette, fonts and the Tailwind sizes the markup
//! uses, so a region reads like its Svelte original (`bg-panel` → `.bg(rgb(color::PANEL))`, `text-sm` →
//! `.text_size(text::SM)`, `rounded-xl` → `.rounded(radius::XL)`). The app is dark only.

use std::borrow::Cow;

use gpui_kit::{App, Hsla, Pixels, px, rgb};

/// The palette, as `0xrrggbb` (`rgb(color::PANEL)`); with alpha through [`alpha`]. Names as in `styles.css`.
/// Complete, whether a ported region uses a colour yet or not.
#[allow(dead_code)]
pub mod color {
    pub const CANVAS: u32 = 0x0e1013;
    pub const PANEL: u32 = 0x14171b;
    pub const PANEL_2: u32 = 0x16191e;
    pub const HOVER: u32 = 0x1d2128;
    pub const SELECTED: u32 = 0x1d222a;
    pub const MODE: u32 = 0x2a3442;

    pub const LINE: u32 = 0x262a31;
    pub const LINE_STRONG: u32 = 0x2f343c;
    pub const ROW_LINE: u32 = 0x1f2329;

    pub const FG: u32 = 0xe8eaed;
    pub const FG_2: u32 = 0xc4cad2;
    pub const DIM: u32 = 0x7d8590;

    pub const GO: u32 = 0x3ecf8e;
    pub const GO_FG: u32 = 0x06140c;
    pub const GO_BG: u32 = 0x23724e;
    pub const FADE: u32 = 0xf5a524;
    pub const FADE_FG: u32 = 0x1a1205;
    pub const FADE_BG: u32 = 0x875b14;
    pub const FADE_LINE: u32 = 0x5a4317;
    pub const FADE_SOFT: u32 = 0xffd58a;
    pub const STOP: u32 = 0xc7484c;
    pub const STOP_FG: u32 = 0x300608;
    pub const STOP_BG: u32 = 0x662426;
    pub const STOP_SOFT: u32 = 0xff8a8f;
    pub const STOP_LINE: u32 = 0x5c2326;
    pub const PAUSE: u32 = 0x5ec4d6;
    pub const PAUSE_FG: u32 = 0x04181c;
    pub const PAUSE_BG: u32 = 0x2a6874;
    pub const PAUSE_LINE: u32 = 0x1f4a52;
    pub const PAUSE_SOFT: u32 = 0xa6e6f0;
    pub const VAMP: u32 = 0xa58bff;
    pub const VAMP_SOFT: u32 = 0xd9ccff;
    pub const PROGRESS: u32 = 0x4c9aff;

    pub const ROW_NEXT: u32 = 0x1b2838;
    pub const ROW_RUNNING: u32 = 0x161d1a;
    pub const ROW_VAMP: u32 = 0x1a1726;
    pub const ROW_PAUSED: u32 = 0x13202a;

    /// Window buttons in the header (no system title bar).
    pub const WIN_MIN: u32 = 0xfebc2e;
    pub const WIN_MAX: u32 = 0x28c840;
    pub const WIN_CLOSE: u32 = 0xff5f57;
    /// Their glyphs: same hue, darkened to ≥ 6.4:1 contrast.
    pub const WIN_MIN_FG: u32 = 0x4a2c00;
    pub const WIN_MAX_FG: u32 = 0x002a06;
    pub const WIN_CLOSE_FG: u32 = 0x2a0000;

    // shadcn's names as `styles.css` maps them onto the palette.
    pub const BACKGROUND: u32 = CANVAS;
    pub const FOREGROUND: u32 = FG;
    pub const CARD: u32 = PANEL;
    pub const POPOVER: u32 = PANEL_2;
    /// The blue for cue numbers, the playhead and focus.
    pub const PRIMARY: u32 = 0x6cb6ff;
    pub const PRIMARY_FOREGROUND: u32 = 0x06121f;
    pub const SECONDARY: u32 = PANEL_2;
    /// A hover surface, like `ACCENT`.
    pub const MUTED: u32 = HOVER;
    pub const MUTED_FOREGROUND: u32 = 0x9aa3ae;
    pub const ACCENT: u32 = HOVER;
    pub const DESTRUCTIVE: u32 = STOP_SOFT;
    pub const BORDER: u32 = LINE;
    pub const INPUT: u32 = LINE_STRONG;
    pub const RING: u32 = PRIMARY;
}

#[allow(dead_code)]
/// `color` at `opacity` (0–1), like Tailwind's `bg-primary/15` (`alpha(color::PRIMARY, 0.15)`).
pub fn alpha(color: u32, opacity: f32) -> Hsla {
    let mut color: Hsla = rgb(color).into();
    color.a = opacity.clamp(0.0, 1.0);
    color
}

/// How strong a disabled control is drawn (`disabled:opacity-45`). Every control has one disabled look, whatever its
/// web original did (40 to 60 %):
/// - a control that acts (button, toggle, switch, checkbox, menu item, slider, colour picker, key capture) fades as a
///   whole to this opacity, as one layer (`widgets::controls::scrim` where its parts lie on each other); a label beside
///   it (a checkbox's or switch's sentence) stays as it is;
/// - a field that holds a value (text and number input, select, rich text) keeps its box at full strength and turns
///   its text `fg-2` (`disabled:text-fg-2`), so a locked inspector or dialog still reads well.
///
/// Both show the not-allowed cursor over the control and its label, have no hover or pressed look, take no focus and
/// show no tooltip of their own (one that says why the control is disabled goes on a wrapper). The rich text field
/// shows its text as a paragraph instead of its editor: selectable with the pointer (the text cursor over it), no
/// focus, no caret.
pub const DISABLED: f32 = 0.45;

/// `color` at `opacity` (0–1) over the opaque `under`, as one solid colour (`0xrrggbb`): what the browser shows where
/// CSS `opacity` fades an element as a whole. GPUI's `opacity` fades each layer of an element on its own, so layers
/// under the top one (a shadow) show through it; drawing the faded colours instead avoids that.
pub fn over(color: u32, opacity: f32, under: u32) -> u32 {
    let opacity = opacity.clamp(0.0, 1.0);
    let channel = |shift: u32| {
        let (top, bottom) = (((color >> shift) & 0xff) as f32, ((under >> shift) & 0xff) as f32);
        ((bottom + (top - bottom) * opacity).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// `font-sans` and `font-mono`: bundled, so every machine draws them alike. `font-sans` is Inter as jQ Sans, with the
/// symbols it lacks that titles use ("──", shapes, arrows, …) baked in (`fonts/build.py`), so no system font fills in.
#[allow(dead_code)]
pub mod font {
    pub const SANS: &str = "jQ Sans";
    pub const MONO: &str = "JetBrains Mono";
}

/// Tailwind's shadows as the markup uses them.
///
/// GPUI takes a shadow's `blur_radius` as the Gaussian's standard deviation, CSS's blur radius is twice that: a CSS
/// shadow given as it is (GPUI's own `shadow_xl()` and so on do so) comes out twice as soft and wide, a large blurred
/// blob under a menu. [`shadow::css`] takes the CSS values and halves the blur.
pub mod shadow {
    use gpui_kit::{BoxShadow, Hsla, point, px};

    use super::{alpha, color};

    /// A shadow written as in CSS: `x y blur spread color`.
    pub fn css(x: f32, y: f32, blur: f32, spread: f32, color: Hsla) -> BoxShadow {
        BoxShadow {
            color,
            offset: point(px(x), px(y)),
            blur_radius: px(blur / 2.0),
            spread_radius: px(spread),
            inset: false,
        }
    }

    /// `shadow-lg`: `0 10px 15px -3px`, `0 4px 6px -4px`, black at 10 %.
    pub fn lg() -> Vec<BoxShadow> {
        vec![css(0.0, 10.0, 15.0, -3.0, alpha(0x000000, 0.1)), css(0.0, 4.0, 6.0, -4.0, alpha(0x000000, 0.1))]
    }

    /// `shadow-xl`: `0 20px 25px -5px`, `0 8px 10px -6px`, black at 10 %.
    pub fn xl() -> Vec<BoxShadow> {
        vec![
            css(0.0, 20.0, 25.0, -5.0, alpha(0x000000, 0.1)),
            css(0.0, 8.0, 10.0, -6.0, alpha(0x000000, 0.1)),
        ]
    }

    /// `shadow-2xl`: `0 25px 50px -12px`, black at 25 %.
    pub fn xxl() -> Vec<BoxShadow> {
        vec![css(0.0, 25.0, 50.0, -12.0, alpha(0x000000, 0.25))]
    }

    /// `ring-1 ring-foreground/10`: a 1 px spread without blur.
    pub fn ring() -> BoxShadow {
        css(0.0, 0.0, 0.0, 1.0, alpha(color::FOREGROUND, 0.1))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_blur_is_half_the_css_radius() {
            let shadow = &xxl()[0];
            assert_eq!(
                (shadow.blur_radius, shadow.offset.y, shadow.spread_radius),
                (px(25.0), px(25.0), px(-12.0))
            );
        }
    }
}

/// Tailwind's text sizes as the markup uses them, with their line heights (`text-sm` = 14 px on 20 px).
#[allow(dead_code)]
pub mod text {
    use gpui_kit::{Pixels, px};

    #[derive(Clone, Copy)]
    pub struct Size {
        pub size: Pixels,
        pub line: Pixels,
    }

    pub const XS: Size = Size { size: px(12.0), line: px(16.0) };
    pub const SM: Size = Size { size: px(14.0), line: px(20.0) };
    pub const BASE: Size = Size { size: px(16.0), line: px(24.0) };
    pub const LG: Size = Size { size: px(18.0), line: px(28.0) };
    pub const XL: Size = Size { size: px(20.0), line: px(28.0) };
    pub const XL2: Size = Size { size: px(24.0), line: px(32.0) };

    /// An arbitrary size (`text-[13px]`): Tailwind keeps the inherited line height, which is mostly `text-sm`'s.
    pub const fn arbitrary(size: f32) -> Size {
        Size { size: px(size), line: px(20.0) }
    }

    /// An arbitrary size inside `text-sm` where the line height matters: Tailwind's is a ratio (`20 / 14`), so the
    /// line scales with the size (11 px on 15.7 px).
    pub const fn scaled(size: f32) -> Size {
        Size { size: px(size), line: px(size * 20.0 / 14.0) }
    }
}

/// Tailwind v4's corner radii (`rounded-md` = 6 px).
#[allow(dead_code)]
pub mod radius {
    use gpui_kit::{Pixels, px};

    pub const XS: Pixels = px(2.0);
    pub const SM: Pixels = px(4.0);
    pub const MD: Pixels = px(6.0);
    pub const LG: Pixels = px(8.0);
    pub const XL: Pixels = px(12.0);
    pub const XL2: Pixels = px(16.0);
    pub const FULL: Pixels = px(9999.0);
}

/// Tailwind's spacing scale: `space(4)` = `p-4` = 16 px.
pub fn space(steps: f32) -> Pixels {
    px(4.0 * steps)
}

/// The font files, built by `fonts/build.py` from the upstream releases: jQ Sans (regular to extra bold, italics for
/// notes) and JetBrains Mono, all under the SIL Open Font License (`fonts/*-OFL.txt`). Static weights, since GPUI
/// shapes a variable font with its default advances; without TrueType hinting, since GPUI runs it and grid-fits
/// sizes such as 13 px a pixel taller than the browser draws them (unhinted). The remote page uses their WOFF2 copies
/// (`remote/src/styles.css`).
const FONTS: [&[u8]; 11] = [
    include_bytes!("../fonts/jQSans-Regular.ttf"),
    include_bytes!("../fonts/jQSans-Medium.ttf"),
    include_bytes!("../fonts/jQSans-SemiBold.ttf"),
    include_bytes!("../fonts/jQSans-Bold.ttf"),
    include_bytes!("../fonts/jQSans-ExtraBold.ttf"),
    include_bytes!("../fonts/jQSans-Italic.ttf"),
    include_bytes!("../fonts/jQSans-BoldItalic.ttf"),
    include_bytes!("../fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../fonts/JetBrainsMono-Medium.ttf"),
    include_bytes!("../fonts/JetBrainsMono-SemiBold.ttf"),
    include_bytes!("../fonts/JetBrainsMono-Bold.ttf"),
];

/// Makes the bundled fonts known to the text system; before the first window.
pub fn load_fonts(cx: &mut App) {
    let fonts = FONTS.iter().map(|&bytes| Cow::Borrowed(bytes)).collect();
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("could not load the bundled fonts: {e}");
    }
}

/// Maps the palette onto gpui-component's theme, as `styles.css` maps it onto shadcn's tokens, so its components
/// draw in the app's colours where a region uses them as they are; anything else a region sets on the component.
/// Also the window's frame (gpui-component draws it, with a shadow and resize edges, as the window has no system
/// one): rounded and edged like the web UI's body (`rounded-[10px] inset-ring-line-strong`); square while maximized.
pub fn style_components(cx: &mut App) {
    use gpui_kit::component::{Theme, ThemeMode};

    // The app is dark only; a mode switch loads that mode's theme, so it comes before the colours.
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        let paint = |value: u32| -> Hsla { rgb(value).into() };
        let colors = &mut theme.colors;
        colors.background = paint(color::BACKGROUND);
        colors.foreground = paint(color::FOREGROUND);
        colors.popover = paint(color::POPOVER);
        colors.popover_foreground = paint(color::FOREGROUND);
        colors.primary = paint(color::PRIMARY);
        colors.primary_foreground = paint(color::PRIMARY_FOREGROUND);
        colors.secondary = paint(color::SECONDARY);
        colors.secondary_foreground = paint(color::FOREGROUND);
        colors.secondary_hover = paint(color::ACCENT);
        colors.muted = paint(color::MUTED);
        colors.muted_foreground = paint(color::MUTED_FOREGROUND);
        colors.accent = paint(color::ACCENT);
        colors.accent_foreground = paint(color::FOREGROUND);
        colors.danger = paint(color::DESTRUCTIVE);
        colors.border = paint(color::BORDER);
        colors.input = paint(color::INPUT);
        colors.ring = paint(color::RING);
        colors.progress_bar = paint(color::PROGRESS);
        colors.success = paint(color::GO);
        colors.warning = paint(color::FADE);
        colors.switch = paint(color::LINE_STRONG);
        colors.window_border = paint(color::LINE_STRONG);
        // The window's frame (drawn by gpui-component only on Linux, with client-side decorations) is square: GPUI clips
        // to rectangles, so whatever paints into a rounded corner (the header, a panel window's rows, the red edge
        // without keyboard focus) would show past the curve.
        theme.window_radius = px(0.0);
        // Root's overlays (dialogs, notifications) take the fonts from here. `font_size` stays 16 px: Root makes it
        // the window's rem, which is Tailwind's.
        theme.font_family = font::SANS.into();
        theme.mono_font_family = font::MONO.into();
    });
    // After gpui-component's theme, which projects its own scrollbar timing onto gpui-base.
    crate::widgets::style_scrollbars(cx);
}

/// gpui-component and the app's theme in a test's app, as `main` sets them up.
#[cfg(test)]
pub fn init_test(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::keys::bind_overlay_keys(cx);
        style_components(cx);
    });
}

/// Tailwind-like shorthands for what GPUI spells out.
pub trait StyleExt: gpui_kit::Styled + Sized {
    /// A text size with its line height (`text-sm`).
    fn text(self, size: text::Size) -> Self {
        self.text_size(size.size).line_height(size.line)
    }

    /// `font-mono`.
    fn mono(self) -> Self {
        self.font_family(font::MONO)
    }
}

impl<E: gpui_kit::Styled> StyleExt for E {}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::component::Theme;

    use super::*;

    /// gpui-component draws in the app's fonts, on a 16 px rem (Tailwind's).
    #[test]
    fn faded_colours_mix_with_what_is_under_them() {
        assert_eq!(over(0xffffff, 0.45, 0x000000), 0x737373);
        assert_eq!(over(0x3fd18f, 1.0, 0x16181d), 0x3fd18f);
        assert_eq!(over(0x3fd18f, 0.0, 0x16181d), 0x16181d);
    }

    #[gpui_kit::test]
    fn components_use_the_bundled_fonts_on_tailwinds_rem(cx: &mut TestAppContext) {
        init_test(cx);
        cx.update(|cx| {
            let theme = Theme::global(cx);
            assert_eq!(theme.font_family.as_ref(), font::SANS);
            assert_eq!(theme.mono_font_family.as_ref(), font::MONO);
            assert_eq!(theme.font_size, px(16.0));
        });
    }
}
