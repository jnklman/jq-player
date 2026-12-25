//! Control cues and what they send: targets, effects, positions, MIDI and OSC messages.

use super::*;

#[gpui_kit::test]
fn a_fade_picks_its_cues_and_shows_its_effect(cx: &mut TestAppContext) {
    let music = sound("1", "Rain", "main");
    let fade = cue_of("2", serde_json::json!({ "type": "volume", "targets": [], "action": "fade_out" }));
    let (music_id, fade_id) = (music.id, fade.id);
    let (window, store, rx) = harness(vec![music, fade], |_| {}, cx);
    select(&store, &[fade_id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(row("targets")).is_some(), "revealed by its notice");
        for id in ["select-targets", "select-action", "curve-effect", "target-area"] {
            assert!(window.try_find(id).is_some(), "{id}");
        }
        // Fade-out and stop: no target level.
        assert!(window.try_find(row(t!("effect.target_level"))).is_none());
        // The sound cue is the only one a fade can act on.
        assert!(window.try_find(("target", 1usize)).is_none());
        window.click(("target", 0usize), cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Volume(volume) = &cue.kind else { panic!("a fade") };
    assert_eq!(volume.targets, jq_show::Targets::Cues(vec![music_id]));
}

#[gpui_kit::test]
fn a_stopwatch_cue_links_to_the_stopwatches(cx: &mut TestAppContext) {
    let watch =
        cue_of("1", serde_json::json!({ "type": "stopwatch", "stopwatch": "gone", "action": "start" }));
    let id = watch.id;
    let (window, store, _rx) = harness(vec![watch], |_| {}, cx);
    select(&store, &[id], cx);
    let opened = std::rc::Rc::new(std::cell::Cell::new(false));
    let _subscription = cx.update(|cx| {
        let opened = opened.clone();
        cx.subscribe(&store, move |_, event: &crate::store::StoreEvent, _| {
            opened
                .set(*event == crate::store::StoreEvent::OpenDialog(crate::dialogs::DialogKind::Stopwatches));
        })
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(row("stopwatch")).is_some());
        assert!(window.try_find("select-stopwatch-action").is_some());
        // No target cues for a stopwatch cue.
        assert!(window.try_find("select-targets").is_none());
        window.click("open-stopwatches", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(opened.get());
}

/// Without network devices an OSC cue offers to create them, which opens the devices dialog.
#[gpui_kit::test]
fn an_osc_cue_without_devices_links_to_the_devices(cx: &mut TestAppContext) {
    let osc = cue_of("1", serde_json::json!({ "type": "osc" }));
    let id = osc.id;
    let (window, store, _rx) = harness(vec![osc], |_| {}, cx);
    select(&store, &[id], cx);
    let opened = std::rc::Rc::new(std::cell::Cell::new(false));
    let _subscription = cx.update(|cx| {
        let opened = opened.clone();
        cx.subscribe(&store, move |_, event: &crate::store::StoreEvent, _| {
            opened.set(*event == crate::store::StoreEvent::OpenDialog(crate::dialogs::DialogKind::Devices));
        })
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("osc-create-devices", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(opened.get());
}

/// The number field chosen instead of a slider is chosen on the next cue as well.
#[gpui_kit::test]
fn the_number_field_chosen_holds_for_the_next_cue(cx: &mut TestAppContext) {
    let first = cue_of("1", serde_json::json!({ "type": "pan", "targets": "previous", "pan": -0.5 }));
    let second = cue_of("2", serde_json::json!({ "type": "pan", "targets": "previous", "pan": 0.5 }));
    let ids = [first.id, second.id];
    let (window, store, _rx) = harness(vec![first, second], |_| {}, cx);
    select(&store, &[ids[0]], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("slider-mode", cx);
        window.render_frame(cx);
        assert!(window.try_find("slider").is_none());
    })
    .unwrap();
    select(&store, &[ids[1]], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("slider").is_none(), "still the number field");
        assert_eq!(window.find("slider-mode").label(), Some(t!("field.use_slider").as_str()));
        // Back to the slider: so on the next.
        window.click("slider-mode", cx);
    })
    .unwrap();
    select(&store, &[ids[0]], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("slider").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_pan_slider_sends_where_it_is_let_go(cx: &mut TestAppContext) {
    let pan = cue_of("1", serde_json::json!({ "type": "pan", "targets": "previous", "pan": -0.5 }));
    let id = pan.id;
    let (window, store, rx) = harness(vec![pan], |_| {}, cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        // A press in the middle of the slider: pan 0, sent on release only, nothing live.
        window.click("slider", cx);
    })
    .unwrap();
    let requests: Vec<_> = rx.try_iter().collect();
    let pans: Vec<_> = requests
        .iter()
        .filter_map(|request| match request {
            Request::LiveCue(cue) => Some(("live", cue.clone())),
            Request::Edit(op, _) => match op.as_ref() {
                EditOp::UpdateCue { cue } => Some(("update", cue.clone())),
                _ => None,
            },
            _ => None,
        })
        .map(|(kind, cue)| match cue.kind {
            CueKind::Pan(pan) => (kind, (pan.pan * 100.0).round() / 100.0),
            _ => panic!("a pan cue"),
        })
        .collect();
    assert_eq!(pans, [("update", 0.0)]);
    // The button swaps the slider for a number field.
    cx.update_window(window.into(), |_, window, cx| {
        window.click("slider-mode", cx);
        window.render_frame(cx);
        assert!(window.try_find("slider").is_none());
        assert_eq!(window.find("slider-mode").label(), Some(t!("field.use_slider").as_str()));
    })
    .unwrap();
}

/// A cue that goes by a step has a step instead of the target level, the pan slider or the rate's range.
#[gpui_kit::test]
fn a_step_has_fields_of_its_own(cx: &mut TestAppContext) {
    let volume = |action: &str| {
        let fields =
            serde_json::json!({ "type": "volume", "targets": "all", "action": action, "volume_db": 3.0 });
        cue_of("1", fields)
    };
    let pan = |relative: bool| {
        cue_of("2", serde_json::json!({ "type": "pan", "targets": "all", "pan": 0.1, "relative": relative }))
    };
    let cues = vec![volume("fade_to"), volume("fade_by"), pan(false), pan(true)];
    let ids: Vec<_> = cues.iter().map(|cue| cue.id).collect();
    let (window, store, _rx) = harness(cues, |_| {}, cx);
    let shown = |ids: &[CueId], cx: &mut TestAppContext| {
        select(&store, ids, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find("select-action").is_some());
            let has = |label: String| window.try_find(row(label)).is_some();
            (has(t!("effect.target_level")), has(t!("effect.step")), window.try_find("slider").is_some())
        })
        .unwrap()
    };
    assert_eq!(shown(&ids[..1], cx), (true, false, false));
    assert_eq!(shown(&ids[1..2], cx), (false, true, false));
    assert_eq!(shown(&ids[..2], cx), (false, false, false), "a level and a step are not the same");
    assert_eq!(shown(&ids[2..3], cx), (false, false, true));
    assert_eq!(shown(&ids[3..], cx), (false, true, false));
    assert_eq!(shown(&ids[2..], cx), (false, false, false));
}

#[gpui_kit::test]
fn a_goto_starts_its_target_when_told(cx: &mut TestAppContext) {
    let goto = cue_of("2", serde_json::json!({ "type": "goto" }));
    let id = goto.id;
    let (window, store, rx) = harness(vec![wait("1"), goto], |_| {}, cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(row("target")).is_some());
        window.within("toggle-goto-start").click(("toggle", 1usize), cx);
    })
    .unwrap();
    let sent = updated(&rx);
    assert!(matches!(sent.as_slice(), [cue] if matches!(&cue.kind, CueKind::GoTo(goto) if goto.start)));
}

/// A start cue that starts later in the file says how its targets fade in there: its own time only for "from there".
#[gpui_kit::test]
fn a_start_from_a_position_chooses_its_fade(cx: &mut TestAppContext) {
    let mut shown = |from: Option<f64>, fade: &str| {
        let mut kind =
            serde_json::json!({ "type": "start_stop", "targets": [], "action": "start", "start_fade": fade });
        if let Some(from) = from {
            kind["from"] = from.into();
        }
        let start = cue_of("2", kind);
        let id = start.id;
        let (window, store, rx) = harness(vec![wait("1"), start], |_| {}, cx);
        select(&store, &[id], cx);
        let found = cx
            .update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let found = (
                    window.try_find(row(t!("effect.start_fade"))).is_some(),
                    window.try_find(row(t!("effect.start_fade_time"))).is_some(),
                );
                if found.0 {
                    window.within("toggle-start-fade").click(("toggle", 1usize), cx);
                }
                found
            })
            .unwrap();
        (found, updated(&rx))
    };
    assert_eq!(shown(None, "here").0, (false, false), "from its start: nothing to choose");
    let ((choice, time), sent) = shown(Some(4.0), "here");
    assert!(choice && time, "the choice and a time of its own");
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    assert!(matches!(&cue.kind, CueKind::StartStop(c) if c.start_fade == jq_show::StartFade::File));
    assert_eq!(shown(Some(4.0), "file").0, (true, false), "as in the file: no time of its own");
}

#[gpui_kit::test]
fn midi_and_osc_messages_are_added(cx: &mut TestAppContext) {
    let midi = cue_of(
        "1",
        serde_json::json!({ "type": "midi", "messages": [{ "kind": "note_on", "channel": 3, "note": 60, "velocity": 9 }] }),
    );
    let osc = cue_of("2", serde_json::json!({ "type": "osc" }));
    let (midi_id, osc_id) = (midi.id, osc.id);
    let (window, store, rx) = harness(vec![midi, osc], |_| {}, cx);
    select(&store, &[midi_id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(("midi-kind", 0usize)).is_some());
        assert!(window.try_find(("midi-remove", 0usize)).is_some());
        window.click("midi-add", cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update") };
    let CueKind::Midi(midi) = &cue.kind else { panic!("a MIDI cue") };
    // The new one keeps the channel of the last.
    assert_eq!(midi.messages[1], jq_show::MidiMessage::ProgramChange { channel: 3, program: 0 });

    select(&store, &[osc_id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("select-osc-device").is_some());
        // No network devices yet: the link to create them.
        assert!(window.try_find("osc-create-devices").is_some());
        window.click("osc-add", cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update") };
    let CueKind::Osc(osc) = &cue.kind else { panic!("an OSC cue") };
    assert_eq!(osc.messages.len(), 1);
}

/// The button does not take the focus: the text typed in the second message is the second's, although it is the first
/// one now.
#[gpui_kit::test]
fn a_removed_message_leaves_the_text_typed_in_another(cx: &mut TestAppContext) {
    let mut osc = cue_of("1", serde_json::json!({ "type": "osc" }));
    if let CueKind::Osc(osc) = &mut osc.kind {
        osc.messages = ["/a", "/b", "/c"]
            .map(|address| jq_show::OscMessage { address: address.into(), args: Vec::new() })
            .to_vec();
    }
    let id = osc.id;
    let (window, store, rx) = harness(vec![osc], |_| {}, cx);
    select(&store, &[id], cx);
    type_left_of(window, ("osc-remove", 1usize), "7", cx);
    cx.update_window(window.into(), |_, window, cx| window.click(("osc-remove", 0usize), cx)).unwrap();
    blur(window, cx);
    let sent = updated(&rx);
    let CueKind::Osc(osc) = &sent.last().expect("an update").kind else { panic!("an OSC cue") };
    let left: Vec<_> =
        osc.messages.iter().map(|message| (message.address.as_str(), message.args.len())).collect();
    assert_eq!(left, [("/b", 1), ("/c", 0)]);
}
