//! The fields of live cues: the input with its patch and state, how long they last, their level.

use std::sync::Arc;

use jq_backend::session::{DirectSound, InputState, InputStates};
use jq_core::{InputPatch, InputSource, InputStatus, LevelMeter, MeterOf};
use jq_i18n::Detail;
use jq_show::{Input, LiveCue};

use super::*;
use crate::dialogs::DialogKind;
use crate::store::StoreEvent;

fn live(number: &str, input: &str, duration: Option<f64>) -> Cue {
    let mut cue = Cue::new(CueKind::Live(LiveCue { duration, ..LiveCue::new(input) }));
    cue.number = number.into();
    cue
}

/// The inputs "mic", patched to channel 1 of "Desk", and "line", not patched.
pub(super) fn with_mic(view: &mut View) {
    view.show.inputs = vec![Input::new("mic", "Lectern"), Input::new("line", "Line")];
    let source = InputSource::Device { host: None, device: Some("Desk".into()), channels: vec![1] };
    view.settings.input_routing.insert("mic".into(), InputPatch::new(source));
}

fn lives(rx: &Receiver<Request>) -> Vec<LiveCue> {
    let live = |cue: Cue| match cue.kind {
        CueKind::Live(live) => Some(live),
        _ => None,
    };
    updated(rx).into_iter().filter_map(live).collect()
}

fn found(window: WindowHandle<Inspector>, id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

/// What the line under the input says.
fn said(window: WindowHandle<Inspector>, cx: &mut TestAppContext) -> String {
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.find("live-input-state").label().unwrap_or_default().to_string()
    })
    .unwrap()
}

#[gpui_kit::test]
fn a_live_cue_shows_its_input_as_it_is_doing(cx: &mut TestAppContext) {
    let cue = live("1", "mic", None);
    let id = cue.id;
    let (window, store, _rx) = harness(vec![cue], with_mic, cx);
    select(&store, &[id], cx);
    let on = format!("Desk · {}", t!("routing.channel", channel = 1));
    assert_eq!(said(window, cx), format!("{} · {on}", t!("inputs.opening")), "nothing told yet");
    let tell = |status: InputStatus, cx: &mut TestAppContext| {
        store.update(cx, |store, cx| {
            let state = InputState { status, ..InputState::default() };
            store.state.inputs = Arc::new(InputStates::from([("mic".to_owned(), state)]));
            cx.notify();
        });
        said(window, cx)
    };
    assert_eq!(tell(InputStatus::Running, cx), format!("{} · {on}", t!("device.running")));
    assert_eq!(tell(InputStatus::Silent, cx), format!("{} · {on}", t!("inputs.silent")));
    let denied = tell(InputStatus::Failed(Detail::AudioInputDenied), cx);
    assert!(denied.contains(&crate::errors::detail_text(&Detail::AudioInputDenied)));
    assert!(found(window, "meter", cx) && found(window, "preview", cx));
    // The meter is that of the input.
    let meters = cx.update(crate::meters::shared_meters);
    meters.update(cx, |meters, cx| {
        let of = MeterOf::Input("mic".into());
        meters.receive(vec![LevelMeter { of, left: 1.5, right: 1.5, down: false }], cx)
    });
    cx.run_until_parked();
    assert!(found(window, "clip", cx));
}

#[gpui_kit::test]
fn a_program_that_is_heard_twice_says_so_below_its_state(cx: &mut TestAppContext) {
    let cue = live("1", "mic", None);
    let id = cue.id;
    let with_program = |view: &mut View| {
        with_mic(view);
        let source = InputSource::Program { name: "player.exe".into(), take_over: false };
        view.settings.input_routing.insert("mic".into(), InputPatch::new(source));
    };
    let (window, store, _rx) = harness(vec![cue], with_program, cx);
    select(&store, &[id], cx);
    assert!(!found(window, "live-input-direct", cx));
    store.update(cx, |store, cx| {
        let direct = Some(DirectSound::Doubled);
        let state = InputState { status: InputStatus::Running, direct, ..InputState::default() };
        store.state.inputs = Arc::new(InputStates::from([("mic".to_owned(), state)]));
        cx.notify();
    });
    assert!(said(window, cx).contains("player.exe"));
    assert!(found(window, "live-input-direct", cx) && found(window, "meter", cx));
}

/// Neither an input that is not patched nor one that is gone has a level.
#[gpui_kit::test]
fn an_input_without_a_patch_has_no_meter(cx: &mut TestAppContext) {
    let cues = vec![live("1", "line", None), live("2", "gone", None), live("3", "mic", None)];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (window, store, _rx) = harness(cues, with_mic, cx);
    for shown in [&ids[..1], &ids[1..2], &ids[1..]] {
        select(&store, shown, cx);
        assert!(found(window, "select-input", cx));
        assert!(!found(window, "meter", cx) && !found(window, "live-input-state", cx));
    }
    select(&store, &ids[2..], cx);
    assert!(found(window, "meter", cx));
}

/// Without inputs the row leads to where they are made; with some a link beside the title does.
#[gpui_kit::test]
fn the_way_to_the_inputs_is_always_there(cx: &mut TestAppContext) {
    let without: fn(&mut View) = |_| {};
    for (change, some) in [(without, false), (with_mic, true)] {
        let cue = live("1", "", None);
        let id = cue.id;
        let (window, store, _rx) = harness(vec![cue], change, cx);
        select(&store, &[id], cx);
        assert_eq!(found(window, "select-input", cx), some);
        let opened = std::rc::Rc::new(std::cell::Cell::new(false));
        let _subscription = cx.update(|cx| {
            let opened = opened.clone();
            cx.subscribe(&store, move |_, event: &StoreEvent, _| {
                opened.set(*event == StoreEvent::OpenDialog(DialogKind::Inputs));
            })
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("open-inputs", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(opened.get());
    }
}

/// Only a cue that ends by itself has seconds and an end fade.
#[gpui_kit::test]
fn a_duration_brings_its_seconds_and_the_end_fade(cx: &mut TestAppContext) {
    let (endless, timed) = (live("1", "mic", None), live("2", "mic", Some(12.0)));
    let ids = [endless.id, timed.id];
    let (window, store, rx) = harness(vec![endless, timed], with_mic, cx);
    let press = |ids: &[CueId], id: &str, cx: &mut TestAppContext| {
        select(&store, ids, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            match id.strip_prefix("toggle-") {
                Some(at) => {
                    window.within("live-duration").click(("toggle", at.parse::<usize>().unwrap()), cx)
                }
                None => window.click(ElementId::Name(id.to_owned().into()), cx),
            }
        })
        .unwrap();
        lives(&rx)
    };
    assert!(!found(window, "switch-end_fade", cx));
    let sent = press(&ids[..1], "toggle-1", cx);
    assert_eq!(sent.iter().map(|live| live.duration).collect::<Vec<_>>(), [Some(30.0)]);
    let sent = press(&ids[1..], "switch-end_fade", cx);
    assert!(sent.iter().any(|live| live.end_fade && live.duration == Some(12.0)));
    let sent = press(&ids[1..], "toggle-0", cx);
    assert_eq!(sent.last().map(|live| live.duration), Some(None));
}

/// Level and pan as a sound cue has them, nothing of a file.
#[gpui_kit::test]
fn the_sound_tab_of_a_live_cue_has_level_and_pan(cx: &mut TestAppContext) {
    let (cue, other) = (live("1", "mic", None), sound("2", "Rain", "main"));
    let ids = [cue.id, other.id];
    let (window, store, rx) = harness(vec![cue, other], with_mic, cx);
    select(&store, &ids[..1], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-sound", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find(row(t!("control.pan"))).is_some());
        for label in ["normalize".to_owned(), t!("control.rate"), t!("effect.transposition")] {
            assert!(window.try_find(row(&label)).is_none(), "{label}");
        }
        window.within(row("volume")).click("slider", cx);
    })
    .unwrap();
    assert_eq!(lives(&rx).last().map(|live| live.volume_db), Some(-10.0));
    // With a sound cue what both have.
    select(&store, &ids, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(row(t!("control.pan"))).is_some());
        assert!(window.try_find(row(t!("control.rate"))).is_none());
    })
    .unwrap();
}
