//! The inspector in a window: what it shows for the selection, what it sends, how its rows lay out.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, ElementId, Focusable, TestAppContext, WindowHandle, px, size};
use jq_backend::backend::Request;
use jq_backend::channel::Backend;
use jq_backend::error::{AppError, Error};
use jq_backend::session::EditOp;
use jq_show::{Cue, CueId, CueKind, GroupCue, Show, WaitCue};

use super::edit::patch;
use super::*;
use crate::model::{CueInfo, Preview, ShowModel, View};

fn sound(number: &str, title: &str, output: &str) -> Cue {
    let kind = serde_json::json!({ "file": "a.wav", "output": output });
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
    crate::theme::init_test(cx);
    let mut view = View { name: "Show".into(), show: Show { cues, ..Show::default() }, ..View::default() };
    change(&mut view);
    let (tx, rx) = std::sync::mpsc::channel();
    let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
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

fn frame(window: WindowHandle<Inspector>, cx: &mut TestAppContext) {
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
}

fn body(window: WindowHandle<Inspector>, cx: &mut TestAppContext) -> Entity<InspectorBody> {
    window.read_with(cx, |inspector, _| inspector.body.clone()).unwrap().expect("a body")
}

/// The edits sent so far (their reply channels dropped).
fn edits(rx: &Receiver<Request>) -> Vec<EditOp> {
    rx.try_iter()
        .filter_map(|request| match request {
            Request::Edit(op, _) => Some(*op),
            _ => None,
        })
        .collect()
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
        // The output row of the main tab.
        assert!(window.try_find("select-output").is_some());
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
        store.state.preview = Some(Preview { cue: id, playing: true, progress: 0.25 });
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
        assert!(window.try_find("select-output").is_some());
    })
    .unwrap();
    let body = body(window, cx);
    let output = body.read_with(cx, |body, _| body.edit.value(super::main_tab::output));
    assert!(output.is_mixed());
    body.update(cx, |body, cx| {
        let change = patch(|cue| {
            if let CueKind::Sound(sound) = &mut cue.kind {
                sound.output = "main".into();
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
    assert!(body(window, cx).read_with(cx, |body, _| body.edit.locked));
}

/// A group's cues are listed; the label sits beside its control, or on top of it in a narrow panel.
#[gpui_kit::test]
fn rows_put_the_label_on_top_when_narrow(cx: &mut TestAppContext) {
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![wait("1.1")], ..GroupCue::default() }));
    let id = group.id;
    let (window, store, _rx) = harness(vec![group], |_| {}, cx);
    select(&store, &[id], cx);
    let name = t!("control_main.cues");
    let label_id = ElementId::Name(format!("field-label-{name}").into());
    let control_id = ElementId::Name(format!("field-control-{name}").into());
    let layout = |cx: &mut TestAppContext, width: f32| {
        cx.simulate_window_resize(window.into(), size(px(width), px(700.0)));
        cx.update_window(window.into(), |_, window, cx| {
            // The first frame measures the width, the second lays out by it.
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find("edit-group").is_some());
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
