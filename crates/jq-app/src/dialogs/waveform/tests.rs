//! The waveform dialog, driven in a window.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    Bounds, Modifiers, PinchEvent, Pixels, PlatformInput, ScrollDelta, ScrollEvent, TestAppContext,
    WindowHandle, point,
};

use super::*;
use crate::model::{CueInfo, View};
use crate::waveform::Stretch;
use crate::waveform::peaks::Load;

mod triggers;

/// For the tests of the dialog over it.
impl WaveformDialog {
    pub(in crate::dialogs) fn select_mark(&self, i: usize, cx: &mut Context<Self>) {
        self.select(Selection::Mark(i), cx);
    }

    pub(in crate::dialogs) fn marks(&self) -> &[Mark] {
        &self.draft.marks
    }

    pub(in crate::dialogs) fn press_done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply(window, cx);
    }
}

/// The dialog on a sound cue of 40 s with an end fade, its peaks read.
fn dialog(
    cx: &mut TestAppContext,
    show_mode: bool,
) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId) {
    let kind = serde_json::json!({ "type": "sound", "file": "rain.wav", "end_fade": true, "fade_out": 2.0 });
    dialog_of(cx, show_mode, kind)
}

/// The dialog on a sound cue of 40 s with 0–10, 20–30 and 30–40 s of the file as its parts.
fn dialog_with_parts(
    cx: &mut TestAppContext,
    show_mode: bool,
) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId) {
    let kind = serde_json::json!({
        "type": "sound",
        "file": "rain.wav",
        "parts": [{ "from": 0, "to": 10 }, { "from": 20, "to": 30 }, { "from": 30, "to": 40 }],
    });
    dialog_of(cx, show_mode, kind)
}

fn dialog_of(
    cx: &mut TestAppContext,
    show_mode: bool,
    kind: serde_json::Value,
) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId) {
    dialog_and(cx, show_mode, kind, |_| Vec::new())
}

/// [`dialog_of`] with the cues `others` gives (for the id of the sound cue) after it in the show.
fn dialog_and(
    cx: &mut TestAppContext,
    show_mode: bool,
    kind: serde_json::Value,
    others: impl FnOnce(CueId) -> Vec<Cue>,
) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId) {
    let cue = Cue::new(serde_json::from_value(kind).unwrap());
    let id = cue.id;
    let mut view = View { media_dir: "media".into(), ..View::default() };
    view.show.cues = std::iter::once(cue).chain(others(id)).collect();
    view.settings.show_mode = show_mode;
    view.settings.preview_channel = Some(1);
    view.cue_info.insert(id, CueInfo { file_duration: Some(40.0), file_version: 1, ..CueInfo::default() });
    let (store, rx) = crate::testing::store_of(view, cx);
    let peaks = Stretch { from: 0.0, to: 40.0, peaks: vec![0.5; 8000] };
    cx.update(|cx| {
        Peaks::put(std::path::Path::new("media"), "rain.wav", 1, 8000, Load::Ready(Arc::new(peaks)), cx)
    });
    let window = cx.add_window(|_, cx| WaveformDialog::new(store, WeakEntity::new_invalid(), id, None, cx));
    cx.update_window(window.into(), |_, window, cx| {
        // The first frame lays the timeline out, the second places what is on it.
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    (window, rx, id)
}

/// The middle of the source file's lane, from the lanes' top.
const FILE_LANE_MIDDLE: f32 = 22.0;

/// Window x of `secs` on the whole file's timeline.
fn x_of(area: Bounds<Pixels>, secs: f32) -> Pixels {
    area.origin.x + area.size.width * (secs / 40.0)
}

/// Window x of cue time `secs` on the timeline of a cue `length` seconds long.
fn x_in(area: Bounds<Pixels>, secs: f32, length: f32) -> Pixels {
    area.origin.x + area.size.width * (secs / length)
}

fn parts(window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext) -> Vec<(f64, f64)> {
    let parts = window.read_with(cx, |dialog, _| dialog.draft.parts.clone()).unwrap();
    parts
        .iter()
        .map(|part| {
            part.range(40.0)
                .map(|(from, to)| ((from * 100.0).round() / 100.0, (to * 100.0).round() / 100.0))
                .unwrap()
        })
        .collect()
}

fn selected(window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext) -> Option<usize> {
    window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).selected()).unwrap()
}

fn selection(window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext) -> Selection {
    window.read_with(cx, |dialog, cx| dialog.selection(cx)).unwrap()
}

fn select(window: WindowHandle<WaveformDialog>, selection: Selection, cx: &mut TestAppContext) {
    window.update(cx, |dialog, _, cx| dialog.select(selection, cx)).unwrap();
    // The second frame has the fields of what was selected in the first.
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
}

/// Clicks what has the id `id`.
fn click(window: WindowHandle<WaveformDialog>, id: impl Into<gpui_kit::ElementId>, cx: &mut TestAppContext) {
    let id = id.into();
    cx.update_window(window.into(), |_, window, cx| {
        window.click(id, cx);
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
}

fn shows(
    window: WindowHandle<WaveformDialog>,
    id: impl Into<gpui_kit::ElementId>,
    cx: &mut TestAppContext,
) -> bool {
    let id = id.into();
    cx.update_window(window.into(), |_, window, _| window.try_find(id).is_some()).unwrap()
}

/// Drags across the waveform of a cue `length` seconds long.
fn drag_section(
    window: WindowHandle<WaveformDialog>,
    from: f32,
    to: f32,
    length: f32,
    cx: &mut TestAppContext,
) {
    cx.update_window(window.into(), |_, window, cx| {
        let area = window.find("timeline").bounds();
        let y = area.center().y;
        window.drag(point(x_in(area, from, length), y), point(x_in(area, to, length), y), cx);
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
}

/// The two times of the selected section.
fn section(window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext) -> (f64, f64) {
    match selection(window, cx) {
        Selection::Section { from, to } => (from, to),
        other => panic!("a section, not {other:?}"),
    }
}

fn press(window: WindowHandle<WaveformDialog>, key: PlayerKey, cx: &mut TestAppContext) {
    window.update(cx, |dialog, window, cx| dialog.player(key, window, cx)).unwrap();
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
}

fn updates(rx: &Receiver<Request>) -> Vec<Cue> {
    rx.try_iter()
        .filter_map(|request| match request {
            Request::UpdateCue(cue, ..) => Some(*cue),
            _ => None,
        })
        .collect()
}

/// A fade handle dragged goes into the draft only; undo and redo step through it; "Done" sends it as one edit.
#[gpui_kit::test]
fn a_dragged_fade_is_undone_and_applied_once(cx: &mut TestAppContext) {
    let (window, rx, _) = dialog(cx, false);
    cx.update_window(window.into(), |_, window, cx| {
        for id in ["timeline-start", "timeline-end", "timeline-fade-in", "timeline-fade-out", "wave-play"] {
            assert!(window.try_find(id).is_some(), "{id}");
        }
        let area = window.find("timeline").bounds();
        let from = window.find("timeline-fade-in").bounds().center();
        window.drag(from, point(from.x + area.size.width * 0.1, from.y), cx);
    })
    .unwrap();
    let fade_in = |cx: &mut TestAppContext| window.read_with(cx, |dialog, _| dialog.draft.fade_in).unwrap();
    assert!((fade_in(cx) - 4.0).abs() < 0.1, "{}", fade_in(cx));
    assert!(updates(&rx).is_empty(), "only the draft");
    window.update(cx, |dialog, window, cx| dialog.undo(false, window, cx)).unwrap();
    assert_eq!(fade_in(cx), 0.0);
    window.update(cx, |dialog, window, cx| dialog.undo(true, window, cx)).unwrap();
    assert!((fade_in(cx) - 4.0).abs() < 0.1);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("dialog-apply", cx);
    })
    .unwrap();
    let sent = updates(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert!((sound.fade_in - 4.0).abs() < 0.1);
    assert_eq!(sound.fade_out, 2.0);
}

/// A click places the cursor; the crosshair sets the start there; Space plays from it; the zoom doubles.
#[gpui_kit::test]
fn the_cursor_sets_the_start_and_space_plays_from_it(cx: &mut TestAppContext) {
    let (window, rx, id) = dialog(cx, false);
    cx.update_window(window.into(), |_, window, cx| {
        let area = window.find("timeline").bounds();
        window.click_at("timeline", point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0), cx);
        window.render_frame(cx);
        window.click("wf-start-here-button", cx);
    })
    .unwrap();
    let (cursor, start) =
        window.read_with(cx, |dialog, cx| (dialog.timeline.read(cx).cursor(), dialog.draft.start)).unwrap();
    let cursor = cursor.expect("a cursor");
    assert!((cursor - 10.0).abs() < 0.1, "{cursor}");
    assert_eq!(start, cursor);
    rx.try_iter().for_each(drop);
    window.update(cx, |dialog, window, cx| dialog.player(PlayerKey::Play, window, cx)).unwrap();
    let played: Vec<_> = rx
        .try_iter()
        .filter_map(|request| match request {
            Request::PreviewDraft(cue, _, at, until) => Some((cue, at, until)),
            _ => None,
        })
        .collect();
    assert_eq!(played, [(id, cursor, None)]);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("wave-zoom-in-button", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).zoom()).unwrap(), 2.0);
}

/// Zoomed in, a wheel's notch glides sideways; Ctrl+wheel and a pinch zoom, the time under the pointer staying.
/// A finger drags the handles and the scrollbar; elsewhere on the waveform it scrolls or pinches.
#[gpui_kit::test]
fn handles_and_scrollbar_take_a_finger(cx: &mut TestAppContext) {
    for show_mode in [false, true] {
        let (window, _rx, _) = dialog(cx, show_mode);
        cx.update_window(window.into(), |_, window, _| {
            let area = window.find("timeline").bounds();
            match window.try_find("timeline-start") {
                Some(start) => assert!(!show_mode && window.takes_touch_drag(start.bounds().center())),
                None => assert!(show_mode, "locked in show mode"),
            }
            assert!(!window.takes_touch_drag(area.center()));
        })
        .unwrap();
        window
            .update(cx, |dialog, _, cx| {
                dialog.timeline.update(cx, |timeline, cx| timeline.set_zoom(4.0, None, cx))
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.hover("timeline", cx);
            window.render_frame(cx);
            let bar = window.find("timeline-scrollbar").bounds();
            assert!(window.takes_touch_drag(bar.center()));
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn the_wheel_scrolls_and_a_pinch_zooms(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog(cx, false);
    let area = cx.update_window(window.into(), |_, window, _| window.find("timeline").bounds()).unwrap();
    let at = point(x_of(area, 10.0), area.center().y);
    let send = |cx: &mut TestAppContext, event: PlatformInput| {
        cx.update_window(window.into(), |_, window, cx| {
            window.dispatch_event(event, cx);
            window.render_frame(cx);
        })
        .unwrap();
    };
    let wheel = |lines: f32, modifiers: Modifiers| {
        PlatformInput::Scroll(ScrollEvent {
            position: at,
            delta: ScrollDelta::Lines(point(0.0, lines)),
            modifiers,
            ..Default::default()
        })
    };
    let pinch = |delta: f32| PlatformInput::Pinch(PinchEvent { position: at, delta, ..Default::default() });
    let zoom =
        |cx: &mut TestAppContext| window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).zoom()).unwrap();
    // The cursor a click at the pointer sets: the time there.
    let time = |cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.click_at("timeline", at - area.origin, cx);
            window.render_frame(cx);
        })
        .unwrap();
        window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).cursor()).unwrap().expect("a cursor")
    };

    send(cx, wheel(-3.0, Modifiers::default()));
    assert_eq!(zoom(cx), 1.0);
    send(cx, pinch(1.0));
    assert!((zoom(cx) - 2.0).abs() < 1e-6, "{}", zoom(cx));
    assert!((time(cx) - 10.0).abs() < 0.1, "{}", time(cx));

    send(cx, wheel(-3.0, Modifiers::default()));
    std::thread::sleep(crate::widgets::WHEEL_GLIDE * 2);
    cx.update_window(window.into(), |_, window, cx| {
        window.refresh();
        window.render_frame(cx);
    })
    .unwrap();
    assert!(time(cx) > 10.5, "later in the file: {}", time(cx));

    send(cx, pinch(-0.5));
    assert!((zoom(cx) - 1.0).abs() < 1e-6, "{}", zoom(cx));
    send(cx, wheel(3.0, Modifiers::control()));
    assert!(zoom(cx) > 1.0);
}

/// I, O and M set the start, the end and a mark at the cursor; nothing in show mode, nor without a cursor.
#[gpui_kit::test]
fn the_keys_set_times_at_the_cursor(cx: &mut TestAppContext) {
    for show_mode in [false, true] {
        let (window, _rx, _) = dialog(cx, show_mode);
        let press = |key: PlayerKey, cx: &mut TestAppContext| {
            window.update(cx, |dialog, window, cx| dialog.player(key, window, cx)).unwrap();
            window.read_with(cx, |dialog, _| dialog.draft.clone()).unwrap()
        };
        let click = |secs: f32, cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                let area = window.find("timeline").bounds();
                let at = point(x_of(area, secs) - area.origin.x, area.size.height / 2.0);
                window.click_at("timeline", at, cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        let before = press(PlayerKey::Mark, cx);
        assert!(before.marks.is_empty(), "no cursor");
        click(10.0, cx);
        press(PlayerKey::Start, cx);
        click(20.0, cx);
        press(PlayerKey::Mark, cx);
        let times = press(PlayerKey::End, cx);
        if show_mode {
            assert_eq!(times, before);
            continue;
        }
        assert!((times.start - 10.0).abs() < 0.1, "{times:?}");
        assert!(times.end.is_some_and(|end| (end - 20.0).abs() < 0.1), "{times:?}");
        assert_eq!(times.marks, Mark::jumps([times.end.unwrap()]));
    }
}

/// Show mode: no handles, nothing changes, the file still plays.
#[gpui_kit::test]
fn show_mode_only_plays(cx: &mut TestAppContext) {
    let (window, rx, _) = dialog(cx, true);
    cx.update_window(window.into(), |_, window, cx| {
        assert!(window.try_find("timeline-start").is_none());
        assert!(window.try_find("wave-play").is_some());
        let area = window.find("timeline").bounds();
        window.click_at("timeline", point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0), cx);
        window.render_frame(cx);
        window.click("wf-start-here-button", cx);
        window.click("dialog-apply", cx);
    })
    .unwrap();
    assert_eq!(window.read_with(cx, |dialog, _| dialog.draft.start).unwrap(), 0.0);
    assert!(updates(&rx).is_empty());
}

/// A time still being typed goes with "Done".
#[gpui_kit::test]
fn done_takes_the_time_being_typed(cx: &mut TestAppContext) {
    let (window, rx, _) = dialog(cx, false);
    crate::testing::type_into_field(window, &t!("wave.start_s"), "5", cx);
    cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
    let sent = updates(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert_eq!(sound.start, 5.0);
}

/// A vamp stays selected wherever a typed start sorts it to: "Remove vamp" takes that one, and its section stays
/// selected.
#[gpui_kit::test]
fn a_vamp_is_removed_with_the_time_typed_in_it(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog(cx, false);
    window
        .update(cx, |dialog, _, cx| {
            dialog.draft.vamps = vec![Vamp { start: 4.0, end: 8.0 }, Vamp { start: 10.0, end: 12.0 }];
            cx.notify();
        })
        .unwrap();
    select(window, Selection::Vamp(1), cx);
    // Typed so that the second vamp comes before the first.
    crate::testing::type_into_field(window, &t!("sound_main.vamp_start", number = 2), "2", cx);
    click(window, "wf-vamp-remove-button", cx);
    assert_eq!(draft(window, cx).vamps, [Vamp { start: 4.0, end: 8.0 }]);
    assert_eq!(section(window, cx), (2.0, 12.0));
}

/// A vamp's play button plays its loop point in the draft, also in show mode; the vamp is the one whose time was
/// just typed, wherever it sorts to.
#[gpui_kit::test]
fn a_vamp_plays_its_loop_point(cx: &mut TestAppContext) {
    for show_mode in [false, true] {
        let (window, rx, id) = dialog(cx, show_mode);
        window
            .update(cx, |dialog, _, cx| {
                dialog.draft.vamps = vec![Vamp { start: 4.0, end: 8.0 }, Vamp { start: 10.0, end: 12.0 }];
                cx.notify();
            })
            .unwrap();
        select(window, Selection::Vamp(1), cx);
        if !show_mode {
            // Typed so that the second vamp comes before the first.
            crate::testing::type_into_field(window, &t!("sound_main.vamp_start", number = 2), "2", cx);
        }
        rx.try_iter().for_each(drop);
        cx.update_window(window.into(), |_, window, cx| window.click("wf-vamp-play-button", cx)).unwrap();
        cx.run_until_parked();
        let played: Vec<_> = rx
            .try_iter()
            .filter_map(|request| match request {
                Request::PreviewVamp(cue, sound, vamp, lead) => Some((cue, sound.vamps.len(), vamp, lead)),
                _ => None,
            })
            .collect();
        let vamp = if show_mode { Vamp { start: 10.0, end: 12.0 } } else { Vamp { start: 2.0, end: 12.0 } };
        assert_eq!(played, [(id, 2, vamp, LOOP_LEAD)], "show mode: {show_mode}");
    }
}

/// S splits where the cursor is (the first cut first), Ctrl+D copies the selected part, Alt+arrows move it,
/// Delete removes it; undo and redo step through it; the preview plays the draft; "Done" sends the parts once.
#[gpui_kit::test]
fn the_keys_split_copy_move_and_remove_parts(cx: &mut TestAppContext) {
    let (window, rx, id) = dialog(cx, false);
    cx.update_window(window.into(), |_, window, cx| {
        assert!(window.try_find("wf-part-remove-button").is_none(), "no parts yet");
        let area = window.find("timeline").bounds();
        window.click_at("timeline", point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0), cx);
        window.render_frame(cx);
    })
    .unwrap();
    press(window, PlayerKey::Split, cx);
    assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0)]);
    assert_eq!(selected(window, cx), Some(1), "the part after the split");
    cx.update_window(window.into(), |_, window, _| {
        for id in ["timeline-part-start", "timeline-part-end"] {
            assert!(window.try_find(id).is_some(), "{id}");
        }
        assert!(window.try_find(("timeline-part", 1usize)).is_some());
    })
    .unwrap();
    press(window, PlayerKey::Duplicate, cx);
    assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0), (10.0, 40.0)]);
    assert_eq!(selected(window, cx), Some(2));
    cx.update_window(window.into(), |_, window, cx| window.click(("timeline-part", 0usize), cx)).unwrap();
    assert_eq!(selected(window, cx), Some(0), "selected on its lane");
    press(window, PlayerKey::Later, cx);
    assert_eq!(parts(window, cx), [(10.0, 40.0), (0.0, 10.0), (10.0, 40.0)]);
    assert_eq!(selected(window, cx), Some(1));
    press(window, PlayerKey::Earlier, cx);
    press(window, PlayerKey::Earlier, cx);
    assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0), (10.0, 40.0)], "not before the first");
    press(window, PlayerKey::Remove, cx);
    assert_eq!(parts(window, cx), [(10.0, 40.0), (10.0, 40.0)]);
    window.update(cx, |dialog, window, cx| dialog.undo(false, window, cx)).unwrap();
    assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0), (10.0, 40.0)]);
    window.update(cx, |dialog, window, cx| dialog.undo(true, window, cx)).unwrap();
    assert_eq!(parts(window, cx), [(10.0, 40.0), (10.0, 40.0)]);

    rx.try_iter().for_each(drop);
    press(window, PlayerKey::Play, cx);
    let draft = window.read_with(cx, |dialog, _| dialog.draft.parts.clone()).unwrap();
    let played: Vec<_> = rx
        .try_iter()
        .filter_map(|request| match request {
            Request::PreviewDraft(cue, sound, _, _) => Some((cue, sound.parts)),
            _ => None,
        })
        .collect();
    assert_eq!(played, [(id, draft.clone())], "the draft plays");
    cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
    let sent = updates(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert_eq!(sound.parts, draft);
}

/// A part is turned round, and its button says what it does next, also in a cue played backwards as a whole.
#[gpui_kit::test]
fn a_part_is_reversed_and_played_forwards_again(cx: &mut TestAppContext) {
    let offers = |window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext| {
        let label = |window: &mut Window| window.find("wf-part-reverse-button").label().map(str::to_owned);
        cx.update_window(window.into(), |_, window, _| label(window)).unwrap().unwrap()
    };
    let (backwards, forwards) = (t!("wave.play_backwards"), t!("wave.play_forwards"));
    let (window, _rx, _) = dialog_with_parts(cx, false);
    select(window, Selection::Part(1), cx);
    assert_eq!(offers(window, cx), backwards);
    click(window, "wf-part-reverse-button", cx);
    assert_eq!(draft(window, cx).parts[1], jq_show::Part::file(20.0, 30.0).reversed(true));
    assert_eq!((selected(window, cx), offers(window, cx)), (Some(1), forwards.clone()));
    click(window, "wf-part-reverse-button", cx);
    assert_eq!(draft(window, cx).parts[1], jq_show::Part::file(20.0, 30.0));

    let kind = serde_json::json!({
        "type": "sound", "file": "rain.wav", "reversed": true,
        "parts": [{ "from": 0, "to": 10 }, { "from": 20, "to": 30, "reversed": true }],
    });
    let (window, rx, _) = dialog_of(cx, false, kind);
    select(window, Selection::Part(0), cx);
    assert_eq!(offers(window, cx), backwards);
    select(window, Selection::Part(1), cx);
    assert_eq!(offers(window, cx), forwards);
    click(window, "wf-part-reverse-button", cx);
    cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
    let sent = updates(&rx);
    let CueKind::Sound(sound) = &sent[0].kind else { panic!("a sound cue") };
    assert!(sound.reversed && sound.parts.iter().all(|part| !part.is_reversed()));
}

/// A cue played backwards stays the way round it is set: its time runs from right to left, for what is drawn and for the
/// pointer, zoomed in as well.
#[gpui_kit::test]
fn a_reversed_cue_runs_from_right_to_left(cx: &mut TestAppContext) {
    let kind = serde_json::json!({
        "type": "sound", "file": "rain.wav", "reversed": true, "start": 4.0,
        "parts": [{ "from": 30, "to": 40 }, { "from": 0, "to": 30 }],
    });
    let (window, _rx, _) = dialog_of(cx, false, kind);
    let near = |a: Pixels, b: Pixels| assert!((a - b).abs() < px(3.0), "{a} {b}");
    cx.update_window(window.into(), |_, window, cx| {
        let area = window.find("timeline").bounds();
        // What is heard first is the end of the file, at the right.
        let first = window.find(("timeline-part", 0usize)).bounds();
        near(first.left(), x_of(area, 30.0));
        near(first.right(), x_of(area, 40.0));
        let start = window.find("timeline-start").bounds();
        near(start.center().x, x_of(area, 36.0) - px(3.5));
        window.drag(start.center(), point(start.center().x - area.size.width * 0.1, start.center().y), cx);
    })
    .unwrap();
    assert!((draft(window, cx).start - 8.0).abs() < 0.1, "{}", draft(window, cx).start);
    // A section dragged across the waveform at 10 to 20 s of the file.
    drag_section(window, 10.0, 20.0, 40.0, cx);
    let (from, to) = section(window, cx);
    assert!((from - 20.0).abs() < 0.2 && (to - 30.0).abs() < 0.2, "{from} {to}");
    // A part dragged to the left goes later.
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let area = window.find("timeline").bounds();
        let from = window.find(("timeline-part", 0usize)).bounds().center();
        window.drag(from, point(x_of(area, 1.0), from.y), cx);
    })
    .unwrap();
    assert_eq!(parts(window, cx), [(0.0, 30.0), (30.0, 40.0)]);
    // Zoomed in around a place, what is there stays there.
    window
        .update(cx, |dialog, _, cx| {
            dialog.timeline.update(cx, |timeline, cx| timeline.set_zoom(4.0, None, cx));
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let area = window.find("timeline").bounds();
        let join = window.find(("timeline-part", 0usize)).bounds().left();
        near(join, area.center().x + area.size.width * 4.0 * (10.0 / 40.0 - 0.5));
    })
    .unwrap();
}

/// A reversed cue is cut where it is heard, without parts as well.
#[gpui_kit::test]
fn a_reversed_cue_is_cut_as_it_is_heard(cx: &mut TestAppContext) {
    let kind = serde_json::json!({ "type": "sound", "file": "rain.wav", "reversed": true });
    let (window, _rx, _) = dialog_of(cx, false, kind);
    select(window, Selection::Section { from: 0.0, to: 10.0 }, cx);
    click(window, "wf-section-part-button", cx);
    assert_eq!(parts(window, cx), [(30.0, 40.0), (0.0, 30.0)]);
}

/// A part dragged by its block goes to the join nearest the pointer; an edge dragged trims it.
#[gpui_kit::test]
fn parts_move_by_their_block_and_trim_by_their_edges(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog_with_parts(cx, false);
    cx.update_window(window.into(), |_, window, cx| {
        let area = window.find("timeline").bounds();
        let from = window.find(("timeline-part", 0usize)).bounds().center();
        window.drag(from, point(x_in(area, 29.0, 30.0), from.y), cx);
    })
    .unwrap();
    assert_eq!(parts(window, cx), [(20.0, 30.0), (30.0, 40.0), (0.0, 10.0)]);
    assert_eq!(selected(window, cx), Some(2));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let area = window.find("timeline").bounds();
        let from = window.find("timeline-part-start").bounds().center();
        window.drag(from, point(from.x + area.size.width * 0.1, from.y), cx);
    })
    .unwrap();
    let trimmed = parts(window, cx);
    assert!((trimmed[2].0 - 3.0).abs() < 0.1, "{trimmed:?}");
    assert_eq!(trimmed[..2], [(20.0, 30.0), (30.0, 40.0)]);
}

/// The keys that change something wait while a part is dragged by its block as well.
#[gpui_kit::test]
fn the_keys_change_nothing_while_a_part_is_dragged(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog_with_parts(cx, false);
    let before = parts(window, cx);
    let button = gpui_kit::MouseButton::Left;
    let there = cx
        .update_window(window.into(), |_, window, cx| {
            let area = window.find("timeline").bounds();
            let from = window.find(("timeline-part", 0usize)).bounds().center();
            let there = point(x_in(area, 29.0, 30.0), from.y);
            let down =
                gpui_kit::MouseDownEvent { button, position: from, click_count: 1, ..Default::default() };
            window.dispatch_event(PlatformInput::MouseDown(down), cx);
            window.render_frame(cx);
            let moved = gpui_kit::MouseMoveEvent {
                position: there,
                pressed_button: Some(button),
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::MouseMove(moved), cx);
            window.render_frame(cx);
            there
        })
        .unwrap();
    for key in [PlayerKey::Split, PlayerKey::Mark, PlayerKey::Start] {
        press(window, key, cx);
        assert_eq!(parts(window, cx), before);
    }
    cx.update_window(window.into(), |_, window, cx| {
        let up = gpui_kit::MouseUpEvent { button, position: there, click_count: 1, ..Default::default() };
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
    })
    .unwrap();
    assert_eq!(parts(window, cx), [(20.0, 30.0), (30.0, 40.0), (0.0, 10.0)]);
}

/// A stretch dragged across the file lane is inserted at the cursor.
#[gpui_kit::test]
fn a_stretch_of_the_file_goes_in_at_the_cursor(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog_with_parts(cx, false);
    click(window, "wave-file-lane", cx);
    cx.update_window(window.into(), |_, window, cx| {
        let area = window.find("timeline").bounds();
        window.click_at(
            "timeline",
            point(x_in(area, 5.0, 30.0) - area.origin.x, area.size.height * 0.55),
            cx,
        );
        window.render_frame(cx);
        let lane = area.origin.y + px(FILE_LANE_MIDDLE);
        window.drag(point(x_in(area, 12.0, 40.0), lane), point(x_in(area, 16.0, 40.0), lane), cx);
        window.render_frame(cx);
        assert!(window.try_find("timeline-pick").is_some());
        window.click("wf-insert-button", cx);
    })
    .unwrap();
    let inserted = parts(window, cx);
    assert_eq!(inserted.len(), 5, "{inserted:?}");
    assert_eq!((inserted[0], inserted[2], inserted[3]), ((0.0, 5.0), (5.0, 10.0), (20.0, 30.0)));
    assert!((inserted[1].0 - 12.0).abs() < 0.1 && (inserted[1].1 - 16.0).abs() < 0.1, "{inserted:?}");
    assert_eq!(selected(window, cx), Some(1));
}

/// Show mode: the parts show and can be selected and played, but nothing changes.
#[gpui_kit::test]
fn show_mode_leaves_the_parts_alone(cx: &mut TestAppContext) {
    let (window, rx, _) = dialog_with_parts(cx, true);
    cx.update_window(window.into(), |_, window, cx| {
        window.click(("timeline-part", 1usize), cx);
        window.render_frame(cx);
        assert!(window.try_find("wf-part-play-button").is_some());
        assert!(window.try_find("timeline-part-start").is_none(), "no edges to drag");
        let area = window.find("timeline").bounds();
        let from = window.find(("timeline-part", 1usize)).bounds().center();
        window.drag(from, point(x_in(area, 1.0, 30.0), from.y), cx);
    })
    .unwrap();
    for key in [PlayerKey::Split, PlayerKey::Remove, PlayerKey::Duplicate, PlayerKey::Earlier] {
        press(window, key, cx);
    }
    assert_eq!(parts(window, cx), [(0.0, 10.0), (20.0, 30.0), (30.0, 40.0)]);
    cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
    assert!(updates(&rx).is_empty());
}
/// Types `typed` into the field named `name` and presses Enter.
fn type_in(window: WindowHandle<WaveformDialog>, name: &str, typed: &str, cx: &mut TestAppContext) {
    crate::testing::type_into_field(window, name, typed, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
}

fn draft(window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext) -> Times {
    window.read_with(cx, |dialog, _| dialog.draft.clone()).unwrap()
}

/// The text field named `name`.
fn text_field(window: &mut Window, name: &str) -> gpui_kit::test::ElementSnapshot {
    use gpui_kit::test::TestQueryExt;
    window
        .find_all_by_label(name)
        .into_iter()
        .find(|e| e.role() == Some(gpui_kit::Role::TextInput))
        .expect(name)
}

/// The selected part's level: dragged on its line (near 0 dB onto it, beyond the top the highest level), typed in
/// its field; only the selected part's line can be dragged.
#[gpui_kit::test]
fn a_parts_level_is_dragged_on_its_line_and_typed(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog_of(
        cx,
        false,
        serde_json::json!({ "type": "sound", "file": "rain.wav",
            "parts": [{ "from": 0, "to": 10 }, { "from": 20, "to": 30, "gain_db": -6 }] }),
    );
    cx.update_window(window.into(), |_, window, _| {
        assert!(window.try_find("timeline-level").is_none(), "nothing selected");
    })
    .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.click(("timeline-part", 1usize), cx);
        window.render_frame(cx);
    })
    .unwrap();
    let line_y = |db: f64, cx: &mut TestAppContext| {
        window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).line_y(db)).unwrap()
    };
    let (near_zero, top, at) = (line_y(0.6, cx), line_y(30.0, cx), line_y(-6.0, cx));
    cx.update_window(window.into(), |_, window, cx| {
        let area = window.find("timeline").bounds();
        let line = window.find("timeline-level");
        assert_eq!(line.label(), Some(t!("wave.part_level_line", number = 2).as_str()));
        let from = line.bounds().center();
        assert!((f32::from(from.y - area.origin.y) - at).abs() < 1.0, "on its level");
        window.drag(from, point(from.x, area.origin.y + px(near_zero)), cx);
    })
    .unwrap();
    assert_eq!(draft(window, cx).parts[1].gain_db(), 0.0, "snapped to 0 dB");
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let area = window.find("timeline").bounds();
        let from = window.find("timeline-level").bounds().center();
        window.drag(from, point(from.x, area.origin.y + px(top - 40.0)), cx);
    })
    .unwrap();
    assert_eq!(draft(window, cx).parts[1].gain_db(), 12.0, "at most +12 dB");
    assert_eq!(draft(window, cx).parts[0].gain_db(), 0.0, "the other part stays");
    type_in(window, &t!("wave.part_level"), "-8", cx);
    assert_eq!(draft(window, cx).parts[1].gain_db(), -8.0);
    // Undo steps back through it.
    window.update(cx, |dialog, window, cx| dialog.undo(false, window, cx)).unwrap();
    assert_eq!(draft(window, cx).parts[1].gain_db(), 12.0);
}

/// The fade into the selected part: its fields are named by the kind of join and gone where the file only goes on;
/// its bar shifts it around the split (snapping to the middle, never off the split); a line says how it joins.
#[gpui_kit::test]
fn the_fade_into_a_part_is_set_in_its_fields_and_shifted_on_its_bar(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog_of(
        cx,
        false,
        serde_json::json!({ "type": "sound", "file": "rain.wav", "parts": [
            { "from": 0, "to": 10 },
            { "from": 10, "to": 20 },
            { "from": 20, "to": 30, "gain_db": -6 },
            { "from": 35, "to": 40, "fade": 2.0 },
        ] }),
    );
    let select = |part: usize, cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.click(("timeline-part", part), cx);
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
    };
    let join = |cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, _| {
            window.find("wf-selection-text").value().map(str::to_owned)
        })
        .unwrap()
    };
    select(0, cx);
    assert_eq!(join(cx), Some(t!("wave.join_first")));
    assert!(
        cx.update_window(window.into(), |_, window, _| window.try_find("timeline-fade-bar").is_none())
            .unwrap()
    );
    select(1, cx);
    assert_eq!(join(cx), Some(t!("wave.join_same")));
    cx.update_window(window.into(), |_, window, _| {
        use gpui_kit::test::TestQueryExt;
        assert!(window.find_all_by_label(&t!("wave.crossfade_ms")).is_empty(), "nothing to fade");
        assert!(window.try_find("timeline-fade-bar").is_none());
    })
    .unwrap();
    select(2, cx);
    assert_eq!(join(cx), Some(t!("wave.join_level")));
    cx.update_window(window.into(), |_, window, _| {
        let field = text_field(window, &t!("wave.level_fade_ms"));
        assert_ne!(field.disabled(), Some(true));
        assert_eq!(field.placeholder(), Some(t!("wave.auto_ms", ms = 300).as_str()));
        assert!(window.try_find("timeline-fade-bar").is_some());
    })
    .unwrap();
    type_in(window, &t!("wave.level_fade_ms"), "1000", cx);
    assert_eq!(draft(window, cx).parts[2].fade, Some(1.0));

    // A jump: a crossfade of 2 s, before the split; the bar dragged half its width later centres it.
    select(3, cx);
    assert_eq!(join(cx), Some(t!("wave.join_jump", number = 3)));
    cx.update_window(window.into(), |_, window, cx| {
        let bar = window.find("timeline-fade-bar").bounds();
        let from = bar.center();
        window.drag(from, point(from.x + bar.size.width * 0.45, from.y), cx);
    })
    .unwrap();
    assert_eq!(draft(window, cx).parts[3].fade_before, Some(1.0), "snapped to the middle");
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let from = window.find("timeline-fade-bar").bounds().center();
        window.drag(from, point(from.x + px(400.0), from.y), cx);
    })
    .unwrap();
    assert_eq!(draft(window, cx).parts[3].fade_before, Some(0.0), "all after the split, no further");
    type_in(window, &t!("wave.fade_before_ms"), "500", cx);
    assert_eq!(draft(window, cx).parts[3].fade_before, Some(0.5));
    assert_eq!(draft(window, cx).parts[3].fade, Some(2.0), "the length stays");
}

/// The ends of the fade into a part are dragged one by one; the other one stays. The shortest fade can be pulled open,
/// and in show mode there are no handles.
#[gpui_kit::test]
fn a_fades_ends_are_dragged(cx: &mut TestAppContext) {
    let kind = |fade: serde_json::Value| serde_json::json!({ "type": "sound", "file": "rain.wav", "parts": [{ "from": 0, "to": 10 }, fade] });
    let drag =
        |window: WindowHandle<WaveformDialog>, id: &'static str, secs: f32, cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                let area = window.find("timeline").bounds();
                let from = window.find(id).bounds().center();
                window.drag(from, point(from.x + area.size.width * (secs / 20.0), from.y), cx);
                window.render_frame(cx);
            })
            .unwrap();
            let part = draft(window, cx).parts[1];
            (part.fade.unwrap(), part.fade_before.unwrap())
        };
    let near = |(fade, before): (f64, f64), wanted: (f64, f64)| {
        assert!((fade - wanted.0).abs() < 0.05 && (before - wanted.1).abs() < 0.05, "{fade} {before}");
    };
    let jump = serde_json::json!({ "from": 20, "to": 30, "fade": 2.0, "fade_before": 1.0 });
    let (window, _rx, _) = dialog_of(cx, false, kind(jump.clone()));
    select(window, Selection::Part(1), cx);
    near(drag(window, "timeline-fade-start", -2.0, cx), (4.0, 3.0));
    near(drag(window, "timeline-fade-end", 1.0, cx), (5.0, 3.0));
    near(drag(window, "timeline-fade-start", 8.0, cx), (2.0, 0.0));

    let (window, _rx, _) = dialog_of(cx, false, kind(serde_json::json!({ "from": 20, "to": 30 })));
    select(window, Selection::Part(1), cx);
    near(drag(window, "timeline-fade-end", 2.0, cx), (2.0, 0.0));

    let (window, _rx, _) = dialog_of(cx, true, kind(jump));
    select(window, Selection::Part(1), cx);
    assert!(shows(window, "timeline-fade-bar", cx));
    assert!(!shows(window, "timeline-fade-start", cx));
}

/// A fade ends where the one at the other end of its part begins: dragged by its end or its bar, and typed.
#[gpui_kit::test]
fn a_fade_keeps_out_of_the_next_one(cx: &mut TestAppContext) {
    let kind = serde_json::json!({ "type": "sound", "file": "rain.wav", "parts": [
        { "from": 0, "to": 10 },
        { "from": 10, "to": 20, "gain_db": -6, "fade": 2.0, "fade_before": 0.0 },
        { "from": 20, "to": 30, "fade": 4.0, "fade_before": 4.0 },
    ] });
    let (window, _rx, _) = dialog_of(cx, false, kind);
    select(window, Selection::Part(1), cx);
    let fade = |cx: &mut TestAppContext| {
        let part = draft(window, cx).parts[1];
        (part.fade.unwrap(), part.fade_before.unwrap())
    };
    let drag = |id: &'static str, cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let from = window.find(id).bounds().center();
            window.drag(from, point(from.x + px(400.0), from.y), cx);
        })
        .unwrap();
    };
    drag("timeline-fade-end", cx);
    assert_eq!(fade(cx), (6.0, 0.0));
    let shown = |cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            text_field(window, &t!("wave.level_fade_ms")).value().map(str::to_owned)
        })
        .unwrap()
    };
    // Twice: the second time nothing changes, and the field still shows what is set.
    for typed in ["9000", "8000"] {
        type_in(window, &t!("wave.level_fade_ms"), typed, cx);
        assert_eq!(fade(cx), (6.0, 0.0));
        assert_eq!(shown(cx).as_deref(), Some("6000"));
    }
    type_in(window, &t!("wave.fade_before_ms"), "3000", cx);
    assert_eq!(fade(cx), (6.0, 3.0));
    type_in(window, &t!("wave.level_fade_ms"), "9000", cx);
    assert_eq!(fade(cx), (9.0, 3.0));
    drag("timeline-fade-bar", cx);
    assert_eq!(fade(cx), (9.0, 3.0), "there is no room after the split");
}

/// "Vamp" puts a vamp over exactly the selected part; a fade shifted into it is noted before "Done".
#[gpui_kit::test]
fn a_part_is_vamped_and_a_fade_inside_the_vamp_is_noted(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog_of(
        cx,
        false,
        serde_json::json!({ "type": "sound", "file": "rain.wav", "parts": [
            { "from": 0, "to": 10 },
            { "from": 20, "to": 30, "fade": 1.0, "fade_before": 1.0 },
        ] }),
    );
    cx.update_window(window.into(), |_, window, cx| {
        assert!(window.try_find("wf-warnings").is_none());
        window.click(("timeline-part", 0usize), cx);
        window.render_frame(cx);
        window.click("wf-part-vamp-button", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(draft(window, cx).vamps, [Vamp { start: 0.0, end: 10.0 }]);
    let note = cx
        .update_window(window.into(), |_, window, _| window.find("wf-warnings").value().map(str::to_owned))
        .unwrap();
    assert_eq!(note, Some(t!("wave.fade_in_vamp", number = 2)));
}

/// Position cues that land elsewhere after the parts changed are named before "Done" (and stay as they are).
#[gpui_kit::test]
fn position_cues_that_now_land_elsewhere_are_named(cx: &mut TestAppContext) {
    use jq_show::{PositionCue, PositionTo, Targets};
    let (window, _rx, _) = dialog_and(
        cx,
        false,
        serde_json::json!({ "type": "sound", "file": "rain.wav",
            "parts": [{ "from": 0, "to": 10 }, { "from": 20, "to": 30 }, { "from": 30, "to": 40 }] }),
        |id| {
            let to = |secs: f64, number: &str| {
                let mut cue = Cue::new(CueKind::Position(PositionCue {
                    targets: Targets::Cues(vec![id]),
                    to: PositionTo::Absolute { secs },
                    crossfade_ms: 20.0,
                }));
                cue.number = number.into();
                cue
            };
            vec![to(15.0, "7"), to(5.0, "8")]
        },
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.click(("timeline-part", 1usize), cx);
        window.render_frame(cx);
    })
    .unwrap();
    press(window, PlayerKey::Later, cx);
    let note = cx
        .update_window(window.into(), |_, window, _| window.find("wf-warnings").value().map(str::to_owned))
        .unwrap();
    assert_eq!(note, Some(t!("wave.moved_positions", cues = "7", count = 1)));
}

/// The dialog on item 2 of a playlist (a 10 s file, then the 40 s `rain.wav`), its peaks read; the store too.
fn item_dialog(
    cx: &mut TestAppContext,
) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId, Entity<Store>) {
    item_dialog_with(cx, |_| {}, Vec::new())
}

/// [`item_dialog`] on the playlist after `change`, with `others` after it in the cue list.
fn item_dialog_with(
    cx: &mut TestAppContext,
    change: impl FnOnce(&mut jq_show::PlaylistCue),
    others: Vec<Cue>,
) -> (WindowHandle<WaveformDialog>, Receiver<Request>, CueId, Entity<Store>) {
    let mut list = jq_show::PlaylistCue::new(vec!["intro.wav".into(), "rain.wav".into()]);
    list.fade_in = 1.0;
    change(&mut list);
    let mut cue = Cue::new(CueKind::Playlist(list));
    cue.number = "4".into();
    let id = cue.id;
    let mut view = View { media_dir: "media".into(), ..View::default() };
    view.show.cues = std::iter::once(cue).chain(others).collect();
    view.settings.preview_channel = Some(1);
    let info = CueInfo {
        item_durations: vec![Some(10.0), Some(40.0)],
        item_versions: vec![1, 1],
        missing_items: vec![false, false],
        ..CueInfo::default()
    };
    view.cue_info.insert(id, info);
    let (store, rx) = crate::testing::store_of(view, cx);
    assert!(cx.read(|cx| can_open_item(store.read(cx), id, 1)));
    assert!(!cx.read(|cx| can_open_item(store.read(cx), id, 2)), "no third item");
    assert!(!cx.read(|cx| can_open(store.read(cx), id)), "a playlist has no waveform of its own");
    let peaks = Stretch { from: 0.0, to: 40.0, peaks: vec![0.5; 8000] };
    cx.update(|cx| {
        Peaks::put(std::path::Path::new("media"), "rain.wav", 1, 8000, Load::Ready(Arc::new(peaks)), cx)
    });
    let own = store.clone();
    let window = cx.add_window(|_, cx| WaveformDialog::new(own, WeakEntity::new_invalid(), id, Some(1), cx));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    (window, rx, id, store)
}

/// An item shows only what it has: no vamps, marks to jump to, end fade or curve; a double-click and M set no mark. Its parts
/// are split as a sound cue's, the preview plays the draft under the playlist, and "Done" writes the item: its
/// parts, its start, and as its own the fade changed.
#[gpui_kit::test]
fn an_items_parts_are_arranged_and_written_to_it(cx: &mut TestAppContext) {
    let (window, rx, id, _) = item_dialog(cx);
    cx.update_window(window.into(), |_, window, cx| {
        for gone in ["wf-end-fade", "wf-fade-in-curve", "wf-split-marks-button", "wf-fade-out-here-button"] {
            assert!(window.try_find(gone).is_none(), "{gone}");
        }
        for lane in ["timeline-vamps", "timeline-marks"] {
            assert!(window.try_find(lane).is_none(), "{lane}");
        }
        let area = window.find("timeline").bounds();
        let at = point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0);
        window.click_at("timeline", at, cx);
        window.click_at("timeline", at, cx);
        window.render_frame(cx);
        assert!(window.try_find("wf-fade-in-here-button").is_some());
        assert!(window.try_find("wf-mark-here-button").is_none(), "no marks");
    })
    .unwrap();
    press(window, PlayerKey::Mark, cx);
    assert!(draft(window, cx).marks.is_empty(), "no marks");
    let title = window.read_with(cx, |dialog, cx| dialog.label(cx)).unwrap();
    assert!(title.ends_with(&t!("overrides.item", number = 2, file = "rain.wav")), "{title}");

    press(window, PlayerKey::Split, cx);
    assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0)]);
    cx.update_window(window.into(), |_, window, _| {
        assert!(window.try_find("wf-part-vamp-button").is_none(), "no vamps");
        assert!(window.try_find("wf-part-remove-button").is_some());
    })
    .unwrap();
    press(window, PlayerKey::Later, cx);
    assert_eq!(parts(window, cx), [(0.0, 10.0), (10.0, 40.0)], "the second part is the last");
    cx.update_window(window.into(), |_, window, cx| window.click(("timeline-part", 0usize), cx)).unwrap();
    press(window, PlayerKey::Later, cx);
    assert_eq!(parts(window, cx), [(10.0, 40.0), (0.0, 10.0)]);
    type_in(window, &t!("wave.start_s"), "2", cx);
    type_in(window, &t!("wave.fade_out_s"), "3", cx);

    rx.try_iter().for_each(drop);
    press(window, PlayerKey::Play, cx);
    let played: Vec<_> = rx
        .try_iter()
        .filter_map(|request| match request {
            Request::PreviewDraft(cue, sound, _, _) => Some((cue, sound.file, sound.parts.len())),
            _ => None,
        })
        .collect();
    assert_eq!(played, [(id, "rain.wav".to_owned(), 2)], "the draft of the item, under the playlist");
    cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
    let sent = updates(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Playlist(list) = &cue.kind else { panic!("the playlist") };
    let (first, second) = (&list.items[0], &list.items[1]);
    assert!(first.parts.is_empty() && first.overrides == jq_show::ItemOverrides::default(), "{first:?}");
    assert_eq!(second.parts, [jq_show::Part::file(10.0, 40.0), jq_show::Part::file(0.0, 10.0)]);
    assert_eq!(second.overrides.start, 2.0);
    assert_eq!(
        (second.overrides.fade_in, second.overrides.fade_out),
        (None, Some(3.0)),
        "the fade-in stays the list's"
    );
}

/// "Reset parts" takes all parts away as `set parts none` does: the file plays from where the cue began to where it
/// ended; undo brings them back, and "Done" sends the cue without them.
#[gpui_kit::test]
fn reset_parts_plays_the_file_as_it_is(cx: &mut TestAppContext) {
    let (window, rx, _) = dialog_with_parts(cx, false);
    type_in(window, &t!("wave.start_s"), "2", cx);
    let before = draft(window, cx);
    assert_eq!(before.start, 2.0);
    cx.update_window(window.into(), |_, window, cx| window.click("wf-reset-parts-button", cx)).unwrap();
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
    let after = draft(window, cx);
    assert!(after.parts.is_empty());
    assert_eq!((after.start, after.end), (2.0, None), "from 2 s in the file to the end of the last part");
    cx.update_window(window.into(), |_, window, _| {
        assert!(window.try_find("wf-reset-parts-button").is_none(), "nothing left to reset");
    })
    .unwrap();
    window.update(cx, |dialog, window, cx| dialog.undo(false, window, cx)).unwrap();
    assert_eq!(draft(window, cx), before);
    window.update(cx, |dialog, window, cx| dialog.undo(true, window, cx)).unwrap();

    rx.try_iter().for_each(drop);
    cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
    let sent = updates(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert!(sound.parts.is_empty());
    assert_eq!((sound.start, sound.end), (2.0, None));
}

/// A playlist item is reset as a sound cue: "Done" writes it without parts, its end where its last part ended.
#[gpui_kit::test]
fn reset_parts_of_an_item(cx: &mut TestAppContext) {
    let (window, rx, _, _) = item_dialog(cx);
    cx.update_window(window.into(), |_, window, cx| {
        let area = window.find("timeline").bounds();
        window.click_at("timeline", point(x_of(area, 10.0) - area.origin.x, area.size.height / 2.0), cx);
        window.render_frame(cx);
    })
    .unwrap();
    press(window, PlayerKey::Split, cx);
    cx.update_window(window.into(), |_, window, cx| window.click(("timeline-part", 1usize), cx)).unwrap();
    press(window, PlayerKey::Remove, cx);
    assert_eq!(parts(window, cx), [(0.0, 10.0)]);
    cx.update_window(window.into(), |_, window, cx| window.click("wf-reset-parts-button", cx)).unwrap();
    assert!(draft(window, cx).parts.is_empty());

    rx.try_iter().for_each(drop);
    cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
    let sent = updates(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Playlist(list) = &cue.kind else { panic!("the playlist") };
    let item = &list.items[1];
    assert!(item.parts.is_empty(), "{item:?}");
    assert_eq!((item.overrides.start, item.overrides.end), (0.0, Some(10.0)));
}

/// Another item at its place (moved, removed) closes the dialog.
#[gpui_kit::test]
fn another_item_at_its_place_closes_it(cx: &mut TestAppContext) {
    let (window, _rx, _, store) = item_dialog(cx);
    let dismissed = Rc::new(std::cell::Cell::new(false));
    let seen = dismissed.clone();
    window
        .update(cx, |_, _, cx| {
            cx.subscribe(&cx.entity(), move |_, _, _: &DismissEvent, _| seen.set(true)).detach()
        })
        .unwrap();
    let change = |cx: &mut TestAppContext, f: fn(&mut jq_show::PlaylistCue)| {
        store.update(cx, |store, cx| {
            let show = store.show.as_mut().unwrap();
            if let CueKind::Playlist(list) = &mut show.view.show.cues[0].kind {
                f(list);
            }
            cx.notify();
        });
        cx.run_until_parked();
    };
    change(cx, |list| list.gap = 2.0);
    assert!(!dismissed.get(), "the playlist's settings change nothing");
    change(cx, |list| list.items.swap(0, 1));
    assert!(dismissed.get());
}

/// With parts, trimming acts on the first part's start and the last part's end, where they play the file.
#[gpui_kit::test]
fn trimming_with_parts_takes_the_first_and_last_part(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog_of(
        cx,
        false,
        serde_json::json!({ "type": "sound", "file": "rain.wav",
            "parts": [{ "from": 0, "to": 10 }, { "silence": 2 }] }),
    );
    let trimmed = window
        .read_with(cx, |dialog, _| (dialog.trimmed_part(Edge::Start), dialog.trimmed_part(Edge::End)))
        .unwrap();
    assert_eq!(trimmed, (Some((0, (0.0, 10.0))), None), "a silence has nothing to trim");
    cx.update_window(window.into(), |_, window, _| {
        assert_ne!(window.find("wave-trim-start").disabled(), Some(true));
        assert_eq!(window.find("wave-trim-end").disabled(), Some(true));
    })
    .unwrap();
}

/// A drag across the waveform selects a section and changes nothing; the button on it (or V) makes it a vamp, which is
/// selected, and Delete takes the vamp away again.
#[gpui_kit::test]
fn a_section_becomes_a_vamp(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog(cx, false);
    let before = draft(window, cx);
    drag_section(window, 10.0, 20.0, 40.0, cx);
    let (from, to) = section(window, cx);
    assert!((from - 10.0).abs() < 0.1 && (to - 20.0).abs() < 0.1, "{from} {to}");
    assert_eq!(draft(window, cx), before, "only selected");
    click(window, "section-vamp", cx);
    let vamp = Vamp { start: from, end: to };
    assert_eq!(draft(window, cx).vamps, [vamp]);
    assert_eq!(selection(window, cx), Selection::Vamp(0));
    assert!(shows(window, "wf-vamp-play-button", cx));

    press(window, PlayerKey::Remove, cx);
    assert!(draft(window, cx).vamps.is_empty());
    assert_eq!(section(window, cx), (from, to), "to try another");
    press(window, PlayerKey::Vamp, cx);
    assert_eq!(draft(window, cx).vamps, [vamp]);
    click(window, "wave-undo-button", cx);
    assert!(draft(window, cx).vamps.is_empty());
    click(window, "wave-redo-button", cx);
    assert_eq!(draft(window, cx).vamps, [vamp]);
}

/// The selected section plays by itself, and its loop point before it is a vamp, also in show mode.
#[gpui_kit::test]
fn a_section_plays_and_its_loop_is_tried(cx: &mut TestAppContext) {
    for show_mode in [false, true] {
        let (window, rx, id) = dialog(cx, show_mode);
        drag_section(window, 10.0, 20.0, 40.0, cx);
        let (from, to) = section(window, cx);
        rx.try_iter().for_each(drop);
        click(window, "section-play", cx);
        click(window, "section-loop", cx);
        let mut sent = rx.try_iter();
        assert!(matches!(sent.next(), Some(Request::PreviewDraft(cue, _, at, until))
            if (cue, at, until) == (id, from, Some(to))));
        assert!(matches!(sent.next(), Some(Request::PreviewVamp(cue, _, vamp, _))
            if (cue, vamp) == (id, Vamp { start: from, end: to })));
        // In show mode it stays a try.
        press(window, PlayerKey::Remove, cx);
        assert_eq!(draft(window, cx).parts.is_empty(), show_mode);
        select(window, Selection::Section { from: 1.0, to: 2.0 }, cx);
        press(window, PlayerKey::Vamp, cx);
        assert_eq!(draft(window, cx).vamps.is_empty(), show_mode);
    }
}

/// A section becomes a part of its own, silence, the cue from its start to its end, or goes.
#[gpui_kit::test]
fn a_section_is_cut_out_silenced_or_removed(cx: &mut TestAppContext) {
    let run = |id: &'static str, cx: &mut TestAppContext| {
        let (window, _rx, _) = dialog(cx, false);
        select(window, Selection::Section { from: 10.0, to: 20.0 }, cx);
        click(window, id, cx);
        (draft(window, cx), selection(window, cx))
    };
    let part = jq_show::Part::file;
    let (times, selected) = run("wf-section-part-button", cx);
    assert_eq!(times.parts, [part(0.0, 10.0), part(10.0, 20.0), part(20.0, 40.0)]);
    assert_eq!(selected, Selection::Part(1));
    let (times, selected) = run("wf-section-silence-button", cx);
    assert_eq!((times.parts.len(), times.parts[1].is_silence()), (3, true));
    assert_eq!(selected, Selection::Part(1));
    let (times, selected) = run("wf-section-remove-button", cx);
    assert_eq!(times.parts, [part(0.0, 10.0), part(20.0, 40.0)]);
    assert_eq!(selected, Selection::Cursor);
    let (times, selected) = run("wf-section-cue-button", cx);
    assert_eq!((times.start, times.end, times.parts.is_empty()), (10.0, Some(20.0), true));
    assert_eq!(selected, Selection::Cue);
}

/// The source file's lane is hidden at first, also with parts; the first cut shows it, but once hidden it stays so.
#[gpui_kit::test]
fn the_first_cut_shows_the_source_file(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog_with_parts(cx, false);
    let shown = |window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext| {
        window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).file_lane()).unwrap()
    };
    assert!(!shown(window, cx));
    let (window, _rx, _) = dialog(cx, false);
    assert!(!shown(window, cx));
    let split = |secs: f64, cx: &mut TestAppContext| {
        window.update(cx, |dialog, _, cx| dialog.split(secs, cx)).unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
    };
    split(10.0, cx);
    assert!(shown(window, cx));
    click(window, "wave-file-lane", cx);
    split(20.0, cx);
    assert_eq!(parts(window, cx).len(), 3);
    assert!(!shown(window, cx));
}

/// Only of a cue that sends timecode the ruler can have addresses in place of the time.
#[gpui_kit::test]
fn the_ruler_can_show_timecode(cx: &mut TestAppContext) {
    for sends in [false, true] {
        let mut kind = serde_json::json!({ "type": "sound", "file": "rain.wav" });
        if sends {
            kind["timecode"] = serde_json::json!({ "start": "10:00:00:00" });
        }
        let (window, _rx, _) = dialog_of(cx, false, kind);
        let shown = |cx: &mut TestAppContext| {
            window.read_with(cx, |dialog, cx| dialog.timeline.read(cx).addresses()).unwrap()
        };
        assert_eq!(shown(cx), sends.then_some(false));
        assert_eq!(crate::testing::found(window, "wave-timecode", cx), sends);
        if sends {
            click(window, "wave-timecode", cx);
            assert_eq!(shown(cx), Some(true));
        }
    }
}

/// "Play part" plays the selected part with all its passes.
#[gpui_kit::test]
fn a_part_plays_with_its_repeats(cx: &mut TestAppContext) {
    let kind = serde_json::json!({ "type": "sound", "file": "rain.wav",
        "parts": [{ "from": 0, "to": 10 }, { "from": 20, "to": 25, "times": 3 }, { "from": 30, "to": 40 }] });
    let (window, rx, id) = dialog_of(cx, false, kind);
    click(window, ("timeline-part", 1usize), cx);
    rx.try_iter().for_each(drop);
    click(window, "wf-part-play-button", cx);
    assert!(matches!(rx.try_iter().next(), Some(Request::PreviewDraft(cue, _, at, until))
        if (cue, at, until) == (id, 10.0, Some(25.0))));
}

/// A mark's time typed keeps it selected; "Split here" splits at it and Delete removes it.
#[gpui_kit::test]
fn a_mark_is_moved_split_at_and_removed(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog(cx, false);
    window
        .update(cx, |dialog, _, cx| {
            dialog.draft.marks = Mark::jumps([5.0, 10.0]);
            cx.notify();
        })
        .unwrap();
    select(window, Selection::Mark(0), cx);
    type_in(window, &t!("wave.time_s"), "20", cx);
    assert_eq!(draft(window, cx).marks, Mark::jumps([10.0, 20.0]));
    assert_eq!(selection(window, cx), Selection::Mark(1));
    click(window, "wf-mark-split-button", cx);
    assert_eq!(parts(window, cx), [(0.0, 20.0), (20.0, 40.0)]);
    select(window, Selection::Mark(1), cx);
    press(window, PlayerKey::Remove, cx);
    assert_eq!(draft(window, cx).marks, Mark::jumps([10.0]));
    assert_eq!(selection(window, cx), Selection::Cursor);
}

/// A time still being typed is in the draft before a press on the timeline selects something else.
#[gpui_kit::test]
fn a_press_on_the_timeline_takes_the_time_being_typed(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog_with_parts(cx, false);
    click(window, ("timeline-part", 1usize), cx);
    crate::testing::type_into_field(window, &t!("wave.part_from_s"), "22", cx);
    click(window, ("timeline-part", 2usize), cx);
    assert_eq!(parts(window, cx), [(0.0, 10.0), (22.0, 30.0), (30.0, 40.0)]);
    assert_eq!(selected(window, cx), Some(2));
}

/// The keys that change something wait while a handle is dragged: the drag goes on with the parts it began with, among
/// which the part a split selects is not.
#[gpui_kit::test]
fn the_keys_change_nothing_during_a_drag(cx: &mut TestAppContext) {
    let (window, _rx, _) = dialog(cx, false);
    window
        .update(cx, |dialog, _, cx| {
            dialog.timeline.update(cx, |timeline, cx| timeline.set_cursor(Some(10.0), cx));
        })
        .unwrap();
    let mouse = |event: gpui_kit::PlatformInput, cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.dispatch_event(event, cx);
            window.render_frame(cx);
        })
        .unwrap();
    };
    let at = cx
        .update_window(window.into(), |_, window, _| window.find("timeline-end").bounds().center())
        .unwrap();
    let there = point(at.x - px(50.0), at.y);
    let button = gpui_kit::MouseButton::Left;
    let down = gpui_kit::MouseDownEvent { button, position: at, click_count: 1, ..Default::default() };
    mouse(gpui_kit::PlatformInput::MouseDown(down), cx);
    let moved =
        gpui_kit::MouseMoveEvent { position: there, pressed_button: Some(button), ..Default::default() };
    mouse(gpui_kit::PlatformInput::MouseMove(moved), cx);
    let before = draft(window, cx);
    for key in [PlayerKey::Split, PlayerKey::Mark, PlayerKey::Start] {
        press(window, key, cx);
        assert_eq!(draft(window, cx), before);
    }
    let up = gpui_kit::MouseUpEvent { button, position: there, click_count: 1, ..Default::default() };
    mouse(gpui_kit::PlatformInput::MouseUp(up), cx);
    assert!(draft(window, cx).end.is_some_and(|end| end < 40.0), "what was dragged is in the draft");
    press(window, PlayerKey::Split, cx);
    assert_eq!(parts(window, cx).len(), 2);
}

/// The draft keeps the triggers of the cue through all that is done to its marks and parts, and "Done" sends them.
#[gpui_kit::test]
fn triggers_stay_in_the_draft(cx: &mut TestAppContext) {
    let trigger = serde_json::json!({ "at": 5.0, "trigger": {
        "id": "6c1e5c8e-0000-4000-8000-000000000001",
        "starts": { "link": "6c1e5c8e-0000-4000-8000-000000000002" },
        "passes": [2],
    } });
    let kind = serde_json::json!({ "type": "sound", "file": "rain.wav", "marks": [2.0, trigger, 8.0] });
    let (window, rx, _) = dialog_of(cx, false, kind);
    let trigger: Mark = serde_json::from_value(trigger).unwrap();
    window
        .update(cx, |dialog, window, cx| {
            dialog.timeline.update(cx, |timeline, cx| timeline.set_cursor(Some(5.0), cx));
            dialog.player(PlayerKey::Mark, window, cx);
        })
        .unwrap();
    let marks = |cx: &mut TestAppContext| draft(window, cx).marks;
    assert_eq!(marks(cx).iter().filter(|mark| mark.at == 5.0).count(), 2, "one at the same time");
    assert!(marks(cx).contains(&trigger));
    window.update(cx, |dialog, _, cx| dialog.set_mark(3, 9.0, cx)).unwrap();
    assert_eq!(marks(cx).iter().filter(|mark| mark.is_jump()).count(), 3);
    window.update(cx, |dialog, _, cx| dialog.split_at_marks(cx)).unwrap();
    assert!(marks(cx).contains(&trigger));
    assert_eq!(parts(window, cx).len(), 4, "at the trigger as well");
    rx.try_iter().for_each(drop);
    window.update(cx, |dialog, window, cx| dialog.apply(window, cx)).unwrap();
    let CueKind::Sound(sent) = &updates(&rx)[0].kind else { panic!("a sound cue") };
    assert!(sent.marks.contains(&trigger));
}
