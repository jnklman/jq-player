//! The effect cue: the effects of its targets, what it fades of them, and what no target has.

use jq_show::{
    ControlKind, Effect, EffectCue, EffectFade, EffectKind, EffectRef, EffectType, EffectValue, Targets,
    ValueFade,
};

use super::effects::{applied, effect, press, with_effects};
use super::*;

const REVERB: EffectRef = EffectRef { kind: EffectType::Reverb, number: 1 };

/// An effect cue on `targets` that does `fades`.
fn effect_cue(targets: Targets, fades: Vec<EffectFade>) -> Cue {
    let CueKind::Effect(control) = CueKind::control(ControlKind::Effect, targets) else { panic!() };
    Cue { number: "9".into(), ..Cue::new(CueKind::Effect(EffectCue { fades, ..control })) }
}

/// The inspector on an effect cue that acts on a cue with these effects.
fn on_target(effects: &[Effect], fades: Vec<EffectFade>, cx: &mut TestAppContext) -> Rig {
    let target = with_effects("1", effects);
    let own = effect_cue(Targets::Cues(vec![target.id]), fades);
    let id = own.id;
    let rig = rig(vec![target, own], &["main"], cx);
    select(&rig.store, &[id], cx);
    in_window(&rig, cx, |window, cx| window.render_frame(cx));
    rig
}

/// What the cue changes after the last edit.
fn fades(rig: &Rig, cx: &mut TestAppContext) -> Vec<EffectFade> {
    let cues = applied(rig, cx);
    assert_eq!(cues.len(), 1, "one edit");
    match &cues[0][0].kind {
        CueKind::Effect(control) => control.fades.clone(),
        other => panic!("{other:?}"),
    }
}

#[gpui_kit::test]
fn a_value_is_faded_from_where_the_target_has_it(cx: &mut TestAppContext) {
    let rig = on_target(&[effect(EffectType::Reverb)], Vec::new(), cx);
    let wet = t!("effect_fades.fade", value = t!("effects.value.wet"));
    press(&rig, &wet, cx);
    let saved = effect(EffectType::Reverb).kind.value(EffectValue::Wet).unwrap();
    let to = |to| vec![ValueFade { value: EffectValue::Wet, to }];
    assert_eq!(fades(&rig, cx), [EffectFade { effect: REVERB, on: None, values: to(saved) }]);
    // It can be typed, and the effect be switched as well.
    in_window(&rig, cx, |window, _| {
        use gpui_kit::test::TestQueryExt;
        assert!(!window.find_all_by_label(&t!("effects.value.wet")).is_empty());
    });
    press(&rig, &t!("effects.is_off"), cx);
    assert_eq!(fades(&rig, cx), [EffectFade { effect: REVERB, on: Some(false), values: to(saved) }]);
    press(&rig, &wet, cx);
    press(&rig, &t!("effect.unchanged"), cx);
    let last = applied(&rig, cx).pop().unwrap();
    assert!(matches!(&last[0].kind, CueKind::Effect(control) if control.fades.is_empty()));
}

/// What no target has stays listed with its problem, until it is removed.
#[gpui_kit::test]
fn what_no_target_has_can_only_be_removed(cx: &mut TestAppContext) {
    let gone = EffectFade { on: Some(true), ..EffectFade::new(REVERB) };
    let eq = EffectRef::first(EffectType::Eq);
    let band = EffectFade {
        values: vec![ValueFade { value: EffectValue::BandFreq { band: 7 }, to: 300.0 }],
        ..EffectFade::new(eq)
    };
    let mut own = effect(EffectType::Eq);
    if let EffectKind::Eq(eq) = &mut own.kind {
        eq.bands.truncate(1);
    }
    let rig = on_target(&[own], vec![gone.clone(), band], cx);
    press(&rig, &t!("effects.band_remove", number = 7), cx);
    assert_eq!(fades(&rig, cx), [gone]);
    press(&rig, &t!("effects.remove", effect = t!("fx.reverb")), cx);
    assert!(fades(&rig, cx).is_empty());
}

#[gpui_kit::test]
fn without_effects_to_change_the_cue_says_so(cx: &mut TestAppContext) {
    use gpui_kit::test::TestQueryExt;
    let says = |rig: &Rig, told: String, cx: &mut TestAppContext| {
        in_window(rig, cx, |window, _| assert!(!window.find_all_by_label(&told).is_empty(), "{told}"));
    };
    let rig = on_target(&[], Vec::new(), cx);
    says(&rig, t!("effect_fades.no_effects"), cx);
    let own = effect_cue(Targets::Cues(Vec::new()), Vec::new());
    let rig = super::rig(vec![own], &["main"], cx);
    says(&rig, t!("effect_fades.no_targets"), cx);
}

/// Show mode shows it all and changes nothing.
#[gpui_kit::test]
fn show_mode_locks_the_fades(cx: &mut TestAppContext) {
    let rig = on_target(&[effect(EffectType::Reverb)], Vec::new(), cx);
    rig.store.update(cx, |store, cx| {
        let mut view = store.show.as_ref().unwrap().view.clone();
        view.settings.show_mode = true;
        store.show = Some(ShowModel::new(view));
        cx.notify();
    });
    press(&rig, &t!("effect_fades.fade", value = t!("effects.value.wet")), cx);
    press(&rig, &t!("effects.is_off"), cx);
    assert!(rig.sent(cx).is_empty());
}

#[gpui_kit::test]
fn the_fades_follow_the_language(cx: &mut TestAppContext) {
    let target = with_effects("1", &[effect(EffectType::Eq), effect(EffectType::Reverb)]);
    let on = |effect| EffectFade { on: Some(true), ..EffectFade::new(effect) };
    let missing = on(EffectRef::first(EffectType::Delay));
    let own = effect_cue(Targets::Cues(vec![target.id]), vec![on(REVERB), missing]);
    let id = own.id;
    let show = Show { cues: vec![target, own], ..Show::default() };
    let (store, _rx) = crate::testing::store_of(View { show, ..View::default() }, cx);
    store.update(cx, |store, cx| store.select(Some(id), cx));
    let texts = crate::i18n::testing::follows_the_language(cx, move |window, cx| {
        Inspector::new(store.clone(), window, cx)
    });
    assert!(texts.iter().any(|text| text.contains("Nachhallzeit")), "{texts:?}");
}
