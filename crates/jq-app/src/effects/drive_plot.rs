//! What a Lo-Fi makes of the waveform: the curve of its drive and the steps of its bits, from each sample as it goes in (left to right) to how it
//! comes out (bottom to top), silence in the middle and full scale at the edges. The straight line is a signal left as
//! it is. The part of the curve that the signal reaches now is marked, so that one sees how far into the bend it gets;
//! beside it how loud it goes in and comes out ([`DriveShown::of`]), which is also where noise and crackle show, as
//! they do not depend on the signal and have no place in the curve; nor has the sample rate, which goes by time.

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Entity, Pixels, Role, SharedString, TestSupportExt, Window, canvas,
    div, point, px, relative, rgb,
};
use jq_core::MeterOf;
use jq_show::{EffectKind, Lofi};

use super::dynamics_plot::{FOOT, foot, level_at};
use crate::curve::plot::paint_line;
use crate::i18n::t;
use crate::meters::{EffectDisplays, METER_WIDTH, Side, paint_pair, shared_displays};
use crate::theme::{alpha, color, radius, space};

const HEIGHT: f32 = 132.0;
/// Pieces of a curve drawn over its whole width.
const PIECES: usize = 400;

#[derive(Clone, Debug, PartialEq)]
pub struct DriveShown {
    pub lofi: Lofi,
    /// As it plays now, where an effect cue has moved it.
    pub now: Option<EffectKind>,
    /// The effect is off.
    pub off: bool,
    /// Whose level is shown; that of several cues is not.
    pub of: Option<MeterOf>,
}

pub struct DrivePlot {
    shown: DriveShown,
    displays: Entity<EffectDisplays>,
    input: [Side; 2],
    output: [Side; 2],
}

/// The loudest sample (1 = full scale) at the height `share` of a meter; nothing at its bottom.
fn reach(share: f32) -> f64 {
    if share > 0.0 { 10f64.powf(level_at(share) / 20.0).min(1.0) } else { 0.0 }
}

impl DrivePlot {
    pub fn new(shown: DriveShown, cx: &mut Context<Self>) -> Self {
        let displays = shared_displays(cx);
        cx.observe(&displays, |this, _, cx| {
            if this.listen(cx) {
                cx.notify();
            }
        })
        .detach();
        Self { shown, displays, input: Default::default(), output: Default::default() }
    }

    /// Takes what is heard now; whether it looks different.
    fn listen(&mut self, cx: &App) -> bool {
        let of = self.shown.of.as_ref();
        let heard = of.map(|of| self.displays.read(cx).reading(of)).unwrap_or_default();
        let changed = (self.input, self.output) != (heard.input, heard.output);
        (self.input, self.output) = (heard.input, heard.output);
        changed
    }

    /// Set each time the owner is drawn.
    pub fn show(&mut self, shown: DriveShown, cx: &App) {
        self.shown = shown;
        self.listen(cx);
    }

    fn curve(&self) -> impl IntoElement + use<> {
        let DriveShown { lofi, now, off, .. } = self.shown.clone();
        let input = self.input;
        let drawing = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, cx| {
                let place = |input: f64, output: f64| {
                    let [x, y] = [0.5 + input / 2.0, 0.5 - output / 2.0].map(|share| share as f32);
                    point(bounds.origin.x + bounds.size.width * x, bounds.origin.y + bounds.size.height * y)
                };
                // As far as `reach` both ways.
                let curve = |lofi: &Lofi, reach: f64| -> Vec<_> {
                    let across = |i: usize| (i as f64 / PIECES as f64 * 2.0 - 1.0) * reach;
                    (0..=PIECES).map(across).map(|input| place(input, lofi.output(input))).collect()
                };
                let straight = [place(-1.0, -1.0), place(1.0, 1.0)];
                paint_line(&straight, 1.0, rgb(color::LINE_STRONG), window);
                paint_line(
                    &curve(&lofi, 1.0),
                    2.0,
                    rgb(if off { color::DIM } else { color::PRIMARY }),
                    window,
                );
                let now = match &now {
                    Some(EffectKind::Lofi(now)) => {
                        paint_line(&curve(now, 1.0), 1.5, rgb(color::GO), window);
                        now
                    }
                    _ => &lofi,
                };
                let at = cx.background_executor().now();
                let loudest = reach(input.iter().map(|side| side.at(at)).fold(0.0, f32::max));
                if loudest > 0.0 {
                    // Off, it leaves the signal as it is.
                    if off {
                        let ends = [place(-loudest, -loudest), place(loudest, loudest)];
                        paint_line(&ends, 4.0, rgb(color::DIM), window);
                    } else {
                        paint_line(&curve(now, loudest), 4.0, rgb(color::FADE), window);
                    }
                }
            },
        );
        div()
            .id("drive-plot")
            .role(Role::Group)
            .aria_label(SharedString::from(t!("effects.lofi_plot")))
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(HEIGHT))
            .rounded(radius::LG)
            .overflow_hidden()
            .bg(rgb(color::CANVAS))
            .children(grid())
            .child(drawing.absolute().inset_0())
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
            .id("drive-levels")
            .flex()
            .flex_none()
            .h_full()
            .gap(space(1.0))
            .child(pair(self.input, t!("effects.in")))
            .child(pair(self.output, t!("effects.out")))
            .test_support()
    }
}

/// Lines through the middle and halfway to the edges, both ways.
fn grid() -> impl Iterator<Item = AnyElement> {
    [0.25, 0.5, 0.75].into_iter().flat_map(|share: f32| {
        let faint = alpha(color::LINE_STRONG, if share == 0.5 { 0.8 } else { 0.4 });
        let across = div().absolute().left_0().right_0().top(relative(share)).h(px(1.0)).bg(faint);
        let up = div().absolute().top_0().bottom_0().left(relative(share)).w(px(1.0)).bg(faint);
        [across.into_any_element(), up.into_any_element()]
    })
}

impl Render for DrivePlot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let live = self.shown.of.is_some();
        div()
            .flex()
            .h(px(HEIGHT + if live { FOOT } else { 0.0 }))
            .gap(space(2.0))
            .child(self.curve())
            .children(live.then(|| self.meters()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meters::share_of;

    #[test]
    fn a_level_reaches_as_far_as_its_samples() {
        assert_eq!((reach(0.0), reach(1.0)), (0.0, 1.0));
        assert!((reach(share_of(-20.0)) - 0.1).abs() < 1e-5);
    }
}
