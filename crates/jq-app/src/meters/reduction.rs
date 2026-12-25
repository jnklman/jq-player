//! What a compressor or limiter takes away: a bar from the left, up to [`MOST_DB`], and the number beside it. It shows
//! each report as it came, with the most of the last second as a line; nothing while the effect takes nothing away.
//! [`ReductionMeter::slim`] is the bar alone, for the foot of a row.
//!
//! A view of its own like [`super::MeterView`], so a report draws nothing else again.

use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Context, Entity, Role, TestSupportExt, Window, canvas, div, fill, point, px, relative, rgb, size,
};
use jq_core::MeterOf;

use super::{LevelMeters, Reading, shared_meters};
use crate::format::db;
use crate::i18n::t;
use crate::theme::{StyleExt, alpha, color, radius, space, text};

/// As much as the meter shows, in dB.
const MOST_DB: f32 = 24.0;

/// The share of the meter that `db` taken away fills.
pub(super) fn share_of(db: f32) -> f32 {
    (db / MOST_DB).clamp(0.0, 1.0)
}

pub struct ReductionMeter {
    of: MeterOf,
    meters: Entity<LevelMeters>,
    shown: Reading,
    slim: bool,
}

impl ReductionMeter {
    /// Of an effect of a cue or bus ([`MeterOf::is_reduction`]).
    pub fn new(of: MeterOf, cx: &mut Context<Self>) -> Self {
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
        Self { of, meters, shown, slim: false }
    }

    /// Only the bar, 2 px high and without a track.
    pub fn slim(mut self) -> Self {
        self.slim = true;
        self
    }

    /// Shows the meter of `of` from now on; set when the panel is drawn.
    pub fn set(&mut self, of: MeterOf, cx: &mut Context<Self>) {
        if self.of != of {
            self.shown = self.meters.read(cx).reading(&of);
            self.of = of;
            cx.notify();
        }
    }

    /// What is taken away now, in dB.
    pub fn db(&self) -> f32 {
        self.shown.sides[0].still * MOST_DB
    }
}

impl Render for ReductionMeter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let side = self.shown.sides[0];
        let line = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                if let Some(most) = side.line() {
                    let x = (bounds.size.width * most - px(2.0)).max(px(0.0));
                    let at = point(bounds.origin.x + x, bounds.origin.y);
                    let line = Bounds { origin: at, size: size(px(2.0), bounds.size.height) };
                    window.paint_quad(fill(line, rgb(color::FADE)));
                }
            },
        );
        if self.slim {
            return div()
                .id("reduction-meter")
                .w_full()
                .h(px(2.0))
                .child(div().h_full().w(relative(side.still)).bg(rgb(color::FADE)))
                .test_support();
        }
        let bar = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(6.0))
            .rounded(radius::XS)
            .overflow_hidden()
            .bg(alpha(color::FADE, 0.14))
            .child(div().h_full().w(relative(side.still)).bg(rgb(color::FADE)))
            .child(line.absolute().inset_0());
        div()
            .id("reduction-meter")
            .role(Role::Group)
            .aria_label(t!("effects.reduction"))
            .flex()
            .w_full()
            .min_h(space(8.0))
            .items_center()
            .gap(space(2.0))
            .child(bar)
            .child(
                div()
                    .flex_none()
                    .w(space(16.0))
                    .text_right()
                    .text(text::XS)
                    .mono()
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(db(Some(f64::from(-self.db())))),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use jq_core::LevelMeter;
    use jq_show::{CueId, EffectId};

    use super::*;

    /// It stands at each report, up as down, and at rest is not kept.
    #[gpui_kit::test]
    fn it_shows_what_was_told_last(cx: &mut TestAppContext) {
        let (_store, _rx) = crate::testing::empty_store(cx);
        let of = MeterOf::CueEffect(CueId::new(), EffectId::new());
        let view = cx.add_window({
            let of = of.clone();
            move |_, cx| ReductionMeter::new(of, cx)
        });
        let meters = cx.update(shared_meters);
        for db in [6.0, 3.0, 40.0, 0.0] {
            let meter = LevelMeter { of: of.clone(), left: db, right: db, down: false };
            meters.update(cx, |meters, cx| meters.receive(vec![meter], cx));
            cx.run_until_parked();
            let (shown, clipped) = view.update(cx, |view, _, _| (view.db(), view.shown.clipped)).unwrap();
            assert!((shown - db.min(MOST_DB)).abs() < 1e-3, "{db}: {shown}");
            assert!(!clipped, "no level");
        }
        cx.executor().advance_clock(super::super::HOLD * 2);
        cx.run_until_parked();
        assert_eq!(view.update(cx, |view, _, _| view.shown).unwrap(), Reading::default());
    }
}
