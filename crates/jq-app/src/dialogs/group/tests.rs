use std::sync::mpsc::Receiver;

use gpui_kit::test::{TestEventExt, TestWindowExt};
use gpui_kit::{TestAppContext, WindowHandle};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_show::{GroupCue, Show, WaitCue};

use super::*;
use crate::commands::Place;
use crate::model::{ShowModel, View};
use crate::panels::cues::toolbar::{Adds, add_groups_at};
use crate::testing::edits;

fn wait(number: &str) -> Cue {
    let mut cue = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
    cue.number = number.into();
    cue
}

/// The dialog on a group of `cues`; its id and the cues'.
fn dialog(
    cx: &mut TestAppContext,
    cues: usize,
    show_mode: bool,
) -> (WindowHandle<GroupDialog>, Entity<Store>, Receiver<Request>, CueId, Vec<CueId>) {
    let inner: Vec<Cue> = (1..=cues).map(|n| wait(&format!("1.{n}"))).collect();
    let ids = inner.iter().map(|cue| cue.id).collect();
    let group = Cue::new(CueKind::Group(GroupCue { cues: inner, ..GroupCue::default() }));
    let id = group.id;
    let mut view = View { show: Show { cues: vec![group], ..Show::default() }, ..View::default() };
    view.settings.show_mode = show_mode;
    let (store, rx) = crate::testing::store_of(view, cx);
    let window = cx.add_window({
        let store = store.clone();
        move |_, cx| GroupDialog::new(store, id, cx)
    });
    (window, store, rx, id, ids)
}

/// Audio files dropped onto the list become sound cues of the group where they are let go, a row standing where
/// they would go; the drop is welcome only over the list.
#[gpui_kit::test]
fn audio_files_dropped_onto_the_list_join_the_group(cx: &mut TestAppContext) {
    use gpui_kit::{ExternalPaths, FileDropEvent, PlatformInput};
    let media = jq_testdir::folder("jq-app-test");
    let file = media.join("Rain.wav");
    std::fs::write(&file, b"RIFF").unwrap();
    let group =
        Cue::new(CueKind::Group(GroupCue { cues: vec![wait("1.1"), wait("1.2")], ..GroupCue::default() }));
    let id = group.id;
    let mut view = View { show: Show { cues: vec![group], ..Show::default() }, ..View::default() };
    view.settings.show_mode = false;
    view.media_dir = media.to_path_buf();
    let (store, requests) = crate::testing::store_of(view, cx);
    // The edit is sent while the test waits (after the import), and the store waits for its answer on the test
    // thread: a thread of its own takes the requests and drops their replies, which answers them at once.
    let (edited, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for request in requests {
            if let Request::Edit(op, _) = request {
                let _ = edited.send(*op);
            }
        }
    });
    let window = cx.add_window({
        let store = store.clone();
        move |_, cx| GroupDialog::new(store, id, cx)
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let row = window.find(("group-cue", 1usize)).bounds();
        let at = point(row.center().x, row.top() + px(2.0));
        let paths = ExternalPaths([file.clone()].into_iter().collect());
        let entered = window
            .dispatch_event(PlatformInput::FileDrop(FileDropEvent::Entered { position: at, paths }), cx);
        assert!(entered.default_prevented);
        window.render_frame(cx);
        assert!(window.try_find("drop-zone").is_some());
        // The row standing for the file takes the second row's place, which makes room; it stays put.
        for _ in 0..2 {
            window.render_frame(cx);
            assert_eq!(window.find("files-row").bounds().top(), row.top());
            assert!(window.find(("group-cue", 1usize)).bounds().top() > row.top());
        }
        // The new cue's title (a soundboard cue gets no number).
        assert_eq!(window.find("files-row").label(), Some("Rain"));
        let elsewhere =
            PlatformInput::FileDrop(FileDropEvent::Pending { position: point(px(900.0), px(300.0)) });
        assert!(!window.dispatch_event(elsewhere, cx).default_prevented, "not over the inspector");
        window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Pending { position: at }), cx);
        window.render_frame(cx);
        window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position: at }), cx);
        window.render_frame(cx);
        assert!(window.try_find("drop-zone").is_none());
    })
    .unwrap();
    cx.run_until_parked();
    let ops: Vec<EditOp> = rx.recv_timeout(std::time::Duration::from_secs(5)).into_iter().collect();
    assert!(
        matches!(&ops[..], [EditOp::AddSounds { paths, index: Some(1), group: Some(group), .. }] if paths == std::slice::from_ref(&file) && *group == id),
        "{ops:?}"
    );
}

/// The first cue is picked and in the inspector; up is disabled for it, down moves it one place on.
#[gpui_kit::test]
fn the_first_cue_is_picked_and_moves(cx: &mut TestAppContext) {
    let (window, _, requests, _, ids) = dialog(cx, 3, false);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(("group-cue", 2usize)).is_some());
        assert!(window.try_find("group-select-left").is_none(), "the inspector shows the picked cue");
        assert_eq!(window.find("group-up").disabled(), Some(true));
        window.click("group-down", cx);
    })
    .unwrap();
    let ops = edits(&requests);
    assert!(matches!(&ops[..], [EditOp::Move { ids: moved, to: 1 }] if moved == &ids[..1]), "{ops:?}");
    cx.run_until_parked();
}

/// Delete (button or key) removes the picked cue and picks the next one; duplicate copies it.
#[gpui_kit::test]
fn delete_and_duplicate_the_picked_cue(cx: &mut TestAppContext) {
    let (window, _, requests, _, ids) = dialog(cx, 3, false);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("group-cue", 1usize), cx);
        window.render_frame(cx);
        window.click("group-duplicate", cx);
        window.click("group-delete", cx);
    })
    .unwrap();
    let ops = edits(&requests);
    assert!(matches!(ops[0], EditOp::Duplicate { id, linked: false } if id == ids[1]), "{:?}", ops[0]);
    assert!(matches!(&ops[1], EditOp::Delete { ids: gone } if gone == &ids[1..2]), "{:?}", ops[1]);
    window.update(cx, |dialog, _, _| assert_eq!(dialog.selection.selected, Some(ids[2]))).unwrap();
    let close = window.update(cx, |dialog, _, _| dialog.close.clone()).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.focus(&close, cx);
        window.press("delete", cx);
    })
    .unwrap();
    assert!(matches!(&edits(&requests)[..], [EditOp::Delete { ids: gone }] if gone == &ids[2..]));
    cx.run_until_parked();
}

/// In the group of a soundboard button, too, the copy is picked once the show has it.
#[gpui_kit::test]
fn a_copy_in_a_buttons_group_is_picked(cx: &mut TestAppContext) {
    let (window, store, requests, group, ids) = dialog(cx, 2, false);
    store.update(cx, |store, _| {
        let mut view = store.show.as_ref().unwrap().view.clone();
        let own = view.show.cues.remove(0);
        let mut page = jq_show::BoardPage::new("Page".into());
        page.buttons.push(jq_show::BoardButton::own(jq_show::Cell::new(0, 0), own));
        view.show.soundboard.push(page);
        store.show = Some(ShowModel::new(view));
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("group-duplicate", cx);
    })
    .unwrap();
    window
        .update(cx, |dialog, _, cx| assert_eq!(dialog.grouping(cx), Some(false), "can be grouped"))
        .unwrap();
    let reply = requests.try_iter().find_map(|request| match request {
        Request::Edit(op, reply) if matches!(*op, EditOp::Duplicate { id, .. } if id == ids[0]) => {
            Some(reply)
        }
        _ => None,
    });
    let copy = wait("");
    let picked = copy.id;
    store.update(cx, |store, _| {
        let mut view = store.show.as_ref().unwrap().view.clone();
        let Some(CueKind::Group(inner)) = view.show.cue_mut(group).map(|cue| &mut cue.kind) else {
            panic!("a group");
        };
        inner.cues.insert(1, copy);
        store.show = Some(ShowModel::new(view));
    });
    reply.expect("the edit was sent").send(Ok(0)).unwrap();
    // The answer comes from another thread.
    cx.executor().allow_parking();
    cx.run_until_parked();
    window.update(cx, |dialog, _, _| assert_eq!(dialog.selection.selected, Some(picked))).unwrap();
}

/// New cues go into the group after the picked one; the add menu leaves out scene markers (groups nest).
#[gpui_kit::test]
fn adds_into_the_group(cx: &mut TestAppContext) {
    let (window, _, requests, group, _) = dialog(cx, 2, false);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("group-add-volume", cx);
    })
    .unwrap();
    let ops = edits(&requests);
    cx.run_until_parked();
    assert!(
        matches!(ops[..], [EditOp::AddControl { kind: ControlKind::Volume, index: Some(1), targets: None, group: Some(g) }] if g == group),
        "{ops:?}"
    );
    let entries: Vec<Adds> = add_groups_at(Place::in_group(group, 0))
        .into_iter()
        .flat_map(|(_, entries)| entries)
        .map(|(_, _, adds)| adds)
        .collect();
    assert!(entries.contains(&Adds::Cue(Add::Group)) && !entries.contains(&Adds::Cue(Add::Scene)));
    assert!(
        entries.contains(&Adds::Cue(Add::Wait)) && entries.contains(&Adds::Files(commands::Files::Playlist))
    );
}

/// Show mode locks every button; an empty group says so and asks to pick a cue.
#[gpui_kit::test]
fn show_mode_and_an_empty_group(cx: &mut TestAppContext) {
    let (window, _, _, _, _) = dialog(cx, 2, true);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        for id in ["group-down", "group-duplicate", "group-delete", "group-add-sound", "group-add-more"] {
            assert_eq!(window.find(id).disabled(), Some(true), "{id}");
        }
    })
    .unwrap();
    let (window, _, _, _, _) = dialog(cx, 0, false);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("group-empty").is_some());
        assert!(window.try_find("group-select-left").is_some());
        assert_eq!(window.find("group-delete").disabled(), Some(true));
    })
    .unwrap();
}

/// A group deleted meanwhile closes the dialog.
#[gpui_kit::test]
fn closes_when_the_group_goes(cx: &mut TestAppContext) {
    let (window, store, _, _, _) = dialog(cx, 1, false);
    let closed = std::rc::Rc::new(std::cell::Cell::new(false));
    let entity = window.root(cx).unwrap();
    cx.update(|cx| {
        let closed = closed.clone();
        cx.subscribe(&entity, move |_, _: &DismissEvent, _| closed.set(true)).detach();
    });
    store.update(cx, |store, cx| {
        store.show = Some(ShowModel::new(View::default()));
        cx.notify();
    });
    cx.run_until_parked();
    assert!(closed.get());
}

/// A nested group's caret shows its cues under it, indented, without picking it; they are picked, moved and added
/// to in their own list. Closed with one of them picked, the group is picked. Opening the dialog on a nested group
/// opens it in place, picked.
#[gpui_kit::test]
fn a_nested_group_opens_in_the_list(cx: &mut TestAppContext) {
    let (first, second) = (wait(""), wait(""));
    let (first_id, second_id) = (first.id, second.id);
    let nested = Cue::new(CueKind::Group(GroupCue { cues: vec![first, second], ..GroupCue::default() }));
    let nested_id = nested.id;
    let outer = Cue::new(CueKind::Group(GroupCue { cues: vec![wait(""), nested], ..GroupCue::default() }));
    let outer_id = outer.id;
    let mut view = View { show: Show { cues: vec![outer], ..Show::default() }, ..View::default() };
    view.settings.show_mode = false;
    let (store, requests) = crate::testing::store_of(view, cx);
    let window = cx.add_window({
        let store = store.clone();
        move |_, cx| GroupDialog::new(store, outer_id, cx)
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(("group-cue", 2usize)).is_none(), "closed");
        assert!(window.try_find(("group-caret", 0usize)).is_none(), "no caret on a cue");
        window.click(("group-caret", 1usize), cx);
        window.render_frame(cx);
        assert!(window.try_find(("group-cue", 3usize)).is_some(), "its two cues under it");
        window.click(("group-cue", 3usize), cx);
        window.render_frame(cx);
        assert_eq!(window.find("group-down").disabled(), Some(true), "the last of its list");
        window.click("group-up", cx);
        window.click("group-add-volume", cx);
    })
    .unwrap();
    let ops = edits(&requests);
    assert!(matches!(&ops[0], EditOp::Move { ids, to: 0 } if ids == &[second_id]), "{:?}", ops[0]);
    assert!(
        matches!(ops[1], EditOp::AddControl { index: Some(2), group: Some(g), .. } if g == nested_id),
        "after it, in the nested group: {:?}",
        ops[1]
    );
    window
        .update(cx, |dialog, _, cx| {
            assert_eq!(dialog.selection.selected, Some(second_id));
            dialog.set_open(nested_id, false, cx);
            assert_eq!(dialog.selection.selected, Some(nested_id), "closed, the group is picked");
            dialog.select(Some(first_id), cx);
            dialog.show_group(nested_id, cx);
            assert_eq!((dialog.group, dialog.selection.selected), (outer_id, Some(nested_id)));
            assert!(dialog.open.contains(&nested_id));
        })
        .unwrap();
    cx.run_until_parked();
}

/// A nested group in the dialog's (open) and two cues before it; their ids, the window, the store and the
/// requests sent.
#[allow(clippy::type_complexity)]
fn nested(
    cx: &mut TestAppContext,
) -> (WindowHandle<GroupDialog>, Entity<Store>, Receiver<Request>, CueId, CueId, Vec<CueId>) {
    let inner = Cue::new(CueKind::Group(GroupCue { cues: vec![wait("")], ..GroupCue::default() }));
    let inner_id = inner.id;
    let cues = vec![wait(""), wait(""), inner];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let outer = Cue::new(CueKind::Group(GroupCue { cues, ..GroupCue::default() }));
    let outer_id = outer.id;
    let mut view = View { show: Show { cues: vec![outer], ..Show::default() }, ..View::default() };
    view.settings.show_mode = false;
    view.can_paste = true;
    let (store, requests) = crate::testing::store_of(view, cx);
    let window = cx.add_window({
        let store = store.clone();
        move |_, cx| GroupDialog::new(store, outer_id, cx)
    });
    window.update(cx, |dialog, _, cx| dialog.set_open(inner_id, true, cx)).unwrap();
    (window, store, requests, outer_id, inner_id, ids)
}

/// Ctrl and Shift pick several cues; Delete, Ctrl+C and Ctrl+X act on them all, Ctrl+V pastes after the last.
#[gpui_kit::test]
fn the_keys_act_on_the_picked_cues(cx: &mut TestAppContext) {
    let (window, _, requests, _, _, ids) = nested(cx);
    let close = window.update(cx, |dialog, _, _| dialog.close.clone()).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("group-cue", 0usize), cx);
        window.render_frame(cx);
        window.click_with_modifiers(("group-cue", 1usize), gpui_kit::Modifiers::shift(), cx);
        window.render_frame(cx);
        window.focus(&close, cx);
        for key in ["ctrl-c", "ctrl-x", "ctrl-v", "delete"] {
            window.press(key, cx);
        }
    })
    .unwrap();
    let ops = edits(&requests);
    let two = &ids[..2];
    assert!(matches!(&ops[0], EditOp::Copy { ids } if ids == two), "{:?}", ops[0]);
    assert!(matches!(&ops[1], EditOp::Cut { ids } if ids == two), "{:?}", ops[1]);
    assert!(
        matches!(ops[2], EditOp::Paste { after: Some(after), linked: false } if after == ids[2]),
        "{:?}",
        ops[2]
    );
    assert!(matches!(&ops[3], EditOp::Delete { ids: gone } if gone == &ids[2..]), "{:?}", ops[3]);
    cx.run_until_parked();
}

/// A right click opens the menu of the cue under the pointer, which pastes into the group when nothing is picked.
#[gpui_kit::test]
fn the_context_menu_acts_on_the_cue_under_the_pointer(cx: &mut TestAppContext) {
    let (window, _, requests, outer, _, ids) = nested(cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click(("group-cue", 1usize), cx);
        window.render_frame(cx);
        // Above, below, a separator, copy.
        assert_eq!(window.find(("menu-item", 3usize)).label(), Some(t!("cuemenu.copy").as_str()));
        window.click(("menu-item", 3usize), cx);
    })
    .unwrap();
    assert!(matches!(&edits(&requests)[..], [EditOp::Copy { ids: copied }] if copied == &ids[1..2]));
    window
        .update(cx, |dialog, _, cx| {
            dialog.select(None, cx);
            dialog.paste(cx);
        })
        .unwrap();
    let ops = edits(&requests);
    assert!(
        matches!(ops[..], [EditOp::PasteInto { group: Some(group), index: None, linked: false }] if group == outer),
        "{ops:?}"
    );
    cx.run_until_parked();
}

/// A row dragged between the nested group's cue and the end goes into the nested group; the line shows where.
#[gpui_kit::test]
fn rows_are_dragged_into_a_nested_group(cx: &mut TestAppContext) {
    let (window, _, requests, _, inner, ids) = nested(cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let from = window.find(("group-cue", 0usize)).bounds().center();
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(from + point(px(0.0), px(10.0)), Some(MouseButton::Left), cx);
        window.render_frame(cx);
        // The lower half of the nested group's last cue (row 3): after it, still in the group.
        let last = window.find(("group-cue", 3usize)).bounds();
        let at = point(from.x, last.bottom() - px(3.0));
        window.pointer_move(at, Some(MouseButton::Left), cx);
        window.render_frame(cx);
        assert!(window.try_find("group-drag-line").is_some());
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    let ops = edits(&requests);
    assert!(
        matches!(&ops[..], [EditOp::MoveInto { ids: moved, group: Some(g), to: 1 }] if moved == &ids[..1] && *g == inner),
        "{ops:?}"
    );
    cx.run_until_parked();
}

/// Down and Up pick the next and previous row (Shift: the rows up to it), Left closes the nested group around the
/// picked cue, Right opens the picked group; not from inside the inspector.
/// A click that no control takes (here on the inspector's placeholder) leaves the focus in the dialog: its keys
/// still work.
#[gpui_kit::test]
fn the_keys_work_after_a_click_on_no_control(cx: &mut TestAppContext) {
    let (window, _, _, _, ids) = dialog(cx, 2, false);
    window
        .update(cx, |dialog, _, cx| {
            dialog.selection = Selection::default();
            cx.notify();
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        window.click("group-select-left", cx);
        window.press("down", cx);
    })
    .unwrap();
    let (focused, picked) = cx
        .update_window(window.into(), |_, window, cx| {
            let dialog = window.root::<GroupDialog>().unwrap().unwrap();
            let dialog = dialog.read(cx);
            (dialog.focus.is_focused(window), dialog.selection.selected)
        })
        .unwrap();
    assert!(focused, "the dialog has the focus");
    assert_eq!(picked, Some(ids[0]));
}

#[gpui_kit::test]
fn the_arrow_keys_walk_the_rows(cx: &mut TestAppContext) {
    let (window, _, _, _, inner, ids) = nested(cx);
    let close = window.update(cx, |dialog, _, _| dialog.close.clone()).unwrap();
    let picked =
        |cx: &mut TestAppContext| window.update(cx, |dialog, _, _| dialog.selection.clone()).unwrap();
    let press = |key: &str, cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.focus(&close, cx);
            window.press(key, cx);
        })
        .unwrap();
    };
    assert_eq!(picked(cx).selected, Some(ids[0]), "the first row, picked when it opens");
    press("down", cx);
    assert_eq!(picked(cx).selected, Some(ids[1]));
    for _ in 0..2 {
        press("down", cx);
    }
    let in_inner = picked(cx).selected.unwrap();
    assert!(!ids.contains(&in_inner), "the nested group's cue");
    press("left", cx);
    assert_eq!(picked(cx).selected, Some(inner), "its group closed and picked");
    press("right", cx);
    assert!(window.update(cx, |dialog, _, _| dialog.open.contains(&inner)).unwrap());
    press("up", cx);
    press("shift-up", cx);
    let selection = picked(cx);
    assert!(selection.contains(ids[0]) && selection.contains(ids[1]), "{selection:?}");
}

/// A group fits into a group with room for one level more, as the add menus show.
#[gpui_kit::test]
fn a_group_is_added_only_where_it_fits(cx: &mut TestAppContext) {
    let (_, store, _, outer, inner, _) = nested(cx);
    let deepest = Cue::new(CueKind::Group(GroupCue::default()));
    let deepest_id = deepest.id;
    store.update(cx, |store, _| {
        let mut view = store.show.as_ref().unwrap().view.clone();
        let Some(CueKind::Group(group)) = view.show.cue_mut(inner).map(|cue| &mut cue.kind) else {
            panic!("a group")
        };
        group.cues.push(deepest);
        store.show = Some(ShowModel::new(view));
    });
    store.read_with(cx, |store, _| {
        let fits = |group| commands::fits(store, Add::Group, Place::in_group(group, 0));
        assert!(fits(outer) && fits(inner));
        assert!(!fits(deepest_id), "a fourth level");
        assert!(commands::fits(store, Add::Wait, Place::in_group(deepest_id, 0)));
    });
}

/// The picked cue leaves the group (an undo): nothing is picked any more, so Delete does nothing.
#[gpui_kit::test]
fn a_cue_gone_from_the_group_is_not_acted_on(cx: &mut TestAppContext) {
    let (window, store, requests, group, ids) = dialog(cx, 2, false);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("group-cue", 1usize), cx);
    })
    .unwrap();
    store.update(cx, |store, cx| {
        let mut view = store.show.as_ref().unwrap().view.clone();
        let cue = view.show.cues.iter_mut().find(|cue| cue.id == group).unwrap();
        let CueKind::Group(inner) = &mut cue.kind else { panic!("a group") };
        let moved = inner.cues.pop().unwrap();
        assert_eq!(moved.id, ids[1]);
        view.show.cues.push(moved);
        store.show = Some(ShowModel::new(view));
        cx.notify();
    });
    let close = window.update(cx, |dialog, _, _| dialog.close.clone()).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("group-delete").disabled(), Some(true));
        assert_eq!(window.find("group-duplicate").disabled(), Some(true));
        window.focus(&close, cx);
        window.press("delete", cx);
    })
    .unwrap();
    assert!(edits(&requests).is_empty());
}
