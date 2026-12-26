//! The effects of cues and busses: the chain, its fields, and what is sent for them.

use std::sync::Arc;

use gpui_kit::test::TestQueryExt;
use gpui_kit::{
    InputEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, point,
};
use jq_backend::library::Libraries;
use jq_core::{EffectState, EffectValueState};
use jq_show::{
    BandShape, Chain, ChainOwner, ChainRef, Effect, EffectId, EffectKind, EffectRef, EffectType, EffectValue,
    GateMode, LiveCue, Slope, Stereo, StereoSource,
};

use super::*;
use crate::effects::chain::boosts;
use crate::effects::values::{value_label, value_text};
use crate::model::Active;
use crate::store::Asked;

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
    use EffectType::*;
    assert_eq!(kinds(&chain), [Stereo, Eq, Compressor, Lofi, Eq]);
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

/// Several cues edited together have the handle too, and it moves the effect in each.
#[gpui_kit::test]
fn the_handle_moves_an_effect_of_several_cues(cx: &mut TestAppContext) {
    use EffectType::*;
    let first = [effect(Eq), effect(Reverb)];
    let ids = first.each_ref().map(|effect| effect.id);
    let second = [effect(Eq), effect(Reverb)];
    let rig = effects_of(vec![with_effects("1", &first), with_effects("2", &second)], cx);
    let (from, to) = in_window(&rig, cx, |window, _| {
        let handle = window.within(block(ids[0])).find("effect-handle").bounds().center();
        (handle, window.find(block(ids[1])).bounds().bottom())
    });
    let to = point(from.x, to);
    down(&rig, from, cx);
    pull(&rig, to, cx);
    assert!(in_window(&rig, cx, |window, _| window.try_find("effect-drop-line").is_some()));
    up(&rig, to, cx);
    let sent = applied(&rig, cx);
    assert_eq!(
        sent[0].iter().map(|cue| kinds(&chain_of(cue))).collect::<Vec<_>>(),
        [[Reverb, Eq], [Reverb, Eq]]
    );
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

/// What a compressor goes by is chosen among its own signal and the busses; one that is not there is told, and what is
/// not played with it.
#[gpui_kit::test]
fn a_stereo_is_set(cx: &mut TestAppContext) {
    let (one, two) = (effect(EffectType::Stereo), effect(EffectType::Stereo));
    let id = one.id;
    let cues = vec![with_effects("1", &[one]), with_effects("2", &[two])];
    let ids = [cues[0].id, cues[1].id];
    let rig = effects_of(cues, cx);
    let stereo = |cue: &Cue| match chain_of(cue)[0].kind {
        EffectKind::Stereo(own) => own,
        _ => panic!("another effect"),
    };
    // Of both cues at once.
    press(&rig, &t!("effects.swap"), cx);
    let sent = applied(&rig, cx);
    assert!(sent[0].len() == 2 && sent[0].iter().all(|cue| stereo(cue).swap));

    select(&rig.store, &ids[..1], cx);
    frame(rig.window, cx);
    press(&rig, &t!("effects.invert_right"), cx);
    applied(&rig, cx);
    press(&rig, &t!("effects.swap"), cx);
    applied(&rig, cx);
    in_window(&rig, cx, |window, cx| {
        window.click(ElementId::Name(format!("effect-{}-source", id.0).into()), cx);
        window.render_frame(cx);
        window.click(("menu-item", 1usize), cx);
    });
    let set = stereo(&applied(&rig, cx)[0][0]);
    assert_eq!(set, Stereo { source: StereoSource::Left, invert_right: true, ..Stereo::default() });
}

#[gpui_kit::test]
fn a_side_chain_is_chosen(cx: &mut TestAppContext) {
    let compressor = effect(EffectType::Compressor);
    let id = compressor.id;
    let rig = effects_of(vec![with_effects("1", &[compressor])], cx);
    let choose = |rig: &Rig, item: usize, cx: &mut TestAppContext| {
        in_window(rig, cx, |window, cx| {
            window.click(ElementId::Name(format!("effect-{}-side-chain", id.0).into()), cx);
            window.render_frame(cx);
            window.click(("menu-item", item), cx);
        });
        chain_of(&applied(rig, cx)[0][0])[0].kind.side_chain().map(String::from)
    };
    press(&rig, &t!("effects.group.side_chain"), cx);
    let note = t!("effects.note_side_chain");
    let warnings = [t!("value.side_chain_none"), t!("value.side_chain_unknown")];
    let keyed = |rig: &Rig, cx: &mut TestAppContext| {
        in_window(rig, cx, |window, _| window.try_find("dynamics-key").is_some())
    };
    assert!(!has(&rig, &note, cx) && !keyed(&rig, cx));
    assert_eq!(choose(&rig, 1, cx).as_deref(), Some("main"));
    assert!(has(&rig, &note, cx) && keyed(&rig, cx));
    assert!(!warnings.iter().any(|warning| has(&rig, warning, cx)));
    // Off, it hears no bus.
    press(&rig, &t!("effects.on", effect = t!("fx.compressor")), cx);
    applied(&rig, cx);
    assert!(!keyed(&rig, cx) && !has(&rig, &note, cx));
    assert_eq!(choose(&rig, 0, cx), None);

    for (bus, warning) in ["", "gone"].into_iter().zip(&warnings) {
        let mut compressor = effect(EffectType::Compressor);
        compressor.kind.set_side_chain(Some(bus.into()));
        let rig = effects_of(vec![with_effects("1", &[compressor])], cx);
        assert!(has(&rig, warning, cx) && keyed(&rig, cx), "{bus}");
    }
}

/// Setting an effect back to its preset leaves the bus that was chosen here.
#[gpui_kit::test]
fn a_reset_to_the_preset_keeps_the_bus(cx: &mut TestAppContext) {
    let mut compressor = effect(EffectType::Compressor);
    compressor.kind.set_side_chain(Some(String::new()));
    let preset = ChainRef {
        library: uuid::Uuid::from_u128(1),
        preset: "duck".into(),
        revision: 1,
        name: "Duck".into(),
        declined: None,
        effects: vec![compressor],
    };
    let mut chain = Chain::from(preset);
    chain[0].kind.set_side_chain(Some("main".into()));
    let kept = chain.clone();
    chain[0].kind.set_value(EffectValue::Ratio, 9.0);
    let mut cue = sound("1", "Rain", "main");
    *cue.kind.effects_mut().unwrap() = chain;
    let rig = effects_of(vec![cue], cx);
    press(&rig, &t!("effects.reset", effect = t!("fx.compressor")), cx);
    let sent = applied(&rig, cx);
    assert_eq!(chain_of(&sent[0][0]), kept.to_vec());
    press(&rig, &t!("effects.reset", effect = t!("fx.compressor")), cx);
    assert!(applied(&rig, cx).is_empty(), "nothing left to set back");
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
    press(&rig, &t!("effects.group.mix"), cx);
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
        let state = EffectState {
            id: reverb.id,
            off: true,
            share: 0.0,
            differs: true,
            values,
            added: None,
            kind: None,
        };
        store.state.active = vec![Active { cue: id, effects: vec![state], ..Active::default() }];
        cx.notify();
    });
    assert!(has(&rig, &now, cx));
    assert!(has(&rig, &t!("effects.now", value = t!("effects.is_off")), cx));
}

/// One that an effect cue has added is none of the chain, but told below it.
#[gpui_kit::test]
fn what_was_added_as_it_plays_is_told(cx: &mut TestAppContext) {
    let cue = with_effects("1", &[]);
    let id = cue.id;
    let rig = effects_of(vec![cue], cx);
    let told = t!("effects.added", effects = t!("fx.eq"));
    assert!(!has(&rig, &told, cx));
    rig.store.update(cx, |store, cx| {
        let eq = effect(EffectType::Eq);
        let added = Some(EffectRef::first(EffectType::Eq));
        let kind = Some(eq.kind.clone());
        let state =
            EffectState { id: eq.id, off: false, share: 1.0, differs: true, values: Vec::new(), added, kind };
        store.state.active = vec![Active { cue: id, effects: vec![state], ..Active::default() }];
        cx.notify();
    });
    assert!(has(&rig, &told, cx));
}

#[gpui_kit::test]
fn the_effects_follow_the_language(cx: &mut TestAppContext) {
    let mut cue = with_effects("1", &EffectType::ALL.map(effect));
    let (_, hall) = with_hall();
    cue.kind.effects_mut().unwrap().append(hall.into());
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
    let libraries = crate::testing::libraries();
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
    // The last entry, further down than the window reaches.
    in_window(&rig, cx, |window, cx| {
        window.press("up", cx);
        window.press("enter", cx);
    });
    let sent = applied(&rig, cx);
    let chain = chain_of(&sent[0][0]);
    assert_eq!(kinds(&chain), [EffectType::Limiter, EffectType::Eq, EffectType::Reverb], "after the others");

    press(&rig, &t!("effects.chain_menu"), cx);
    press(&rig, &t!("effects.store"), cx);
    let stored = rig.store.update(cx, |store, _| store.saving_chain.take()).unwrap();
    assert_eq!((stored.chain.to_vec(), stored.of), (chain, ChainOwner::Cue(id)));
}

/// A library of one's own with the preset "Hall" (an equalizer and a reverb), and the preset as a cue takes it.
pub(super) fn with_hall() -> (Arc<Libraries>, ChainRef) {
    let libraries = crate::testing::libraries();
    let name = jq_library::Text([("en".to_owned(), "Mine".to_owned())].into());
    let library = libraries.create(name, String::new()).unwrap();
    let effects = [effect(EffectType::Eq), effect(EffectType::Reverb)];
    let hall = libraries.save_chain(library, "Hall", &effects).unwrap();
    (libraries, hall)
}

/// The effects tab of `cues` with these libraries.
fn effects_with(cues: Vec<Cue>, libraries: Arc<Libraries>, cx: &mut TestAppContext) -> Rig {
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (window, store, rx) = harness_with(cues, |_| {}, Some(libraries), cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    select(&store, &ids, cx);
    let rig = Rig { window, store, rx, sent: Default::default() };
    in_window(&rig, cx, |window, cx| {
        window.click("inspector-tab-effects", cx);
        window.render_frame(cx);
    });
    rig
}

fn with_chain(number: &str, chain: Chain) -> Cue {
    let mut cue = with_effects(number, &[]);
    *cue.kind.effects_mut().unwrap() = chain;
    cue
}

fn full_chain(cue: &Cue) -> Chain {
    cue.kind.chain().unwrap().clone()
}

/// A chain says which preset it follows; changed, it can go back, be stored in the preset, or be detached.
#[gpui_kit::test]
fn a_chain_goes_back_to_its_preset_or_is_detached(cx: &mut TestAppContext) {
    let (libraries, hall) = with_hall();
    let chain = Chain::from(hall.clone());
    let decay = chain[1].kind.value(EffectValue::Decay).unwrap();
    let rig = effects_with(vec![with_chain("1", chain.clone())], libraries.clone(), cx);
    let (back, store) =
        (t!("effects.follow.back", preset = "Hall"), t!("effects.follow.store", preset = "Hall"));
    let line = |standing: String| format!("Hall · {standing}");
    assert!(has(&rig, &line(t!("effects.follow.follows")), cx));
    assert!(!has(&rig, &back, cx) && !has(&rig, &store, cx), "nothing was changed");

    let mut changed = chain.clone();
    changed[1].kind.set_value(EffectValue::Decay, decay + 1.0);
    let rig = effects_with(vec![with_chain("1", changed.clone())], libraries.clone(), cx);
    assert!(has(&rig, &line(t!("effects.follow.changed")), cx));
    // It is asked first, and only "yes" changes the preset.
    for (answer, stored) in [(0, decay), (1, decay + 1.0)] {
        press(&rig, &store, cx);
        assert_eq!(answer_question(&rig, answer, cx), t!("effects.follow.store_title", preset = "Hall"));
        let now = libraries.chain(&hall).unwrap();
        assert_eq!(now.effects[1].kind.value(EffectValue::Decay), Some(stored));
    }
    assert!(rig.sent(cx).is_empty(), "the cue is brought along by the show");
    let stored = libraries.chain(&hall).unwrap();
    assert_eq!(stored.effects[1].kind.value(EffectValue::Decay), Some(decay + 1.0));
    assert!(stored.revision > hall.revision);

    // Back is what the library has now.
    changed[1].kind.set_value(EffectValue::Decay, decay + 2.0);
    let rig = effects_with(vec![with_chain("1", changed.clone())], libraries.clone(), cx);
    press(&rig, &back, cx);
    let sent = applied(&rig, cx);
    let own = full_chain(&sent[0][0]);
    assert_eq!(own[1].kind.value(EffectValue::Decay), Some(decay + 1.0));
    assert_eq!(own.iter().map(|effect| effect.id).collect::<Vec<_>>(), [chain[0].id, chain[1].id]);
    assert!(has(&rig, &line(t!("effects.follow.follows")), cx));

    press(&rig, &t!("effects.follow.detach", preset = "Hall"), cx);
    let sent = applied(&rig, cx);
    assert!(full_chain(&sent[0][0]).presets().is_empty());
    assert_eq!(full_chain(&sent[0][0])[..], own[..], "the effects stay");
    assert!(!has(&rig, &line(t!("effects.follow.follows")), cx));
}

/// A version that an undo took back is offered, and taken by a click.
#[gpui_kit::test]
fn a_newer_version_is_taken_by_hand(cx: &mut TestAppContext) {
    let (libraries, hall) = with_hall();
    let mut chain = Chain::from(hall.clone());
    let mut newer = hall.effects.clone();
    newer[1].kind.set_value(EffectValue::Decay, 7.0);
    libraries.replace_chain(&hall, &newer).unwrap();
    chain.decline(0, libraries.chain(&hall).unwrap().revision);
    let rig = effects_with(vec![with_chain("1", chain)], libraries, cx);
    assert!(has(&rig, &format!("Hall · {}", t!("effects.follow.newer")), cx));
    press(&rig, &t!("effects.follow.update", preset = "Hall"), cx);
    let sent = applied(&rig, cx);
    let own = full_chain(&sent[0][0]);
    assert_eq!(own[1].kind.value(EffectValue::Decay), Some(7.0));
    assert_eq!(own.presets()[0].declined, None);
}

/// Two presets in a chain that both got longer, with room for one: each is offered, and once one is taken the other
/// says that it has no room.
#[gpui_kit::test]
fn of_two_newer_versions_one_may_leave_no_room_for_the_other(cx: &mut TestAppContext) {
    let (libraries, hall) = with_hall();
    let cave = libraries.save_chain(hall.library, "Cave", &[effect(EffectType::Delay)]).unwrap();
    let mut chain = Chain::from(hall.clone());
    chain.append(cave.clone().into());
    // Two are free, and each gets two more.
    chain.extend([EffectType::Limiter; 3].map(effect));
    for preset in [&hall, &cave] {
        let mut longer = preset.effects.clone();
        longer.extend([EffectType::Stereo; 2].map(effect));
        libraries.replace_chain(preset, &longer).unwrap();
    }
    let rig = effects_with(vec![with_chain("1", chain)], libraries.clone(), cx);
    let update = |name: &str| t!("effects.follow.update", preset = name);
    press(&rig, &update("Cave"), cx);
    let own = full_chain(&applied(&rig, cx)[0][0]);
    let applied_chain = own.clone();
    assert_eq!(own.len(), 8);
    let hall = |standing: String| {
        let which = crate::effects::chain::chain_text(&own[..2]);
        format!("Hall ({which}) · {standing}")
    };
    assert!(has(&rig, &hall(t!("effects.follow.no_room")), cx));
    press(&rig, &update("Hall"), cx);
    assert!(rig.sent(cx).is_empty());

    // Changed by hand as well: the button back says what keeps it from going there.
    let mut changed = applied_chain;
    changed[0].off = true;
    let rig = effects_with(vec![with_chain("1", changed)], libraries, cx);
    assert!(!has(&rig, &t!("effects.follow.back", preset = "Hall"), cx));
    press(&rig, &t!("effects.follow.no_room"), cx);
    assert!(rig.sent(cx).is_empty());
}

/// Without its library a chain still goes back to what it has kept, but nothing can be stored.
#[gpui_kit::test]
fn a_preset_that_is_not_here_is_kept_in_the_chain(cx: &mut TestAppContext) {
    let (_, hall) = with_hall();
    let elsewhere = crate::testing::libraries();
    let mut chain = Chain::from(hall);
    let rig = effects_with(vec![with_chain("1", chain.clone())], elsewhere.clone(), cx);
    assert!(has(&rig, &format!("Hall · {}", t!("effects.follow.missing")), cx));
    let as_before = chain.to_vec();
    chain[0].off = true;
    let rig = effects_with(vec![with_chain("1", chain)], elsewhere, cx);
    press(&rig, &t!("effects.follow.not_own"), cx);
    assert!(rig.sent(cx).is_empty());
    press(&rig, &t!("effects.follow.back", preset = "Hall"), cx);
    assert_eq!(chain_of(&applied(&rig, cx)[0][0]), as_before);
}

/// Of several cues the preset that all have is shown, each goes back with its own ids, and one's change is not stored.
#[gpui_kit::test]
fn several_cues_go_back_to_their_preset(cx: &mut TestAppContext) {
    let (libraries, hall) = with_hall();
    let (first, mut second) = (Chain::from(hall.clone()), Chain::from(hall).copy());
    second[1].off = true;
    let cues = vec![with_chain("1", first.clone()), with_chain("2", second.clone())];
    let rig = effects_with(cues, libraries.clone(), cx);
    assert!(has(&rig, &format!("Hall · {}", t!("effects.follow.changed")), cx));
    assert!(!has(&rig, &t!("effects.follow.store", preset = "Hall"), cx));
    press(&rig, &t!("effects.follow.back", preset = "Hall"), cx);
    let sent = applied(&rig, cx);
    assert_eq!(sent.len(), 1, "one edit");
    let own = sent[0].iter().find(|cue| cue.kind.chain().unwrap()[1].id == second[1].id).unwrap();
    assert!(!full_chain(own)[1].off && !full_chain(own).is_changed(0));

    // One that has no preset: nothing is said of the other's.
    let cues = vec![with_chain("1", first.clone()), with_effects("2", &first)];
    let rig = effects_with(cues, libraries, cx);
    assert!(!has(&rig, &format!("Hall · {}", t!("effects.follow.follows")), cx));
}

/// An effect from a preset is reset to the preset's values, one beside it to the defaults, which is no change of the preset.
#[gpui_kit::test]
fn an_effect_is_set_back_to_its_preset(cx: &mut TestAppContext) {
    let (libraries, mut hall) = with_hall();
    hall.effects[1].kind.set_value(EffectValue::Decay, 5.0);
    let mut chain = Chain::from(hall);
    chain.push(effect(EffectType::Limiter));
    let rig = effects_with(vec![with_chain("1", chain.clone())], libraries.clone(), cx);
    let which = crate::effects::chain::chain_text(&chain[..2]);
    assert!(has(&rig, &format!("Hall ({which}) · {}", t!("effects.follow.newer")), cx));
    let reset = t!("effects.reset", effect = t!("fx.reverb"));
    press(&rig, &reset, cx);
    assert!(rig.sent(cx).is_empty(), "it is as in the preset");
    chain[1].kind.set_value(EffectValue::Decay, 9.0);
    let rig = effects_with(vec![with_chain("1", chain)], libraries, cx);
    press(&rig, &reset, cx);
    let sent = applied(&rig, cx);
    let own = full_chain(&sent[0][0]);
    assert_eq!(own[1].kind.value(EffectValue::Decay), Some(5.0));
    assert!(!own.is_changed(0));
}

/// In show mode the line only tells.
#[gpui_kit::test]
fn show_mode_locks_the_preset(cx: &mut TestAppContext) {
    let (libraries, hall) = with_hall();
    let mut chain = Chain::from(hall.clone());
    chain[0].off = true;
    let rig = effects_with(vec![with_chain("1", chain)], libraries.clone(), cx);
    rig.store.update(cx, |store, cx| {
        let mut view = store.show.as_ref().unwrap().view.clone();
        view.settings.show_mode = true;
        store.show = Some(ShowModel::new(view));
        cx.notify();
    });
    assert!(has(&rig, &format!("Hall · {}", t!("effects.follow.changed")), cx));
    for key in ["back", "store", "detach"] {
        let label = match key {
            "back" => t!("effects.follow.back", preset = "Hall"),
            "store" => t!("effects.follow.store", preset = "Hall"),
            _ => t!("effects.follow.detach", preset = "Hall"),
        };
        press(&rig, &label, cx);
    }
    assert!(rig.sent(cx).is_empty());
    assert_eq!(libraries.chain(&hall).unwrap().revision, hall.revision);
}

/// Side-chain and mix start folded and say what they are set to; unfolded, their fields are there.
#[gpui_kit::test]
fn sections_are_folded_until_they_are_opened(cx: &mut TestAppContext) {
    for kind in EffectType::ALL {
        let rig = effects_of(vec![with_effects("1", &[effect(kind)])], cx);
        let mix = t!("effects.group.mix");
        let (dry, wet) = (t!("effects.value.dry"), t!("effects.value.wet"));
        assert_eq!(has(&rig, &mix, cx), kind.has_levels(), "{kind:?}");
        assert!(!has(&rig, &dry, cx) && !has(&rig, &wet, cx), "{kind:?}");
        if kind.has_levels() {
            press(&rig, &mix, cx);
            assert!(has(&rig, &dry, cx) && has(&rig, &wet, cx), "{kind:?}");
            press(&rig, &mix, cx);
            assert!(!has(&rig, &dry, cx), "{kind:?}");
        }
        let (section, source) = (t!("effects.group.side_chain"), t!("effects.side_chain_name"));
        assert_eq!(has(&rig, &section, cx), kind.has_side_chain(), "{kind:?}");
        if kind.has_side_chain() {
            assert!(!has(&rig, &source, cx));
            press(&rig, &section, cx);
            assert!(has(&rig, &source, cx) && has(&rig, &t!("effects.shape.low_cut"), cx));
        }
    }
}

/// Folded away, what an effect cue has moved is still told.
#[gpui_kit::test]
fn a_folded_section_tells_what_plays_otherwise(cx: &mut TestAppContext) {
    let reverb = effect(EffectType::Reverb);
    let (cue, id) = (with_effects("1", std::slice::from_ref(&reverb)), reverb.id);
    let of = cue.id;
    let rig = effects_of(vec![cue], cx);
    let now = t!("effects.now", value = value_text(EffectValue::Wet, 0.75));
    assert!(!has(&rig, &now, cx));
    rig.store.update(cx, |store, cx| {
        let values = vec![EffectValueState { value: EffectValue::Wet, now: 0.75 }];
        let state =
            EffectState { id, off: false, share: 1.0, differs: true, values, added: None, kind: None };
        store.state.active = vec![Active { cue: of, effects: vec![state], ..Active::default() }];
        cx.notify();
    });
    assert!(has(&rig, &now, cx));
}

/// It has a row of its own below the slider of the time, which so is as long as the others, and is large.
#[gpui_kit::test]
fn the_tap_button_leaves_the_sliders_alike(cx: &mut TestAppContext) {
    let rig = effects_of(vec![with_effects("1", &[effect(EffectType::Delay)])], cx);
    in_window(&rig, cx, |window, _| {
        let mut slider = |value: EffectValue| {
            let row = ElementId::Name(format!("field-control-{}", value_label(value)).into());
            window.within(row).find("slider").bounds()
        };
        let (time, feedback) = (slider(EffectValue::Time), slider(EffectValue::Feedback));
        assert_eq!((time.left(), time.right()), (feedback.left(), feedback.right()));
        let tap = window.find("effect-tap").bounds();
        assert!(tap.top() >= time.bottom() && tap.bottom() <= feedback.top());
        assert!(tap.size.height >= px(40.0) && tap.size.width > time.size.width, "{tap:?}");
    });
}

/// The taps of one beat set the time; all of them are one undo step.
#[gpui_kit::test]
fn the_time_of_a_delay_is_tapped(cx: &mut TestAppContext) {
    let rig = effects_of(vec![with_effects("1", &[effect(EffectType::Delay)])], cx);
    let tap = |rig: &Rig, cx: &mut TestAppContext| {
        in_window(rig, cx, |window, cx| {
            let at = window.find("effect-tap").bounds().center();
            let event = MouseDownEvent { position: at, click_count: 1, ..Default::default() };
            window.dispatch_event(event.to_platform_input(), cx);
            let_go(window, at, cx);
        });
        let sent = applied(rig, cx);
        sent.first().map(|cues| chain_of(&cues[0])[0].kind.value(EffectValue::Time).unwrap())
    };
    assert_eq!(tap(&rig, cx), None, "one is no beat");
    for _ in 0..3 {
        cx.executor().advance_clock(std::time::Duration::from_millis(480));
        assert_eq!(tap(&rig, cx), Some(0.48));
    }
}

#[gpui_kit::test]
fn a_gate_becomes_an_expander(cx: &mut TestAppContext) {
    let gate = effect(EffectType::Gate);
    let id = gate.id;
    let rig = effects_of(vec![with_effects("1", &[gate])], cx);
    in_window(&rig, cx, |window, cx| {
        window.click(ElementId::Name(format!("effect-{}-mode", id.0).into()), cx);
        window.render_frame(cx);
        window.click(("menu-item", 2usize), cx);
    });
    let chain = chain_of(&applied(&rig, cx)[0][0]);
    let EffectKind::Gate(gate) = &chain[0].kind else { panic!() };
    assert_eq!(gate.mode, GateMode::Exp3);
}

/// Answers the question that waits with its button `answer`; the question's title.
fn answer_question(rig: &Rig, answer: usize, cx: &mut TestAppContext) -> String {
    let mut asked = rig.store.update(cx, |store, _| std::mem::take(&mut store.asked));
    assert_eq!(asked.len(), 1);
    let Some(Asked::Question(ask, reply)) = asked.pop() else { panic!("no question") };
    reply.try_send(answer).unwrap();
    cx.run_until_parked();
    ask.title.to_string()
}
