//! The inspector in a window: what it shows for the selection, what it sends, how its rows lay out.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, AppContext, ElementId, Focusable, TestAppContext, WindowHandle, px, size};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_core::error::{AppError, Error};
use jq_show::{Cue, CueId, CueKind, GroupCue, Show, WaitCue};

use crate::i18n::t;

use super::edit::patch;
use super::*;
use crate::model::{CueInfo, Preview, ShowModel, View};
use crate::testing::{draw as frame, edits};

mod busses;
mod live;

fn sound(number: &str, title: &str, bus: &str) -> Cue {
    let kind = serde_json::json!({ "file": "a.wav", "busses": [{ "bus": bus }] });
    let mut cue = Cue::new(CueKind::Sound(serde_json::from_value(kind).unwrap()));
    cue.number = number.into();
    cue.title = title.into();
    cue
}

fn wait(number: &str) -> Cue {
    let mut cue = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
    cue.number = number.into();
    cue
}

type Harness = (WindowHandle<Inspector>, Entity<Store>, Receiver<Request>);

fn harness(cues: Vec<Cue>, change: impl FnOnce(&mut View), cx: &mut TestAppContext) -> Harness {
    harness_with(cues, change, None, cx)
}

/// [`harness`] with cue libraries in the store.
fn harness_with(
    cues: Vec<Cue>,
    change: impl FnOnce(&mut View),
    libraries: Option<std::sync::Arc<jq_backend::library::Libraries>>,
    cx: &mut TestAppContext,
) -> Harness {
    let mut view = View { name: "Show".into(), show: Show { cues, ..Show::default() }, ..View::default() };
    change(&mut view);
    let (store, rx) = crate::testing::store_with(
        Some(ShowModel::new(view)),
        |store| match libraries {
            Some(libraries) => store.with_libraries(libraries),
            None => store,
        },
        cx,
    );
    let window = cx.add_window({
        let store = store.clone();
        |window, cx| Inspector::new(store, window, cx)
    });
    // Focus changes are told to an active window only.
    cx.update_window(window.into(), |_, window, _| window.activate_window()).unwrap();
    cx.run_until_parked();
    (window, store, rx)
}

fn select(store: &Entity<Store>, ids: &[CueId], cx: &mut TestAppContext) {
    store.update(cx, |store, cx| store.select_all(ids, cx));
}

fn body(window: WindowHandle<Inspector>, cx: &mut TestAppContext) -> Entity<InspectorBody> {
    window.read_with(cx, |inspector, _| inspector.body.clone()).unwrap().expect("a body")
}

/// Types `text` into the title field, as if it had been typed (the field has the focus).
fn type_title(window: WindowHandle<Inspector>, text: &str, cx: &mut TestAppContext) {
    let body = body(window, cx);
    cx.update_window(window.into(), |_, window, cx| {
        let title = body.read(cx).title.clone();
        title.focus_handle(cx).focus(window, cx);
        window.render_frame(cx);
        assert!(title.focus_handle(cx).is_focused(window), "focused");
        title.update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
    })
    .unwrap();
}

/// Takes the focus away; the next frame tells the field.
fn blur(window: WindowHandle<Inspector>, cx: &mut TestAppContext) {
    cx.update_window(window.into(), |_, window, cx| {
        window.blur(cx);
        window.render_frame(cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn asks_for_a_cue_without_a_selection(cx: &mut TestAppContext) {
    let (window, store, _rx) = harness(vec![wait("1")], |_| {}, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("inspector-empty").is_some());
        assert!(window.try_find("inspector-tab-main").is_none());
    })
    .unwrap();
    let id = store.read_with(cx, |store, _| store.show.as_ref().unwrap().cues()[0].id);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("inspector-empty").is_none());
        assert!(window.try_find("inspector-tab-main").is_some());
        // A wait cue has no preview.
        assert!(window.try_find("preview").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_sound_cue_has_its_tabs_and_previews(cx: &mut TestAppContext) {
    let cue = sound("1", "Rain", "main");
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        for tab in ["main", "sound", "flow", "trigger", "notes"] {
            let id = ElementId::Name(format!("inspector-tab-{tab}").into());
            assert!(window.try_find(id).is_some(), "{tab}");
        }
        assert_eq!(window.find("inspector-tab-main").selected(), Some(true));
        // The bus row of the main tab.
        assert!(window.try_find("select-bus").is_some());
        window.click("preview", cx);
    })
    .unwrap();
    let previews: Vec<_> = rx
        .try_iter()
        .filter(|request| matches!(request, Request::Action(Action::Preview(cue)) if *cue == id))
        .collect();
    assert_eq!(previews.len(), 1);
    // While it plays: the progress under the head.
    store.update(cx, |store, cx| {
        store.state.preview = Some(Preview { cue: id, playing: true, progress: 0.25, ..Preview::default() });
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("preview-progress").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_changed_title_is_written_and_a_refusal_puts_it_back(cx: &mut TestAppContext) {
    let cue = sound("1", "Rain", "main");
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    frame(window, cx);
    type_title(window, "Storm", cx);
    blur(window, cx);
    let reply = rx.try_iter().find_map(|request| match request {
        Request::Edit(op, reply) => match *op {
            EditOp::UpdateCue { cue } => {
                assert_eq!((cue.id, cue.title.as_str()), (id, "Storm"));
                Some(reply)
            }
            _ => None,
        },
        _ => None,
    });
    reply.expect("the title is sent").send(Err(Error::from(AppError::NoShow))).unwrap();
    cx.executor().allow_parking();
    let body = body(window, cx);
    for _ in 0..50 {
        cx.run_until_parked();
        if body.read_with(cx, |body, _| body.edit.single().map(|cue| cue.title.clone()))
            == Some("Rain".into())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    frame(window, cx);
    let shown = cx.update(|cx| body.read(cx).title.read(cx).value().to_string());
    assert_eq!(shown, "Rain", "the field shows the cue again");
}

#[gpui_kit::test]
fn a_field_commits_to_its_cue_when_the_selection_moves_on(cx: &mut TestAppContext) {
    let (first, second) = (sound("1", "Rain", "main"), wait("2"));
    let (one, two) = (first.id, second.id);
    let (window, store, rx) = harness(vec![first, second], |_| {}, cx);
    select(&store, &[one], cx);
    frame(window, cx);
    type_title(window, "Storm", cx);
    select(&store, &[two], cx);
    frame(window, cx);
    // The sent edits first: their replies are awaited (dropped here, so nothing waits).
    let titles: Vec<_> = edits(&rx)
        .into_iter()
        .filter_map(|op| match op {
            EditOp::UpdateCue { cue } => Some((cue.id, cue.title)),
            _ => None,
        })
        .collect();
    assert_eq!(titles, [(one, "Storm".to_owned())]);
    cx.run_until_parked();
    assert!(
        window.read_with(cx, |inspector, _| inspector.retired.is_none()).unwrap(),
        "the old body is gone"
    );
}

#[gpui_kit::test]
fn several_cues_are_edited_together(cx: &mut TestAppContext) {
    let (first, second) = (sound("1", "A", "main"), sound("2", "B", "side"));
    let ids = [first.id, second.id];
    let (window, store, rx) = harness(vec![first, second], |_| {}, cx);
    select(&store, &ids, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(("type-count", 0usize)).is_some());
        assert!(window.try_find(("type-count", 1usize)).is_none(), "one type");
        assert!(window.try_find("swatch").is_some());
        assert!(window.try_find("select-bus").is_some());
    })
    .unwrap();
    let body = body(window, cx);
    let busses = body.read_with(cx, |body, _| body.edit.value(|cue| cue.kind.busses().map(<[_]>::to_vec)));
    assert!(busses.is_mixed());
    body.update(cx, |body, cx| {
        let change = patch(|cue| {
            if let CueKind::Sound(sound) = &mut cue.kind {
                sound.busses = vec![jq_show::BusSend::new("main")];
            }
        });
        body.set(change, false, cx);
    });
    let sent: Vec<_> = edits(&rx)
        .into_iter()
        .filter_map(|op| match op {
            EditOp::UpdateCues { cues } => Some(cues.iter().map(|cue| cue.id).collect::<Vec<_>>()),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [ids.to_vec()]);
}

#[gpui_kit::test]
fn the_arrow_keys_open_the_next_tab(cx: &mut TestAppContext) {
    let cue = sound("1", "Rain", "main");
    let id = cue.id;
    let (window, store, _rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-main", cx);
        window.render_frame(cx);
        window.press("right", cx);
        window.render_frame(cx);
        assert_eq!(window.find("inspector-tab-sound").selected(), Some(true));
        assert_eq!(window.find("inspector-tab-sound").focused(), Some(true));
        window.press("left", cx);
        window.press("left", cx);
        window.render_frame(cx);
        assert_eq!(window.find("inspector-tab-notes").selected(), Some(true), "round");
    })
    .unwrap();
    // The tab is remembered for the next cue that has it.
    assert_eq!(window.read_with(cx, |inspector, _| inspector.remembered.get()).unwrap(), InspectorTab::Notes);
}

#[gpui_kit::test]
fn a_notice_opens_its_tab(cx: &mut TestAppContext) {
    let cue = sound("1", "Rain", "main");
    let id = cue.id;
    let info = CueInfo { level_capped: true, ..CueInfo::default() };
    let (window, store, _rx) = harness(vec![cue], |view| view.cue_info = HashMap::from([(id, info)]), cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        // The sound tab has the notice's dot.
        assert!(window.try_find(("tab-notice", 1usize)).is_some());
        assert_eq!(window.find("inspector-tab-main").selected(), Some(true));
        window.click(("notice", 0usize), cx);
        window.render_frame(cx);
        assert_eq!(window.find("inspector-tab-sound").selected(), Some(true));
        // The box closes and opens.
        window.click("notices-summary", cx);
        window.render_frame(cx);
        assert!(window.try_find(("notice", 0usize)).is_none());
        window.click("notices-summary", cx);
        window.render_frame(cx);
        assert!(window.try_find(("notice", 0usize)).is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn show_mode_says_locked(cx: &mut TestAppContext) {
    let cue = wait("1");
    let id = cue.id;
    let (window, store, _rx) = harness(vec![cue], |view| view.settings.show_mode = true, cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("inspector-locked").is_some());
    })
    .unwrap();
    assert!(body(window, cx).read_with(cx, |body, _| body.edit.locked()));
}

/// The label sits beside its control, or on top of it in a narrow panel.
#[gpui_kit::test]
fn rows_put_the_label_on_top_when_narrow(cx: &mut TestAppContext) {
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![wait("1.1")], ..GroupCue::default() }));
    let id = group.id;
    let (window, store, _rx) = harness(vec![group], |_| {}, cx);
    select(&store, &[id], cx);
    let name = t!("type.start");
    let label_id = ElementId::Name(format!("field-label-{name}").into());
    let control_id = ElementId::Name(format!("field-control-{name}").into());
    let layout = |cx: &mut TestAppContext, width: f32| {
        cx.simulate_window_resize(window.into(), size(px(width), px(700.0)));
        cx.update_window(window.into(), |_, window, cx| {
            // The first frame measures the width, the second lays out by it.
            window.render_frame(cx);
            window.render_frame(cx);
            (window.find(label_id.clone()).bounds(), window.find(control_id.clone()).bounds())
        })
        .unwrap()
    };
    let (label, control) = layout(cx, 700.0);
    assert_eq!(label.size.width, px(112.0));
    assert_eq!(control.left(), label.right() + px(12.0), "beside it");
    assert_eq!(control.top(), label.top(), "the label's text a little lower, by its padding");
    let (label, control) = layout(cx, 360.0);
    assert_eq!(control.left(), label.left(), "under it");
    assert!(control.top() >= label.bottom());
}

/// A cue of `kind` as the show file has it (`{"type": …}` with its fields).
fn cue_of(number: &str, kind: serde_json::Value) -> Cue {
    let mut cue = Cue::new(serde_json::from_value(kind).expect("a cue kind"));
    cue.number = number.into();
    cue
}

/// The cues sent with `update_cue`, in order.
fn updated(rx: &Receiver<Request>) -> Vec<Cue> {
    edits(rx)
        .into_iter()
        .filter_map(|op| match op {
            EditOp::UpdateCue { cue } => Some(*cue),
            _ => None,
        })
        .collect()
}

fn row(label: impl std::fmt::Display) -> ElementId {
    ElementId::Name(format!("field-control-{label}").into())
}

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

#[gpui_kit::test]
fn the_main_tab_arranges_each_kind(cx: &mut TestAppContext) {
    let playlist = cue_of("3", serde_json::json!({ "type": "playlist", "items": [] }));
    let (first, second) = (wait("1"), wait("2"));
    let sound_cue = sound("4", "Rain", "main");
    let group = Cue::new(CueKind::Group(GroupCue::default()));
    let ids = [first.id, second.id, playlist.id, sound_cue.id, group.id];
    let (window, store, _rx) = harness(vec![first, second, playlist, sound_cue, group], |_| {}, cx);
    // Two waits: their shared duration, without a title.
    select(&store, &ids[..2], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(row(t!("field.duration"))).is_some());
    })
    .unwrap();
    // A sound cue and a playlist: their fades, without the end fade of sound cues.
    select(&store, &ids[2..4], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(row(t!("check.field.fade_in"))).is_some());
        assert!(window.try_find(row(t!("check.field.fade_out"))).is_some());
        assert!(window.try_find("switch-row-end_fade").is_none());
        assert!(window.try_find("select-bus").is_some());
    })
    .unwrap();
    // A group: its start mode (its cues are shown in the list).
    select(&store, &ids[4..], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(row(t!("type.start"))).is_some());
        assert!(window.try_find("edit-group").is_none());
    })
    .unwrap();
}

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
    assert_eq!(sound.marks, [2.0, 3.0]);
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
    assert_eq!(sound.marks, [2.0]);
    cx.update_window(window.into(), |_, window, cx| {
        // In the middle: 20 s.
        window.double_click("waveform", cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert_eq!(sound.marks.len(), 2, "{:?}", sound.marks);
    assert!((sound.marks[1] - 20.0).abs() < 0.2, "{:?}", sound.marks);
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

/// One cue that ducks the others: its scope, reduction, mode and fade.
#[gpui_kit::test]
fn a_cue_of_its_own_on_start_shows_its_settings(cx: &mut TestAppContext) {
    let mut cue = sound("1", "Rain", "main");
    cue.others = Some(jq_show::OthersEffect { effect: jq_show::OthersAction::Duck, ..Default::default() });
    let id = cue.id;
    let (window, store, _rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("select-others").is_some());
        assert!(window.within("toggle-others-scope").try_find(("toggle", 1usize)).is_some());
        assert!(window.try_find(row(t!("others_group.duck"))).is_some());
        let order = [t!("showmenu.scope"), t!("others_group.duck"), t!("others_group.mode"), t!("type.fade")]
            .map(|label| window.find(row(label)).bounds().origin.y);
        assert!(order.is_sorted(), "what the mode decides comes after it: {order:?}");
    })
    .unwrap();
}

/// A fade longer than a show may have is brought down to the longest, not refused.
#[gpui_kit::test]
fn the_fade_of_the_other_cues_ends_at_its_longest(cx: &mut TestAppContext) {
    let mut cue = sound("1", "Rain", "main");
    let effect = jq_show::OthersAction::FadeOut;
    cue.others = Some(jq_show::OthersEffect { effect, ..Default::default() });
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.within(row(t!("type.fade"))).click("number-field", cx);
        window.render_frame(cx);
        window.dispatch_keystroke(gpui_kit::Keystroke::parse("ctrl-a").unwrap(), cx);
        window.input("700", cx);
    })
    .unwrap();
    blur(window, cx);
    let sent = updated(&rx);
    let fade = sent.last().and_then(|cue| cue.others.as_ref()).map(|others| others.fade);
    assert_eq!(fade, Some(*jq_show::OthersEffect::FADE_RANGE.end()));
}

/// A level-controlled duck has settings of its own in place of the fade; the mode gives it a key or takes it away.
#[gpui_kit::test]
fn the_mode_of_a_duck_decides_which_settings_it_shows(cx: &mut TestAppContext) {
    let mut shown = |key: Option<jq_show::DuckKey>, other: usize| {
        let mut cue = sound("1", "Rain", "main");
        let effect = jq_show::OthersAction::Duck;
        cue.others = Some(jq_show::OthersEffect { effect, key, ..Default::default() });
        let id = cue.id;
        let (window, store, rx) = harness(vec![cue], |_| {}, cx);
        select(&store, &[id], cx);
        // Tall enough for all of the group.
        cx.simulate_window_resize(window.into(), size(px(900.0), px(1600.0)));
        let rows = cx
            .update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let keyed = [
                    t!("others_group.threshold"),
                    t!("others_group.attack"),
                    t!("others_group.hold"),
                    t!("others_group.release"),
                    t!("others_group.hysteresis"),
                    t!("others_group.sidechain_low_cut"),
                    t!("field.curve"),
                ]
                .map(|label| window.try_find(row(label)).is_some());
                let rows = (keyed, window.try_find(row(t!("type.fade"))).is_some());
                window.within("toggle-others-mode").click(("toggle", other), cx);
                rows
            })
            .unwrap();
        let sent = updated(&rx);
        let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
        (rows, cue.others.as_ref().and_then(|others| others.key))
    };
    let default = Some(jq_show::DuckKey::default());
    assert_eq!(shown(None, 1), (([false; 7], true), default));
    assert_eq!(shown(default, 0), (([true; 7], false), None));
}

/// The tooltips of a duck's settings sit on the inputs, not on the free space beside them.
#[gpui_kit::test]
fn the_tooltips_of_a_duck_sit_on_its_inputs(cx: &mut TestAppContext) {
    let mut cue = sound("1", "Rain", "main");
    let (effect, key) = (jq_show::OthersAction::Duck, Some(jq_show::DuckKey::default()));
    cue.others = Some(jq_show::OthersEffect { effect, key, ..Default::default() });
    let id = cue.id;
    let (window, store, _rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    cx.simulate_window_resize(window.into(), size(px(900.0), px(1600.0)));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        for name in ["attack", "hold", "release", "hysteresis"] {
            let id = gpui_kit::ElementId::Name(format!("others-{name}-tip").into());
            assert_eq!(window.find(id).bounds().size.width, space(28.0), "{name}");
        }
        let control = gpui_kit::ElementId::Name(
            format!("field-control-{}", t!("others_group.sidechain_low_cut")).into(),
        );
        let (low_cut, control) = (window.find("others-low-cut-tip").bounds(), window.find(control).bounds());
        assert!(low_cut.size.width < control.size.width, "{low_cut:?} in {control:?}");
    })
    .unwrap();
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
fn the_flow_tab_starts_the_next_cue_at_a_point(cx: &mut TestAppContext) {
    let mut first = wait("1");
    first.follow = jq_show::Follow::new(jq_show::FollowWhen::After { secs: 3.0 });
    let second = wait("2");
    let (first_id, second_id) = (first.id, second.id);
    let (window, store, rx) = harness(vec![first, second], |_| {}, cx);
    select(&store, &[second_id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-flow", cx);
        window.render_frame(cx);
        assert!(window.try_find(row(t!("check.field.pre_wait"))).is_some());
        assert!(window.try_find(row("repeat")).is_some(), "a top-level cue repeats");
        // Off: no point to choose.
        assert!(window.try_find("select-follow").is_none());
        window.click("switch-row-next", cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    assert!(cue.follow.active);
    select(&store, &[first_id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("select-follow").is_some());
        assert!(window.try_find("select-exit-of").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_trigger_tab_records_a_hotkey_and_offers_the_second_trigger(cx: &mut TestAppContext) {
    let cue = sound("1", "Rain", "main");
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |view| view.midi.port = Some("In".into()), cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-trigger", cx);
        window.render_frame(cx);
        assert!(window.try_find("select-second-trigger").is_some());
        assert!(window.try_find("switch-row-release").is_some(), "a sound cue plays media");
        assert!(window.try_find("midi-learn").is_some());
        window.click("key-capture", cx);
        window.render_frame(cx);
        // Not `simulate_keystrokes`: running until parked would wait for the edit's answer.
        window.dispatch_keystroke(gpui_kit::Keystroke::parse("f5").unwrap(), cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    assert_eq!(cue.hotkey.as_ref().map(|chord| chord.code.as_str()), Some("F5"));
    // The learn button asks for a control for this cue.
    cx.update_window(window.into(), |_, window, cx| window.click("midi-learn", cx)).unwrap();
    let learns: Vec<_> = rx
        .try_iter()
        .filter_map(|request| match request {
            Request::MidiLearn(target, _) => Some(target),
            _ => None,
        })
        .collect();
    assert_eq!(learns, [Some(jq_backend::session::LearnTarget::Cue { cue: id })]);
}

#[gpui_kit::test]
fn leaving_the_trigger_tab_ends_a_learn(cx: &mut TestAppContext) {
    let cue = sound("1", "Rain", "main");
    let id = cue.id;
    let learning = Some(jq_backend::session::LearnTarget::Cue { cue: id });
    let (window, store, rx) = harness(vec![cue], |view| view.midi.learning = learning, cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-trigger", cx);
        window.render_frame(cx);
        assert!(window.try_find("midi-learn-cancel").is_some(), "learning");
        window.click("inspector-tab-main", cx);
        window.render_frame(cx);
    })
    .unwrap();
    let learns: Vec<_> = rx
        .try_iter()
        .filter_map(|request| match request {
            Request::MidiLearn(target, _) => Some(target),
            _ => None,
        })
        .collect();
    assert_eq!(learns, [None]);
}

#[gpui_kit::test]
fn the_notes_tab_formats_the_detail_text_and_sends_it_when_left(cx: &mut TestAppContext) {
    let mut cue = wait("1");
    cue.notes = "a word".into();
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    let field = format!("rich-text-{}", t!("inspector.tab.notes"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-notes", cx);
        window.render_frame(cx);
        window.click(field.clone(), cx);
        window.render_frame(cx);
        for keys in ["ctrl-a", "ctrl-b"] {
            window.dispatch_keystroke(gpui_kit::Keystroke::parse(keys).unwrap(), cx);
        }
        window.render_frame(cx);
        // The button keeps the focus in the field and switches the format for the selection.
        window.click("richtext-italic", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert!(updated(&rx).is_empty(), "nothing sent while it has the focus");
    blur(window, cx);
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    assert_eq!(cue.notes, "***a word***");
}

#[gpui_kit::test]
fn the_notes_tab_is_locked_in_show_mode(cx: &mut TestAppContext) {
    let mut cue = wait("1");
    cue.notes = "a word".into();
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |view| view.settings.show_mode = true, cx);
    select(&store, &[id], cx);
    let field = format!("rich-text-{}", t!("inspector.tab.notes"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-notes", cx);
        window.render_frame(cx);
        window.click(field.clone(), cx);
        window.render_frame(cx);
        for keys in ["ctrl-a", "ctrl-b"] {
            window.dispatch_keystroke(gpui_kit::Keystroke::parse(keys).unwrap(), cx);
        }
        window.click("richtext-italic", cx);
        window.render_frame(cx);
    })
    .unwrap();
    blur(window, cx);
    assert!(updated(&rx).is_empty(), "nothing changes in show mode");
}

/// A cue made from the bundled X32 library's "ch-mute" preset, compared as `state` says; the store has the bundled
/// libraries.
fn preset_harness(state: Option<crate::model::PresetState>, cx: &mut TestAppContext) -> (Harness, CueId) {
    let libraries = std::sync::Arc::new(jq_backend::library::Libraries::load(None, None, None));
    let view = libraries.view();
    let x32 =
        view.libraries.iter().find(|summary| summary.file == "x32.jqlibrary").and_then(|summary| summary.id);
    let mut cue = wait("1");
    cue.preset = Some(jq_show::PresetRef {
        library: x32.expect("the bundled X32 library"),
        preset: "ch-mute".into(),
        revision: 1,
        params: Default::default(),
    });
    let id = cue.id;
    let info = CueInfo { preset: state, ..CueInfo::default() };
    let harness = harness_with(vec![cue], |view| drop(view.cue_info.insert(id, info)), Some(libraries), cx);
    select(&harness.1, &[id], cx);
    frame(harness.0, cx);
    (harness, id)
}

/// The preset box opens on its summary; without the library it says so.
#[gpui_kit::test]
fn the_preset_box_without_its_library(cx: &mut TestAppContext) {
    let ((window, _, _), _) = preset_harness(Some(crate::model::PresetState::Missing), cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("preset-box").is_some());
        assert!(window.try_find("preset-missing").is_none(), "closed at first");
        window.click("preset-summary", cx);
        window.render_frame(cx);
        assert!(window.try_find("preset-missing").is_some());
    })
    .unwrap();
}

/// A changed field is reset on its own or with all the others; detaching forgets the preset; the parameters apply
/// only once changed.
#[gpui_kit::test]
fn the_preset_box_resets_and_detaches(cx: &mut TestAppContext) {
    let library = jq_library::Text(Default::default());
    let state = crate::model::PresetState::Linked {
        library: library.clone(),
        title: library,
        modified: vec!["title".into()],
        update: None,
    };
    let ((window, _, requests), id) = preset_harness(Some(state), cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("preset-summary", cx);
        window.render_frame(cx);
        assert_eq!(window.find("preset-apply").disabled(), Some(true), "nothing changed");
        assert!(window.try_find(("preset-param", 1usize)).is_some(), "the choice of the preset's form");
        window.click(("preset-reset-field", 0usize), cx);
        window.click("preset-reset-all", cx);
        window.click("preset-detach", cx);
    })
    .unwrap();
    let ops = edits(&requests);
    assert!(
        matches!(&ops[..], [
            EditOp::ResetToPreset { ids: a, fields: Some(fields) },
            EditOp::ResetToPreset { ids: b, fields: None },
            EditOp::DetachPreset { ids: c },
        ] if a == &[id] && b == &[id] && c == &[id] && fields == &["title".to_owned()]),
        "{ops:?}"
    );
    cx.run_until_parked();
}

/// Draws a frame; how many more it asked for.
fn frames_asked(window: WindowHandle<Inspector>, cx: &mut TestAppContext) -> usize {
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.simulate_next_frame(cx)
    })
    .unwrap()
}

/// Draws until no more frames are asked for, however long the computer takes for that.
fn settle(window: WindowHandle<Inspector>, cx: &mut TestAppContext) {
    let start = std::time::Instant::now();
    while frames_asked(window, cx) > 0 {
        assert!(start.elapsed() < Duration::from_secs(10), "it settles");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui_kit::test]
fn a_new_width_is_drawn_again(cx: &mut TestAppContext) {
    let cue = wait("1");
    let id = cue.id;
    let (window, store, _rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    settle(window, cx);
    cx.simulate_window_resize(window.into(), size(px(360.0), px(700.0)));
    assert!(frames_asked(window, cx) > 0, "another frame is asked for");
    settle(window, cx);
}

/// Changed from elsewhere while the title field has the focus: Enter writes nothing without typing, and the field shows
/// the new one once it is left.
#[gpui_kit::test]
fn a_title_not_typed_in_does_not_overwrite_a_newer_one(cx: &mut TestAppContext) {
    let cue = wait("1");
    let mut later = cue.clone();
    later.title = "Later".into();
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    frame(window, cx);
    let body = body(window, cx);
    cx.update_window(window.into(), |_, window, cx| {
        body.read(cx).title.focus_handle(cx).focus(window, cx);
        window.render_frame(cx);
    })
    .unwrap();
    store.update(cx, |store, cx| {
        let view = View { show: Show { cues: vec![later], ..Show::default() }, ..View::default() };
        store.set_show(Some(ShowModel::new(view)), cx);
        cx.notify();
    });
    frame(window, cx);
    cx.update_window(window.into(), |_, window, cx| window.press("enter", cx)).unwrap();
    assert!(updated(&rx).is_empty(), "nothing typed, nothing sent");
    blur(window, cx);
    assert!(updated(&rx).is_empty(), "nothing typed, nothing sent");
    frame(window, cx);
    assert_eq!(cx.update(|cx| body.read(cx).title.read(cx).value().to_string()), "Later");
}

/// Enter in a field of the head writes what was typed and leaves the field, so the keys go to the cue list again.
#[gpui_kit::test]
fn enter_in_the_title_writes_it_and_leaves_the_field(cx: &mut TestAppContext) {
    let cue = wait("1");
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    frame(window, cx);
    let body = body(window, cx);
    cx.update_window(window.into(), |_, window, cx| {
        let title = body.read(cx).title.clone();
        title.update(cx, |title, cx| {
            title.focus(window, cx);
            title.set_value("Thunder", window, cx);
        });
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        let focused = body.read(cx).title.focus_handle(cx).is_focused(window);
        assert!(!focused, "Enter leaves the field");
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    assert_eq!(cue.title, "Thunder");
    frame(window, cx);
    assert!(updated(&rx).is_empty(), "the blur sends nothing more");
}

/// A group has no row for its missing file: revealing it ends with the frame that drew the tab.
#[gpui_kit::test]
fn a_notice_without_a_row_asks_for_no_more_frames(cx: &mut TestAppContext) {
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![wait("1.1")], ..GroupCue::default() }));
    let id = group.id;
    let info = CueInfo { missing: true, ..CueInfo::default() };
    let (window, store, _rx) = harness(vec![group], |view| view.cue_info = HashMap::from([(id, info)]), cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("notice", 0usize), cx);
    })
    .unwrap();
    settle(window, cx);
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

/// Clicks into the text field left of the button `id`, empties it and types `typed`.
fn type_left_of(
    window: WindowHandle<Inspector>,
    id: impl Into<ElementId>,
    typed: &str,
    cx: &mut TestAppContext,
) {
    let id = id.into();
    let button = cx
        .update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            window.find(id).bounds()
        })
        .unwrap();
    let at = gpui_kit::point(button.left() - px(30.0), button.center().y);
    let mut visual = gpui_kit::VisualTestContext::from_window(window.into(), cx);
    visual.simulate_click(at, gpui_kit::Modifiers::default());
    visual.update(|window, cx| {
        window.render_frame(cx);
        window.dispatch_keystroke(gpui_kit::Keystroke::parse("ctrl-a").unwrap(), cx);
        window.input(typed, cx);
    });
    visual.run_until_parked();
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
    assert_eq!(sound.marks, [3.0, 5.0]);
}

/// The inspector's fields are kept with what it draws, also over a change of the language: names and placeholders are
/// those of the new one.
#[gpui_kit::test]
fn the_fields_follow_the_language(cx: &mut TestAppContext) {
    let first = sound("1", "Rain", "main");
    let mut cues = vec![
        wait("2"),
        cue_of(
            "3",
            serde_json::json!({
                "type": "sound",
                "file": "a.wav",
                "rate": 90.0,
                "marks": [1.0],
                "vamps": [{ "start": 1.0, "end": 2.0 }],
            }),
        ),
        cue_of("4", serde_json::json!({ "type": "playlist", "items": [{ "file": "a.wav" }] })),
        cue_of("5", serde_json::json!({ "type": "osc" })),
        cue_of("8", serde_json::json!({ "type": "live", "input": "mic", "duration": 5.0 })),
        cue_of("6", serde_json::json!({ "type": "midi" })),
    ];
    for kind in ["volume", "pan", "rate", "position", "reset", "start_stop"] {
        let mut control = serde_json::json!({ "type": kind, "targets": [first.id] });
        match kind {
            "volume" => control["action"] = "fade_to".into(),
            "start_stop" => control["action"] = "start".into(),
            "pan" => control["pan"] = 0.5.into(),
            "position" => control["to"] = serde_json::json!({ "kind": "absolute", "secs": 1.0 }),
            _ => {}
        }
        cues.push(cue_of("7", control));
    }
    cues.push(first);
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (_window, store, _rx) = harness(cues, live::with_mic, cx);
    for id in ids {
        for tab in [
            InspectorTab::Main,
            InspectorTab::Sound,
            InspectorTab::Flow,
            InspectorTab::Trigger,
            InspectorTab::Notes,
        ] {
            REMEMBERED.with(|remembered| remembered.set(tab));
            crate::i18n::testing::follows_the_language(cx, |window, cx| {
                Inspector::pinned(store.clone(), id, window, cx)
            });
        }
    }
}

/// The soundboard's selection: a button's own cue has the cue's fields without a number and without "Then", a button
/// that starts a cue of the list or does an action its colour and label on top and below what it starts or does (the
/// page a page opening opens) and its triggers, an empty cell what can go there, a page its settings.
#[gpui_kit::test]
fn the_soundboard_selection_has_its_fields(cx: &mut TestAppContext) {
    use crate::board::Pick;
    let mut show = crate::board::tests::board();
    let beds = show.soundboard[1].id;
    let opens = jq_show::BoardButton::action(jq_show::Cell::new(2, 0), jq_show::BoardAction::OpenPage(beds));
    show.soundboard[0].buttons.push(opens);
    let page = show.soundboard[0].clone();
    let (window, store, rx) = harness(Vec::new(), |view| view.show = show.clone(), cx);
    let pick = |pick, cx: &mut TestAppContext| {
        store.update(cx, |store, cx| store.pick(pick, cx));
        cx.run_until_parked();
        frame(window, cx);
        frame(window, cx);
    };
    let found = |id: &'static str, cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, _| window.try_find(id).is_some()).unwrap()
    };

    pick(Pick::Button(page.buttons[0].id), cx);
    assert!(found("inspector-tab-trigger", cx) && found("board-page-of", cx));
    assert_eq!(
        body(window, cx).read_with(cx, |body, _| body.edit.ids().to_vec()),
        [page.buttons[0].cue_id().unwrap()]
    );

    pick(Pick::Button(page.buttons[1].id), cx);
    assert!(found("trigger-keys", cx) && !found("inspector-tab-trigger", cx));
    assert!(found("swatch", cx) && found("board-type", cx), "a head like a cue's");

    pick(Pick::Button(page.buttons[2].id), cx);
    assert!(found("swatch", cx) && found("board-action", cx) && found("board-open-page", cx));

    pick(Pick::Cell(page.id, jq_show::Cell::new(3, 3)), cx);
    assert!(found("board-add-sound", cx) && found("board-cell-cue", cx));
    cx.update_window(window.into(), |_, window, cx| window.click("board-add-placeholder", cx)).unwrap();
    let sent = edits(&rx);
    assert!(matches!(&sent[..], [EditOp::Board(jq_backend::session::BoardOp::Fill { .. })]), "{sent:?}");

    pick(Pick::Page(page.id), cx);
    assert!(found("trigger-keys", cx) && !found("board-add-sound", cx));
    assert!(found("swatch", cx) && found("board-type", cx), "a head like a cue's");

    store.update(cx, |store, cx| store.select(Some(show.cues[0].id), cx));
    cx.run_until_parked();
    frame(window, cx);
    assert!(!found("board-page-of", cx) && found("inspector-tab-trigger", cx), "the list's cue again");
}

/// What the soundboard can have selected draws with an accessibility client connected (a touch connects one on
/// Windows), where two elements with equal ids are a duplicate node, which ends a debug build.
#[gpui_kit::test]
fn the_soundboard_selection_has_ids_of_its_own(cx: &mut TestAppContext) {
    use crate::board::Pick;
    let show = crate::board::tests::board();
    let (first, second) = (show.soundboard[0].clone(), show.soundboard[1].clone());
    let view = View { name: "Show".into(), show, ..View::default() };
    let (store, _rx) = crate::testing::store_of(view, cx);
    let (_view, vcx) = cx.add_window_view({
        let store = store.clone();
        |window, cx| Inspector::new(store, window, cx)
    });
    vcx.simulate_accessibility_activation();
    let mut picks =
        vec![Pick::Page(first.id), Pick::Page(second.id), Pick::Cell(second.id, jq_show::Cell::new(0, 0))];
    picks.extend(first.buttons.iter().map(|button| Pick::Button(button.id)));
    for pick in picks {
        store.update(vcx, |store, cx| store.pick(pick, cx));
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
        assert!(vcx.update(|window, _| window.is_a11y_active()));
    }
}

/// A sound cue (2 s fade-in, 4 s fade-out) with its fade-in's curve open in the editor.
fn curve_harness(
    libraries: Option<std::sync::Arc<jq_backend::library::Libraries>>,
    cx: &mut TestAppContext,
) -> Harness {
    let mut cue = sound("1", "Rain", "main");
    if let CueKind::Sound(sound) = &mut cue.kind {
        (sound.fade_in, sound.fade_out) = (2.0, 4.0);
    }
    let id = cue.id;
    // The test's clock stands still: the editor would never finish opening.
    cx.update(|cx| cx.set_reduce_motion(true));
    let harness = harness_with(vec![cue], |_| {}, libraries, cx);
    cx.update_window(harness.0.into(), |_, window, _| window.resize(size(px(1100.0), px(900.0)))).unwrap();
    select(&harness.1, &[id], cx);
    frame(harness.0, cx);
    in_editor(harness.0, cx, |window, cx| window.click("curve-fade-in", cx));
    cx.run_until_parked();
    harness
}

/// Does `f` and draws what comes of it. Doesn't wait for what runs in the background: an edit waits there for an answer,
/// which never comes while its request (see [`curves`]) is not taken.
fn in_editor(
    window: WindowHandle<Inspector>,
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut Window, &mut App),
) {
    cx.update_window(window.into(), |_, window, cx| {
        f(window, cx);
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
}

/// The fade curves of the cues sent since the last time.
fn curves(rx: &Receiver<Request>) -> Vec<jq_show::FadeCurves> {
    let sound = |op| match op {
        EditOp::UpdateCue { cue } => match cue.kind {
            CueKind::Sound(sound) => Some(sound.curves),
            _ => None,
        },
        _ => None,
    };
    edits(rx).into_iter().filter_map(sound).collect()
}

/// Made shapes and domains go into the one fade only; "Use for fade-out" mirrors the curve into the other.
#[gpui_kit::test]
fn the_curve_editor_sets_domain_and_shape(cx: &mut TestAppContext) {
    use jq_show::{FadeCurve, FadeDomain, FadeShape};
    let (window, _store, rx) = curve_harness(None, cx);
    in_editor(window, cx, |window, cx| {
        assert!(window.try_find("curve-editor").is_some(), "open");
        window.click(("curve-shape", 1usize), cx);
    });
    let sent = curves(&rx);
    assert_eq!(sent.len(), 1);
    assert_eq!((&sent[0].fade_in, &sent[0].fade_out), (&FadeCurve::DECIBEL_S, &FadeCurve::FADE_OUT));
    in_editor(window, cx, |window, cx| window.click(("curve-shape", 2usize), cx));
    in_editor(window, cx, |window, cx| window.click("curve-mirror", cx));
    let sent = curves(&rx).pop().unwrap();
    assert_eq!(sent.fade_in, FadeCurve::new(FadeDomain::Decibel, FadeShape::EaseIn));
    // A fade-in that begins gently is, backwards, a fade-out that ends gently.
    assert_eq!(sent.fade_out, FadeCurve::new(FadeDomain::Decibel, FadeShape::EaseOut));
    in_editor(window, cx, |window, cx| window.click("curve-reset", cx));
    assert_eq!(curves(&rx).pop().unwrap().fade_in, FadeCurve::FADE_IN);
}

/// Pulling the line draws a curve of one's own, one edit when it is let go; points are added by a double-click, moved
/// with the arrow keys and removed with Delete.
#[gpui_kit::test]
fn a_curve_is_drawn(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, PlatformInput};
    use jq_show::FadeShape;
    let (window, _store, rx) = curve_harness(None, cx);
    let points = |rx: &Receiver<Request>| {
        let mut sent = curves(rx);
        assert_eq!(sent.len(), 1, "one step of the undo history");
        match sent.pop().unwrap().fade_in.shape {
            FadeShape::Custom(points) => points,
            shape => panic!("{shape:?} is not drawn"),
        }
    };
    // Even from corner to corner first, so its middle is on the line.
    in_editor(window, cx, |window, cx| window.click(("curve-shape", 0usize), cx));
    curves(&rx);
    // The drawn area within the axes.
    let at = |window: &mut Window, x: f32, y: f32| {
        let plot = window.find("curve-plot").bounds();
        let (width, height) = (plot.size.width - px(52.0), plot.size.height - px(28.0));
        gpui_kit::point(plot.left() + px(44.0) + width * x, plot.top() + px(8.0) + height * (1.0 - y))
    };
    in_editor(window, cx, |window, cx| {
        let (from, to) = (at(window, 0.5, 0.5), at(window, 0.5, 0.8));
        window.drag(from, to, cx);
    });
    let drawn = points(&rx);
    assert_eq!(drawn.len(), 2, "bent, no point added");
    let middle = FadeShape::Custom(drawn).at(0.5, true);
    assert!((middle - 0.8).abs() < 0.03, "the line follows the pointer: {middle}");
    // Let go outside the window, which does not hear of it: the pull ends when the pointer is back.
    in_editor(window, cx, |window, cx| {
        let (from, to, back) = (at(window, 0.5, middle as f32), at(window, 0.5, 0.6), at(window, 0.5, 0.2));
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent { position: from, click_count: 1, ..Default::default() }),
            cx,
        );
        window.render_frame(cx);
        let held =
            MouseMoveEvent { position: to, pressed_button: Some(MouseButton::Left), ..Default::default() };
        window.dispatch_event(PlatformInput::MouseMove(held), cx);
        window.render_frame(cx);
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent { position: back, ..Default::default() }),
            cx,
        );
    });
    let left = FadeShape::Custom(points(&rx)).at(0.5, true);
    assert!((left - 0.6).abs() < 0.03, "where it was let go: {left}");
    in_editor(window, cx, |window, cx| window.click("curve-add", cx));
    let before = points(&rx);
    assert_eq!(before.len(), 3);
    in_editor(window, cx, |window, cx| {
        // Selected already; a click on the point gives the plot the keys.
        let place = at(window, before[1].x as f32, before[1].y as f32);
        window.drag(place, place, cx);
        window.press("down", cx);
    });
    let moved = points(&rx);
    assert!((before[1].y - moved[1].y - 0.01).abs() < 1e-9, "{} → {}", before[1].y, moved[1].y);
    in_editor(window, cx, |window, cx| window.press("delete", cx));
    assert_eq!(points(&rx).len(), 2);
}

/// Stored in a library, a curve is a preset the cue remembers; drawing on ends that, and a preset that changed since is
/// taken again only when the operator says so.
#[gpui_kit::test]
fn a_curve_is_stored_as_a_preset(cx: &mut TestAppContext) {
    use jq_show::{FadeCurve, FadeDomain, FadeShape};
    let libraries = crate::testing::libraries(cx);
    let (window, store, rx) = curve_harness(Some(libraries.clone()), cx);
    in_editor(window, cx, |window, cx| window.click("curve-store", cx));
    // The name field has the focus.
    in_editor(window, cx, |window, cx| {
        for letter in ["s", "l", "o", "w"] {
            window.press(letter, cx);
        }
    });
    in_editor(window, cx, |window, cx| window.click("curve-store-now", cx));
    let stored = curves(&rx).pop().expect("the cue takes the note").fade_in;
    let from = stored.preset.clone().expect("a note where it is from");
    assert_eq!((from.name.as_str(), stored.unnoted()), ("slow", FadeCurve::FADE_IN));
    assert_eq!(libraries.curves().len(), 1);
    in_editor(window, cx, |window, _| {
        assert!(window.try_find("curve-preset-0-0").is_some());
        assert!(window.try_find("curve-update").is_none(), "as in the library");
    });
    // Another machine's version of the library, or an edit there.
    let other = FadeCurve::new(FadeDomain::Fader, FadeShape::Linear);
    store.update(cx, |store, cx| {
        store.change_libraries(
            |libraries| libraries.save_curve(from.library, "slow", other.clone()).map(drop),
            cx,
        )
    });
    in_editor(window, cx, |_, _| {});
    assert!(curves(&rx).is_empty(), "nothing changes by itself");
    in_editor(window, cx, |window, cx| window.click("curve-update", cx));
    let updated = curves(&rx).pop().unwrap().fade_in;
    assert_eq!(updated.unnoted(), other);
    assert!(updated.preset.is_some());
    in_editor(window, cx, |window, cx| window.click(("curve-shape", 1usize), cx));
    assert_eq!(curves(&rx).pop().unwrap().fade_in.preset, None, "a curve of its own again");
}
