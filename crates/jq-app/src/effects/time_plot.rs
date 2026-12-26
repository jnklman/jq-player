//! What a delay or reverb makes of one short sound, over the time after it: the sound itself at the left, then the
//! echoes as bars, the left side up and the right one down, or the room as it fades, down to 60 dB below. Pale is all
//! of it, strong what is left of the treble ([`TREBLE`]), which the high cut of a delay takes away; in a room it fades
//! sooner by the damping, and begins lower by the cuts. At the right the level that comes out now ([`TimeShown::of`]).
//!
//! The scale goes by what has to be seen ([`span`]) and glides to another one instead of jumping, its lines with it.
//!
//! It is reckoned from the settings; while an effect cue moves them, from what plays, in the colour of that.

use std::time::Duration;

use gpui_kit::base::transition;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, ElementId, Entity, Pixels, Role, SharedString, TestSupportExt, Window,
    canvas, div, fill, point, px, relative, rgb, size,
};
use jq_core::MeterOf;
use jq_show::{Delay, EffectKind, Reverb, TREBLE};

use super::dynamics_plot::{FOOT, level_pair};
use crate::curve::plot::paint_area;
use crate::format::number;
use crate::i18n::t;
use crate::meters::{EffectDisplays, Side, shared_displays};
use crate::theme::{StyleExt, alpha, color, font, radius, space};
use crate::widgets::eased;

const HEIGHT: f32 = 90.0;
/// How far down (dB) below the sound itself is drawn.
const DEEP_DB: f64 = 60.0;
/// Echoes quieter than that (dB), or beyond that many, need no room.
const QUIET_DB: f64 = 40.0;
const MOST_ECHOES: usize = 16;
/// The width of a bar.
const BAR: f32 = 4.0;
/// How long the scale takes to another one.
const RESCALE: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq)]
pub struct TimeShown {
    /// A delay or reverb.
    pub kind: EffectKind,
    /// As it plays now, where an effect cue has moved it.
    pub now: Option<EffectKind>,
    /// The effect is off.
    pub off: bool,
    /// Whose level is shown; that of several cues is not.
    pub of: Option<MeterOf>,
}

/// Whether `kind` is drawn here.
pub fn has_time(kind: &EffectKind) -> bool {
    matches!(kind, EffectKind::Delay(_) | EffectKind::Reverb(_))
}

/// How high a level (1 is the sound itself) is drawn, 0 … 1.
fn height(level: f64) -> f32 {
    if level > 0.0 { (1.0 + 20.0 * level.log10() / DEEP_DB).clamp(0.0, 1.0) as f32 } else { 0.0 }
}

/// The seconds drawn where `needed` have to be seen: they double, so that what is pulled moves instead of the scale.
fn span(needed: f64) -> f64 {
    let mut span = 0.25;
    while span < needed {
        span *= 2.0;
    }
    span
}

/// The seconds after which the echoes hardly matter.
fn echoes_need(delay: &Delay) -> f64 {
    let quiet = 10f64.powf(-QUIET_DB / 20.0);
    let heard = |sides: [f64; 2]| sides[0].max(sides[1]) > quiet;
    let echoes = delay.echoes().take(MOST_ECHOES).take_while(|echo| heard(echo.sides));
    echoes.last().map_or(delay.time, |echo| echo.at) * 1.05
}

fn needed(kind: &EffectKind) -> f64 {
    match kind {
        EffectKind::Delay(delay) => echoes_need(delay),
        EffectKind::Reverb(reverb) => reverb.pre_delay + reverb.decay * f64::from(height(reverb.wet)),
        _ => 0.0,
    }
}

pub struct TimePlot {
    shown: TimeShown,
    displays: Entity<EffectDisplays>,
    /// What comes out now.
    level: [Side; 2],
    /// The seconds drawn last.
    #[cfg(test)]
    span: f64,
}

impl TimePlot {
    pub fn new(shown: TimeShown, cx: &mut Context<Self>) -> Self {
        let displays = shared_displays(cx);
        cx.observe(&displays, |this, _, cx| {
            if this.listen(cx) {
                cx.notify();
            }
        })
        .detach();
        Self {
            shown,
            displays,
            level: Default::default(),
            #[cfg(test)]
            span: 0.0,
        }
    }

    /// Takes what is heard now; whether it looks different.
    fn listen(&mut self, cx: &App) -> bool {
        let of = self.shown.of.as_ref();
        let level = of.map(|of| self.displays.read(cx).reading(of).output).unwrap_or_default();
        std::mem::replace(&mut self.level, level) != level
    }

    /// Set each time the owner is drawn.
    pub fn show(&mut self, shown: TimeShown, cx: &App) {
        self.shown = shown;
        self.listen(cx);
    }
}

fn paint_bar(
    bounds: Bounds<Pixels>,
    x: f32,
    top: f32,
    bottom: f32,
    colour: gpui_kit::Hsla,
    window: &mut Window,
) {
    let left = (bounds.origin.x + bounds.size.width * x).min(bounds.right() - px(BAR));
    let bar = Bounds {
        origin: point(left, bounds.origin.y + bounds.size.height * top),
        size: size(px(BAR), bounds.size.height * (bottom - top)),
    };
    window.paint_quad(fill(bar, colour));
}

fn paint_echoes(bounds: Bounds<Pixels>, delay: &Delay, span: f64, colour: u32, window: &mut Window) {
    // Left up and right down from the middle.
    let mut bar = |at: f64, sides: [f64; 2], colour: gpui_kit::Hsla| {
        let [left, right] = sides.map(|level| height(level) / 2.0);
        paint_bar(bounds, (at / span) as f32, 0.5 - left, 0.5 + right, colour, window);
    };
    bar(0.0, [delay.dry; 2], rgb(color::FG_2).into());
    for echo in delay.echoes().take_while(|echo| echo.at <= span) {
        if echo.sides.iter().all(|side| height(*side) <= 0.0) {
            break;
        }
        bar(echo.at, echo.sides, alpha(colour, 0.35));
        bar(echo.at, echo.sides.map(|side| side * echo.treble), rgb(colour).into());
    }
}

fn paint_room(bounds: Bounds<Pixels>, reverb: &Reverb, span: f64, colour: u32, window: &mut Window) {
    let place = |at: f64, share: f32| {
        let x = (at / span) as f32;
        point(bounds.origin.x + bounds.size.width * x, bounds.bottom() - bounds.size.height * share)
    };
    let mut tail = |level: f64, decay: f64, strength: f32| {
        let start = height(level);
        if start > 0.0 {
            // A straight line in dB, to the bottom of the picture.
            let over = decay * f64::from(start);
            let line = [place(reverb.pre_delay, start), place(reverb.pre_delay + over, 0.0)];
            paint_area(&line, bounds.bottom(), alpha(colour, strength), window);
        }
    };
    tail(reverb.wet, reverb.decay, 0.30);
    tail(reverb.wet * reverb.cut_at(TREBLE), reverb.decay_at(TREBLE), 0.65);
    paint_bar(bounds, 0.0, 1.0 - height(reverb.dry), 1.0, rgb(color::FG_2).into(), window);
}

/// The times (s) with a line where `span` is drawn, and how strong each is: the quarters of a scale at rest; between
/// two, those of the shorter one fade as those of the longer one come, and what both have stays.
fn marks(span: f64) -> impl Iterator<Item = (f64, f32)> {
    let doublings = span.log2();
    let quarter = doublings.floor().exp2() / 4.0;
    let longer = doublings.fract().rem_euclid(1.0) as f32;
    [(1.0, 1.0 - longer), (2.0, 1.0), (3.0, 1.0 - longer), (4.0, longer), (6.0, longer)]
        .into_iter()
        .map(move |(quarters, strength)| (quarters * quarter, strength))
        .filter(move |(at, strength)| *at < span && *strength > 0.0)
}

/// The lines of [`marks`], with their times at the top: at the bottom they would be lost in what is drawn of a reverb.
fn grid(span: f64) -> impl Iterator<Item = AnyElement> {
    marks(span).flat_map(move |(at, strength)| {
        let share = (at / span) as f32;
        let told = if at < 1.0 {
            format!("{} ms", number((at * 1000.0).round(), Some(0)))
        } else {
            format!("{} s", number(at, None))
        };
        let line = div().absolute().top_0().bottom_0().left(relative(share)).w(px(1.0)).opacity(strength);
        let label = div()
            .absolute()
            .opacity(strength)
            .left(relative(share))
            .ml(px(3.0))
            .top(px(2.0))
            .text_size(px(10.0))
            .line_height(px(12.0))
            .font_family(font::MONO)
            .text_color(rgb(color::DIM))
            .whitespace_nowrap()
            .child(told);
        [line.bg(alpha(color::LINE_STRONG, 0.4)).into_any_element(), label.into_any_element()]
    })
}

/// "L" above and "R" below the middle.
fn sides() -> impl Iterator<Item = AnyElement> {
    let name = |told: String| {
        div()
            .absolute()
            .right(px(4.0))
            .text_size(px(10.0))
            .line_height(px(12.0))
            .mono()
            .text_color(rgb(color::DIM))
            .child(told)
    };
    let middle = div().absolute().left_0().right_0().top(relative(0.5)).h(px(1.0));
    [
        middle.bg(rgb(color::LINE_STRONG)).into_any_element(),
        name(t!("effects.left")).top(px(2.0)).into_any_element(),
        name(t!("effects.right")).bottom(px(2.0)).into_any_element(),
    ]
    .into_iter()
}

impl Render for TimePlot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (moved, off) = (self.shown.now.is_some(), self.shown.off);
        let kind = self.shown.now.as_ref().unwrap_or(&self.shown.kind).clone();
        let colour = match (off, moved) {
            (true, _) => color::DIM,
            (false, true) => color::GO,
            (false, false) => color::PRIMARY,
        };
        let is_delay = matches!(kind, EffectKind::Delay(_));
        // In doublings, so that it goes evenly. Named by whose it is: that of another cue is there at once.
        let scale = ElementId::Name(format!("time-scale-{:?}", self.shown.of).into());
        let doublings = span(needed(&kind)).log2() as f32;
        let span = f64::from(transition(scale, doublings, eased(RESCALE), window, cx)).exp2();
        #[cfg(test)]
        {
            self.span = span;
        }
        let drawing = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| match &kind {
                EffectKind::Delay(delay) => paint_echoes(bounds, delay, span, colour, window),
                EffectKind::Reverb(reverb) => paint_room(bounds, reverb, span, colour, window),
                _ => {}
            },
        );
        let name = if is_delay { t!("effects.delay_plot") } else { t!("effects.reverb_plot") };
        let plot = div()
            .id("time-plot")
            .role(Role::Group)
            .aria_label(SharedString::from(name))
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(radius::LG)
            .overflow_hidden()
            .bg(rgb(color::CANVAS))
            .children(grid(span))
            .when(is_delay, |this| this.children(sides()))
            .child(drawing.absolute().inset_0())
            .test_support();
        let level = self.level;
        let meter = self
            .shown
            .of
            .is_some()
            .then(|| level_pair(level, t!("effects.out")).id("time-level").h_full().test_support());
        div().flex().h(px(HEIGHT + FOOT)).gap(space(2.0)).child(plot).children(meter)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use jq_show::EffectValue;

    use super::*;

    #[test]
    fn the_scale_doubles_until_all_is_seen() {
        assert_eq!([0.1, 0.25, 0.3, 3.0, 17.0].map(span), [0.25, 0.25, 0.5, 4.0, 32.0]);
        assert_eq!((height(1.0), height(0.001), height(0.0)), (1.0, 0.0, 0.0));
        assert!((height(0.1) - 2.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn the_lines_of_two_scales_blend_into_each_other() {
        let marks = |span: f64| marks(span).collect::<Vec<_>>();
        assert_eq!(marks(0.25), [(0.0625, 1.0), (0.125, 1.0), (0.1875, 1.0)]);
        assert_eq!(marks(4.0), [(1.0, 1.0), (2.0, 1.0), (3.0, 1.0)]);
        let between = marks(2f64.powf(1.75));
        assert_eq!(between.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [0.5, 1.0, 1.5, 2.0, 3.0]);
        let strengths = between.iter().map(|(_, strength)| *strength).zip([0.25, 1.0, 0.25, 0.75, 0.75]);
        assert!(strengths.into_iter().all(|(strength, wanted)| (strength - wanted).abs() < 1e-6));
    }

    /// The scale is on its way for a moment, and then exactly the new one; that of another cue is there at once.
    #[gpui_kit::test]
    fn the_scale_glides_to_another(cx: &mut gpui_kit::TestAppContext) {
        crate::theme::init_test(cx);
        let shown = |time: f64, of: Option<MeterOf>| {
            let mut kind = EffectKind::new(jq_show::EffectType::Delay, false);
            for (value, to) in [(EffectValue::Time, time), (EffectValue::Feedback, 0.0)] {
                kind.set_value(value, to);
            }
            TimeShown { kind, now: None, off: false, of }
        };
        let window = cx.add_window(|_, cx| TimePlot::new(shown(0.2, None), cx));
        let spans = |shown: Option<TimeShown>, cx: &mut gpui_kit::TestAppContext| {
            if let Some(shown) = shown {
                window
                    .update(cx, |plot, _, cx| {
                        plot.show(shown, cx);
                        cx.notify();
                    })
                    .unwrap();
            }
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
            window.read_with(cx, |plot, _| plot.span).unwrap()
        };
        assert_eq!(spans(None, cx), 0.25);
        assert_eq!(spans(Some(shown(0.9, None)), cx), 0.25);
        cx.executor().advance_clock(RESCALE / 2);
        let between = spans(None, cx);
        assert!(between > 0.25 && between < 1.0, "{between}");
        cx.executor().advance_clock(RESCALE);
        assert_eq!(spans(None, cx), 1.0);
        assert_eq!(spans(Some(shown(0.2, Some(MeterOf::Channel(1)))), cx), 0.25);
    }

    /// Without feedback one echo has to be seen, with much of it no more than there is room for; without any level the
    /// time still shows.
    #[test]
    fn a_delay_needs_as_long_as_its_echoes_are_heard() {
        let delay = |feedback: f64, wet: f64| {
            let mut kind = EffectKind::new(jq_show::EffectType::Delay, false);
            for (value, to) in
                [(EffectValue::Time, 0.5), (EffectValue::Feedback, feedback), (EffectValue::Wet, wet)]
            {
                kind.set_value(value, to);
            }
            needed(&kind) / 1.05
        };
        assert!((delay(0.0, 1.0) - 0.5).abs() < 1e-9);
        assert!((delay(0.9, 1.0) - 8.0).abs() < 1e-9);
        assert!(delay(0.5, 1.0) > 2.9 && delay(0.5, 1.0) < 4.0);
        assert!((delay(0.5, 0.0) - 0.5).abs() < 0.03);
    }
}
