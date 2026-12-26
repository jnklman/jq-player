//! What a compressor, limiter or gate takes away, up to [`MOST_DB`]: a bar that falls from the top as on a desk, with
//! the most of the last second as a line and the number, which goes on beyond that, below ([`ReductionMeter::new`]), or
//! a slim one from the left for the foot of a row ([`ReductionMeter::slim`]). It shows each report as it came; nothing
//! while the effect takes nothing away.
//!
//! A view of its own like [`super::MeterView`], so a report draws nothing else again.

use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Role, TestSupportExt, Window, div, px, relative, rgb};
use jq_core::MeterOf;

use super::{LevelMeters, Reading, shared_meters};
use crate::format::number;
use crate::i18n::t;
use crate::theme::{StyleExt, alpha, color, space};

/// As much as the meter shows, in dB.
const MOST_DB: f32 = 24.0;

/// The share of the meter that `db` taken away fills.
pub fn share_of(db: f32) -> f32 {
    (db / MOST_DB).clamp(0.0, 1.0)
}

pub struct ReductionMeter {
    of: MeterOf,
    meters: Entity<LevelMeters>,
    shown: Reading,
    standing: bool,
}

impl ReductionMeter {
    /// Of an effect of a cue or bus ([`MeterOf::is_reduction`]), as high as there is room.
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
        Self { of, meters, shown, standing: true }
    }

    /// Only the bar, 2 px high and without a track.
    pub fn slim(mut self) -> Self {
        self.standing = false;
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
        self.shown.taken_db
    }
}

impl Render for ReductionMeter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let side = self.shown.sides[0];
        if !self.standing {
            return div()
                .id("reduction-meter")
                .w_full()
                .h(px(2.0))
                .child(div().h_full().w(relative(side.still)).bg(rgb(color::FADE)))
                .test_support();
        }
        // Less than is shown is none.
        let taken = match self.db() {
            ..0.05 => String::new(),
            // A gate down to silence.
            jq_engine::GATE_SILENCE_DB.. => "\u{2212}∞".to_owned(),
            db => number(-f64::from(db), Some(1)),
        };
        let most = side.line().map(|most| {
            let line = div().absolute().left_0().right_0().top(relative(most)).mt(px(-2.0)).h(px(2.0));
            line.bg(rgb(color::FADE))
        });
        let bar = div()
            .relative()
            .flex_1()
            .w(px(10.0))
            .overflow_hidden()
            .bg(alpha(color::FADE, 0.14))
            .child(div().w_full().h(relative(side.still)).bg(rgb(color::FADE)))
            .children(most);
        div()
            .id("reduction-meter")
            .role(Role::Group)
            .aria_label(t!("effects.reduction"))
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .h_full()
            .w(space(9.0))
            .child(bar)
            .child(
                div()
                    .h(px(14.0))
                    .pt(px(2.0))
                    .text_size(px(10.0))
                    .line_height(px(12.0))
                    .mono()
                    .text_color(rgb(color::FADE))
                    .whitespace_nowrap()
                    .child(taken),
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
        for db in [6.0, 3.0, 40.0, 80.0, 0.0] {
            let meter = LevelMeter { of: of.clone(), left: db, right: db, down: false };
            meters.update(cx, |meters, cx| meters.receive(vec![meter], cx));
            cx.run_until_parked();
            let (shown, bar, clipped) = view
                .update(cx, |view, _, _| (view.db(), view.shown.sides[0].still, view.shown.clipped))
                .unwrap();
            assert_eq!(shown, db);
            assert!((bar - (db / MOST_DB).min(1.0)).abs() < 1e-3, "{db}: {bar}");
            assert!(!clipped, "no level");
        }
        cx.executor().advance_clock(super::super::HOLD * 2);
        cx.run_until_parked();
        assert_eq!(view.update(cx, |view, _, _| view.shown).unwrap(), Reading::default());
    }
}
