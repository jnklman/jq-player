//! What comes out of a stereo as on the goniometer and the correlation meter of a desk ([`StereoPlot::show`] says whose).
//!
//! In the goniometer each point is a sample of the last moments, the older the fainter: up and down is what both sides have
//! in common, across what they differ by, so a mono signal is a vertical line, one of the left alone leans to the left and
//! one whose sides are inverse lies flat. It is drawn as large as fits, whatever the level; that stands beside it, going
//! in and coming out. The correlation goes from −1 to +1, and is red below 0, where the sides cancel in mono.

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, Entity, Pixels, Role, SharedString, TestSupportExt, Window, canvas, div, fill,
    point, px, relative, rgb, size,
};
use jq_backend::displays::StereoField;
use jq_core::MeterOf;

use super::dynamics_plot::{FOOT, foot};
use crate::curve::plot::paint_line;
use crate::format::number;
use crate::i18n::t;
use crate::meters::{EffectDisplays, METER_WIDTH, Side, paint_pair, shared_displays};
use crate::theme::{StyleExt, alpha, color, font, radius, space, text};

const HEIGHT: f32 = 168.0;
/// Free space around the field.
const EDGE: f32 = 14.0;
const POINT: f32 = 1.5;
/// Steps in which the points get fainter.
const AGES: usize = 8;
/// The height of the correlation's bar.
const BAR: f32 = 8.0;

#[derive(Clone, Debug, PartialEq)]
pub struct StereoShown {
    /// The effect is off.
    pub off: bool,
    pub of: MeterOf,
}

pub struct StereoPlot {
    shown: StereoShown,
    displays: Entity<EffectDisplays>,
    field: Option<Arc<StereoField>>,
    input: [Side; 2],
    output: [Side; 2],
}

/// The correlation as a number: "+0.85", "−1.00".
fn correlation_text(correlation: f32) -> String {
    let hundredths = (f64::from(correlation) * 100.0).round() / 100.0;
    let sign = if hundredths < 0.0 {
        "\u{2212}"
    } else if hundredths > 0.0 {
        "+"
    } else {
        ""
    };
    format!("{sign}{}", number(hundredths.abs(), Some(2)))
}

impl StereoPlot {
    pub fn new(shown: StereoShown, cx: &mut Context<Self>) -> Self {
        let displays = shared_displays(cx);
        cx.observe(&displays, |this, _, cx| {
            if this.listen(cx) {
                cx.notify();
            }
        })
        .detach();
        Self { shown, displays, field: None, input: Default::default(), output: Default::default() }
    }

    /// Takes what is heard now; whether it looks different.
    fn listen(&mut self, cx: &App) -> bool {
        let heard = self.displays.read(cx).reading(&self.shown.of);
        let changed = (self.input, self.output) != (heard.input, heard.output) || self.field != heard.stereo;
        (self.input, self.output, self.field) = (heard.input, heard.output, heard.stereo);
        changed
    }

    /// Set each time the owner is drawn.
    pub fn show(&mut self, shown: StereoShown, cx: &App) {
        self.shown = shown;
        self.listen(cx);
    }

    fn goniometer(&self) -> impl IntoElement + use<> {
        let (field, off) = (self.field.clone(), self.shown.off);
        let drawing = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let middle = bounds.center();
                let half = bounds.size.height.min(bounds.size.width) / 2.0 - px(EDGE);
                let place = |across: f32, up: f32| point(middle.x + half * across, middle.y - half * up);
                let line = |dots: &[(f32, f32)], share: f32, window: &mut Window| {
                    let dots: Vec<_> = dots.iter().map(|&(across, up)| place(across, up)).collect();
                    paint_line(&dots, 1.0, alpha(color::LINE_STRONG, share), window);
                };
                line(&[(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0), (0.0, 1.0)], 1.0, window);
                line(&[(0.0, 1.0), (0.0, -1.0)], 0.9, window);
                line(&[(-1.0, 0.0), (1.0, 0.0)], 0.9, window);
                // Left alone, and right alone.
                line(&[(-0.5, 0.5), (0.5, -0.5)], 0.6, window);
                line(&[(0.5, 0.5), (-0.5, -0.5)], 0.6, window);
                let points = field.as_ref().map(|field| &field.points[..]).unwrap_or_default();
                let colour = if off { color::DIM } else { color::GO };
                for (age, points) in points.chunks(points.len().div_ceil(AGES).max(1)).enumerate() {
                    let colour = alpha(colour, ((age + 1) as f32 / AGES as f32).powi(2) * 0.9);
                    for &[across, up] in points {
                        let at = place(across, up);
                        let corner = point(at.x - px(POINT / 2.0), at.y - px(POINT / 2.0));
                        window.paint_quad(fill(Bounds::new(corner, size(px(POINT), px(POINT))), colour));
                    }
                }
            },
        );
        // Beside the middle of the edge or the corner they name.
        let name = |told: String, across: f32, up: f32| {
            let middle = HEIGHT / 2.0;
            let reach = middle - EDGE;
            div()
                .absolute()
                .left(relative(0.5))
                .ml(px(across * reach - 10.0))
                .top(px(middle - up * reach - 6.0))
                .w(px(20.0))
                .flex()
                .justify_center()
                .text_size(px(10.0))
                .line_height(px(12.0))
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(told)
        };
        div()
            .id("goniometer")
            .role(Role::Group)
            .aria_label(SharedString::from(t!("effects.goniometer")))
            .relative()
            .h(px(HEIGHT))
            .rounded(radius::LG)
            .overflow_hidden()
            .bg(rgb(color::CANVAS))
            .child(drawing.absolute().inset_0())
            .child(name(t!("effects.left"), -0.62, 0.62))
            .child(name(t!("effects.right"), 0.62, 0.62))
            .child(name("M".into(), 0.0, 1.1))
            .child(name("S".into(), 1.1, 0.0))
            .test_support()
    }

    fn correlation(&self) -> impl IntoElement + use<> {
        let correlation = self.field.as_ref().and_then(|field| field.correlation);
        let off = self.shown.off;
        let told = correlation.map(correlation_text).unwrap_or_else(|| "–".into());
        let label = SharedString::from(format!("{}: {told}", t!("effects.correlation")));
        let bar = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let along = |value: f32| bounds.origin.x + bounds.size.width * ((value + 1.0) / 2.0);
                let part = |from: f32, to: f32| {
                    Bounds::from_corners(
                        point(along(from), bounds.origin.y),
                        point(along(to), bounds.origin.y + bounds.size.height),
                    )
                };
                window.paint_quad(fill(part(-1.0, 0.0), alpha(color::STOP, 0.3)));
                window.paint_quad(fill(part(0.0, 1.0), alpha(color::GO, 0.2)));
                let Some(now) = correlation else { return };
                let colour = match now {
                    _ if off => color::DIM,
                    now if now < 0.0 => color::STOP_SOFT,
                    _ => color::GO,
                };
                window.paint_quad(fill(part(now.min(0.0), now.max(0.0)), alpha(colour, 0.6)));
                let at = along(now).clamp(bounds.origin.x, bounds.origin.x + bounds.size.width - px(3.0));
                let mark = Bounds::new(point(at, bounds.origin.y), size(px(3.0), bounds.size.height));
                window.paint_quad(fill(mark, rgb(if off { color::DIM } else { color::FG })));
            },
        );
        let ends = div().flex().justify_between().child(foot("\u{2212}1")).child(foot("0")).child(foot("+1"));
        div()
            .id("correlation")
            .role(Role::Label)
            .aria_label(label)
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text(text::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(t!("effects.correlation"))
                    .child(div().font_family(font::MONO).text_color(rgb(color::FG_2)).child(told)),
            )
            .child(div().h(px(BAR)).rounded(radius::XS).overflow_hidden().child(bar.size_full()))
            .child(ends)
            .test_support()
    }

    fn meters(&self) -> impl IntoElement + use<> {
        let pair = |sides: [Side; 2], name: String| {
            let bars = canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    paint_pair(bounds, &sides, window, cx.background_executor().now());
                },
            );
            div()
                .flex()
                .flex_col()
                .flex_none()
                .items_center()
                .child(bars.w(px(METER_WIDTH)).flex_1())
                .child(foot(name))
        };
        div()
            .id("stereo-levels")
            .flex()
            .flex_none()
            .h(px(HEIGHT + FOOT))
            .gap(space(1.0))
            .child(pair(self.input, t!("effects.in")))
            .child(pair(self.output, t!("effects.out")))
            .test_support()
    }
}

impl Render for StereoPlot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let left = div().flex().flex_col().flex_1().min_w_0().gap(space(1.5));
        div()
            .flex()
            .gap(space(2.0))
            .child(left.child(self.goniometer()).child(self.correlation()))
            .child(self.meters())
    }
}

#[cfg(test)]
mod tests {
    use jq_i18n::Lang;

    use super::*;

    #[test]
    fn a_correlation_has_its_sign() {
        crate::i18n::testing::speak(Lang::En);
        let texts = [1.0, 0.854, 0.001, -0.001, -0.5].map(correlation_text);
        assert_eq!(texts, ["+1.00", "+0.85", "0.00", "0.00", "\u{2212}0.50"]);
    }
}
