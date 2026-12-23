//! The meter of a key, the sidechain level of a cue with a level-controlled duck: one bar from left to right on the
//! scale of the other meters ([`share_of`]), a mark across it at the threshold, lit while the others are lowered. Under
//! it a line says so, or while the cue does not run that the level shows then.
//!
//! A view of its own like [`super::MeterView`], so a report draws nothing else again, and drawn with its bars.

use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Context, Entity, Role, SharedString, TestSupportExt, Window, canvas, div, fill, point, px, rgb,
    size,
};
use jq_core::MeterOf;
use jq_show::{Cue, CueId};

use super::view::paint_side;
use super::{LevelMeters, Reading, share_of, shared_meters};
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, radius, space, text};

/// The height of the bar.
const BAR: f32 = 10.0;
/// The width of the mark at the threshold, and how far it stands out of the bar.
const MARK: f32 = 2.0;
const OUT: f32 = 2.0;

/// What the line under the bar says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyHint {
    /// The cue does not run: the level shows while it does.
    Idle,
    Listening,
    /// The others are lowered now.
    Down,
}

pub struct KeyMeter {
    cue: Option<CueId>,
    /// The cue with everything inside it: it runs while any of them does.
    tree: Vec<CueId>,
    threshold_db: f64,
    running: bool,
    store: Entity<Store>,
    meters: Entity<LevelMeters>,
    shown: Reading,
}

impl KeyMeter {
    pub fn new(store: &Entity<Store>, cx: &mut Context<Self>) -> Self {
        let meters = shared_meters(cx);
        cx.observe(&meters, |this, _, cx| {
            let reading = this.reading(cx);
            if this.shown != reading {
                this.shown = reading;
                cx.notify();
            }
        })
        .detach();
        // Its cue starting and ending.
        cx.observe(store, |this, _, cx| {
            let running = this.runs(cx);
            if this.running != running {
                this.running = running;
                cx.notify();
            }
        })
        .detach();
        Self {
            cue: None,
            tree: Vec::new(),
            threshold_db: 0.0,
            running: false,
            store: store.clone(),
            meters,
            shown: Reading::default(),
        }
    }

    fn reading(&self, cx: &Context<Self>) -> Reading {
        self.cue.map_or_else(Reading::default, |cue| self.meters.read(cx).reading(&MeterOf::Key(cue)))
    }

    /// Something of the cue plays, or it waits between two items.
    fn runs(&self, cx: &Context<Self>) -> bool {
        let state = &self.store.read(cx).state;
        state.active.iter().any(|active| self.tree.contains(&active.cue))
            || state.gaps.iter().any(|gap| self.tree.contains(&gap.cue))
    }

    /// Whose key it shows, with the threshold of it; set when the panel is drawn.
    pub fn set(&mut self, cue: &Cue, threshold_db: f64, cx: &mut Context<Self>) {
        let tree: Vec<CueId> = std::iter::once(cue.id).chain(cue.descendants()).collect();
        if (self.cue, &self.tree, self.threshold_db) != (Some(cue.id), &tree, threshold_db) {
            (self.cue, self.tree, self.threshold_db) = (Some(cue.id), tree, threshold_db);
            self.running = self.runs(cx);
            self.shown = self.reading(cx);
            cx.notify();
        }
    }

    pub fn hint(&self) -> KeyHint {
        match (self.running, self.shown.down) {
            (false, _) => KeyHint::Idle,
            (true, false) => KeyHint::Listening,
            (true, true) => KeyHint::Down,
        }
    }
}

impl Render for KeyMeter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let hint = self.hint();
        let down = hint == KeyHint::Down;
        // Nothing of an ended run stays.
        let side = if self.running { self.shown.sides[0] } else { Default::default() };
        let mark = share_of(self.threshold_db as f32);
        let bar = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let now = cx.background_executor().now();
                let bar = Bounds {
                    origin: point(bounds.origin.x, bounds.origin.y + px(OUT)),
                    size: size(bounds.size.width, px(BAR)),
                };
                if down {
                    window.paint_quad(fill(bounds, alpha(color::FADE, 0.35)));
                }
                paint_side(bar, &side, true, window, now);
                let at = bounds.origin.x + bounds.size.width * mark - px(MARK / 2.0);
                let line =
                    Bounds { origin: point(at, bounds.origin.y), size: size(px(MARK), bounds.size.height) };
                window.paint_quad(fill(line, rgb(color::FG)));
            },
        )
        .w_full()
        .h(px(BAR + 2.0 * OUT));
        let words: SharedString = match hint {
            KeyHint::Idle => t!("others_group.meter_idle").into(),
            // Keeps the line's height.
            KeyHint::Listening => "\u{a0}".into(),
            KeyHint::Down => t!("others_group.meter_down").into(),
        };
        div()
            .id("key-meter")
            .role(Role::Group)
            .aria_label(t!("others_group.meter"))
            .flex()
            .flex_col()
            .w_full()
            .gap(space(1.0))
            .child(div().rounded(radius::XS).child(bar))
            .child(
                div()
                    .text(text::XS)
                    .text_color(rgb(if down { color::FADE_SOFT } else { color::MUTED_FOREGROUND }))
                    .child(words),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext, TestAppContext};
    use jq_core::LevelMeter;
    use jq_show::{CueKind, SoundCue};

    use super::*;
    use crate::model::Active;
    use jq_backend::channel::Backend;

    #[gpui_kit::test]
    fn it_follows_its_cue_and_reads_its_key(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let cue = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        let (id, other) = (cue.id, CueId::new());
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), None));
        let view = cx.add_window({
            let store = store.clone();
            move |_, cx| KeyMeter::new(&store, cx)
        });
        view.update(cx, |view, _, cx| view.set(&cue, -30.0, cx)).unwrap();
        let meters = cx.update(shared_meters);
        let tell = |of: CueId, down: bool, cx: &mut TestAppContext| {
            let meter = LevelMeter { of: MeterOf::Key(of), left: 0.5, right: 0.5, down };
            meters.update(cx, |meters, cx| meters.receive(vec![meter], cx));
            cx.run_until_parked();
        };
        let runs = |running: Option<CueId>, cx: &mut TestAppContext| {
            store.update(cx, |store, cx| {
                store.state.active =
                    running.map(|cue| Active { cue, ..Active::default() }).into_iter().collect();
                cx.notify();
            });
            cx.run_until_parked();
        };
        let hint = |cx: &mut TestAppContext| view.update(cx, |view, _, _| view.hint()).unwrap();
        assert_eq!(hint(cx), KeyHint::Idle);
        runs(Some(id), cx);
        assert_eq!(hint(cx), KeyHint::Listening);
        tell(other, true, cx);
        assert_eq!(hint(cx), KeyHint::Listening, "another cue's");
        tell(id, true, cx);
        assert_eq!(hint(cx), KeyHint::Down);
        tell(id, false, cx);
        assert_eq!(hint(cx), KeyHint::Listening);
        runs(None, cx);
        assert_eq!(hint(cx), KeyHint::Idle);
    }
}
