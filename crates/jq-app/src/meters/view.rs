//! A level meter: a bar for each side of a bus or one for a channel of the device, filled from the bottom on a scale in dB ([`share_of`]) and coloured by
//! how near it is to full scale, over it the line of the loudest of the last second, above both the clip mark, a button
//! while it is lit. It shows what goes out: a bus behind its fader and mute, a channel behind the matrix.
//!
//! A view of its own, which alone observes [`LevelMeters`] and has itself drawn only when it looks different:
//! neither the store nor the panel around it hears of a report. The bars fall by the window's moving fill
//! (`Window::paint_moving_fill`, our patch: `vendor/README.md`), which draws no view again.
//!
//! It stands, or lies where a row has no height for it ([`MeterView::lay`]).
//!
//! Screen readers hear nothing of the bars, which never rest; the clip mark is said to be there.

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, ContentMask, Context, Entity, FillMotion, Pixels, SharedString, TestSupportExt,
    Window, canvas, div, point, px, rgb, size,
};

use jq_core::MeterOf;

use super::{LevelMeters, Reading, Side, share_of, shared_meters};
use crate::i18n::t;
use crate::theme::{color, radius, space};
use crate::widgets::{Tip, TipExt, button};

/// The width of a bar and the gap between the two.
const BAR: f32 = 6.0;
const GAP: f32 = 2.0;
/// The width of a meter.
pub const WIDTH: f32 = 2.0 * BAR + GAP;
/// The height of the clip mark.
const CLIP: f32 = 8.0;
/// The height of the line of the loudest.
const LINE: f32 = 2.0;
/// The colours of the scale, each from its level (dBFS) up to the next.
const ZONES: [(f32, u32); 3] = [(super::FLOOR_DB, color::GO), (-12.0, color::FADE), (0.0, color::STOP)];

pub struct MeterView {
    of: MeterOf,
    /// The bus's name or the channel's number, for the clip mark.
    name: SharedString,
    /// Lying, filled from the left, with this many bars above each other and the clip mark at their right.
    across: Option<usize>,
    meters: Entity<LevelMeters>,
    shown: Reading,
}

impl MeterView {
    pub fn new(of: MeterOf, name: SharedString, cx: &mut Context<Self>) -> Self {
        let meters = shared_meters(cx);
        cx.observe(&meters, |this, meters, cx| {
            let reading = meters.read(cx).reading(&this.of);
            if this.shown != reading {
                this.shown = reading;
                cx.notify();
            }
        })
        .detach();
        let shown = meters.read(cx).reading(&of);
        Self { of, name, across: None, meters, shown }
    }

    /// Its name as of now; set when the panel is drawn.
    pub fn set_name(&mut self, name: &SharedString) {
        if self.name != *name {
            self.name = name.clone();
        }
    }

    /// Lays it down, as wide as there is room, and shows what `of` is now: `bars` of its sides.
    pub fn lay(&mut self, of: MeterOf, name: &SharedString, bars: usize, cx: &mut Context<Self>) {
        self.set_name(name);
        if (&self.of, self.across) != (&of, Some(bars)) {
            (self.of, self.across) = (of, Some(bars));
            self.shown = self.meters.read(cx).reading(&self.of);
            cx.notify();
        }
    }

    /// The bars lying above each other.
    fn lying(&self, bars: usize, cx: &mut Context<Self>) -> AnyElement {
        let sides = self.shown.sides;
        let height = bars as f32 * (BAR + GAP) - GAP;
        let drawn = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let now = cx.background_executor().now();
                for (i, side) in sides.iter().take(bars).enumerate() {
                    let top = bounds.origin.y + px(i as f32 * (BAR + GAP));
                    let bar = Bounds {
                        origin: point(bounds.origin.x, top),
                        size: size(bounds.size.width, px(BAR)),
                    };
                    paint_side(bar, side, true, window, now);
                }
            },
        )
        .size_full();
        div()
            .id("meter")
            .flex()
            .w_full()
            .h(px(height))
            .gap(space(0.75))
            .child(div().flex_1().min_w_0().child(drawn))
            .child(self.clip_mark(CLIP, height, cx))
            .test_support()
            .into_any_element()
    }

    fn clip_mark(&self, width: f32, height: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let mark = div().w(px(width)).h(px(height)).rounded(radius::XS);
        if !self.shown.clipped {
            return mark.bg(rgb(color::LINE)).into_any_element();
        }
        button("clip", color::STOP_FG, None)
            .w(px(width))
            .h(px(height))
            .rounded(radius::XS)
            .accessibility_label(match self.of {
                MeterOf::Bus(_) => t!("mixer.clip_name", bus = &self.name),
                MeterOf::Input(_) => t!("inputs.clip_name", input = &self.name),
                MeterOf::Channel(_) | MeterOf::Key(_) | MeterOf::CueEffect(..) | MeterOf::BusEffect(..) => {
                    t!("routing.clip_name", channel = &self.name)
                }
            })
            .with_tip(Tip::new(t!("mixer.clip")))
            .on_click(cx.listener(|this, _, _, cx| {
                let of = this.of.clone();
                this.meters.update(cx, |meters, cx| meters.reset_clip(&of, cx));
            }))
            .child(mark.bg(rgb(color::STOP_SOFT)))
            .into_any_element()
    }
}

/// The part of a bar from `from` to `to`, shares of the way it fills: up, or with `across` to the right.
fn part(bar: Bounds<Pixels>, from: f32, to: f32, across: bool) -> Bounds<Pixels> {
    let Bounds { origin, size: all } = bar;
    if across {
        Bounds {
            origin: point(origin.x + all.width * from, origin.y),
            size: size(all.width * (to - from), all.height),
        }
    } else {
        Bounds {
            origin: point(origin.x, bar.bottom() - all.height * to),
            size: size(all.width, all.height * (to - from)),
        }
    }
}

/// The scale's colours with where each begins and ends, shares of the height.
fn zones() -> impl Iterator<Item = (f32, f32, u32)> {
    ZONES.iter().enumerate().map(|(i, &(from, colour))| {
        let to = ZONES.get(i + 1).map_or(1.0, |&(to, _)| share_of(to));
        (share_of(from), to, colour)
    })
}

/// Paints a bar in the scale's colours, filled from the bottom or, with `across`, from the left.
pub(super) fn paint_side(
    bar: Bounds<Pixels>,
    side: &Side,
    across: bool,
    window: &mut Window,
    now: std::time::Instant,
) {
    let motion = FillMotion { upward: !across, ..side.motion(now) };
    let line = side.line();
    for (from, to, colour) in zones() {
        window.with_content_mask(Some(ContentMask { bounds: part(bar, from, to, across) }), |window| {
            window.paint_quad(gpui_kit::fill(bar, crate::theme::alpha(colour, 0.14)));
            if motion.fraction > from {
                window.paint_moving_fill(bar, px(0.0), rgb(colour), motion);
            }
        });
        if let Some(line) = line.filter(|line| *line > from && *line <= to) {
            let mut at = part(bar, line, line, across);
            if across {
                at.size.width = px(LINE);
            } else {
                at.size.height = px(LINE);
            }
            window.paint_quad(gpui_kit::fill(at, rgb(colour)));
        }
    }
}

/// Paints left and right standing beside each other, [`WIDTH`] wide, from `bounds`' left on.
pub fn paint_pair(bounds: Bounds<Pixels>, sides: &[Side; 2], window: &mut Window, now: std::time::Instant) {
    for (i, side) in sides.iter().enumerate() {
        let origin = point(bounds.origin.x + px(i as f32 * (BAR + GAP)), bounds.origin.y);
        let bar = Bounds { origin, size: size(px(BAR), bounds.size.height) };
        paint_side(bar, side, false, window, now);
    }
}

impl Render for MeterView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(bars) = self.across {
            return self.lying(bars, cx);
        }
        // One wide bar for a channel.
        let (shown, width) = match self.of {
            MeterOf::Bus(_) | MeterOf::Input(_) => (2, BAR),
            MeterOf::Channel(_) | MeterOf::Key(_) | MeterOf::CueEffect(..) | MeterOf::BusEffect(..) => {
                (1, WIDTH)
            }
        };
        let sides = self.shown.sides;
        let bars = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let now = cx.background_executor().now();
                for (i, side) in sides.iter().take(shown).enumerate() {
                    let left = bounds.origin.x + px(i as f32 * (BAR + GAP));
                    let bar = Bounds {
                        origin: point(left, bounds.origin.y),
                        size: size(px(width), bounds.size.height),
                    };
                    paint_side(bar, side, false, window, now);
                }
            },
        )
        .size_full();
        div()
            .id("meter")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(WIDTH))
            .h_full()
            .gap(space(0.75))
            .child(self.clip_mark(WIDTH, CLIP, cx))
            .child(div().flex_1().min_h_0().child(bars))
            .test_support()
            .into_any_element()
    }
}
