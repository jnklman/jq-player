//! The inspector in a window: what it shows for the selection, what it sends, how its rows lay out.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, AppContext, ElementId, Focusable, TestAppContext, WindowHandle, px, size};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_core::error::{AppError, Error};
use jq_show::{Bus, Cue, CueId, CueKind, GroupCue, Mark, Show, WaitCue};

use crate::i18n::t;

use super::edit::patch;
use super::*;
use crate::model::{CueInfo, Preview, ShowModel, View};
use crate::testing::{draw as frame, edits};

mod board;
mod bus;
mod busses;
mod control;
mod curves;
mod displays;
mod effect_state;
mod effects;
mod live;
mod others;
mod preset;
mod sound;
mod tabs;
mod timecode;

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

/// The inspector with what it has sent so far.
struct Rig {
    window: WindowHandle<Inspector>,
    store: Entity<Store>,
    rx: Receiver<Request>,
    sent: std::cell::RefCell<Vec<Sent>>,
}

enum Sent {
    Edit(Box<EditOp>),
    Live(Box<Cue>),
}

impl Rig {
    /// Lets the tasks run. The requests are taken out of the queue first, which drops their reply channels: the task
    /// that waits for a reply blocks its thread, which in a test is this one, so it would wait for itself forever.
    fn settle(&self, cx: &mut TestAppContext) {
        self.sent.borrow_mut().extend(self.rx.try_iter().filter_map(|request| match request {
            Request::Edit(op, _) | Request::EditInRun(op, ..) => Some(Sent::Edit(op)),
            Request::LiveCue(cue) => Some(Sent::Live(cue)),
            _ => None,
        }));
        cx.run_until_parked();
    }

    /// What was sent since the last call.
    fn sent(&self, cx: &mut TestAppContext) -> Vec<Sent> {
        self.settle(cx);
        self.sent.take()
    }
}

/// `cues`, all of them selected, in a show with the busses `ids` (named in capitals).
fn rig(cues: Vec<Cue>, ids: &[&str], cx: &mut TestAppContext) -> Rig {
    let busses = ids.iter().map(|id| Bus::new(*id, id.to_uppercase())).collect();
    let selected: Vec<_> = cues.iter().map(|cue| cue.id).collect();
    let (window, store, rx) = harness(cues, |view| view.show.busses = busses, cx);
    // A closing menu would lie over what is below it for a while.
    cx.update(|cx| cx.set_reduce_motion(true));
    select(&store, &selected, cx);
    frame(window, cx);
    Rig { window, store, rx, sent: Default::default() }
}

fn in_window<T>(rig: &Rig, cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut App) -> T) -> T {
    let done = cx
        .update_window(rig.window.into(), |_, window, cx| {
            window.render_frame(cx);
            act(window, cx)
        })
        .unwrap();
    rig.settle(cx);
    done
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
        for tab in ["main", "sound", "effects", "flow", "trigger", "notes"] {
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

/// The cues sent with `EditOp::UpdateCue`, in order.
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
        cue_of("9", serde_json::json!({ "type": "timecode", "duration": 5.0 })),
        cue_of(
            "10",
            serde_json::json!({ "type": "sound", "file": "a.wav", "loop": "forever", "timecode": {} }),
        ),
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

/// Another cue is selected (GO, OSC) while a slider is held: what was heard last is written into the cue it was dragged
/// for, as the slider that would tell its end is gone.
#[gpui_kit::test]
fn a_drag_ends_with_its_body(cx: &mut TestAppContext) {
    let (dragged, other) = (wait("1"), wait("2"));
    let (window, store, rx) = harness(vec![dragged.clone(), other.clone()], |_| {}, cx);
    select(&store, &[dragged.id], cx);
    frame(window, cx);
    body(window, cx).update(cx, |body, cx| body.set(patch(|cue| cue.pre_wait = 2.0), true, cx));
    assert!(edits(&rx).is_empty(), "only heard so far");
    // The edit is sent while the tasks run, which wait for its reply: dropped on a thread of its own.
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for request in rx {
            if let Request::Edit(op, _) = request {
                let _ = tell.send(*op);
            }
        }
    });
    select(&store, &[other.id], cx);
    frame(window, cx);
    cx.run_until_parked();
    let Ok(EditOp::UpdateCue { cue }) = told.recv_timeout(Duration::from_secs(5)) else {
        panic!("an update")
    };
    assert_eq!((cue.id, cue.pre_wait), (dragged.id, 2.0));
}
