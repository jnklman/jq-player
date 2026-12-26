//! What the displays of the effects show while something plays ([`EffectDisplays`]): the spectrum at an equalizer, the
//! levels and their history at a compressor, limiter or gate, the levels at a Lo-Fi, the sides at a stereo, the level a
//! delay or reverb gives out. One for the program, fed past the store as [`super::LevelMeters`] are; each display
//! observes it and is drawn again only when what it shows has changed.
//!
//! Only effects that are looked at are listened to: whoever draws displays says of which effects
//! ([`watch_displays`]), and what is no longer drawn, or in a window nobody sees, is no longer watched.
//!
//! The levels stand and fall as those of the other meters. No clock is needed for it: reports come until all of it
//! has fallen.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, EntityId, Global, Subscription, Window};
use jq_backend::backend::Request;
use jq_backend::displays::{Dynamics, EffectDisplay, Shown, Spectrum, StereoField};
use jq_core::MeterOf;

use super::{Side, share};
use crate::store::Store;

/// What is heard at an effect now; nothing of it at rest.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EffectReading {
    /// Of an equalizer.
    pub spectrum: Option<Arc<Spectrum>>,
    /// Of a compressor, limiter or gate.
    pub dynamics: Option<Arc<Dynamics>>,
    /// Of a stereo.
    pub stereo: Option<Arc<StereoField>>,
    /// Left and right as they go in (of a compressor, limiter, gate, Lo-Fi or stereo) and as they come out.
    pub input: [Side; 2],
    pub output: [Side; 2],
    /// What a compressor, limiter or gate goes by.
    pub heard: [Side; 2],
}

#[derive(Default)]
pub struct EffectDisplays {
    readings: HashMap<MeterOf, EffectReading>,
    /// Which effects each place that draws displays looks at.
    watched: HashMap<EntityId, Vec<MeterOf>>,
    /// All of them, as the show thread was told.
    told: Vec<MeterOf>,
}

struct Shared(Entity<EffectDisplays>);

impl Global for Shared {}

/// The program's displays.
pub fn shared_displays(cx: &mut App) -> Entity<EffectDisplays> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let displays = cx.new(|_| EffectDisplays::default());
    cx.set_global(Shared(displays.clone()));
    displays
}

impl EffectDisplays {
    pub fn reading(&self, of: &MeterOf) -> EffectReading {
        self.readings.get(of).cloned().unwrap_or_default()
    }

    /// Takes what was found out since the last time.
    pub fn receive(&mut self, displays: Vec<EffectDisplay>, cx: &mut Context<Self>) {
        let (now, still) = (cx.background_executor().now(), cx.reduce_motion());
        let mut changed = false;
        for EffectDisplay { of, shown } in displays {
            // (One may still be on its way when nobody looks any more.)
            let Some(shown) = shown.filter(|_| self.told.contains(&of)) else {
                changed |= self.readings.remove(&of).is_some();
                continue;
            };
            let reading = self.readings.entry(of).or_default();
            let mut take = |sides: &mut [Side; 2], peaks: [f32; 2]| {
                for (side, peak) in sides.iter_mut().zip(peaks) {
                    changed |= side.end(now);
                    changed |= side.take(share(peak), still, now);
                }
            };
            match shown {
                Shown::Spectrum(spectrum) => {
                    changed |= reading.spectrum.as_ref() != Some(&spectrum);
                    reading.spectrum = Some(spectrum);
                }
                Shown::Dynamics(dynamics) => {
                    take(&mut reading.input, dynamics.input);
                    take(&mut reading.output, dynamics.output);
                    take(&mut reading.heard, dynamics.heard);
                    changed |= reading.dynamics.as_ref() != Some(&dynamics);
                    reading.dynamics = Some(dynamics);
                }
                Shown::Stereo(field) => {
                    take(&mut reading.input, field.input);
                    take(&mut reading.output, field.output);
                    changed |= reading.stereo.as_ref() != Some(&field);
                    reading.stereo = Some(field);
                }
                Shown::Level(level) => take(&mut reading.output, level),
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// Another show: what was heard is not of it.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        if !self.readings.is_empty() {
            self.readings.clear();
            cx.notify();
        }
    }

    /// What the show thread was told is looked at.
    #[cfg(test)]
    pub fn told(&self) -> &[MeterOf] {
        &self.told
    }

    /// `who` looks at `of` and nothing else.
    fn watch(&mut self, who: EntityId, of: Vec<MeterOf>, store: &Entity<Store>, cx: &mut Context<Self>) {
        if self.watched.get(&who).map(Vec::as_slice).unwrap_or_default() == of.as_slice() {
            return;
        }
        if of.is_empty() {
            self.watched.remove(&who);
        } else {
            self.watched.insert(who, of);
        }
        let mut all: Vec<MeterOf> = Vec::new();
        for of in self.watched.values().flatten() {
            if !all.contains(of) {
                all.push(of.clone());
            }
        }
        let known = self.readings.len();
        self.readings.retain(|of, _| all.contains(of));
        if self.readings.len() < known {
            // What still draws them, in a window just hidden, must not keep them.
            cx.notify();
        }
        self.told.clone_from(&all);
        let _ = store.read(cx).backend().send(Request::WatchEffects(all));
    }
}

/// Lives as long as what draws the displays is drawn.
struct Watching {
    who: EntityId,
    wanted: Vec<MeterOf>,
    visible: bool,
    store: Entity<Store>,
    _subscriptions: [Subscription; 2],
}

impl Watching {
    fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let seen = window.observe_window_visibility(move |visibility, _, cx| {
            let _ = this.update(cx, |this, cx| this.set(None, visibility.is_visible(), cx));
        });
        let gone = cx.on_release(|this, cx| {
            let (who, store) = (this.who, this.store.clone());
            shared_displays(cx).update(cx, |displays, cx| displays.watch(who, Vec::new(), &store, cx));
        });
        Self { who: cx.entity_id(), wanted: Vec::new(), visible: true, store, _subscriptions: [seen, gone] }
    }

    fn set(&mut self, wanted: Option<Vec<MeterOf>>, visible: bool, cx: &mut Context<Self>) {
        self.visible = visible;
        self.wanted = wanted.unwrap_or_else(|| std::mem::take(&mut self.wanted));
        let of = if visible { self.wanted.clone() } else { Vec::new() };
        let (who, store) = (self.who, self.store.clone());
        shared_displays(cx).update(cx, |displays, cx| displays.watch(who, of, &store, cx));
    }
}

/// Called whenever a view that draws displays is drawn: it looks at `of` until it is no longer drawn (noticed with the
/// window's next frame but one, of which there are many while anything plays) or says otherwise; not while its window
/// cannot be seen.
pub fn watch_displays(of: Vec<MeterOf>, store: &Entity<Store>, window: &mut Window, cx: &mut App) {
    let store = store.clone();
    let watching =
        window.use_keyed_state("effect-displays", cx, move |window, cx| Watching::new(store, window, cx));
    let visible = window.is_visible();
    watching.update(cx, |watching, cx| watching.set(Some(of), visible, cx));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::{TestAppContext, WindowVisibility};
    use jq_show::{CueId, EffectId};

    use super::*;

    /// Looks at what it is told to, or draws none of it.
    struct Place {
        of: Option<Vec<MeterOf>>,
        store: Entity<Store>,
    }

    impl Render for Place {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if let Some(of) = &self.of {
                watch_displays(of.clone(), &self.store, window, cx);
            }
            gpui_kit::div()
        }
    }

    fn effect() -> MeterOf {
        MeterOf::CueEffect(CueId::new(), EffectId::new())
    }

    fn level(of: &MeterOf, level: Option<f32>) -> EffectDisplay {
        EffectDisplay { of: of.clone(), shown: level.map(|level| Shown::Level([level, 0.0])) }
    }

    /// Only what is drawn in a window that can be seen is listened to, and only it is kept.
    #[gpui_kit::test]
    fn what_is_drawn_is_listened_to(cx: &mut TestAppContext) {
        let (store, rx) = crate::testing::empty_store(cx);
        let (one, two) = (effect(), effect());
        let first = Some(vec![one.clone()]);
        let window = cx.add_window(|_, _| Place { of: first, store });
        let displays = cx.update(shared_displays);
        let watched = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            let sent = rx.try_iter().filter_map(|request| match request {
                Request::WatchEffects(of) => Some(of),
                _ => None,
            });
            sent.collect::<Vec<_>>()
        };
        assert_eq!(watched(cx), [vec![one.clone()]]);
        let show = |of: Option<Vec<MeterOf>>, cx: &mut TestAppContext| {
            window
                .update(cx, |place, _, cx| {
                    place.of = of;
                    cx.notify();
                })
                .unwrap();
        };
        displays.update(cx, |displays, cx| {
            displays.receive(vec![level(&one, Some(0.5)), level(&two, Some(0.5))], cx);
            assert!(displays.reading(&one) != EffectReading::default());
            assert_eq!(displays.reading(&two), EffectReading::default(), "nobody looks at it");
        });
        show(Some(vec![one.clone(), two.clone()]), cx);
        assert_eq!(watched(cx), [vec![one.clone(), two.clone()]]);
        show(Some(vec![one.clone(), two.clone()]), cx);
        assert!(watched(cx).is_empty(), "the same again");
        // (The window keeps what an element had for one frame more.)
        show(None, cx);
        cx.run_until_parked();
        show(None, cx);
        assert_eq!(watched(cx), [Vec::new()]);
        displays.read_with(cx, |displays, _| assert_eq!(displays.reading(&one), EffectReading::default()));
        show(Some(vec![two.clone()]), cx);
        assert_eq!(watched(cx), [vec![two.clone()]]);
        cx.simulate_window_visibility_change(window.into(), WindowVisibility::Hidden);
        assert_eq!(watched(cx), [Vec::new()], "minimized");
        cx.simulate_window_visibility_change(window.into(), WindowVisibility::Visible);
        assert_eq!(watched(cx), [vec![two]]);
        window.update(cx, |_, window, _| window.remove_window()).unwrap();
        assert_eq!(watched(cx), [Vec::new()], "the window closed");
    }

    /// The bars jump up and fall as those of the busses, and are gone at the end.
    #[gpui_kit::test]
    fn a_level_falls_with_the_reports(cx: &mut TestAppContext) {
        let (store, _rx) = crate::testing::empty_store(cx);
        let of = effect();
        let drawn = Some(vec![of.clone()]);
        let _window = cx.add_window(|_, _| Place { of: drawn, store });
        cx.run_until_parked();
        let displays = cx.update(shared_displays);
        let told = |peak: Option<f32>, cx: &mut TestAppContext| {
            displays.update(cx, |displays, cx| displays.receive(vec![level(&of, peak)], cx));
            let reading = displays.read_with(cx, |displays, _| displays.reading(&of));
            cx.executor().advance_clock(Duration::from_millis(500));
            let now = cx.executor().now() - Duration::from_millis(500);
            reading.output.map(|side| side.at(now))
        };
        let top = told(Some(0.5), cx);
        assert_eq!(top, [share(0.5), 0.0]);
        let fallen = told(Some(0.0), cx)[0];
        assert!(fallen < top[0] && fallen > 0.0, "{fallen}");
        assert_eq!(told(None, cx), [0.0; 2]);
    }
}
