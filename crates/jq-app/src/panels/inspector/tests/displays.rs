//! The displays of the effects: whose signal is looked at, and what is set in them.

use std::sync::Arc;

use gpui_kit::point;
use gpui_kit::test::TestQueryExt;
use jq_backend::displays::{Dynamics, EffectDisplay, HISTORY, Moment, POINTS, Shown, Spectrum, StereoField};
use jq_core::{EffectState, EffectValueState, MeterOf};
use jq_show::{EffectType, EffectValue};

use super::effects::{applied, chain_of, down, effect, effects_of, fold, let_go, moved, with_effects};
use super::*;
use crate::layout::SpectrumChoice;
use crate::meters::shared_displays;
use crate::model::Active;

fn told(cx: &mut TestAppContext) -> Vec<MeterOf> {
    cx.update(shared_displays).read_with(cx, |displays, _| displays.told().to_vec())
}

fn click(rig: &Rig, id: impl Into<ElementId>, cx: &mut TestAppContext) {
    in_window(rig, cx, |window, cx| window.click(id, cx));
    frame(rig.window, cx);
}

/// The effects folded open on the tab, of one cue.
#[gpui_kit::test]
fn what_is_open_is_looked_at(cx: &mut TestAppContext) {
    let chain = [effect(EffectType::Eq), effect(EffectType::Compressor)];
    let cues = vec![with_effects("1", &chain), with_effects("2", &chain)];
    let ids = [cues[0].id, cues[1].id];
    let rig = effects_of(cues, cx);
    assert!(told(cx).is_empty(), "of several cues none");
    select(&rig.store, &ids[..1], cx);
    frame(rig.window, cx);
    let of = |i: usize| MeterOf::CueEffect(ids[0], chain[i].id);
    assert_eq!(told(cx), [of(0)]);
    click(&rig, fold(chain[1].id), cx);
    assert_eq!(told(cx), [of(0), of(1)]);
    click(&rig, "inspector-tab-main", cx);
    frame(rig.window, cx);
    assert!(told(cx).is_empty(), "another tab");
    click(&rig, "inspector-tab-effects", cx);
    assert_eq!(told(cx), [of(0), of(1)]);
    click(&rig, fold(chain[0].id), cx);
    assert_eq!(told(cx), [of(1)]);
}

/// Each spectrum is switched by itself, for this computer; without any nothing is listened to.
#[gpui_kit::test]
fn the_spectra_are_chosen(cx: &mut TestAppContext) {
    let eq = effect(EffectType::Eq);
    let cue = with_effects("1", std::slice::from_ref(&eq));
    let of = MeterOf::CueEffect(cue.id, eq.id);
    let rig = effects_of(vec![cue], cx);
    let chosen = |cx: &mut TestAppContext| rig.store.read_with(cx, |store, _| store.layout.spectrum);
    assert_eq!(chosen(cx), SpectrumChoice::BOTH);
    let spectrum = Arc::new(Spectrum { before: [-30.0; POINTS], after: [-50.0; POINTS] });
    let shown = EffectDisplay { of: of.clone(), shown: Some(Shown::Spectrum(spectrum)) };
    let displays = cx.update(shared_displays);
    displays.update(cx, |displays, cx| displays.receive(vec![shown], cx));
    frame(rig.window, cx);
    click(&rig, "spectrum-before", cx);
    assert_eq!(chosen(cx), SpectrumChoice { before: false, after: true });
    assert_eq!(told(cx), [of]);
    click(&rig, "spectrum-after", cx);
    assert!(!chosen(cx).any() && told(cx).is_empty());
    click(&rig, "spectrum-before", cx);
    assert_eq!((chosen(cx), told(cx).len()), (SpectrumChoice { before: true, after: false }, 1));
}

/// The threshold is pulled across and a ceiling up and down: heard as it goes, one edit where it ends, locked in the
/// show.
#[gpui_kit::test]
fn a_threshold_and_a_ceiling_are_pulled(cx: &mut TestAppContext) {
    let lines = [
        (EffectType::Compressor, EffectValue::Threshold, point(px(-20.0), px(0.0))),
        (EffectType::Gate, EffectValue::Threshold, point(px(-20.0), px(0.0))),
        (EffectType::Limiter, EffectValue::Ceiling, point(px(0.0), px(20.0))),
    ];
    for (kind, value, by) in lines {
        let dynamics = effect(kind);
        let before = dynamics.kind.value(value).unwrap();
        let rig = effects_of(vec![with_effects("1", std::slice::from_ref(&dynamics))], cx);
        // (A limiter has no signal beside it that would pass its ceiling.)
        let dry = in_window(&rig, cx, |window, _| window.find_all_by_label(&t!("effects.value.dry")).len());
        assert_eq!(dry > 0, kind != EffectType::Limiter);
        let from = in_window(&rig, cx, |window, _| window.find("dynamics-point").bounds().center());
        let pull = |rig: &Rig, cx: &mut TestAppContext| {
            down(rig, from, cx);
            in_window(rig, cx, |window, cx| moved(window, from + by, cx));
            let live = rig.sent(cx);
            in_window(rig, cx, |window, cx| let_go(window, from + by, cx));
            live
        };
        let live = pull(&rig, cx);
        assert!(matches!(live.as_slice(), [Sent::Live(_)]), "{kind:?}: {}", live.len());
        let sent = applied(&rig, cx);
        assert_eq!(sent.len(), 1);
        let after = chain_of(&sent[0][0])[0].kind.value(value).unwrap();
        // 20 of 132 px of 66 dB.
        assert!((before - after - 10.0).abs() < 0.3, "{kind:?}: {before} to {after}");

        rig.store.update(cx, |store, cx| {
            let mut view = store.show.as_ref().unwrap().view.clone();
            view.settings.show_mode = true;
            store.show = Some(ShowModel::new(view));
            cx.notify();
        });
        frame(rig.window, cx);
        assert!(pull(&rig, cx).is_empty() && rig.sent(cx).is_empty(), "locked");
    }
}

/// The lamp of a gate, while something goes through it and it is on.
#[gpui_kit::test]
fn a_gate_says_whether_it_is_open(cx: &mut TestAppContext) {
    let gate = effect(EffectType::Gate);
    let cue = with_effects("1", std::slice::from_ref(&gate));
    let of = MeterOf::CueEffect(cue.id, gate.id);
    let rig = effects_of(vec![cue], cx);
    let told = |input: f32, reduction_db: f32, cx: &mut TestAppContext| {
        let history = vec![Moment { level_db: -50.0, reduction_db }; HISTORY];
        let dynamics = Dynamics { input: [input; 2], output: [0.0; 2], heard: [input; 2], history };
        let shown = Some(Shown::Dynamics(Arc::new(dynamics)));
        cx.update(shared_displays).update(cx, |displays, cx| {
            displays.receive(vec![EffectDisplay { of: of.clone(), shown }], cx);
        });
        in_window(&rig, cx, |window, cx| {
            window.render_frame(cx);
            let there = |label: String| !window.find_all_by_label(&label).is_empty();
            [there(t!("effects.gate.open")), there(t!("effects.gate.closed"))]
        })
    };
    assert_eq!(told(0.0, 0.0, cx), [false, false], "nothing is heard");
    assert_eq!(told(0.003, 30.0, cx), [false, true]);
    assert_eq!(told(0.3, 0.0, cx), [true, false]);
}

/// Of several cues there is the curve alone, if they have the same; what one plays is drawn beside its own.
#[gpui_kit::test]
fn only_one_cue_has_levels_beside_the_curve(cx: &mut TestAppContext) {
    let (one, mut two) = (effect(EffectType::Compressor), effect(EffectType::Compressor));
    let of = one.id;
    let cues = vec![with_effects("1", &[one]), with_effects("2", std::slice::from_ref(&two))];
    let cue = cues[0].id;
    let there = |rig: &Rig, cx: &mut TestAppContext| {
        in_window(rig, cx, |window, cx| {
            window.render_frame(cx);
            ["dynamics-plot", "dynamics-history", "reduction-meter"].map(|id| window.try_find(id).is_some())
        })
    };
    let rig = effects_of(cues.clone(), cx);
    assert_eq!(there(&rig, cx), [true, false, false]);
    select(&rig.store, &[cue], cx);
    assert_eq!(there(&rig, cx), [true; 3]);
    let history = vec![Moment { level_db: -12.0, reduction_db: 6.0 }; HISTORY];
    let dynamics = Dynamics { input: [0.5, 0.4], output: [0.3, 0.2], heard: [0.5, 0.4], history };
    let shown = Some(Shown::Dynamics(Arc::new(dynamics)));
    cx.update(shared_displays).update(cx, |displays, cx| {
        displays.receive(vec![EffectDisplay { of: MeterOf::CueEffect(cue, of), shown }], cx);
    });
    assert_eq!(there(&rig, cx), [true; 3]);

    two.kind.set_value(EffectValue::Ratio, 9.0);
    let rig = effects_of(vec![cues[0].clone(), with_effects("2", &[two])], cx);
    assert_eq!(there(&rig, cx), [false; 3], "unlike ones have no curve in common");
}

/// Echoes and rooms are drawn from the settings, or from what plays; the level is that of one cue.
#[gpui_kit::test]
fn echoes_and_rooms_are_drawn(cx: &mut TestAppContext) {
    for kind in [EffectType::Delay, EffectType::Reverb] {
        let one = effect(kind);
        let cues = vec![with_effects("1", std::slice::from_ref(&one)), with_effects("2", &[effect(kind)])];
        let cue = cues[0].id;
        let rig = effects_of(cues, cx);
        let there = |rig: &Rig, cx: &mut TestAppContext| {
            in_window(rig, cx, |window, cx| {
                window.render_frame(cx);
                ["time-plot", "time-level"].map(|id| window.try_find(id).is_some())
            })
        };
        assert_eq!(there(&rig, cx), [true, false]);
        select(&rig.store, &[cue], cx);
        assert_eq!(there(&rig, cx), [true; 2]);
        // Moved to where nothing of the effect is heard: nothing to draw but the sound itself.
        rig.store.update(cx, |store, cx| {
            let values = vec![EffectValueState { value: EffectValue::Wet, now: 0.0 }];
            let state = EffectState {
                id: one.id,
                off: false,
                share: 1.0,
                differs: true,
                values,
                added: None,
                kind: None,
            };
            store.state.active = vec![Active { cue, effects: vec![state], ..Active::default() }];
            cx.notify();
        });
        assert_eq!(there(&rig, cx), [true; 2]);
    }
}

/// The curve of a drive is drawn from the settings and what plays; the levels are those of one cue.
#[gpui_kit::test]
fn the_curve_of_a_drive_is_drawn(cx: &mut TestAppContext) {
    let (one, mut two) = (effect(EffectType::Lofi), effect(EffectType::Lofi));
    let of = one.id;
    let cues = vec![with_effects("1", &[one]), with_effects("2", std::slice::from_ref(&two))];
    let cue = cues[0].id;
    let there = |rig: &Rig, cx: &mut TestAppContext| {
        in_window(rig, cx, |window, cx| {
            window.render_frame(cx);
            ["drive-plot", "drive-levels"].map(|id| window.try_find(id).is_some())
        })
    };
    let rig = effects_of(cues.clone(), cx);
    assert_eq!(there(&rig, cx), [true, false]);
    select(&rig.store, &[cue], cx);
    assert_eq!(there(&rig, cx), [true; 2]);
    // Heard, and moved by an effect cue.
    let dynamics = Dynamics { input: [0.5, 0.4], output: [0.3, 0.2], heard: [0.5, 0.4], history: Vec::new() };
    let shown = Some(Shown::Dynamics(Arc::new(dynamics)));
    cx.update(shared_displays).update(cx, |displays, cx| {
        displays.receive(vec![EffectDisplay { of: MeterOf::CueEffect(cue, of), shown }], cx);
    });
    rig.store.update(cx, |store, cx| {
        let values = vec![EffectValueState { value: EffectValue::Drive, now: 1.0 }];
        let state =
            EffectState { id: of, off: false, share: 1.0, differs: true, values, added: None, kind: None };
        store.state.active = vec![Active { cue, effects: vec![state], ..Active::default() }];
        cx.notify();
    });
    assert_eq!(there(&rig, cx), [true; 2]);

    two.kind.set_value(EffectValue::Noise, 0.9);
    let rig = effects_of(vec![cues[0].clone(), with_effects("2", &[two])], cx);
    assert_eq!(there(&rig, cx), [false; 2], "unlike ones have no curve in common");
}

/// The sides of a stereo are those of one cue: not of several, nor of the state of an effect cue.
#[gpui_kit::test]
fn the_sides_of_a_stereo_are_drawn(cx: &mut TestAppContext) {
    let (one, two) = (effect(EffectType::Stereo), effect(EffectType::Stereo));
    let of = one.id;
    let cues = vec![with_effects("1", &[one]), with_effects("2", &[two])];
    let cue = cues[0].id;
    let there = |rig: &Rig, cx: &mut TestAppContext| {
        in_window(rig, cx, |window, cx| {
            window.render_frame(cx);
            ["goniometer", "correlation", "stereo-levels"].map(|id| window.try_find(id).is_some())
        })
    };
    let named = |rig: &Rig, told: &str, cx: &mut TestAppContext| {
        let label = format!("{}: {told}", t!("effects.correlation"));
        in_window(rig, cx, |window, _| !window.find_all_by_label(&label).is_empty())
    };
    let rig = effects_of(cues, cx);
    assert_eq!(there(&rig, cx), [false; 3]);
    select(&rig.store, &[cue], cx);
    assert_eq!(there(&rig, cx), [true; 3]);
    assert!(named(&rig, "–", cx), "nothing is heard");
    let field = StereoField {
        input: [0.5, 0.4],
        output: [0.3, 0.2],
        points: vec![[0.0, 1.0], [-0.5, 0.5]],
        correlation: Some(-0.5),
    };
    let shown = Some(Shown::Stereo(Arc::new(field)));
    cx.update(shared_displays).update(cx, |displays, cx| {
        displays.receive(vec![EffectDisplay { of: MeterOf::CueEffect(cue, of), shown }], cx);
    });
    assert_eq!(there(&rig, cx), [true; 3]);
    assert!(named(&rig, &format!("\u{2212}{}", crate::format::number(0.5, Some(2))), cx));
}
