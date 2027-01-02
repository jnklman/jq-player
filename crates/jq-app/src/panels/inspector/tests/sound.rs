//! Sound and playlist cues: files, range, vamps, marks, parts, items, level.

use super::*;

/// One sound cue: its file, range, loop, vamps and marks; "+ Vamp" and "+ Mark" add after the last one.
#[gpui_kit::test]
fn a_sound_cue_shows_its_file_range_vamps_and_marks(cx: &mut TestAppContext) {
    let cue = cue_of(
        "1",
        serde_json::json!({ "type": "sound", "file": "music/rain.wav", "end": 20.0, "marks": [2.0],
            "vamps": [{ "start": 4.0, "end": 8.0 }] }),
    );
    let id = cue.id;
    let info = CueInfo {
        file_duration: Some(30.0),
        cue_length: Some(30.0),
        missing: true,
        timing: vec![jq_show::TimingIssue::EndPastFile],
        ..CueInfo::default()
    };
    let (window, store, rx) = harness(vec![cue], |view| view.cue_info = HashMap::from([(id, info)]), cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        for id in ["sound-file-tip", "sound-replace", "vamp-add", "sound-mark-add"] {
            assert!(window.try_find(id).is_some(), "{id}");
        }
        assert!(window.try_find(row("file")).is_some());
        assert!(window.try_find(row(t!("sound_main.vamps"))).is_some());
        assert!(window.try_find(("vamp-remove", 0usize)).is_some());
        // With vamps the loop does not apply.
        assert!(window.try_find(row(t!("sound_main.loop_gap"))).is_none());
        assert!(window.try_find("select-others").is_some(), "other cues on start");
        window.click("vamp-add", cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert_eq!(sound.vamps.last(), Some(&jq_show::Vamp { start: 8.0, end: 12.0 }));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("sound-mark-add", cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert_eq!(sound.marks, Mark::jumps([2.0, 3.0]));
}

/// The waveform under the file: its handles once the peaks are read; dragging the end sends one update, a
/// double-click sets a mark, a plain click on a handle sends nothing; in show mode there are no handles.
#[gpui_kit::test]
fn the_waveform_drags_the_end_and_sets_marks(cx: &mut TestAppContext) {
    use crate::waveform::Stretch;
    use crate::waveform::peaks::{Load, Peaks};

    let cue =
        cue_of("1", serde_json::json!({ "type": "sound", "file": "rain.wav", "end": 20.0, "marks": [2.0] }));
    let id = cue.id;
    let info = CueInfo { file_duration: Some(40.0), file_version: 3, ..CueInfo::default() };
    let (window, store, rx) = harness(
        vec![cue],
        |view| {
            view.media_dir = "media".into();
            view.cue_info = HashMap::from([(id, info)]);
        },
        cx,
    );
    let peaks = Stretch { from: 0.0, to: 40.0, peaks: vec![0.5; 400] };
    cx.update(|cx| {
        Peaks::put(
            std::path::Path::new("media"),
            "rain.wav",
            3,
            crate::waveform::peaks::OVERVIEW_BUCKETS,
            Load::Ready(std::sync::Arc::new(peaks)),
            cx,
        )
    });
    select(&store, &[id], cx);
    let time_x = |area: gpui_kit::Bounds<gpui_kit::Pixels>, secs: f32| {
        // Inside the 1 px border.
        area.origin.x + px(1.0) + (area.size.width - px(2.0)) * (secs / 40.0)
    };
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("wave-start").label(), Some(t!("check.field.start").as_str()));
        assert_eq!(window.find("wave-end").label(), Some(t!("overrides.end").as_str()));
        assert!(window.try_find(("wave-mark", 0usize)).is_some());
        assert!(window.try_find("wave-expand").is_some());
        window.click("wave-end", cx);
    })
    .unwrap();
    assert!(updated(&rx).is_empty(), "a click on a handle moves nothing");
    cx.update_window(window.into(), |_, window, cx| {
        let area = window.find("waveform").bounds();
        let from = window.find("wave-end").bounds().center();
        window.drag(from, gpui_kit::point(time_x(area, 10.0), from.y), cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert!(sound.end.is_some_and(|end| (end - 10.0).abs() < 0.2), "{:?}", sound.end);
    assert_eq!(sound.marks, Mark::jumps([2.0]));
    cx.update_window(window.into(), |_, window, cx| {
        // In the middle: 20 s.
        window.double_click("waveform", cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert_eq!(sound.marks.len(), 2, "{:?}", sound.marks);
    assert!((sound.marks[1].at - 20.0).abs() < 0.2, "{:?}", sound.marks);
    // Show mode: the waveform shows, without handles or the hint.
    store.update(cx, |store, cx| {
        if let Some(show) = store.show.as_mut() {
            show.view.settings.show_mode = true;
        }
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("waveform").is_some());
        assert!(window.try_find("wave-start").is_none());
        assert!(window.try_find("wave-expand").is_none());
    })
    .unwrap();
}

/// A cue played backwards keeps its waveform the way round it is; it begins at the right, and the playhead runs to the
/// left.
#[gpui_kit::test]
fn a_cue_played_backwards_runs_to_the_left_on_its_waveform(cx: &mut TestAppContext) {
    use crate::waveform::Stretch;
    use crate::waveform::peaks::{Load, OVERVIEW_BUCKETS, Peaks};

    let cue = cue_of("1", serde_json::json!({ "type": "sound", "file": "rain.wav", "reversed": true }));
    let id = cue.id;
    let info = CueInfo { file_duration: Some(40.0), file_version: 3, ..CueInfo::default() };
    let (window, store, rx) = harness(
        vec![cue],
        |view| {
            view.media_dir = "media".into();
            view.cue_info = HashMap::from([(id, info)]);
        },
        cx,
    );
    let peaks = Load::Ready(std::sync::Arc::new(Stretch { from: 0.0, to: 40.0, peaks: vec![0.5; 400] }));
    cx.update(|cx| {
        Peaks::put(std::path::Path::new("media"), "rain.wav", 3, OVERVIEW_BUCKETS, peaks, cx);
    });
    select(&store, &[id], cx);
    let playhead = |progress: f32, cx: &mut TestAppContext| {
        store.update(cx, |store, cx| {
            store.state.active = vec![jq_core::ActiveState { cue: id, progress, ..Default::default() }];
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let area = window.find("waveform").bounds();
            (window.find("wave-playhead").bounds().center().x - area.left()) / area.size.width
        })
        .unwrap()
    };
    for progress in [0.0, 0.25, 1.0] {
        let at = playhead(progress, cx);
        assert!((at - (1.0 - progress)).abs() < 0.02, "{progress}: {at}");
    }
    cx.update_window(window.into(), |_, window, cx| {
        let area = window.find("waveform").bounds();
        let start = window.find("wave-start").bounds().center();
        assert!((start.x - area.right()).abs() < px(3.0), "{start:?}");
        // Half of it is past the waveform's side.
        let start = gpui_kit::point(start.x - px(3.0), start.y);
        window.drag(start, gpui_kit::point(area.left() + area.size.width * 0.75, start.y), cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert!((sound.start - 10.0).abs() < 0.2, "{}", sound.start);
}

/// A cue with parts: its waveform is its cue time (a dragged end lands there), and beside its volume how many parts it
/// has and their levels.
#[gpui_kit::test]
fn a_cue_with_parts_shows_them_in_cue_time_and_beside_its_volume(cx: &mut TestAppContext) {
    use crate::waveform::Stretch;
    use crate::waveform::peaks::{Load, Peaks};

    let cue = cue_of(
        "1",
        serde_json::json!({ "type": "sound", "file": "rain.wav", "end": 18.0, "parts": [
            { "from": 0, "to": 10 }, { "from": 20, "to": 25, "gain_db": -6 }, { "from": 30, "to": 35 },
        ] }),
    );
    let id = cue.id;
    let info =
        CueInfo { file_duration: Some(40.0), cue_length: Some(20.0), file_version: 3, ..CueInfo::default() };
    let (window, store, rx) = harness(
        vec![cue],
        |view| {
            view.media_dir = "media".into();
            view.cue_info = HashMap::from([(id, info)]);
        },
        cx,
    );
    let peaks = Stretch { from: 0.0, to: 40.0, peaks: vec![0.5; 400] };
    cx.update(|cx| {
        Peaks::put(
            std::path::Path::new("media"),
            "rain.wav",
            3,
            crate::waveform::peaks::OVERVIEW_BUCKETS,
            Load::Ready(std::sync::Arc::new(peaks)),
            cx,
        )
    });
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let area = window.find("waveform").bounds();
        let from = window.find("wave-end").bounds().center();
        // Three quarters of 20 s of cue time.
        let to = area.origin.x + px(1.0) + (area.size.width - px(2.0)) * 0.75;
        window.drag(from, gpui_kit::point(to, from.y), cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert!(sound.end.is_some_and(|end| (end - 15.0).abs() < 0.2), "{:?}", sound.end);
    cx.update_window(window.into(), |_, window, cx| {
        window.click("inspector-tab-sound", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        let levels = t!(
            "sound_tab.part_levels",
            from = crate::format::db(Some(-6.0)),
            to = crate::format::db(Some(0.0))
        );
        let summary = format!("{} · {levels}", t!("sound_tab.parts", count = 3));
        assert_eq!(window.find("sound-parts").value(), Some(summary.as_str()));
    })
    .unwrap();
}

/// A placeholder offers to choose a file; several sound cues share range, fades and loop only.
#[gpui_kit::test]
fn a_placeholder_chooses_a_file_and_several_share_the_range(cx: &mut TestAppContext) {
    let placeholder = cue_of("1", serde_json::json!({ "type": "sound" }));
    let (one, two) = (sound("2", "A", "main"), sound("3", "B", "main"));
    let ids = [placeholder.id, one.id, two.id];
    let (window, store, _rx) = harness(vec![placeholder, one, two], |_| {}, cx);
    select(&store, &ids[..1], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("sound-choose-file").is_some());
        assert!(window.try_find("sound-replace").is_none());
    })
    .unwrap();
    select(&store, &ids[1..], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(row("file")).is_none());
        assert!(window.try_find(row("range")).is_some());
        assert!(window.try_find(row(t!("sound_main.loop"))).is_some());
        assert!(window.try_find(row(t!("sound_main.vamps"))).is_none());
        assert!(window.try_find(row(t!("sound_main.marks"))).is_none());
    })
    .unwrap();
}

/// A playlist's items: a missing one is marked, moving one down swaps it with the next, and its own settings (of the
/// item as moved) open in a popover whose "like the playlist" takes them back.
#[gpui_kit::test]
fn a_playlist_moves_its_items_and_edits_their_own_settings(cx: &mut TestAppContext) {
    let list = cue_of(
        "1",
        serde_json::json!({ "type": "playlist", "items": [{ "file": "a.wav", "rate": 90.0 }, { "file": "b.wav" }] }),
    );
    let id = list.id;
    let info = CueInfo { missing_items: vec![false, true], ..CueInfo::default() };
    let (window, store, rx) = harness(vec![list], |view| view.cue_info = HashMap::from([(id, info)]), cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(("item-missing", 1usize)).is_some());
        assert!(window.try_find(("item-missing", 0usize)).is_none());
        assert!(window.try_find("playlist-add").is_some());
        assert!(window.try_find(row(t!("playlist.gap"))).is_some());
        assert!(window.try_find("select-shuffle").is_some());
        assert!(window.try_find(row(t!("playlist.at_end"))).is_some());
        window.click(("item-down", 0usize), cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Playlist(playlist) = &cue.kind else { panic!("a playlist") };
    let files: Vec<&str> = playlist.items.iter().map(|item| item.file.as_str()).collect();
    assert_eq!(files, ["b.wav", "a.wav"]);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("item-overrides", 1usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("item-overrides-panel").is_some());
        window.click("overrides-reset", cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Playlist(playlist) = &cue.kind else { panic!("a playlist") };
    assert!(playlist.items.iter().all(|item| !item.has_overrides()));
}

/// Each item opens its waveform, also in show mode; one whose file is missing cannot.
#[gpui_kit::test]
fn a_playlist_item_opens_its_waveform(cx: &mut TestAppContext) {
    let items =
        serde_json::json!([{ "file": "a.wav", "parts": [{ "from": 0, "to": 1 }] }, { "file": "b.wav" }]);
    let list = cue_of("1", serde_json::json!({ "type": "playlist", "items": items }));
    let id = list.id;
    let info = CueInfo { missing_items: vec![false, true], ..CueInfo::default() };
    let (window, store, _rx) = harness(
        vec![list],
        |view| {
            view.cue_info = HashMap::from([(id, info)]);
            view.settings.show_mode = true;
        },
        cx,
    );
    select(&store, &[id], cx);
    let opened = std::rc::Rc::new(std::cell::Cell::new(None));
    let _subscription = cx.update(|cx| {
        let opened = opened.clone();
        cx.subscribe(&store, move |_, event: &crate::store::StoreEvent, _| {
            if let crate::store::StoreEvent::OpenDialog(crate::dialogs::DialogKind::ItemWaveform(cue, item)) =
                event
            {
                opened.set(Some((*cue, *item)));
            }
        })
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let first = window.find(("item-waveform", 0usize));
        assert_eq!(first.label(), Some(t!("playlist.item_waveform", number = 1).as_str()));
        assert_ne!(first.disabled(), Some(true), "to listen in show mode");
        assert_eq!(window.find(("item-waveform", 1usize)).disabled(), Some(true), "its file is missing");
        window.click(("item-waveform", 0usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(opened.get(), Some((id, 0)));
}

/// The switch turns the cue round with its positions; a part set to play backwards stays set so.
#[gpui_kit::test]
fn the_sound_tab_plays_a_cue_backwards(cx: &mut TestAppContext) {
    let cue = cue_of("1", serde_json::json!({ "type": "sound", "file": "rain.wav", "start": 4.0 }));
    let id = cue.id;
    let info = CueInfo { file_duration: Some(40.0), ..CueInfo::default() };
    let (window, store, rx) = harness(vec![cue], |view| view.cue_info = HashMap::from([(id, info)]), cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-sound", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        window.click("switch-reversed", cx);
    })
    .unwrap();
    let ops = edits(&rx);
    let [EditOp::UpdateCue { cue }] = &ops[..] else { panic!("one edit: {ops:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert_eq!((sound.reversed, sound.start, sound.end), (true, 0.0, Some(36.0)));
}

#[gpui_kit::test]
fn the_sound_tab_sets_the_level_on_the_fader_and_normalizes(cx: &mut TestAppContext) {
    let cue = cue_of("1", serde_json::json!({ "type": "sound", "file": "rain.wav", "rate": 90.0 }));
    let id = cue.id;
    let loudness = jq_backend::session::FileLoudness {
        lufs: Some(-18.0),
        peak_db: Some(-1.0),
        suggested_db: Some(-5.0),
    };
    let info = CueInfo { loudness: vec![Some(loudness)], ..CueInfo::default() };
    let (window, store, rx) = harness(vec![cue], |view| view.cue_info = HashMap::from([(id, info)]), cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-sound", cx);
        window.render_frame(cx);
        window.render_frame(cx);
        for label in ["volume".to_owned(), t!("control.pan"), t!("control.rate"), t!("effect.transposition")]
        {
            assert!(window.try_find(row(&label)).is_some(), "{label}");
        }
        assert!(window.try_find(row("normalize")).is_some());
        assert!(window.try_find("switch-row-preserve_pitch").is_some());
        // Nothing to remove yet.
        assert_eq!(window.find("normalize-remove").disabled(), Some(true));
        window.click("normalize-cue", cx);
        // The middle of the fader is −10 dB at the default limits.
        window.within(row("volume")).click("slider", cx);
    })
    .unwrap();
    let ops = edits(&rx);
    assert!(ops.iter().any(|op| matches!(op, EditOp::Normalize { ids } if ids == &[id])), "{ops:?}");
    let levels: Vec<f64> = ops
        .iter()
        .filter_map(|op| match op {
            EditOp::UpdateCue { cue } => match &cue.kind {
                CueKind::Sound(sound) => Some(sound.volume_db),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(levels.last(), Some(&-10.0), "{levels:?}");
}

#[gpui_kit::test]
fn a_playlists_missing_file_shows_its_items(cx: &mut TestAppContext) {
    let list = cue_of("1", serde_json::json!({ "type": "playlist", "items": [{ "file": "a.wav" }] }));
    let id = list.id;
    let info = CueInfo { missing: true, missing_items: vec![true], ..CueInfo::default() };
    let (window, store, _rx) = harness(vec![list], |view| view.cue_info = HashMap::from([(id, info)]), cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("notice", 0usize), cx);
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    let shown = body(window, cx).read_with(cx, |body, _| body.reveal.map(|reveal| reveal.field));
    assert_eq!(shown, Some("files"));
}

/// A time typed in a vamp or mark stays when another is removed, and the removed one does not come back.
#[gpui_kit::test]
fn a_removed_vamp_or_mark_stays_removed(cx: &mut TestAppContext) {
    let cue = cue_of(
        "1",
        serde_json::json!({ "type": "sound", "file": "rain.wav", "marks": [1.0, 2.0, 3.0],
            "vamps": [{ "start": 4.0, "end": 8.0 }, { "start": 10.0, "end": 12.0 }] }),
    );
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |_| {}, cx);
    cx.simulate_window_resize(window.into(), size(px(900.0), px(1600.0)));
    select(&store, &[id], cx);
    type_left_of(window, ("vamp-remove", 1usize), "15", cx);
    cx.update_window(window.into(), |_, window, cx| window.click(("vamp-remove", 0usize), cx)).unwrap();
    blur(window, cx);
    let sent = updated(&rx);
    let CueKind::Sound(sound) = &sent.last().expect("an update").kind else { panic!("a sound cue") };
    assert_eq!(sound.vamps, [jq_show::Vamp { start: 10.0, end: 15.0 }]);

    type_left_of(window, "sound-mark-remove-1", "5", cx);
    cx.update_window(window.into(), |_, window, cx| window.click("sound-mark-remove-0", cx)).unwrap();
    blur(window, cx);
    let sent = updated(&rx);
    let CueKind::Sound(sound) = &sent.last().expect("an update").kind else { panic!("a sound cue") };
    assert_eq!(sound.marks, Mark::jumps([3.0, 5.0]));
}

/// The triggers of one cue: "+ Trigger" sets one, its cue is picked, its time and passes are typed, and it is removed; each
/// is one edit, and the marks to jump to stay. Several cues show none, and in show mode nothing can be changed.
#[gpui_kit::test]
fn triggers_are_edited_in_the_inspector(cx: &mut TestAppContext) {
    let kind = |marks: Vec<Mark>| serde_json::json!({ "type": "sound", "file": "rain.wav", "loop": "forever", "marks": marks });
    let music = cue_of("1", kind(vec![Mark::jump(2.0), Mark::trigger(4.0, None)]));
    let (id, lights) = (music.id, wait("2"));
    let target = lights.id;
    let rig = rig(vec![music, lights], &[], cx);
    let store = rig.store.clone();
    cx.simulate_window_resize(rig.window.into(), size(px(900.0), px(1600.0)));
    in_window(&rig, cx, |window, _| assert!(window.try_find("trigger-add").is_none(), "several cues"));
    select(&store, &[id], cx);
    // The one update sent, as the show has it from then on.
    let edited = |rig: &Rig, cx: &mut TestAppContext| -> Vec<Mark> {
        let sent = rig.sent(cx);
        let [Sent::Edit(op)] = sent.as_slice() else { panic!("one edit, not {}", sent.len()) };
        let EditOp::UpdateCue { cue } = &**op else { panic!("an update") };
        let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
        sound.marks.clone()
    };
    in_window(&rig, cx, |window, cx| {
        window.render_frame(cx);
        window.click("trigger-add", cx);
    });
    let marks = edited(&rig, cx);
    assert_eq!(marks.iter().map(|mark| mark.at).collect::<Vec<_>>(), [2.0, 4.0, 5.0]);
    assert!(marks[2].as_trigger().is_some());

    in_window(&rig, cx, |window, cx| window.click(("trigger-starts", 0usize), cx));
    in_window(&rig, cx, |window, cx| window.click(("menu-item", 0usize), cx));
    let marks = edited(&rig, cx);
    assert_eq!(crate::triggers::linked(marks[1].as_trigger().unwrap()), Some(target));

    let mut typed = |name: String, text: &str| {
        crate::testing::type_into_field(rig.window, &name, text, cx);
        in_window(&rig, cx, |window, cx| window.press("enter", cx));
        frame(rig.window, cx);
        cx.run_until_parked();
        edited(&rig, cx)
    };
    let marks = typed(t!("triggers.time", number = 1), "9");
    assert_eq!(marks.iter().map(|mark| mark.at).collect::<Vec<_>>(), [2.0, 5.0, 9.0]);
    let passes = |mark: &Mark| mark.as_trigger().unwrap().passes.to_string();
    let marks = typed(t!("triggers.passes"), "3,1");
    assert_eq!([passes(&marks[1]), passes(&marks[2])], ["1, 3", ""]);

    in_window(&rig, cx, |window, cx| window.click(("trigger-remove", 0usize), cx));
    let marks = edited(&rig, cx);
    assert_eq!(marks.iter().map(Mark::is_jump).collect::<Vec<_>>(), [true, false]);
    assert_eq!(marks[1].at, 9.0);

    store.update(cx, |store, cx| {
        if let Some(show) = store.show.as_mut() {
            show.view.settings.show_mode = true;
        }
        cx.notify();
    });
    in_window(&rig, cx, |window, cx| {
        window.render_frame(cx);
        for id in [
            ElementId::from("trigger-add"),
            ("trigger-starts", 0usize).into(),
            ("trigger-remove", 0usize).into(),
        ] {
            assert_eq!(window.find(id).disabled(), Some(true));
        }
    });
}

/// The own cue of a trigger has no number, but says whose it is. Its trigger offers "Edit", in show mode too, and any
/// trigger a new cue.
#[gpui_kit::test]
fn the_own_cue_of_a_trigger_is_told_as_such(cx: &mut TestAppContext) {
    use gpui_kit::test::TestQueryExt;
    use jq_show::CueStart;
    let own = wait("");
    let id = own.id;
    let marks = vec![Mark::trigger(4.0, Some(CueStart::Own(Box::new(own)))), Mark::trigger(5.0, None)];
    let music = cue_of("1", serde_json::json!({ "type": "sound", "file": "rain.wav", "marks": marks }));
    let target = music.id;
    let rig = rig(vec![music], &[], cx);
    select(&rig.store, &[target], cx);
    cx.simulate_window_resize(rig.window.into(), size(px(900.0), px(1600.0)));
    let buttons = |rig: &Rig, cx: &mut TestAppContext| {
        in_window(rig, cx, |window, cx| {
            window.render_frame(cx);
            let disabled = |window: &mut Window, id: &'static str, number: usize| {
                window.try_find((id, number)).map(|found| found.disabled() == Some(true))
            };
            [1, 2].map(|number| {
                (disabled(window, "own-cue-new", number), disabled(window, "own-cue-edit", number))
            })
        })
    };
    assert_eq!(buttons(&rig, cx), [(Some(false), Some(false)), (Some(false), None)]);
    rig.store.update(cx, |store, cx| {
        if let Some(show) = store.show.as_mut() {
            show.view.settings.show_mode = true;
        }
        cx.notify();
    });
    assert_eq!(buttons(&rig, cx), [(Some(true), Some(false)), (Some(true), None)]);

    let store = rig.store.clone();
    let window = cx.add_window(|window, cx| Inspector::pinned(store, id, window, cx));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("trigger-of").is_some());
        assert!(window.find_all_by_label(&t!("header_cue.number")).is_empty());
    })
    .unwrap();
}
