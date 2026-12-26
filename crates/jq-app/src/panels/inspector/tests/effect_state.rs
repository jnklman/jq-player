//! The effect cue: the state it holds, what of it is left alone, and where it comes from.

use jq_show::{ControlKind, Effect, EffectCue, EffectType, EffectValue, Targets};

use super::effects::{applied, effect, press, with_effects};
use super::*;

/// An effect cue on `targets` that holds these effects.
fn effect_cue(targets: Targets, effects: &[Effect]) -> Cue {
    let CueKind::Effect(mut control) = CueKind::control(ControlKind::Effect, targets) else { panic!() };
    control.take_state(&effects.to_vec().into());
    Cue { number: "9".into(), ..Cue::new(CueKind::Effect(control)) }
}

/// The inspector on the effect cue `own` of a show with `targets` before it.
fn on(mut targets: Vec<Cue>, own: Cue, cx: &mut TestAppContext) -> Rig {
    let id = own.id;
    targets.push(own);
    let rig = rig(targets, &["main"], cx);
    select(&rig.store, &[id], cx);
    in_window(&rig, cx, |window, cx| window.render_frame(cx));
    rig
}

/// What the cue holds after the last edit.
fn held(rig: &Rig, cx: &mut TestAppContext) -> EffectCue {
    let last = applied(rig, cx).pop().expect("an edit");
    match &last[0].kind {
        CueKind::Effect(control) => control.clone(),
        other => panic!("{other:?}"),
    }
}

fn says(rig: &Rig, told: &str, cx: &mut TestAppContext) -> bool {
    use gpui_kit::test::TestQueryExt;
    in_window(rig, cx, |window, cx| {
        window.render_frame(cx);
        !window.find_all_by_label(told).is_empty()
    })
}

fn chosen(cue: &Cue) -> Targets {
    Targets::Cues(vec![cue.id])
}

#[gpui_kit::test]
fn an_effect_is_included_or_left_alone_and_has_its_own_switch(cx: &mut TestAppContext) {
    let target = with_effects("1", &[effect(EffectType::Reverb)]);
    let own = effect_cue(chosen(&target), target.kind.effects().unwrap());
    let rig = on(vec![target], own, cx);
    let reverb = t!("fx.reverb");
    let decay = t!("effects.value.decay");
    assert!(says(&rig, &decay, cx), "the first one is open");
    press(&rig, &t!("effects.on", effect = &reverb), cx);
    let state = held(&rig, cx);
    assert!(state.chain[0].off && !state.changes_nothing(), "it is switched off there");

    press(&rig, &t!("effect_state.include", effect = &reverb), cx);
    let state = held(&rig, cx);
    assert!(state.changes_nothing() && state.chain[0].off, "its settings stay");
    assert!(!says(&rig, &decay, cx), "folded");
    // Its own switch waits until it is included again.
    press(&rig, &t!("effects.on", effect = &reverb), cx);
    assert!(rig.sent(cx).is_empty());
    press(&rig, &t!("effect_state.include", effect = &reverb), cx);
    assert!(!held(&rig, cx).changes_nothing());
    assert!(says(&rig, &decay, cx));
}

/// What a cue holds is taken over again from its target, or from the one chosen of several.
#[gpui_kit::test]
fn the_state_is_copied_from_a_target(cx: &mut TestAppContext) {
    let mut far = effect(EffectType::Reverb);
    far.kind.set_value(EffectValue::Wet, 0.9);
    let target = with_effects("1", &[far.clone(), effect(EffectType::Eq)]);
    let own = effect_cue(chosen(&target), &[effect(EffectType::Reverb)]);
    let rig = on(vec![target], own, cx);
    press(&rig, &t!("effect_state.include", effect = t!("fx.reverb")), cx);
    let before = held(&rig, cx);
    press(&rig, &t!("effect_state.take"), cx);
    let state = held(&rig, cx);
    assert_eq!(state.chain.len(), 2);
    assert_eq!(state.chain[0].kind, far.kind);
    assert_eq!(state.left_alone, before.left_alone, "what was left alone stays so");

    let (one, other) = (with_effects("1", &[effect(EffectType::Eq)]), with_effects("2", &[far.clone()]));
    let own = effect_cue(Targets::Cues(vec![one.id, other.id]), &[]);
    let rig = on(vec![one, other], own, cx);
    press(&rig, &t!("effect_state.take"), cx);
    assert!(rig.sent(cx).is_empty(), "it asks from which");
    press(&rig, &t!("effects.unify_cue", cue = "2"), cx);
    assert_eq!(held(&rig, cx).chain[0].kind, far.kind);
}

/// An empty effect cue gets the state of what is chosen as its target; one that holds something keeps it.
#[gpui_kit::test]
fn choosing_a_target_fills_an_empty_cue_only(cx: &mut TestAppContext) {
    let choose = |held: &[Effect], cx: &mut TestAppContext| {
        let plain = with_effects("1", &[]);
        let target = with_effects("2", &[effect(EffectType::Delay)]);
        let rig = on(vec![plain, target], effect_cue(Targets::Cues(Vec::new()), held), cx);
        assert_eq!(says(&rig, &t!("effect_state.no_targets"), cx), held.is_empty());
        press(&rig, "1 Rain", cx);
        assert_eq!(says(&rig, &t!("effect_state.no_effects"), cx), held.is_empty());
        press(&rig, "2 Rain", cx);
        let state = self::held(&rig, cx);
        assert_eq!(state.targets, {
            let show =
                rig.store.read_with(cx, |store, _| store.show.as_ref().unwrap().view.show.cues.clone());
            Targets::Cues(vec![show[0].id, show[1].id])
        });
        state.chain.iter().map(|effect| effect.kind.of()).collect::<Vec<_>>()
    };
    assert_eq!(choose(&[], cx), [EffectType::Delay]);
    assert_eq!(choose(&[effect(EffectType::Eq)], cx), [EffectType::Eq]);
}

/// Show mode shows it all and changes nothing.
#[gpui_kit::test]
fn show_mode_locks_the_state(cx: &mut TestAppContext) {
    let target = with_effects("1", &[effect(EffectType::Reverb)]);
    let own = effect_cue(chosen(&target), target.kind.effects().unwrap());
    let rig = on(vec![target], own, cx);
    rig.store.update(cx, |store, cx| {
        let mut view = store.show.as_ref().unwrap().view.clone();
        view.settings.show_mode = true;
        store.show = Some(ShowModel::new(view));
        cx.notify();
    });
    press(&rig, &t!("effect_state.include", effect = t!("fx.reverb")), cx);
    press(&rig, &t!("effects.on", effect = t!("fx.reverb")), cx);
    press(&rig, &t!("effect_state.take"), cx);
    assert!(rig.sent(cx).is_empty());
}

#[gpui_kit::test]
fn the_state_follows_the_language(cx: &mut TestAppContext) {
    let target = with_effects("1", &[effect(EffectType::Eq), effect(EffectType::Reverb)]);
    let mut own = effect_cue(chosen(&target), target.kind.effects().unwrap());
    if let CueKind::Effect(state) = &mut own.kind {
        state.set_included(state.chain[1].id, false);
    }
    let id = own.id;
    let show = Show { cues: vec![target, own], ..Show::default() };
    let (store, _rx) = crate::testing::store_of(View { show, ..View::default() }, cx);
    store.update(cx, |store, cx| store.select(Some(id), cx));
    let texts = crate::i18n::testing::follows_the_language(cx, move |window, cx| {
        Inspector::new(store.clone(), window, cx)
    });
    assert!(texts.iter().any(|text| text.contains("einbeziehen")), "{texts:?}");
}
