//! The effects of cues and busses: the chain, its fields, and what is sent for them.

use gpui_kit::test::TestQueryExt;
use gpui_kit::{
    InputEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, point,
};
use jq_core::{EffectState, EffectValueState};
use jq_show::{BandShape, Effect, EffectId, EffectKind, EffectType, EffectValue, LiveCue, Slope};

use super::*;
use crate::effects::chain::boosts;
use crate::model::Active;

pub(super) fn effect(kind: EffectType) -> Effect {
    Effect::new(EffectKind::new(kind, false))
}

pub(super) fn with_effects(number: &str, effects: &[Effect]) -> Cue {
    let mut cue = sound(number, "Rain", "main");
    *cue.kind.effects_mut().unwrap() = effects.to_vec().into();
    cue
}

pub(super) fn chain_of(cue: &Cue) -> Vec<Effect> {
    cue.kind.effects().unwrap().to_vec()
}

fn kinds(chain: &[Effect]) -> Vec<EffectType> {
    chain.iter().map(|effect| effect.kind.of()).collect()
}

/// The show takes what was sent, as the backend's answer; the cues of each edit.
pub(super) fn applied(rig: &Rig, cx: &mut TestAppContext) -> Vec<Vec<Cue>> {
    let mut found = Vec::new();
    for sent in rig.sent(cx) {
        let Sent::Edit(op) = sent else { continue };
        let cues = match *op {
            EditOp::UpdateCue { cue } => vec![*cue],
            EditOp::UpdateCues { cues } => cues,
            other => panic!("another edit: {other:?}"),
        };
        rig.store.update(cx, |store, cx| {
            let mut view = store.show.as_ref().unwrap().view.clone();
            for cue in &cues {
                *view.show.cue_mut(cue.id).unwrap() = cue.clone();
            }
            store.show = Some(ShowModel::new(view));
            cx.notify();
        });
        found.push(cues);
    }
    cx.run_until_parked();
    frame(rig.window, cx);
    found
}

/// The inspector on the effects tab of `cues`.
pub(super) fn effects_of(cues: Vec<Cue>, cx: &mut TestAppContext) -> Rig {
    let rig = rig(cues, &["main"], cx);
    in_window(&rig, cx, |window, cx| {
        window.click("inspector-tab-effects", cx);
        window.render_frame(cx);
    });
    rig
}

pub(super) fn block(id: EffectId) -> ElementId {
    ElementId::Name(format!("effect-{}", id.0).into())
}

pub(super) fn fold(id: EffectId) -> ElementId {
    ElementId::Name(format!("effect-{}-fold", id.0).into())
}

/// Hands `event` to the window. Not by [`gpui_kit::VisualTestContext`], which lets the tasks run at once: the one that
/// waits for the answer to an edit would wait for ever (see [`Rig::settle`]).
fn hand(rig: &Rig, event: impl InputEvent, cx: &mut TestAppContext) {
    in_window(rig, cx, |window, cx| {
        window.dispatch_event(event.to_platform_input(), cx);
        window.render_frame(cx);
    });
}

pub(super) fn down(rig: &Rig, at: Point<Pixels>, cx: &mut TestAppContext) {
    hand(rig, MouseMoveEvent { position: at, ..Default::default() }, cx);
    hand(rig, MouseDownEvent { position: at, click_count: 1, ..Default::default() }, cx);
}

/// The pointer at `to`, with its button down.
pub(super) fn moved(window: &mut Window, to: Point<Pixels>, cx: &mut App) {
    let pressed_button = Some(MouseButton::Left);
    let event = MouseMoveEvent { position: to, pressed_button, ..Default::default() };
    window.dispatch_event(event.to_platform_input(), cx);
    window.render_frame(cx);
}

fn pull(rig: &Rig, to: Point<Pixels>, cx: &mut TestAppContext) {
    in_window(rig, cx, |window, cx| moved(window, to, cx));
}

/// The button let go at `at`.
pub(super) fn let_go(window: &mut Window, at: Point<Pixels>, cx: &mut App) {
    let event = MouseUpEvent { position: at, click_count: 1, ..Default::default() };
    window.dispatch_event(event.to_platform_input(), cx);
    window.render_frame(cx);
}

fn up(rig: &Rig, at: Point<Pixels>, cx: &mut TestAppContext) {
    in_window(rig, cx, |window, cx| let_go(window, at, cx));
}

/// Presses the button named `label`.
pub(super) fn press(rig: &Rig, label: &str, cx: &mut TestAppContext) {
    let at = in_window(rig, cx, |window, cx| {
        window.render_frame(cx);
        let found = window.find_all_by_label(label);
        found.first().unwrap_or_else(|| panic!("no {label}")).bounds().center()
    });
    down(rig, at, cx);
    up(rig, at, cx);
}

fn has(rig: &Rig, label: &str, cx: &mut TestAppContext) -> bool {
    in_window(rig, cx, |window, _| !window.find_all_by_label(label).is_empty())
}

#[gpui_kit::test]
fn an_effect_is_added_switched_and_removed(cx: &mut TestAppContext) {
    let rig = effects_of(vec![with_effects("1", &[])], cx);
    assert!(has(&rig, &t!("effects.none"), cx));
    press(&rig, &t!("effects.add"), cx);
    press(&rig, &t!("fx.delay"), cx);
    let sent = applied(&rig, cx);
    assert_eq!(sent.len(), 1);
    let chain = chain_of(&sent[0][0]);
    assert_eq!(kinds(&chain), [EffectType::Delay]);
    // It opens, with its values.
    assert!(has(&rig, &t!("effects.value.feedback"), cx) && has(&rig, &t!("effects.ping_pong"), cx));

    press(&rig, &t!("effects.on", effect = t!("fx.delay")), cx);
    assert!(chain_of(&applied(&rig, cx)[0][0])[0].off);
    press(&rig, &t!("effects.remove", effect = t!("fx.delay")), cx);
    assert!(chain_of(&applied(&rig, cx)[0][0]).is_empty());

    // A ready-made chain comes as its effects.
    press(&rig, &t!("effects.add"), cx);
    press(&rig, &t!("effects.preset.telephone"), cx);
    let chain = chain_of(&applied(&rig, cx)[0][0]);
    assert_eq!(kinds(&chain), [EffectType::Eq, EffectType::Compressor]);
    assert!(boosts(&chain) && has(&rig, &t!("effects.note_level"), cx));
}

#[gpui_kit::test]
fn a_full_chain_says_why_none_is_added(cx: &mut TestAppContext) {
    let full: Vec<_> = (0..jq_show::MAX_EFFECTS).map(|_| effect(EffectType::Limiter)).collect();
    let rig = effects_of(vec![with_effects("1", &full)], cx);
    in_window(&rig, cx, |window, cx| {
        assert!(window.try_find("effects-full").is_some());
        window.click("effect-add", cx);
        window.render_frame(cx);
        assert!(window.try_find(("menu-item", 0usize)).is_none(), "no menu");
    });
}

/// Alt+Up and Alt+Down take the effect along whose block has the focus; the handle drags it.
#[gpui_kit::test]
fn an_effect_moves_by_keys_and_by_its_handle(cx: &mut TestAppContext) {
    use EffectType::*;
    let chain = [effect(Eq), effect(Reverb), effect(Limiter)];
    let ids = chain.each_ref().map(|effect| effect.id);
    let rig = effects_of(vec![with_effects("1", &chain)], cx);
    in_window(&rig, cx, |window, cx| {
        // Closed, and with the focus.
        window.click(fold(ids[0]), cx);
        window.render_frame(cx);
        assert_eq!(window.find(fold(ids[0])).focused(), Some(true));
        window.press("alt-down", cx);
    });
    assert_eq!(kinds(&chain_of(&applied(&rig, cx)[0][0])), [Reverb, Eq, Limiter]);
    in_window(&rig, cx, |window, cx| {
        assert_eq!(window.find(fold(ids[0])).focused(), Some(true), "it keeps the focus");
        window.press("alt-up", cx);
    });
    assert_eq!(kinds(&chain_of(&applied(&rig, cx)[0][0])), [Eq, Reverb, Limiter]);

    let (from, to) = in_window(&rig, cx, |window, _| {
        let handle = window.within(block(ids[0])).find("effect-handle").bounds().center();
        (handle, window.find(block(ids[2])).bounds().bottom())
    });
    let to = point(from.x, to);
    down(&rig, from, cx);
    pull(&rig, to, cx);
    assert!(in_window(&rig, cx, |window, _| window.try_find("effect-drop-line").is_some()));
    up(&rig, to, cx);
    assert_eq!(kinds(&chain_of(&applied(&rig, cx)[0][0])), [Reverb, Limiter, Eq]);
}

/// Pulling a point is heard as it goes and is one edit where it ends.
#[gpui_kit::test]
fn a_band_is_pulled_on_the_curve(cx: &mut TestAppContext) {
    let eq = effect(EffectType::Eq);
    let rig = effects_of(vec![with_effects("1", std::slice::from_ref(&eq))], cx);
    let from = in_window(&rig, cx, |window, _| window.find(("eq-point", 1usize)).bounds().center());
    let to = from + point(px(20.0), px(-30.0));
    down(&rig, from, cx);
    pull(&rig, to, cx);
    let sent = rig.sent(cx);
    assert!(matches!(sent.as_slice(), [Sent::Live(_)]), "{}", sent.len());
    up(&rig, to, cx);
    let sent = applied(&rig, cx);
    assert_eq!(sent.len(), 1);
    let bands = |chain: &[Effect]| match &chain[0].kind {
        EffectKind::Eq(eq) => eq.bands.clone(),
        other => panic!("{other:?}"),
    };
    let pulled = bands(&chain_of(&sent[0][0]));
    assert!(pulled[1].freq > 500.0 && pulled[1].gain_db > 5.0, "{:?}", pulled[1]);
    assert_eq!(pulled[0], bands(std::slice::from_ref(&eq))[0], "the others stay");

    // The wheel over it narrows it, the keys move it on, Delete takes it out.
    let delta = ScrollDelta::Pixels(point(px(0.0), px(60.0)));
    in_window(&rig, cx, |window, cx| window.scroll(("eq-point", 1usize), delta, cx));
    let turned = bands(&chain_of(&applied(&rig, cx)[0][0]));
    assert!(turned[1].q > 1.3, "{:?}", turned[1]);
    in_window(&rig, cx, |window, cx| window.press("up", cx));
    let raised = bands(&chain_of(&applied(&rig, cx)[0][0]));
    assert!((raised[1].gain_db - turned[1].gain_db - 0.5).abs() < 1e-9);
    in_window(&rig, cx, |window, cx| window.press("delete", cx));
    assert_eq!(bands(&chain_of(&applied(&rig, cx)[0][0])).len(), 3);
}

/// A key changes only what it is for: a frequency typed to the last digit stays when the gain is raised.
#[gpui_kit::test]
fn the_keys_leave_what_they_do_not_move(cx: &mut TestAppContext) {
    let mut eq = effect(EffectType::Eq);
    eq.kind.set_value(EffectValue::BandFreq { band: 2 }, 1234.0);
    let rig = effects_of(vec![with_effects("1", &[eq])], cx);
    let value = |cue: &Cue, value| chain_of(cue)[0].kind.value(value).unwrap();
    in_window(&rig, cx, |window, cx| {
        window.click(("eq-point", 1usize), cx);
        window.press("up", cx);
    });
    let raised = &applied(&rig, cx)[0][0];
    assert_eq!(value(raised, EffectValue::BandFreq { band: 2 }), 1234.0);
    in_window(&rig, cx, |window, cx| window.press("right", cx));
    let moved = &applied(&rig, cx)[0][0];
    assert_eq!(value(moved, EffectValue::BandFreq { band: 2 }), 1310.0);
    let gain = EffectValue::BandGain { band: 2 };
    assert_eq!(value(moved, gain), value(raised, gain));
}

#[gpui_kit::test]
fn bands_are_added_and_a_cut_has_no_gain(cx: &mut TestAppContext) {
    let rig = effects_of(vec![with_effects("1", &[effect(EffectType::Eq)])], cx);
    assert!(has(&rig, &t!("effects.value.gain"), cx));
    in_window(&rig, cx, |window, cx| window.click("eq-band-add", cx));
    let chain = chain_of(&applied(&rig, cx)[0][0]);
    let EffectKind::Eq(eq) = &chain[0].kind else { panic!() };
    assert_eq!(eq.bands.len(), 5);
    // The new one is selected; its type changes.
    in_window(&rig, cx, |window, cx| {
        assert_eq!(window.find(("eq-band", 4usize)).checked(), Some(true));
        window.click(ElementId::Name(format!("eq-shape-{}", chain[0].id.0).into()), cx);
        window.render_frame(cx);
        window.click(("menu-item", 0usize), cx);
    });
    let chain = chain_of(&applied(&rig, cx)[0][0]);
    let EffectKind::Eq(eq) = &chain[0].kind else { panic!() };
    assert_eq!((eq.bands[4].shape, eq.bands[4].slope), (BandShape::LowCut, Slope::Db12));
    assert!(!has(&rig, &t!("effects.value.gain"), cx) && has(&rig, &t!("effects.value.q"), cx));
    // The least steep one does not rise.
    in_window(&rig, cx, |window, cx| {
        window.click(ElementId::Name(format!("eq-slope-{}", chain[0].id.0).into()), cx);
        window.render_frame(cx);
        window.click(("menu-item", 0usize), cx);
    });
    let chain = chain_of(&applied(&rig, cx)[0][0]);
    let EffectKind::Eq(eq) = &chain[0].kind else { panic!() };
    assert_eq!(eq.bands[4].slope, Slope::Db6);
    assert!(!has(&rig, &t!("effects.value.q"), cx));
}

/// Several cues with the same kinds in the same order are edited as one; else they can all be given one chain.
#[gpui_kit::test]
fn several_cues_are_edited_together_if_their_chains_are_alike(cx: &mut TestAppContext) {
    use EffectType::*;
    let (mut first, second) = (effect(Reverb), effect(Reverb));
    first.kind.set_value(EffectValue::Wet, 0.5);
    let rig = effects_of(vec![with_effects("1", &[first]), with_effects("2", &[second])], cx);
    press(&rig, &t!("effects.on", effect = t!("fx.reverb")), cx);
    let sent = applied(&rig, cx);
    assert!(sent[0].len() == 2 && sent[0].iter().all(|cue| chain_of(cue)[0].off));
    // One field for the level of the effect, which differs.
    cx.run_until_parked();
    crate::testing::type_into_field(rig.window, &t!("effects.value.wet"), "20", cx);
    in_window(&rig, cx, |window, cx| window.press("enter", cx));
    let sent = applied(&rig, cx);
    assert_eq!(
        sent[0].iter().map(|cue| chain_of(cue)[0].kind.value(EffectValue::Wet)).collect::<Vec<_>>(),
        [Some(0.2), Some(0.2)]
    );
}

/// What is reset is as newly added, but keeps its id and its switch; where nothing differs there is nothing to reset.
#[gpui_kit::test]
fn an_effect_is_set_back_to_its_defaults(cx: &mut TestAppContext) {
    use EffectType::*;
    let reset = t!("effects.reset", effect = t!("fx.reverb"));
    let (mut first, second) = (effect(Reverb), effect(Reverb));
    let rig = effects_of(
        vec![with_effects("1", &[first.clone()]), with_effects("2", std::slice::from_ref(&second))],
        cx,
    );
    press(&rig, &reset, cx);
    assert!(rig.sent(cx).is_empty(), "both have the defaults");
    // Only one of them differs.
    first.kind.set_value(EffectValue::Decay, 9.0);
    first.off = true;
    let rig = effects_of(
        vec![with_effects("1", &[first.clone()]), with_effects("2", std::slice::from_ref(&second))],
        cx,
    );
    press(&rig, &reset, cx);
    let sent = applied(&rig, cx);
    assert_eq!(sent.len(), 1, "one edit");
    let chains: Vec<_> = sent[0].iter().map(chain_of).collect();
    let as_new = Effect { kind: EffectKind::new(Reverb, false), ..first };
    assert_eq!(chains[0], [as_new]);
    assert!(chains[1..].iter().all(|chain| *chain == [second.clone()]));
}

#[gpui_kit::test]
fn unlike_chains_can_be_made_alike(cx: &mut TestAppContext) {
    use EffectType::*;
    let cues = vec![with_effects("1", &[effect(Eq), effect(Reverb)]), with_effects("2", &[])];
    let ids = chain_of(&cues[0]).iter().map(|effect| effect.id).collect::<Vec<_>>();
    let rig = effects_of(cues, cx);
    in_window(&rig, cx, |window, _| {
        assert!(window.try_find("effects-unlike").is_some());
        assert!(window.try_find("effect-add").is_none());
    });
    press(&rig, &t!("effects.unify"), cx);
    press(&rig, &t!("effects.unify_cue", cue = "1"), cx);
    let sent = applied(&rig, cx);
    assert!(sent[0].iter().all(|cue| kinds(&chain_of(cue)) == [Eq, Reverb]));
    assert!(chain_of(&sent[0][1]).iter().all(|effect| !ids.contains(&effect.id)), "effects of their own");
}

#[gpui_kit::test]
fn a_chain_is_copied_to_another_cue(cx: &mut TestAppContext) {
    let chain = [effect(EffectType::Delay), effect(EffectType::Limiter)];
    let live = {
        let mut cue = Cue::new(CueKind::Live(LiveCue::new("mic")));
        cue.number = "2".into();
        cue
    };
    let (first, second) = (with_effects("1", &chain), live);
    let ids = (first.id, second.id);
    let rig = effects_of(vec![first, second], cx);
    select(&rig.store, &[ids.0], cx);
    press(&rig, &t!("effects.chain_menu"), cx);
    press(&rig, &t!("effects.copy"), cx);
    select(&rig.store, &[ids.1], cx);
    press(&rig, &t!("effects.chain_menu"), cx);
    press(&rig, &t!("effects.paste"), cx);
    let sent = applied(&rig, cx);
    let pasted = chain_of(&sent[0][0]);
    assert_eq!(sent[0][0].id, ids.1);
    assert_eq!(kinds(&pasted), kinds(&chain));
    assert!(pasted.iter().zip(&chain).all(|(new, old)| new.kind == old.kind && new.id != old.id));
}

/// A soundboard button's own cue has its chain in the inspector as one of the list has.
#[gpui_kit::test]
fn a_cue_of_the_soundboard_has_effects(cx: &mut TestAppContext) {
    let mut show = crate::board::tests::board();
    let button = show.soundboard[0].buttons[0].clone();
    let id = button.cue_id().unwrap();
    *show.cue_mut(id).unwrap().kind.effects_mut().unwrap() = vec![effect(EffectType::Eq)].into();
    let (window, store, rx) = harness(Vec::new(), |view| view.show = show.clone(), cx);
    let rig = Rig { window, store, rx, sent: Default::default() };
    cx.update(|cx| cx.set_reduce_motion(true));
    rig.store.update(cx, |store, cx| store.pick(crate::board::Pick::Button(button.id), cx));
    cx.run_until_parked();
    in_window(&rig, cx, |window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-effects", cx);
        window.render_frame(cx);
    });
    press(&rig, &t!("effects.on", effect = t!("fx.eq")), cx);
    let sent = applied(&rig, cx);
    assert_eq!(sent[0][0].id, id);
    assert!(chain_of(&sent[0][0])[0].off);
    press(&rig, &t!("effects.add"), cx);
    press(&rig, &t!("fx.limiter"), cx);
    assert_eq!(kinds(&chain_of(&applied(&rig, cx)[0][0])), [EffectType::Eq, EffectType::Limiter]);
}

#[gpui_kit::test]
fn show_mode_locks_the_chain(cx: &mut TestAppContext) {
    let rig = effects_of(vec![with_effects("1", &[effect(EffectType::Eq), effect(EffectType::Reverb)])], cx);
    rig.store.update(cx, |store, cx| {
        let mut view = store.show.as_ref().unwrap().view.clone();
        view.settings.show_mode = true;
        store.show = Some(ShowModel::new(view));
        cx.notify();
    });
    in_window(&rig, cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("effect-handle").is_none());
        for id in ["effect-add", "eq-band-add", "eq-band-remove"] {
            window.click(id, cx);
            window.render_frame(cx);
        }
        window.click(("eq-point", 1usize), cx);
        window.press("up", cx);
    });
    assert!(rig.sent(cx).is_empty());
}

/// What an effect cue made of a running cue is told beside what is saved.
#[gpui_kit::test]
fn what_plays_is_told_where_it_differs(cx: &mut TestAppContext) {
    let reverb = effect(EffectType::Reverb);
    let cue = with_effects("1", std::slice::from_ref(&reverb));
    let id = cue.id;
    let rig = effects_of(vec![cue], cx);
    let now = t!("effects.now", value = "80 %");
    assert!(!has(&rig, &now, cx));
    rig.store.update(cx, |store, cx| {
        let values = vec![EffectValueState { value: EffectValue::Wet, now: 0.8 }];
        let state = EffectState { id: reverb.id, off: true, share: 0.0, differs: true, values };
        store.state.active = vec![Active { cue: id, effects: vec![state], ..Active::default() }];
        cx.notify();
    });
    assert!(has(&rig, &now, cx));
    assert!(has(&rig, &t!("effects.now", value = t!("effects.is_off")), cx));
}

#[gpui_kit::test]
fn the_effects_follow_the_language(cx: &mut TestAppContext) {
    let chain = EffectType::ALL.map(effect);
    let cue = with_effects("1", &chain);
    let (store, _rx) = crate::testing::store_of(
        View { show: Show { cues: vec![cue.clone()], ..Show::default() }, ..View::default() },
        cx,
    );
    store.update(cx, |store, cx| store.select(Some(cue.id), cx));
    REMEMBERED.with(|tab| tab.set(InspectorTab::Effects));
    let texts = crate::i18n::testing::follows_the_language(cx, move |window, cx| {
        Inspector::new(store.clone(), window, cx)
    });
    assert!(texts.iter().any(|text| text.contains("Frequenzgang")), "{texts:?}");
}

/// The chains of the cue libraries are offered beside the ready-made ones, and the chain there is can be stored there.
#[gpui_kit::test]
fn chains_of_libraries_are_added_and_stored(cx: &mut TestAppContext) {
    let libraries = crate::testing::libraries(cx);
    let name = jq_library::Text([("en".to_owned(), "Mine".to_owned())].into());
    let library = libraries.create(name, String::new()).unwrap();
    libraries.save_chain(library, "Hall", &[effect(EffectType::Eq), effect(EffectType::Reverb)]).unwrap();
    let cue = with_effects("1", &[effect(EffectType::Limiter)]);
    let id = cue.id;
    let (window, store, rx) = harness_with(vec![cue], |_| {}, Some(libraries), cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    select(&store, &[id], cx);
    let rig = Rig { window, store, rx, sent: Default::default() };
    in_window(&rig, cx, |window, cx| {
        window.click("inspector-tab-effects", cx);
        window.render_frame(cx);
    });
    press(&rig, &t!("effects.add"), cx);
    press(&rig, "Hall", cx);
    let sent = applied(&rig, cx);
    let chain = chain_of(&sent[0][0]);
    assert_eq!(kinds(&chain), [EffectType::Limiter, EffectType::Eq, EffectType::Reverb], "after the others");

    press(&rig, &t!("effects.chain_menu"), cx);
    press(&rig, &t!("effects.store"), cx);
    let stored = rig.store.update(cx, |store, _| store.saving_chain.take());
    assert_eq!(stored, Some(chain));
}
