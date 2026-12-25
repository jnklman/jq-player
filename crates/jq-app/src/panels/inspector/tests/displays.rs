//! The displays of the effects: whose signal is looked at, and what is set in them.

use std::sync::Arc;

use jq_backend::displays::{EffectDisplay, POINTS, Shown, Spectrum};
use jq_core::MeterOf;
use jq_show::EffectType;

use super::effects::{effect, effects_of, fold, with_effects};
use super::*;
use crate::layout::SpectrumChoice;
use crate::meters::shared_displays;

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
