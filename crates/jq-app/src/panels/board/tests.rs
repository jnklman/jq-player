use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    ExternalPaths, FileDropEvent, MouseButton, MouseUpEvent, PlatformInput, ScrollDelta, ScrollEvent,
    TestAppContext, TouchClaim, TouchId, TouchPhase, TouchPressEvent, WindowHandle, size,
};
use jq_backend::backend::Request;
use jq_show::{BoardButton, CueId, Show};

use super::dragging::{cell_at, with_moved};
use super::*;
use crate::board::tests::{board, edits, store as store_of};
use crate::store::ClickKey;

fn panel(
    cx: &mut TestAppContext,
    show: Show,
    show_mode: bool,
) -> (WindowHandle<Soundboard>, Entity<Store>, Receiver<Request>) {
    crate::theme::init_test(cx);
    let (store, requests) = store_of(cx, show);
    store.update(cx, |store, _| {
        store.show.as_mut().unwrap().view.settings.show_mode = show_mode;
    });
    let window = cx.add_window({
        let store = store.clone();
        |window, cx| Soundboard::new(store, window, cx)
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.activate_window();
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    (window, store, requests)
}

fn actions(requests: &Receiver<Request>) -> Vec<Action> {
    requests
        .try_iter()
        .filter_map(|request| match request {
            Request::Action(action) => Some(action),
            _ => None,
        })
        .collect()
}

#[test]
fn a_point_is_in_the_nearest_cell() {
    // Four columns of 100 and three rows of 50, with the gaps between them.
    let bounds = Bounds::new(point(px(10.0), px(20.0)), size(px(400.0 + 3.0 * GAP), px(150.0 + 2.0 * GAP)));
    let at = |x: f32, y: f32| {
        let cell = cell_at(bounds, 4, 3, point(px(x), px(y)));
        (cell.column, cell.row)
    };
    assert_eq!(cell_size(bounds, 4, 3), (100.0, 50.0));
    assert_eq!(at(11.0, 21.0), (0, 0));
    assert_eq!(at(120.0, 80.0), (1, 1));
    assert_eq!(at(409.0 + 3.0 * GAP, 169.0 + 2.0 * GAP), (3, 2));
    assert_eq!((at(0.0, 0.0), at(900.0, 900.0)), ((0, 0), (3, 2)), "outside");
}

/// Every page draws in both modes with an accessibility client connected (a touch connects one on Windows), where two
/// elements with equal ids are a duplicate node, which ends a debug build.
#[gpui_kit::test]
fn the_pages_have_ids_of_their_own(cx: &mut TestAppContext) {
    crate::theme::init_test(cx);
    let show = board();
    let pages: Vec<_> = show.soundboard.iter().map(|page| page.id).collect();
    let (store, _requests) = store_of(cx, show);
    let (_view, vcx) = cx.add_window_view({
        let store = store.clone();
        |window, cx| Soundboard::new(store, window, cx)
    });
    vcx.simulate_accessibility_activation();
    for show_mode in [false, true] {
        for page in &pages {
            store.update(vcx, |store, cx| {
                store.show.as_mut().unwrap().view.settings.show_mode = show_mode;
                board::open_page(store, *page, !show_mode, cx);
            });
            vcx.update(|window, _| window.refresh());
            vcx.run_until_parked();
            assert!(vcx.update(|window, _| window.is_a11y_active()));
        }
    }
}

/// The menu of an empty cell has what it can hold in two submenus; a button that does an action has no entries for
/// arming, flagging and presets, which are a cue's.
#[gpui_kit::test]
fn the_menus_have_only_what_the_cell_can_use(cx: &mut TestAppContext) {
    let mut show = board();
    show.soundboard[0].buttons.truncate(1);
    let first = show.soundboard[0].buttons[0].cell;
    let columns = usize::from(show.soundboard[0].columns);
    let button = usize::from(first.row) * columns + usize::from(first.column);
    show.soundboard[0].buttons[0].content =
        jq_show::ButtonContent::Action(jq_show::ButtonAction::new(jq_show::BoardAction::StopAll));
    let (window, _store, _requests) = panel(cx, show, false);
    let labels = |id: &'static str, window: &mut Window| -> Vec<String> {
        (0usize..40).filter_map(|i| Some(window.try_find((id, i))?.label()?.to_owned())).collect()
    };
    cx.update_window(window.into(), |_, window, cx| {
        window.right_click(("board-cell", button + 1), cx);
        window.render_frame(cx);
        assert_eq!(labels("menu-item", window), [t!("cuemenu.paste")]);
        assert_eq!(labels("menu-sub-trigger", window), [t!("cuemenu.add"), t!("board.action")]);
        window.press("escape", cx);
        window.render_frame(cx);
        window.right_click(("board-button", button), cx);
        window.render_frame(cx);
        let edits = [t!("cuemenu.copy"), t!("cuemenu.cut"), t!("cuemenu.paste"), t!("group.duplicate")];
        let expected: Vec<String> = edits.into_iter().chain([t!("common.delete")]).collect();
        assert_eq!(labels("menu-button", window), expected);
        assert!(labels("menu-item", window).is_empty(), "nothing of a cue's");
        assert_eq!(labels("menu-sub-trigger", window), [t!("board.move_to_page")]);
    })
    .unwrap();
}

/// "Duplicate linked" links the copy of a button's own cue; a link has no cue of its own to link.
#[gpui_kit::test]
fn a_buttons_own_cue_is_duplicated_linked(cx: &mut TestAppContext) {
    let show = board();
    let buttons: Vec<_> = show.soundboard[0].buttons.iter().map(|button| button.id).collect();
    let (store, requests) = store_of(cx, show);
    for (button, sent) in [(buttons[0], 1), (buttons[1], 0)] {
        store.update(cx, |store, cx| {
            store.board = Some(board::Pick::Button(button));
            crate::commands::duplicate(store, true, cx);
        });
        let edits = edits(&requests);
        assert_eq!(edits.len(), sent, "{edits:?}");
        assert!(edits.iter().all(|op| op.contains("linked: true")), "{edits:?}");
    }
}

/// Show mode: the cue starts with the press, once, and a cue that sounds while held ends with it.
#[gpui_kit::test]
fn a_press_starts_the_cue_at_once(cx: &mut TestAppContext) {
    let mut show = board();
    let own = own_cue(&mut show);
    own.release_trigger = true;
    let id = own.id;
    let (window, store, requests) = panel(cx, show, true);
    cx.update_window(window.into(), |_, window, cx| {
        let at = window.find(("board-button", 0usize)).bounds().center();
        let press = |at| {
            PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                click_count: 1,
                ..Default::default()
            })
        };
        window.dispatch_event(press(at), cx);
        assert_eq!(actions(&requests), [Action::StartCue(id)]);
        window.render_frame(cx);
        // Let go elsewhere.
        let up = MouseUpEvent {
            button: MouseButton::Left,
            position: point(px(1.0), px(1.0)),
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
        assert_eq!(actions(&requests), [Action::ReleaseCue(id)]);
        window.render_frame(cx);
        window.click(("board-button", 0usize), cx);
    })
    .unwrap();
    assert_eq!(actions(&requests), [Action::StartCue(id), Action::ReleaseCue(id)], "one start a click");
    assert!(store.read_with(cx, |store, _| store.board.is_none()), "nothing is selected");
}

/// Show mode: fingers besides the first, which is the mouse, press and hold buttons by themselves, stop the board
/// and open pages, also right after a key press.
#[gpui_kit::test]
fn several_fingers_press_several_buttons(cx: &mut TestAppContext) {
    let mut show = board();
    own_cue(&mut show).release_trigger = true;
    let first = show.soundboard[0].buttons[0].clone();
    // Another held sound, under the second button.
    let mut other = first.own_cue().unwrap().clone();
    other.id = CueId::new();
    let cell = show.soundboard[0].buttons[1].cell;
    show.soundboard[0].buttons[1] = BoardButton::own(cell, other.clone());
    let index = |cell: Cell| {
        usize::from(cell.row) * usize::from(show.soundboard[0].columns) + usize::from(cell.column)
    };
    let (held, other_at) = (index(first.cell), index(cell));
    let (cue, other) = (first.cue_id().unwrap(), other.id);
    let (window, store, requests) = panel(cx, show.clone(), true);
    store.update(cx, |store, cx| {
        store.state.active = vec![crate::model::Active { cue, ..Default::default() }];
        cx.notify();
    });
    cx.run_until_parked();
    let finger = |id: u64, phase: TouchPhase, position: Point<Pixels>| {
        PlatformInput::TouchPress(TouchPressEvent { id: TouchId(id), phase, position })
    };
    let send = |cx: &mut TestAppContext, event: PlatformInput| {
        cx.update_window(window.into(), |_, window, cx| window.dispatch_event(event, cx)).unwrap();
        actions(&requests)
    };
    let (a, b, stop, tab) = cx
        .update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            (
                window.find(("board-button", held)).bounds().center(),
                window.find(("board-button", other_at)).bounds().center(),
                window.find("board-stop").bounds().center(),
                window.find(("board-tab", 1usize)).bounds().center(),
            )
        })
        .unwrap();
    let key = gpui_kit::KeyDownEvent {
        keystroke: gpui_kit::Keystroke::parse("f9").unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    let down = gpui_kit::MouseDownEvent { button: MouseButton::Left, position: a, ..Default::default() };
    assert_eq!(send(cx, PlatformInput::MouseDown(down)), [Action::StartCue(cue)]);
    send(cx, PlatformInput::KeyDown(key));
    assert_eq!(send(cx, finger(1, TouchPhase::Started, b)), [Action::StartCue(other)]);
    // A third on the first one's button starts it over; it goes on until both are gone.
    assert_eq!(send(cx, finger(2, TouchPhase::Started, a)), [Action::StartCue(cue)]);
    let up = MouseUpEvent { button: MouseButton::Left, position: a, ..Default::default() };
    assert_eq!(send(cx, PlatformInput::MouseUp(up)), []);
    assert_eq!(send(cx, finger(2, TouchPhase::Ended, b)), [Action::ReleaseCue(cue)]);
    // The title row and the tabs, while the other is still held.
    assert_eq!(send(cx, finger(3, TouchPhase::Started, stop)), [Action::StopBoard]);
    assert_eq!(send(cx, finger(3, TouchPhase::Ended, stop)), [], "once");
    let page = show.soundboard[1].id;
    assert_eq!(send(cx, finger(4, TouchPhase::Started, tab)), [Action::OpenPage(page)]);
    assert_eq!(send(cx, finger(1, TouchPhase::Cancelled, tab)), [Action::ReleaseCue(other)]);
    assert!(window.read_with(cx, |board, _| board.pressed.is_empty()).unwrap());
    // Everything is let go with the panel.
    send(cx, finger(5, TouchPhase::Started, a));
    send(cx, finger(6, TouchPhase::Started, b));
    window.update(cx, |board, _, cx| board.let_all_go(cx)).unwrap();
    assert_eq!(actions(&requests), [Action::ReleaseCue(cue), Action::ReleaseCue(other)]);
}

/// Enter and Space hold the focused button as the mouse does: its cue starts as the key goes down, a held key repeats
/// nothing, and a cue with a release trigger is released as it goes up.
#[gpui_kit::test]
fn a_key_holds_the_focused_button(cx: &mut TestAppContext) {
    use gpui_kit::test::TestEventExt;
    let mut show = board();
    let cue = own_cue(&mut show);
    cue.release_trigger = true;
    let cue = cue.id;
    let (window, store, requests) = panel(cx, show, true);
    for (name, key) in [("enter", ClickKey::Enter), ("space", ClickKey::Space)] {
        cx.update_window(window.into(), |_, window, cx| {
            // The tabs come first.
            let focused = |window: &Window| window.find(("board-button", 0usize)).focused() == Some(true);
            for _ in 0..12 {
                if focused(window) {
                    break;
                }
                window.focus_next(cx);
                window.render_frame(cx);
            }
            assert!(focused(window));
            window.key_down(name, false, cx);
            window.key_down(name, true, cx);
        })
        .unwrap();
        assert_eq!(actions(&requests), [Action::StartCue(cue)], "{name}");
        // The window tells of the key's release wherever the focus is.
        cx.update_window(window.into(), |_, window, cx| window.key_up(name, cx)).unwrap();
        store.update(cx, |_, cx| cx.emit(StoreEvent::ClickKeyUp(key)));
        cx.run_until_parked();
        assert_eq!(actions(&requests), [Action::ReleaseCue(cue)], "{name} is no click as well");
    }
}

/// The edit mode's toolbar acts on the selected button, whatever the list's would do.
#[gpui_kit::test]
fn the_toolbar_acts_on_the_button(cx: &mut TestAppContext) {
    let mut show = board();
    let own = own_cue(&mut show).id;
    let buttons: Vec<_> = show.soundboard[0].buttons.iter().map(|button| button.id).collect();
    let (window, store, requests) = panel(cx, show, false);
    store.update(cx, |store, _| store.show.as_mut().unwrap().view.can_paste = true);
    let press_all = |cx: &mut TestAppContext| {
        for id in ["board-copy", "board-cut", "board-paste", "board-duplicate", "board-delete"] {
            crate::testing::click(window, id, cx);
        }
        edits(&requests).iter().map(|op| op.split([' ', '{']).next().unwrap().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(press_all(cx), ["Board(Fill"], "nothing selected: pasted into the first free cell");
    store.update(cx, |store, cx| store.pick(Pick::Button(buttons[0]), cx));
    let all = ["Copy", "Cut", "Board(Fill", "Duplicate", "Board(DeleteButtons"];
    assert_eq!(press_all(cx), all);
    store.update(cx, |store, cx| store.pick(Pick::Button(buttons[1]), cx));
    assert_eq!(
        press_all(cx),
        ["Copy", "Board(Fill", "Board(AddLinks", "Board(DeleteButtons"],
        "a link is not cut"
    );
    store.update(cx, |store, cx| {
        store.pick(Pick::Button(buttons[0]), cx);
        board::paste_over(store, true, cx);
    });
    let sent = edits(&requests);
    assert!(
        sent.len() == 1 && sent[0].contains("PasteReplace") && sent[0].contains(&format!("{own:?}")),
        "{sent:?}"
    );
}

/// Show mode: a button whose cue was deleted goes down and up again like any other; the show thread says
/// that its cue is gone.
#[gpui_kit::test]
fn a_button_without_its_cue_still_goes_down(cx: &mut TestAppContext) {
    let mut show = board();
    show.cues.clear();
    let link = show.soundboard[0].buttons[1].clone();
    let gone = link.cue_id().unwrap();
    let index =
        usize::from(link.cell.row) * usize::from(show.soundboard[0].columns) + usize::from(link.cell.column);
    let (window, _store, requests) = panel(cx, show, true);
    let pressed = |cx: &mut TestAppContext| {
        window.read_with(cx, |board, _| board.pressed.first().map(|pressed| pressed.button)).unwrap()
    };
    let at = cx
        .update_window(window.into(), |_, window, cx| {
            let at = window.find(("board-button", index)).bounds().center();
            let press = gpui_kit::MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::MouseDown(press), cx);
            window.render_frame(cx);
            at
        })
        .unwrap();
    assert_eq!(pressed(cx), Some(link.id));
    cx.update_window(window.into(), |_, window, cx| {
        let up =
            MouseUpEvent { button: MouseButton::Left, position: at, click_count: 1, ..Default::default() };
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
    })
    .unwrap();
    assert_eq!((pressed(cx), actions(&requests)), (None, vec![Action::StartCue(gone)]));
}

/// "Fade board" and "Stop board" work while the board sounds.
#[gpui_kit::test]
fn the_board_is_faded_and_stopped_while_it_sounds(cx: &mut TestAppContext) {
    let show = board();
    let cue = show.soundboard[0].buttons[0].cue_id().unwrap();
    let (window, store, requests) = panel(cx, show, true);
    let click_both = |cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("board-fade", cx);
            window.click("board-stop", cx);
        })
        .unwrap();
    };
    click_both(cx);
    assert_eq!(actions(&requests), [], "silent");
    store.update(cx, |store, cx| {
        store.state.active = vec![crate::model::Active { cue, ..Default::default() }];
        cx.notify();
    });
    click_both(cx);
    assert_eq!(actions(&requests), [Action::FadeBoard, Action::StopBoard]);
}

fn own_cue(show: &mut Show) -> &mut jq_show::Cue {
    match &mut show.soundboard[0].buttons[0].content {
        jq_show::ButtonContent::Cue(cue) => cue,
        _ => unreachable!(),
    }
}

/// Edit mode: a click selects and plays nothing; the selected button's play button does.
#[gpui_kit::test]
fn a_click_selects_while_editing(cx: &mut TestAppContext) {
    let show = board();
    let page = show.soundboard[0].id;
    let button = show.soundboard[0].buttons[0].clone();
    let (window, store, requests) = panel(cx, show, false);
    let picked = |cx: &mut TestAppContext| store.read_with(cx, |store, _| store.board);
    cx.update_window(window.into(), |_, window, cx| {
        window.click(("board-button", 0usize), cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(picked(cx), Some(Pick::Button(button.id)));
    assert_eq!(actions(&requests), []);
    cx.update_window(window.into(), |_, window, cx| {
        window.click("board-play", cx);
        window.click(("board-cell", 7usize), cx);
    })
    .unwrap();
    assert_eq!(actions(&requests), [Action::StartCue(button.cue_id().unwrap())]);
    assert_eq!(picked(cx), Some(Pick::Cell(page, Cell::new(2, 1))));
}

/// The tabs open their page, and select it while editing.
#[gpui_kit::test]
fn tabs_open_pages(cx: &mut TestAppContext) {
    let show = board();
    let beds = show.soundboard[1].id;
    let (window, store, requests) = panel(cx, show, false);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("board-tab", 1usize), cx);
    })
    .unwrap();
    assert_eq!(actions(&requests), [Action::OpenPage(beds)]);
    assert_eq!(store.read_with(cx, |store, _| store.board), Some(Pick::Page(beds)));
}

#[test]
fn a_moved_button_swaps_with_what_is_there() {
    let show = board();
    let page = &show.soundboard[0];
    let (first, second) = (&page.buttons[0], &page.buttons[1]);
    let at = |page: &BoardPage, cell| page.at(cell).map(|button| button.id);
    let mut swapped = page.clone();
    with_moved(&mut swapped, first, second.cell);
    assert_eq!((at(&swapped, second.cell), at(&swapped, first.cell)), (Some(first.id), Some(second.id)));
    let mut moved = page.clone();
    with_moved(&mut moved, first, Cell::new(4, 1));
    assert_eq!((at(&moved, Cell::new(4, 1)), at(&moved, first.cell)), (Some(first.id), None));
    let mut same = page.clone();
    with_moved(&mut same, first, first.cell);
    assert_eq!((at(&same, first.cell), same.buttons.len()), (Some(first.id), page.buttons.len()));
    // From another page: what is there leaves this one.
    let mut other = show.soundboard[1].clone();
    let count = other.buttons.len();
    with_moved(&mut other, first, Cell::new(0, 0));
    assert_eq!(at(&other, Cell::new(0, 0)), Some(first.id));
    assert_eq!(other.buttons.len(), count + usize::from(show.soundboard[1].at(Cell::new(0, 0)).is_none()));
}

/// A button dragged by its grip shows in the cell under the pointer, and stays there once let go until the answer.
#[gpui_kit::test]
fn a_dragged_button_shows_where_it_goes(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx, board(), false);
    let other = cx.add_window(|window, cx| Soundboard::new(store, window, cx));
    let mouse = |cx: &mut TestAppContext, event: PlatformInput| {
        cx.update_window(window.into(), |_, window, cx| {
            window.dispatch_event(event, cx);
            window.render_frame(cx);
        })
        .unwrap();
    };
    let go = |position| {
        PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            ..Default::default()
        })
    };
    let shown = |cx: &mut TestAppContext, index: usize| {
        cx.update_window(window.into(), |_, window, _| window.try_find(("board-button", index)).is_some())
            .unwrap()
    };
    let centre = |cx: &mut TestAppContext, id: (&'static str, usize)| {
        cx.update_window(window.into(), |_, window, _| window.find(id).bounds().center()).unwrap()
    };
    let (middle, to) = (centre(cx, ("board-button", 0)), centre(cx, ("board-cell", 9)));
    let from = cx
        .update_window(window.into(), |_, window, _| {
            window.within(("board-cell", 0usize)).find("board-grip").bounds().center()
        })
        .unwrap();
    let press = |position| {
        PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        })
    };
    let up = |position| {
        let up = MouseUpEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() };
        PlatformInput::MouseUp(up)
    };
    // Beside its grip it stays.
    mouse(cx, press(middle));
    mouse(cx, go(middle + point(px(6.0), px(0.0))));
    mouse(cx, go(to));
    assert!(shown(cx, 0) && !shown(cx, 9));
    mouse(cx, up(to));
    assert_eq!(edits(&requests).len(), 0);
    mouse(cx, press(from));
    mouse(cx, go(from + point(px(6.0), px(0.0))));
    assert!(shown(cx, 0) && !shown(cx, 9), "still in its cell");
    mouse(cx, go(to));
    assert!(!shown(cx, 0) && shown(cx, 9), "where it would go");
    let ghost =
        cx.update_window(window.into(), |_, window, _| window.find("board-ghost").bounds().center()).unwrap();
    let held = to + (middle - from);
    assert!((ghost - held).magnitude() < 10.0, "held by its grip: {ghost:?}, {held:?}");
    let elsewhere = cx
        .update_window(other.into(), |_, window, cx| {
            window.render_frame(cx);
            window.try_find("board-ghost").is_some()
        })
        .unwrap();
    assert!(!elsewhere, "only in its window");
    // Beside the grid it is back.
    mouse(cx, go(point(px(1.0), px(1.0))));
    assert!(shown(cx, 0) && !shown(cx, 9));
    mouse(cx, go(to));
    mouse(cx, up(to));
    assert!(!shown(cx, 0) && shown(cx, 9), "until the answer");
    let sent = edits(&requests);
    assert!(
        matches!(&sent[..], [one] if one.contains("MoveButton") && one.contains("column: 4, row: 1")),
        "{sent:?}"
    );
    // The request is gone with its reply: refused.
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
    assert!(window.read_with(cx, |board, _| board.dragging.is_none()).unwrap());
}

/// Show mode: a finger that moves on a button scrolls the grid where it is larger than the panel, also once the
/// panel got smaller or larger.
#[gpui_kit::test]
fn a_finger_scrolls_a_grid_that_does_not_fit(cx: &mut TestAppContext) {
    let (window, ..) = panel(cx, board(), true);
    for (height, claim) in
        [(1000.0, TouchClaim::Press), (150.0, TouchClaim::PressOrPan), (1000.0, TouchClaim::Press)]
    {
        cx.simulate_window_resize(window.into(), size(px(1200.0), px(height)));
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let button = window.find(("board-button", 0usize)).bounds();
            assert_eq!(window.touch_claim(button.center()), Some(claim), "{height}");
        })
        .unwrap();
    }
}

/// A touchpad or a finger scrolls a grid larger than the panel both ways at once.
#[gpui_kit::test]
fn the_grid_scrolls_diagonally(cx: &mut TestAppContext) {
    let (window, ..) = panel(cx, board(), true);
    cx.simulate_window_resize(window.into(), size(px(200.0), px(150.0)));
    cx.run_until_parked();
    let mut scroll = |x: f32, y: f32| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let position = point(px(100.0), px(100.0));
            let delta = ScrollDelta::Pixels(point(px(x), px(y)));
            let moved = gpui_kit::MouseMoveEvent { position, ..Default::default() };
            window.dispatch_event(PlatformInput::MouseMove(moved), cx);
            let wheel = ScrollEvent { position, delta, ..Default::default() };
            window.dispatch_event(PlatformInput::Scroll(wheel), cx);
            window.render_frame(cx);
        })
        .unwrap();
        window.read_with(cx, |board, _| board.scroll.offset()).unwrap()
    };
    assert_eq!(scroll(-20.0, -10.0), point(px(-20.0), px(-10.0)));
    assert_eq!(scroll(-5.0, -15.0), point(px(-25.0), px(-25.0)));
    assert_eq!(scroll(100.0, 10.0), point(px(0.0), px(-15.0)), "as far as it goes");
    assert_eq!(scroll(-7.0, 0.0), point(px(-7.0), px(-15.0)));
}

/// Edit mode: a finger drags a button by its grip and scrolls the grid elsewhere; in show mode, where the grid
/// fits, it presses it.
#[gpui_kit::test]
fn a_finger_drags_by_the_grip(cx: &mut TestAppContext) {
    for show_mode in [false, true] {
        let (window, ..) = panel(cx, board(), show_mode);
        cx.update_window(window.into(), |_, window, _| {
            let cell = window.find(("board-button", 0usize)).bounds();
            assert_eq!(window.touch_claim(cell.center()), show_mode.then_some(TouchClaim::Press));
            assert_eq!(window.within(("board-cell", 0usize)).try_find("board-grip").is_some(), !show_mode);
            let corner = point(cell.right() - px(10.0), cell.top() + px(10.0));
            assert_eq!(window.takes_touch_drag(corner), !show_mode);
        })
        .unwrap();
    }
}

/// Audio files dropped on a cell fill it and the next free ones.
#[gpui_kit::test]
fn files_fill_the_cells(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx, board(), false);
    // Files that are in the show's folder already, so nothing is asked.
    let dir = jq_testdir::folder("jq-app-test");
    let paths: Vec<PathBuf> = ["a.wav", "b.mp3"].iter().map(|name| dir.join(name)).collect();
    paths.iter().for_each(|path| std::fs::write(path, "").unwrap());
    store.update(cx, |store, _| {
        store.show.as_mut().unwrap().view.media_dir = dir.to_string_lossy().into_owned().into();
    });
    cx.update_window(window.into(), |_, window, cx| {
        let at = window.find(("board-cell", 6usize)).bounds().center();
        let enter = FileDropEvent::Entered { position: at, paths: ExternalPaths(paths.into()) };
        window.dispatch_event(PlatformInput::FileDrop(enter), cx);
        window.render_frame(cx);
        window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Pending { position: at }), cx);
        window.render_frame(cx);
        assert!(window.try_find("drop-zone").is_some());
        window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position: at }), cx);
    })
    .unwrap();
    // Stands in for the show thread, which the edit waits for.
    let backend = std::thread::spawn(move || {
        requests.iter().find_map(|request| match request {
            Request::Edit(op, _) => Some(format!("{op:?}")),
            _ => None,
        })
    });
    cx.run_until_parked();
    let sent = backend.join().unwrap().unwrap();
    assert!(sent.contains("Fill") && sent.contains("column: 1, row: 1"), "{sent}");
    assert!(sent.contains("a.wav") && sent.contains("b.mp3"), "{sent}");
}

/// Without a page the panel says what it is for; in edit mode a button makes the first one.
#[gpui_kit::test]
fn a_show_without_a_page_offers_one(cx: &mut TestAppContext) {
    let (window, _, requests) = panel(cx, Show::default(), false);
    cx.update_window(window.into(), |_, window, cx| window.click("board-first-page", cx)).unwrap();
    assert_eq!(edits(&requests).len(), 1);
    let (window, _, _requests) = panel(cx, Show::default(), true);
    cx.update_window(window.into(), |_, window, _| {
        assert!(window.try_find("board-none").is_some() && window.try_find("board-first-page").is_none());
    })
    .unwrap();
}
