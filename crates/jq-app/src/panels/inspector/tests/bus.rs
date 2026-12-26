//! A bus in the inspector: when it is there, its name, its chain, and what is sent while a value is dragged.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gpui_kit::point;
use gpui_kit::test::TestQueryExt;
use jq_core::error::{AppError, Error};
use jq_show::{Effect, EffectKind, EffectType, EffectValue};

use super::effects::{block, down, effect, fold, let_go, moved, press};
use super::*;

fn on_bus(effects: &[Effect], cx: &mut TestAppContext) -> Rig {
    let rig = rig(vec![wait("1")], &["main", "b"], cx);
    let effects = effects.to_vec();
    change(&rig, cx, |view| view.show.busses[1].effects = effects.into());
    rig.store.update(cx, |store, cx| store.inspect_bus("b", cx));
    in_window(&rig, cx, |window, cx| window.render_frame(cx));
    rig
}

fn change(rig: &Rig, cx: &mut TestAppContext, change: impl FnOnce(&mut View)) {
    rig.store.update(cx, |store, cx| {
        let mut view = store.show.as_ref().unwrap().view.clone();
        change(&mut view);
        store.set_show(Some(ShowModel::new(view)), cx);
        cx.notify();
    });
}

/// What the last edits set the chain of the bus to.
fn sent(rig: &Rig, cx: &mut TestAppContext) -> Vec<Vec<Effect>> {
    let chain = |sent| match sent {
        Sent::Edit(op) => match *op {
            EditOp::SetBusEffects { bus, effects } if bus == "b" => effects.to_vec(),
            other => panic!("another edit: {other:?}"),
        },
        Sent::Live(_) => panic!("not of a cue"),
    };
    rig.sent(cx).into_iter().map(chain).collect()
}

/// On a bus the defaults are those of a bus.
#[gpui_kit::test]
fn an_effect_of_a_bus_is_set_back_to_the_defaults_there(cx: &mut TestAppContext) {
    let own = effect(EffectType::Reverb);
    let as_new = Effect { kind: EffectKind::new(EffectType::Reverb, true), ..own.clone() };
    assert_ne!(own, as_new);
    let rig = on_bus(&[own], cx);
    let reset = t!("effects.reset", effect = t!("fx.reverb"));
    press(&rig, &reset, cx);
    assert_eq!(sent(&rig, cx), [vec![as_new.clone()]]);
    let rig = on_bus(&[as_new], cx);
    press(&rig, &reset, cx);
    assert!(sent(&rig, cx).is_empty());
}

#[gpui_kit::test]
fn a_bus_takes_the_place_of_the_selected_cue(cx: &mut TestAppContext) {
    let rig = on_bus(&[], cx);
    in_window(&rig, cx, |window, _| {
        assert!(window.try_find("bus-type").is_some());
        assert!(window.try_find("inspector-tabs").is_none() && window.try_find("preview").is_none());
        assert!(!window.find_all_by_label(&t!("effects.none_bus")).is_empty());
    });
    let id = rig.store.read_with(cx, |store, _| {
        assert!(store.selected().is_empty(), "no key acts on a cue that is not shown");
        store.show.as_ref().unwrap().cues()[0].id
    });
    // A cue takes its place again, and so does nothing once the bus is gone or asked for again.
    select(&rig.store, &[id], cx);
    rig.store.update(cx, |store, cx| {
        assert_eq!(store.bus, None);
        store.inspect_bus("b", cx);
        store.inspect_bus("b", cx);
        assert_eq!(store.bus, None);
        store.inspect_bus("b", cx);
    });
    change(&rig, cx, |view| view.show.busses.truncate(1));
    rig.store.read_with(cx, |store, _| assert_eq!(store.bus, None));
    in_window(&rig, cx, |window, _| assert!(window.try_find("bus-type").is_none()));
}

/// In show mode it can be looked at, and the list keeps its selection.
#[gpui_kit::test]
fn show_mode_only_shows_the_bus(cx: &mut TestAppContext) {
    let reverb = effect(EffectType::Reverb);
    let rig = on_bus(std::slice::from_ref(&reverb), cx);
    change(&rig, cx, |view| view.settings.show_mode = true);
    let id = rig.store.read_with(cx, |store, _| store.show.as_ref().unwrap().cues()[0].id);
    select(&rig.store, &[id], cx);
    rig.store.update(cx, |store, cx| {
        store.inspect_bus("b", cx);
        assert_eq!(store.selected(), [id]);
    });
    in_window(&rig, cx, |window, cx| {
        window.render_frame(cx);
        window.within(block(reverb.id)).click("effect-power", cx);
        window.render_frame(cx);
        window.click("effect-add", cx);
    });
    assert!(sent(&rig, cx).is_empty());
    // Back in edit mode it is the bus alone.
    change(&rig, cx, |view| view.settings.show_mode = false);
    rig.store.read_with(cx, |store, _| assert!(store.selected().is_empty() && store.bus.is_some()));
}

#[gpui_kit::test]
fn a_bus_is_named_and_gets_effects(cx: &mut TestAppContext) {
    let rig = on_bus(&[], cx);
    crate::testing::type_into_field(rig.window, &t!("busses.name"), "Foyer", cx);
    in_window(&rig, cx, |window, cx| window.press("enter", cx));
    let named = rig.sent(cx);
    let [Sent::Edit(op)] = named.as_slice() else { panic!("{}", named.len()) };
    let EditOp::SetBusses { busses } = &**op else { panic!("{op:?}") };
    assert_eq!(busses.iter().map(|bus| bus.name.as_str()).collect::<Vec<_>>(), ["MAIN", "Foyer"]);

    // A reverb of a bus is heard alone, as the cues are heard on their other busses.
    press(&rig, &t!("effects.add"), cx);
    press(&rig, &t!("fx.reverb"), cx);
    let chains = sent(&rig, cx);
    let [Effect { kind: kind @ EffectKind::Reverb(_), .. }] = chains[0].as_slice() else {
        panic!("{chains:?}");
    };
    assert_eq!(kind.value(EffectValue::Wet), Some(1.0));
}

/// While a point is pulled one edit is on its way at a time, and all of them are one undo step.
#[gpui_kit::test]
fn a_pull_sends_the_newest_chain_once_the_last_has_arrived(cx: &mut TestAppContext) {
    let eq = effect(EffectType::Eq);
    let rig = on_bus(std::slice::from_ref(&eq), cx);
    in_window(&rig, cx, |window, cx| {
        if window.try_find(("eq-point", 1usize)).is_none() {
            window.click(fold(eq.id), cx);
        }
    });
    let from = in_window(&rig, cx, |window, _| window.find(("eq-point", 1usize)).bounds().center());
    down(&rig, from, cx);
    // Answers as the show thread does, on a thread of its own, and notes the runs and the gains asked for.
    let Rig { window, store: _store, rx, .. } = rig;
    let (refuse, asked) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Vec::new())));
    std::thread::spawn({
        let (refuse, asked) = (refuse.clone(), asked.clone());
        move || {
            for request in rx {
                let Request::EditInRun(op, run, reply) = request else { continue };
                let EditOp::SetBusEffects { effects, .. } = *op else { continue };
                let EffectKind::Eq(eq) = &effects[0].kind else { continue };
                asked.lock().unwrap().push((run, eq.bands[1].gain_db));
                let refused = refuse.load(Ordering::SeqCst);
                let _ = reply.send(if refused { Err(Error::from(AppError::NoShow)) } else { Ok(0) });
            }
        }
    });
    let pulled = |by: &[f32], cx: &mut TestAppContext| {
        for by in by {
            cx.update_window(window.into(), |_, window, cx| {
                moved(window, from - point(px(0.0), px(*by)), cx)
            })
            .unwrap();
        }
        cx.run_until_parked();
        std::mem::take(&mut *asked.lock().unwrap())
    };
    let first = pulled(&[10.0, 15.0, 20.0], cx);
    let [(run, start), (same, end)] = first.as_slice() else {
        panic!("the one between is left out: {first:?}")
    };
    assert!(run == same && start < end, "one undo step: {first:?}");
    refuse.store(true, Ordering::SeqCst);
    let second = pulled(&[30.0, 40.0], cx);
    assert_eq!(second.len(), 1, "nothing after a refusal");
    assert_eq!(second[0].0, *run);
    // Let go, and refused once more, the point is back where the show has it.
    cx.update_window(window.into(), |_, window, cx| let_go(window, from - point(px(0.0), px(40.0)), cx))
        .unwrap();
    cx.run_until_parked();
    let back = cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.find(("eq-point", 1usize)).bounds().center()
    });
    let back = back.unwrap();
    assert!((back.y - from.y).abs() < px(1.0), "{back:?} {from:?}");
}

/// The chain of a bus follows a preset as that of a cue does.
#[gpui_kit::test]
fn a_bus_goes_back_to_its_preset(cx: &mut TestAppContext) {
    let (_, hall) = super::effects::with_hall(cx);
    let as_in_preset = jq_show::Chain::from(hall);
    let mut chain = as_in_preset.clone();
    chain.remove(0);
    let rig = on_bus(&[], cx);
    change(&rig, cx, |view| view.show.busses[1].effects = chain);
    press(&rig, &t!("effects.follow.back", preset = "Hall"), cx);
    let chains = sent(&rig, cx);
    assert_eq!(chains.len(), 1);
    let kinds = |chain: &[Effect]| chain.iter().map(|effect| effect.kind.clone()).collect::<Vec<_>>();
    assert_eq!(kinds(&chains[0]), kinds(&as_in_preset));
}
