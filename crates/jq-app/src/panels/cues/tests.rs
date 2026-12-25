use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::test::{TestEventExt, TestWindowExt};
use gpui_kit::{
    App, AppContext, Bounds, Context, Entity, ExternalPaths, FileDropEvent, MouseButton, Pixels, Point,
    ScrollDelta, ScrollEvent, TestAppContext, Window, div, point, px,
};
use jq_backend::channel::Backend;
use jq_backend::session::EditOp;
use jq_core::{Action, SelectionMode};
use jq_show::{Cue, CueId, CueKind, GroupCue, SceneCue, Show, WaitCue};

use super::grid::{CUE_ROW, Col, HEADER, MIN_WIDTH, SCENE_ROW};
use super::places::Places;
use super::rows::Rows;
use super::*;
use crate::i18n::t;
use crate::model::{Active, ShowModel, View};
use crate::selection::Move;
use crate::store::{Store, StoreEvent};
use crate::widgets::NOTCH;

fn cue(number: &str, title: &str) -> Cue {
    let mut cue = Cue::new(CueKind::Wait(WaitCue { duration: 5.0 }));
    cue.number = number.to_owned();
    cue.title = title.to_owned();
    cue
}

fn scene(title: &str) -> Cue {
    let mut cue = Cue::new(CueKind::Scene(SceneCue::default()));
    cue.title = title.to_owned();
    cue
}

#[test]
fn rows_scroll_into_view_clear_of_the_stuck_marker() {
    // In view: nothing to do.
    assert_eq!(scroll_delta(100.0, 48.0, 400.0, 0.0, 0.0, 0.0), 0.0);
    // Under the stuck scene marker: up by what it covers, and the air.
    assert_eq!(scroll_delta(10.0, 48.0, 400.0, 32.0, 12.0, 4.0), -26.0);
    // Below: down, with the room under it.
    assert_eq!(scroll_delta(380.0, 48.0, 400.0, 0.0, 12.0, 0.0), 40.0);
    // Too low a list for the room: the row alone.
    assert_eq!(scroll_delta(380.0, 48.0, 50.0, 0.0, 12.0, 0.0), 378.0);
}

#[test]
fn the_scene_marker_above_sticks_until_the_next_pushes_it_out() {
    let list = vec![scene("A"), cue("1", "One"), cue("2", "Two"), scene("B"), cue("3", "Three")];
    let places = Places::of(&rows_of(list, &[]), None, &HashMap::new(), 0, (0, 0));
    assert_eq!(places.tops, [0.0, 32.0, 80.0, 128.0, 160.0, 208.0]);
    // At the top: in its place.
    assert_eq!(places.stuck(0.0), None);
    // Scrolled a bit: A stays at the top, its chain line drawn back.
    assert_eq!(places.stuck(10.0).map(|(scene, at, _)| (scene, at)), Some((0, 0.0)));
    // B comes up and pushes A out.
    assert_eq!(places.stuck(110.0).map(|(scene, at, _)| (scene, at)), Some((0, -14.0)));
    // B itself sticks then.
    assert_eq!(places.stuck(130.0).map(|(scene, at, _)| (scene, at)), Some((3, 0.0)));
    // A cue row is covered by the marker above it, a marker by nothing.
    assert_eq!((places.cover(1), places.cover(0), places.cover(3)), (SCENE_ROW, 0.0, 0.0));
}

/// The rows of a show of `cues`, the groups `open` shown open.
fn rows_of(cues: Vec<Cue>, open: &[CueId]) -> Rc<Rows> {
    let show = ShowModel::new(View { show: Show { cues, ..Show::default() }, ..View::default() });
    Rc::new(Rows::of(&show, &open.iter().copied().collect()))
}

fn store_with(cues: Vec<Cue>, cx: &mut TestAppContext) -> Entity<Store> {
    let show = Show { cues, ..Show::default() };
    let view = View { name: "Show".into(), show, ..View::default() };
    let (tx, rx) = std::sync::mpsc::channel();
    // The show thread's end of the channel stays open for the test.
    std::mem::forget(rx);
    cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))))
}

struct Narrow(Entity<CueList>);

impl gpui_kit::Render for Narrow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(400.0)).h(px(300.0)).flex().flex_col().child(self.0.clone())
    }
}

/// Narrower than the rows: a sideways notch moves header and rows together; one up or down moves neither
/// sideways (and is not taken for a sideways one).
#[gpui_kit::test]
fn a_narrow_list_scrolls_sideways_with_its_header(cx: &mut TestAppContext) {
    crate::theme::init_test(cx);
    let store = store_with(vec![cue("1", "One"), cue("2", "Two")], cx);
    let (view, window) =
        cx.add_window_view(|window, cx| Narrow(cx.new(|cx| CueList::new(store, window, cx))));
    let lefts = |window: &mut gpui_kit::VisualTestContext| {
        window.update(|window, cx| {
            window.render_frame(cx);
            let row = window.find(("cue", 0usize)).bounds().origin.x;
            (row, window.within("header").find(("col", 0usize)).bounds().origin.x)
        })
    };
    let wheel = |window: &mut gpui_kit::VisualTestContext, at, lines| {
        window.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Lines(lines),
            ..Default::default()
        });
    };
    let (row, col) = lefts(window);
    let at = window.update(|window, _| window.find(("cue", 0usize)).bounds().center());
    window.simulate_mouse_move(at, None, gpui_kit::Modifiers::default());

    wheel(window, at, point(0.0, -1.0));
    window.run_until_parked();
    assert_eq!(lefts(window), (row, col), "up and down is not sideways");

    wheel(window, at, point(-3.0, 0.0));
    let (row_after, col_after) = lefts(window);
    assert!(row_after < row, "the rows moved left: {row:?} → {row_after:?}");
    assert_eq!(row - row_after, col - col_after, "the header with them");
    let most = window.read_entity(&view, |view, cx| view.0.read(cx).sideways.max_offset().x);
    assert_eq!(
        most,
        px(MIN_WIDTH) - window.read_entity(&view, |view, cx| view.0.read(cx).sideways.bounds().size.width)
    );
}

/// A touchpad or a finger scrolls a narrow list both ways at once.
#[gpui_kit::test]
fn a_narrow_list_scrolls_diagonally(cx: &mut TestAppContext) {
    crate::theme::init_test(cx);
    let cues = (1..=30).map(|n| cue(&n.to_string(), "Cue")).collect();
    let store = store_with(cues, cx);
    let (view, window) =
        cx.add_window_view(|window, cx| Narrow(cx.new(|cx| CueList::new(store, window, cx))));
    window.update(|window, cx| window.render_frame(cx));
    let at = window.update(|window, _| window.find(("cue", 0usize)).bounds().center());
    window.simulate_mouse_move(at, None, gpui_kit::Modifiers::default());
    for n in [1.0, 2.0] {
        window.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(-10.0), px(-25.0))),
            ..Default::default()
        });
        window.update(|window, cx| window.render_frame(cx));
        let offsets = window.read_entity(&view, |view, cx| {
            let list = view.0.read(cx);
            (list.sideways.offset().x, list.list.offset().y)
        });
        assert_eq!(offsets, (px(-10.0 * n), px(-25.0 * n)));
    }
}

/// The wheel scrolls also where nothing was followed or revealed yet, and as far as the list goes at its size now.
#[gpui_kit::test]
fn the_wheel_scrolls_to_the_end(cx: &mut TestAppContext) {
    crate::theme::init_test(cx);
    let cues = (1..=30).map(|n| cue(&n.to_string(), "Cue")).collect();
    let store = store_with(cues, cx);
    let (view, window) =
        cx.add_window_view(|window, cx| Narrow(cx.new(|cx| CueList::new(store, window, cx))));
    window.update(|window, cx| window.render_frame(cx));
    let at = window.update(|window, _| window.find(("cue", 0usize)).bounds().center());
    window.simulate_mouse_move(at, None, gpui_kit::Modifiers::default());
    let mut notch = || {
        window.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Lines(point(0.0, -1.0)),
            ..Default::default()
        });
        window.read_entity(&view, |view, cx| view.0.read(cx).glider.borrow().target())
    };
    assert_eq!(notch(), Some(NOTCH));
    let last = (0..20).filter_map(|_| notch()).last().unwrap();
    let most = window.read_entity(&view, |view, cx| {
        let list = view.0.read(cx);
        list.places.as_ref().unwrap().total() - f32::from(list.list.bounds().size.height)
    });
    assert_eq!(last, most);
}

/// A playhead to follow in a list without height (a panel made that low) asks for no frames.
#[gpui_kit::test]
fn a_list_without_height_asks_for_no_frames(cx: &mut TestAppContext) {
    crate::theme::init_test(cx);
    let cues = vec![cue("1", "One"), cue("2", "Two")];
    let second = cues[1].id;
    let store = store_with(cues, cx);
    let first = store.clone();
    let (_view, window) = cx.add_window_view(|window, cx| Low(cx.new(|cx| CueList::new(first, window, cx))));
    let frame = |window: &mut gpui_kit::VisualTestContext| {
        window.update(|window, cx| {
            window.render_frame(cx);
            window.simulate_next_frame(cx)
        })
    };
    frame(window);
    store.update(window, |store, cx| {
        store.state.playhead = Some(second);
        cx.notify();
    });
    assert!((0..10).any(|_| frame(window) == 0), "it settles");
}

/// The playhead going down a row at a time never glides, wherever in a long list, also where the display's
/// scale gives the list a height no float holds exactly.
#[gpui_kit::test]
fn following_the_playhead_by_a_row_is_instant(cx: &mut TestAppContext) {
    crate::theme::init_test(cx);
    let cues: Vec<_> = (1..=60).map(|n| cue(&n.to_string(), "Cue")).collect();
    let ids: Vec<_> = cues.iter().map(|cue| cue.id).collect();
    let store = store_with(cues, cx);
    for (scale, height) in
        [1.25, 1.5, 1.75].into_iter().flat_map(|scale| [410.0, 520.0, 630.0].map(|h| (scale, h)))
    {
        let shown = store.clone();
        cx.update(|cx| cx.set_global(Scrolled::default()));
        store.update(cx, |store, _| store.state.playhead = None);
        let (view, window) =
            cx.add_window_view(|window, cx| Tall(cx.new(|cx| CueList::new(shown, window, cx)), height));
        window.simulate_scale_factor_change(scale);
        window.update(|window, cx| window.render_frame(cx));
        for &id in &ids {
            store.update(window, |store, cx| {
                store.state.playhead = Some(id);
                cx.notify();
            });
            window.update(|window, cx| window.render_frame(cx));
            let gliding = window.read_entity(&view, |view, cx| view.0.read(cx).glider.borrow().active());
            assert!(!gliding, "cue {:?} at {height}, {scale}", ids.iter().position(|&i| i == id));
        }
    }
}

struct Tall(Entity<CueList>, f32);

impl gpui_kit::Render for Tall {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(900.0)).h(px(self.1)).flex().flex_col().child(self.0.clone())
    }
}

struct Low(Entity<CueList>);

impl gpui_kit::Render for Low {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(900.0)).h(px(40.0)).flex().flex_col().child(self.0.clone())
    }
}

/// Moved into a panel window (a new list there), the list comes back where it was scrolled to.
#[gpui_kit::test]
fn a_list_built_again_keeps_its_scroll(cx: &mut TestAppContext) {
    crate::theme::init_test(cx);
    let cues = (1..=30).map(|n| cue(&n.to_string(), "Cue")).collect();
    let store = store_with(cues, cx);
    let first = store.clone();
    let (view, window) =
        cx.add_window_view(|window, cx| Narrow(cx.new(|cx| CueList::new(first, window, cx))));
    window.update(|window, cx| window.render_frame(cx));
    let list = window.read_entity(&view, |view, _| view.0.clone());
    window.update(|window, cx| {
        list.update(cx, |list, cx| {
            list.list.set_offset(point(px(0.0), px(-200.0)));
            list.sideways.set_offset(point(px(-50.0), px(0.0)));
            cx.notify();
        });
        window.render_frame(cx);
    });
    let (again, window) =
        cx.add_window_view(|window, cx| Narrow(cx.new(|cx| CueList::new(store, window, cx))));
    window.update(|window, cx| window.render_frame(cx));
    let offsets = window.read_entity(&again, |view, cx| {
        let list = view.0.read(cx);
        (list.list.offset(), list.sideways.offset())
    });
    assert_eq!(offsets, (point(px(0.0), px(-200.0)), point(px(-50.0), px(0.0))));
}

/// Every column starts and ends where the header's does, also in the playhead's row, a running cue's, a group's
/// and a scene marker's (whose heading spans five). Text has no width in the headless test platform, so this
/// checks the structure (columns, widths, gaps), not how long content would push columns (that is what
/// `flex_none`/`min_w_0` in `cell` are for). A group is one row: the list shows the main list only.
#[gpui_kit::test]
fn the_columns_line_up_with_the_header(cx: &mut TestAppContext) {
    crate::theme::init_test(cx);
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![cue("9", "Inner")], ..GroupCue::default() }));
    let cues = vec![
        cue("1", "Short"),
        cue("6.6.3", &"A very long title that has to be cut off ".repeat(8)),
        cue("12", "Running"),
        group,
        scene("Act two"),
    ];
    let (playhead, running) = (cues[1].id, cues[2].id);
    let store = store_with(cues, cx);
    store.update(cx, |store, _| {
        store.state.playhead = Some(playhead);
        store.state.active = vec![Active {
            cue: running,
            elapsed: 12.3,
            remaining: Some(4.5),
            progress: 0.7,
            ..Active::default()
        }];
    });
    let window = cx.add_window(|window, cx| CueList::new(store, window, cx));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let header: Vec<_> =
            Col::ALL.iter().map(|col| window.within("header").find(("col", col.index())).bounds()).collect();
        assert!(
            header[Col::Title.index()].size.width > px(100.0),
            "the title takes the room left: {header:?}"
        );
        for i in 0..4usize {
            for col in Col::ALL {
                let bounds = window.within(("cue", i)).find(("col", col.index())).bounds();
                let expected = header[col.index()];
                assert_eq!(
                    (bounds.left(), bounds.right()),
                    (expected.left(), expected.right()),
                    "row {i}, {col:?}"
                );
            }
        }
        assert!(window.try_find(("cue", 5usize)).is_none(), "the group's cue is no row of its own");
        let mark = window.within(("cue", 4usize)).find(("col", Col::Mark.index())).bounds();
        assert_eq!(mark.left(), header[Col::Mark.index()].left(), "the scene marker's icon");
        assert!(window.try_find("end").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn clicks_select_and_a_double_click_moves_the_playhead(cx: &mut TestAppContext) {
    crate::theme::init_test(cx);
    let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let show = Show { cues, ..Show::default() };
    let mut view = View { name: "Show".into(), show, ..View::default() };
    view.settings.show_mode = false;
    let (tx, rx) = std::sync::mpsc::channel();
    let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
    let window = cx.add_window({
        let store = store.clone();
        |window, cx| CueList::new(store, window, cx)
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("cue", 0usize), cx);
        window.click_with_modifiers(("cue", 2usize), gpui_kit::Modifiers::shift(), cx);
    })
    .unwrap();
    assert_eq!(store.read_with(cx, |store, _| store.selected()), ids);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click_with_modifiers(("cue", 1usize), gpui_kit::Modifiers::control(), cx);
    })
    .unwrap();
    assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[0], ids[2]]);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.double_click(("cue", 1usize), cx);
    })
    .unwrap();
    assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[1]]);
    let actions: Vec<_> = rx
        .try_iter()
        .filter_map(|request| match request {
            jq_backend::backend::Request::Action(action) => Some(action),
            _ => None,
        })
        .collect();
    assert_eq!(actions, [Action::SetPlayhead(ids[1])]);
}

/// A list in edit mode (`show_mode` off) with the requests it sends.
fn editing(
    cues: Vec<Cue>,
    cx: &mut TestAppContext,
) -> (Entity<Store>, gpui_kit::WindowHandle<CueList>, std::sync::mpsc::Receiver<jq_backend::backend::Request>)
{
    crate::theme::init_test(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let show = Show { cues, ..Show::default() };
    let mut view = View { name: "Show".into(), show, ..View::default() };
    view.settings.show_mode = false;
    let (tx, rx) = std::sync::mpsc::channel();
    let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
    let window = cx.add_window({
        let store = store.clone();
        |window, cx| CueList::new(store, window, cx)
    });
    (store, window, rx)
}

/// A right click on a cue outside the selection selects it and opens the menu at the pointer's right; on one
/// inside the selection it keeps the selection. A choice runs its command and closes the menu.
#[gpui_kit::test]
fn a_right_click_opens_the_cue_menu_for_the_cue_under_the_pointer(cx: &mut TestAppContext) {
    let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (store, window, rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("cue", 0usize), cx);
        window.click_with_modifiers(("cue", 1usize), gpui_kit::Modifiers::shift(), cx);
        window.render_frame(cx);
        window.right_click(("cue", 1usize), cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[0], ids[1]], "kept");
    cx.update_window(window.into(), |_, window, cx| {
        window.right_click(("cue", 2usize), cx);
        window.render_frame(cx);
        window.render_frame(cx);
        let row = window.find(("cue", 2usize)).bounds();
        let menu = window.find("menu").bounds();
        assert_eq!(menu.left(), row.center().x + px(2.0), "at the pointer's right: {menu:?}");
        assert_eq!(menu.top(), row.center().y, "level with the pointer: {menu:?}");
    })
    .unwrap();
    assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[2]], "the cue under the pointer");
    // Copy, the first of the row of buttons.
    cx.update_window(window.into(), |_, window, cx| {
        window.click(("menu-button", 0usize), cx);
    })
    .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("menu").is_none(), "closed by the choice");
    })
    .unwrap();
    let picked = ids[2];
    let copied = rx.try_iter().any(|request| match request {
        jq_backend::backend::Request::Edit(op, _) => {
            matches!(*op, jq_backend::session::EditOp::Copy { ref ids } if ids == &[picked])
        }
        _ => false,
    });
    assert!(copied, "Copy copies the cue right-clicked");
}

/// The Menu key opens the menu under the selected cue's row, past its stripe and handle, with the focus in it.
#[gpui_kit::test]
fn the_menu_key_opens_the_cue_menu_at_the_selected_cue(cx: &mut TestAppContext) {
    let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
    let (store, window, _rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("cue", 1usize), cx);
        window.render_frame(cx);
    })
    .unwrap();
    store.update(cx, |_, cx| cx.emit(StoreEvent::CueMenu));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let row = window.find(("cue", 1usize)).bounds();
        let menu = window.find("menu").bounds();
        assert_eq!(menu.left(), row.left() + MENU_INSET + px(2.0), "{menu:?}");
        assert_eq!(menu.top(), row.bottom(), "under the row: {menu:?}");
    })
    .unwrap();
}

/// Switches the list of [`editing`] to show mode, the selection linked to the playhead.
fn to_show_mode(store: &Entity<Store>, cx: &mut TestAppContext) {
    store.update(cx, |store, cx| {
        if let Some(show) = store.show.as_mut() {
            show.view.settings.show_mode = true;
            show.view.settings.selection_mode = SelectionMode::Linked;
        }
        cx.notify();
    });
}

/// The labels of the open menu's entries.
fn menu_labels(window: &mut Window) -> Vec<String> {
    (0usize..40)
        .filter_map(|i| {
            window.try_find(("menu-item", i)).map(|item| item.label().unwrap_or_default().to_owned())
        })
        .collect()
}

/// In show mode the menu has only what changes nothing that plays, for the cue under the pointer; neither the
/// selection nor the playhead moves. A press beside the rows and the Menu key open it for the selected cue.
#[gpui_kit::test]
fn the_show_mode_menu_leaves_the_selection_and_the_playhead(cx: &mut TestAppContext) {
    let cues = vec![cue("1", "One"), cue("2", "Two")];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (store, window, rx) = editing(cues, cx);
    store.update(cx, |store, cx| store.select(Some(ids[0]), cx));
    to_show_mode(&store, cx);
    let copy = |window: &mut Window, cx: &mut gpui_kit::App| {
        let labels = menu_labels(window);
        let (load, copy) = (t!("cuemenu.load_at"), t!("cuemenu.copy_id"));
        assert_eq!(labels, [load, copy, t!("cuemenu.flag"), t!("cuemenu.flag_note")]);
        // After the cue's name and "Load at a time".
        window.click(("menu-item", 2usize), cx);
        window.render_frame(cx);
    };
    rx.try_iter().for_each(drop);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click(("cue", 1usize), cx);
        window.render_frame(cx);
        copy(window, cx);
    })
    .unwrap();
    let copied = |cx: &mut TestAppContext| cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied(cx), Some(ids[1].0.to_string()), "the cue under the pointer");
    assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[0]]);
    assert_eq!(rx.try_iter().count(), 0, "nothing sent, the playhead stays");
    store.update(cx, |_, cx| cx.emit(StoreEvent::CueMenu));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        copy(window, cx);
    })
    .unwrap();
    assert_eq!(copied(cx), Some(ids[0].0.to_string()), "the Menu key: the selected cue");
}

/// Show mode: Ctrl and Shift add to the selection without moving the playhead, also where they are linked; the menu
/// of a cue among several selected ones flags them all, that of another one only it.
#[gpui_kit::test]
fn several_cues_are_selected_in_show_mode_too(cx: &mut TestAppContext) {
    let cues: Vec<Cue> = ["1", "2", "3", "4"].map(|number| cue(number, "Cue")).into();
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (store, window, rx) = editing(cues, cx);
    store.update(cx, |store, cx| store.select(Some(ids[0]), cx));
    to_show_mode(&store, cx);
    rx.try_iter().for_each(drop);
    let click = |row: usize, modifiers, cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click_with_modifiers(("cue", row), modifiers, cx);
        })
        .unwrap();
        store.read_with(cx, |store, _| store.selected())
    };
    assert_eq!(click(2, gpui_kit::Modifiers::shift(), cx), ids[..3]);
    assert_eq!(click(1, gpui_kit::Modifiers::control(), cx), [ids[0], ids[2]]);
    assert_eq!(rx.try_iter().count(), 0, "the playhead stays");
    for (row, flagged) in [(2usize, vec![ids[0], ids[2]]), (3, vec![ids[3]])] {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("cue", row), cx);
            window.render_frame(cx);
            let is_flag = |i: &usize| {
                let item = window.try_find(("menu-item", *i));
                item.is_some_and(|item| item.label().is_some_and(|label| *label == *t!("cuemenu.flag")))
            };
            let flag = (0usize..40).find(is_flag).unwrap();
            window.click(("menu-item", flag), cx);
            window.render_frame(cx);
        })
        .unwrap();
        let sent = rx.try_iter().find_map(|request| match request {
            jq_backend::backend::Request::Edit(op, _) | jq_backend::backend::Request::EditInRun(op, ..) => {
                Some(*op)
            }
            _ => None,
        });
        let Some(jq_backend::session::EditOp::SetFlags { flags }) = sent else { panic!("flags") };
        assert_eq!(flags.into_iter().map(|(id, _)| id).collect::<Vec<_>>(), flagged);
    }
}

/// A right click on the scene marker stuck over the top is for the scene, not for the row beneath it.
#[gpui_kit::test]
fn the_menu_of_the_stuck_marker_is_the_scenes(cx: &mut TestAppContext) {
    let mut cues = vec![Cue::new(CueKind::Scene(SceneCue::default()))];
    cues.extend((1..=60).map(|n| cue(&n.to_string(), "Cue")));
    let scene = cues[0].id;
    let (store, window, _rx) = editing(cues, cx);
    let right_click = |cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click("stuck-scene", cx);
            window.render_frame(cx);
        })
        .unwrap();
    };
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
    window
        .update(cx, |list, _, cx| {
            list.list.set_offset(point(px(0.0), px(-200.0)));
            cx.notify();
        })
        .unwrap();
    right_click(cx);
    assert_eq!(store.read_with(cx, |store, _| store.selected()), [scene], "edit mode selects it");
    to_show_mode(&store, cx);
    right_click(cx);
    let aimed = window.read_with(cx, |list, _| list.hooks.menu_cue.get()).unwrap();
    assert_eq!(aimed, Some(scene));
}

/// In show mode a right click beside the cues (the header, the room below them) opens nothing, and closes the menu
/// open on a cue.
#[gpui_kit::test]
fn only_the_cues_have_a_menu_in_show_mode(cx: &mut TestAppContext) {
    let cues = vec![cue("1", "One"), cue("2", "Two")];
    let first = cues[0].id;
    let (store, window, _rx) = editing(cues, cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    store.update(cx, |store, cx| store.select(Some(first), cx));
    to_show_mode(&store, cx);
    // At a height from the rows' top.
    let shown_after = |y: f32, cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let rows = window.find("cue-rows").bounds();
            let at = point(rows.left() + px(300.0), rows.top() + px(y));
            window.pointer_down(at, MouseButton::Right, cx);
            window.pointer_up(at, MouseButton::Right, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.try_find("menu").is_some()
        })
        .unwrap()
    };
    let end = CUE_ROW * 2.0;
    for beside in [-HEADER / 2.0, end + 1.0, end + CUE_ROW * 2.0] {
        assert!(!shown_after(beside, cx), "nothing opens at {beside}");
        assert!(shown_after(end - 2.0, cx), "the last cue's menu");
        assert!(!shown_after(beside, cx), "closed at {beside}");
    }
}

/// The edit menu open when show mode starts closes: its entries would change the show.
#[gpui_kit::test]
fn the_edit_menu_closes_with_show_mode(cx: &mut TestAppContext) {
    let (store, window, _rx) = editing(vec![cue("1", "One")], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click(("cue", 0usize), cx);
        window.render_frame(cx);
        assert!(window.try_find("menu").is_some());
    })
    .unwrap();
    to_show_mode(&store, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("menu").is_none());
    })
    .unwrap();
}

/// A group of the list has no entry of its own in the menu: its caret shows its cues.
#[gpui_kit::test]
fn a_groups_menu_has_no_entry_to_open_it(cx: &mut TestAppContext) {
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![cue("9", "Inner")], ..GroupCue::default() }));
    let (_store, window, _rx) = editing(vec![group], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click(("cue", 0usize), cx);
        window.render_frame(cx);
        let labels = menu_labels(window);
        assert!(!labels.is_empty());
        for label in [t!("cuemenu.open_group"), t!("cuemenu.edit_group")] {
            assert!(!labels.contains(&label), "{labels:?}");
        }
    })
    .unwrap();
}

/// A group with the cues `inner` (numbered 1.1, …) after the cue "1".
fn with_group(inner: &[&str]) -> (Vec<Cue>, CueId, Vec<CueId>) {
    let cues: Vec<Cue> =
        inner.iter().enumerate().map(|(n, title)| cue(&format!("2.{}", n + 1), title)).collect();
    let ids = cues.iter().map(|cue| cue.id).collect();
    let mut group = Cue::new(CueKind::Group(GroupCue { cues, ..GroupCue::default() }));
    group.number = "2".into();
    let id = group.id;
    (vec![cue("1", "One"), group, cue("3", "Three")], id, ids)
}

/// The chain of an open group whose cues a scene marker follows comes out of a portal on the marker's top edge and
/// runs on past it.
#[gpui_kit::test]
fn a_portal_opens_onto_a_scene_marker(cx: &mut TestAppContext) {
    let (mut cues, _, _) = with_group(&["Rain"]);
    cues[1].follow.active = true;
    cues.insert(2, scene("Act"));
    let (_store, window, _rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let portal =
            |window: &mut Window, i: usize| window.within(("cue", i)).try_find("chain-portal").is_some();
        assert!(!portal(window, 2), "closed: the chain runs through the marker");
        window.within(("cue", 1usize)).click("group-caret", cx);
        window.render_frame(cx);
        assert!(portal(window, 2), "into the portal on the group's first cue");
        assert!(portal(window, 3), "out of it on the marker after the group's cues");
    })
    .unwrap();
}

/// A scene marker after an open group's cues dragged away: the group's chain comes out of the portal on the cue
/// shown after its cues now.
#[gpui_kit::test]
fn a_portal_moves_to_the_cue_a_dragged_marker_leaves(cx: &mut TestAppContext) {
    let (mut cues, _, _) = with_group(&["Rain"]);
    cues[1].follow.active = true;
    cues.insert(2, scene("Act"));
    let (_store, window, _rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.within(("cue", 1usize)).click("group-caret", cx);
        window.render_frame(cx);
        let portal =
            |window: &mut Window, i: usize| window.within(("cue", i)).try_find("chain-portal").is_some();
        // 1, the group, Rain, Act, 3.
        assert!(portal(window, 3) && !portal(window, 4), "out of the portal on the marker");
        // Down past the middle of the row below: shown 1, the group, Rain, 3, Act.
        let from = handle_of(window, 3);
        let to = from + point(px(0.0), px(CUE_ROW * 0.75));
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.render_frame(cx);
        let at = |window: &mut Window, i: usize| window.find(("cue", i)).bounds().top();
        assert!(at(window, 4) < at(window, 3), "the gap moved down");
        assert!(portal(window, 4), "out of the portal on 3");
        assert!(!portal(window, 3), "none on the marker");
        window.pointer_up(to, MouseButton::Left, cx);
    })
    .unwrap();
}

/// An open group dragged goes without its cues under it, and so does its chain: no portals, the arrow from the gap
/// into the row after its cues and on the floating copy, as for a closed group.
#[gpui_kit::test]
fn a_dragged_open_groups_chain_is_drawn_as_closed(cx: &mut TestAppContext) {
    let (mut cues, _, _) = with_group(&["Rain"]);
    cues[1].follow.active = true;
    let (_store, window, _rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.within(("cue", 1usize)).click("group-caret", cx);
        window.render_frame(cx);
        let portal =
            |window: &mut Window, i: usize| window.within(("cue", i)).try_find("chain-portal").is_some();
        assert!(portal(window, 2) && portal(window, 3), "open: the chain goes through a portal");
        assert!(window.try_find("chain-label").is_none());
        let from = handle_of(window, 1);
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(from + point(px(0.0), px(10.0)), Some(MouseButton::Left), cx);
        window.render_frame(cx);
        assert!(!portal(window, 3), "no portal while dragged");
        let label = window.find("chain-label").bounds().center().y;
        let below = window.find(("cue", 3usize)).bounds().top();
        assert!((label - below).abs() <= px(2.0), "into the row after its cues: {label:?} {below:?}");
        let copy = window.find("floating").bounds();
        let copied = window.find("floating-chain-label").bounds().center().y;
        assert!((copied - copy.bottom()).abs() <= px(2.0), "on the copy: {copied:?} {copy:?}");
        window.pointer_up(from + point(px(0.0), px(10.0)), MouseButton::Left, cx);
    })
    .unwrap();
}

/// A group's caret shows its cues under it, indented, the rows after them moving down; again, it hides them. Its
/// click does not select the group.
#[gpui_kit::test]
fn a_groups_caret_shows_its_cues_under_it(cx: &mut TestAppContext) {
    let (cues, group, _) = with_group(&["Rain", "Wind"]);
    let (store, window, _rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(("cue", 2usize)).label(), Some("3 Three"), "closed: one row");
        window.within(("cue", 1usize)).click("group-caret", cx);
        window.render_frame(cx);
        assert_eq!(window.find(("cue", 2usize)).label(), Some("2.1 Rain"));
        assert_eq!(window.find(("cue", 3usize)).label(), Some("2.2 Wind"));
        assert_eq!(window.find(("cue", 4usize)).label(), Some("3 Three"));
        // The columns stay where they were.
        let title = |window: &mut Window, i: usize| {
            window.within(("cue", i)).find(("col", Col::Title.index())).bounds().left()
        };
        assert_eq!(title(window, 2), title(window, 4));
    })
    .unwrap();
    assert!(store.read_with(cx, |store, _| store.is_open(group) && store.selected().is_empty()));
    cx.update_window(window.into(), |_, window, cx| {
        window.within(("cue", 1usize)).click("group-caret", cx);
        window.render_frame(cx);
        assert_eq!(window.find(("cue", 2usize)).label(), Some("3 Three"));
    })
    .unwrap();
}

/// A cue dragged between the cues of an open group goes into it; one of its cues dragged to the lower half of the
/// place under its last one goes out, after the group.
#[gpui_kit::test]
fn rows_are_dragged_into_an_open_group_and_out(cx: &mut TestAppContext) {
    let (cues, group, inner) = with_group(&["Rain", "Wind"]);
    let three = cues[2].id;
    // Rows: One, the group, Rain, Wind, Three. The row pressed, and where it is let go by Wind's place.
    type Height = fn(Bounds<Pixels>) -> Pixels;
    let cases: [(usize, Height); 2] = [(4, |wind| wind.center().y), (2, |wind| wind.bottom() - px(7.0))];
    let mut sent = Vec::new();
    for (from, to) in cases {
        let (store, window, rx) = editing(cues.clone(), cx);
        store.update(cx, |store, cx| store.set_open(group, true, cx));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let from = handle_of(window, from);
            window.pointer_down(from, MouseButton::Left, cx);
            window.pointer_move(from - point(px(0.0), px(10.0)), Some(MouseButton::Left), cx);
            window.render_frame(cx);
            let at = point(from.x, to(window.find(("cue", 3usize)).bounds()));
            window.pointer_move(at, Some(MouseButton::Left), cx);
            window.render_frame(cx);
            window.pointer_up(at, MouseButton::Left, cx);
        })
        .unwrap();
        sent.push(edits(&rx));
    }
    assert!(
        matches!(&sent[0][..], [EditOp::MoveInto { ids, group: Some(g), to: 1 }] if ids == &[three] && *g == group),
        "between Rain and Wind: {:?}",
        sent[0]
    );
    assert!(
        matches!(&sent[1][..], [EditOp::MoveInto { ids, group: None, to: 2 }] if ids == &inner[..1]),
        "after the group: {:?}",
        sent[1]
    );
}

/// A group closed with one of its cues selected leaves the group selected.
#[gpui_kit::test]
fn closing_a_group_selects_it_for_its_cues(cx: &mut TestAppContext) {
    let (cues, group, inner) = with_group(&["Rain"]);
    let one = cues[0].id;
    let (store, _window, _rx) = editing(cues, cx);
    store.update(cx, |store, cx| {
        store.set_open(group, true, cx);
        store.select(Some(inner[0]), cx);
        store.toggle_selected(one, cx);
        store.set_open(group, false, cx);
    });
    assert_eq!(store.read_with(cx, |store, _| store.selected()), [one, group]);
}

/// With selection and playhead linked, Down and Up walk through an open group's cues without the playhead,
/// which takes the selection along again once it is back in the main list.
#[gpui_kit::test]
fn the_selection_walks_through_an_open_group_without_the_playhead(cx: &mut TestAppContext) {
    let (cues, group, inner) = with_group(&["Rain", "Wind"]);
    let (one, three) = (cues[0].id, cues[2].id);
    let (store, _window, rx) = editing(cues, cx);
    let playheads = |rx: &std::sync::mpsc::Receiver<jq_backend::backend::Request>| -> Vec<CueId> {
        rx.try_iter()
            .filter_map(|request| match request {
                jq_backend::backend::Request::Action(jq_core::Action::SetPlayhead(id)) => Some(id),
                _ => None,
            })
            .collect()
    };
    let walk = |by: i32, store: &Entity<Store>, cx: &mut TestAppContext| {
        store.update(cx, |store, cx| {
            store.move_selection(Move::By(by), false, cx);
            // The backend moves the playhead as asked.
            if let Some(&id) = playheads(&rx).last() {
                store.state.playhead = Some(id);
            }
            store.selection.selected
        })
    };
    store.update(cx, |store, cx| {
        store.show.as_mut().unwrap().view.settings.selection_mode = SelectionMode::Linked;
        store.state.playhead = Some(group);
        store.select(Some(group), cx);
        store.set_open(group, true, cx);
    });
    assert_eq!(walk(1, &store, cx), Some(inner[0]));
    assert_eq!(walk(1, &store, cx), Some(inner[1]));
    assert_eq!(store.read_with(cx, |store, _| store.state.playhead), Some(group), "the playhead stays");
    assert_eq!(walk(1, &store, cx), Some(three));
    assert_eq!(store.read_with(cx, |store, _| store.state.playhead), Some(three), "and follows again");
    assert_eq!(walk(-1, &store, cx), Some(inner[1]), "into the group from below");
    assert_eq!(walk(-1, &store, cx), Some(inner[0]));
    assert_eq!(walk(-1, &store, cx), Some(group));
    assert_eq!(store.read_with(cx, |store, _| store.state.playhead), Some(group));
    assert_eq!(walk(-1, &store, cx), Some(one));
    // Closed, the keys go through the main list again.
    store.update(cx, |store, cx| store.set_open(group, false, cx));
    store.update(cx, |store, cx| store.move_selection(Move::By(1), false, cx));
    assert_eq!(playheads(&rx), [group]);
}

/// "Go to" moves the playhead in every selection mode; the selection goes along only where it follows the playhead,
/// also when the playhead was there already.
#[gpui_kit::test]
fn go_to_always_moves_the_playhead(cx: &mut TestAppContext) {
    use SelectionMode::{Linked, PlayheadFollows, SelectionFollows, Separate};
    let (mut cues, group, _) = with_group(&["Rain"]);
    cues.insert(2, cue("2.5", "Off"));
    cues[2].disarmed = true;
    let (one, off, three) = (cues[0].id, cues[2].id, cues[3].id);
    let (store, _window, rx) = editing(cues, cx);
    for (mode, follows) in
        [(Separate, false), (PlayheadFollows, false), (SelectionFollows, true), (Linked, true)]
    {
        // The number, where the playhead is sent, and where it then stands.
        for (number, sent, stands) in
            [("3", three, three), ("2.1", group, group), ("2.5", off, three), ("1", one, one)]
        {
            let start = if stands == three { one } else { three };
            store.update(cx, |store, cx| {
                store.show.as_mut().unwrap().view.settings.selection_mode = mode;
                store.state.playhead = Some(stands);
                store.selection.select_all(&[start]);
                assert!(store.goto_cue(number, cx));
                let selected = if follows { stands } else { start };
                assert_eq!(store.selection.selected, Some(selected), "{mode:?}, {number}");
            });
            let playheads: Vec<CueId> = rx
                .try_iter()
                .filter_map(|request| match request {
                    jq_backend::backend::Request::Action(Action::SetPlayhead(id)) => Some(id),
                    _ => None,
                })
                .collect();
            assert_eq!(playheads, [sent], "{mode:?}, {number}");
        }
    }
    assert!(!store.update(cx, |store, cx| store.goto_cue("9", cx)));
}

/// Picks the entry `label` of the open menu.
fn pick(label: &str, window: &mut Window, cx: &mut gpui_kit::App) {
    let is_picked = |i: &usize| {
        let item = window.try_find(("menu-item", *i));
        item.is_some_and(|item| item.label().is_some_and(|each| *each == *label))
    };
    let picked = (0usize..40).find(is_picked).unwrap();
    window.click(("menu-item", picked), cx);
}

/// The menu of one cue has neither grouping nor linking, which wait in the toolbar; that of several has both, but
/// only "Unlink" for cues linked to each other already.
#[gpui_kit::test]
fn the_cue_menu_has_only_what_the_cues_can_use(cx: &mut TestAppContext) {
    let (store, window, _rx) = editing(vec![cue("1", "One"), cue("2", "Two")], cx);
    let triggers = |window: &mut Window| -> Vec<String> {
        (0usize..40)
            .filter_map(|i| Some(window.try_find(("menu-sub-trigger", i))?.label()?.to_owned()))
            .collect()
    };
    let marks = [t!("cuemenu.duplicate_linked"), t!("cuemenu.disarm"), t!("cuemenu.flag")];
    let (above, below) = (t!("cuemenu.add_above"), t!("cuemenu.add_below"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click(("cue", 0usize), cx);
        window.render_frame(cx);
        let buttons: Vec<String> = (0usize..9)
            .filter_map(|i| Some(window.try_find(("menu-button", i))?.label()?.to_owned()))
            .collect();
        let edits = [t!("cuemenu.copy"), t!("cuemenu.cut"), t!("cuemenu.paste")];
        assert_eq!(buttons, [&edits[..], &[t!("group.duplicate"), t!("common.delete")]].concat());
        let mut expected = marks.to_vec();
        expected.extend([t!("cuemenu.load_at"), t!("cuemenu.to_board")]);
        expected.extend([t!("cuemenu.save_preset"), t!("cuemenu.copy_id")]);
        assert_eq!(menu_labels(window), expected);
        assert_eq!(triggers(window), [above.clone(), below.clone()]);
        window.press("escape", cx);
        window.render_frame(cx);
        window.click_with_modifiers(("cue", 1usize), gpui_kit::Modifiers::shift(), cx);
        window.render_frame(cx);
        window.right_click(("cue", 1usize), cx);
        window.render_frame(cx);
        let source = store.read(cx).selection.selected.unwrap();
        let source = crate::cue::cue_label(store.read(cx).show.as_ref().unwrap().cue(source).unwrap());
        let mut expected = vec![t!("cuemenu.group"), t!("cuemenu.link_selection", cue = source)];
        expected.extend(marks.clone());
        expected.push(t!("cuemenu.to_board"));
        assert_eq!(menu_labels(window), expected);
        assert_eq!(triggers(window), [above, below]);
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .unwrap();
    store.update(cx, |store, cx| {
        let link = Some(jq_show::LinkId::default());
        let mut view = store.show.as_ref().unwrap().view.clone();
        view.show.cues.iter_mut().for_each(|cue| cue.link = link);
        store.show = Some(ShowModel::new(view));
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click(("cue", 1usize), cx);
        window.render_frame(cx);
        let mut expected = vec![t!("cuemenu.group"), t!("cuemenu.unlink")];
        expected.extend(marks);
        expected.push(t!("cuemenu.to_board"));
        assert_eq!(menu_labels(window), expected);
    })
    .unwrap();
}

/// A right click beside the rows clears the selection and opens the list's own menu, also right after one on a cue.
#[gpui_kit::test]
fn a_right_click_beside_the_cues_opens_the_lists_menu(cx: &mut TestAppContext) {
    let cues = vec![cue("1", "One"), cue("2", "Two")];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (store, window, _rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click(("cue", 0usize), cx);
        window.render_frame(cx);
        window.press("escape", cx);
        window.render_frame(cx);
        // The middle of the rows' area is below both cues.
        window.right_click("cue-rows", cx);
        window.render_frame(cx);
        let labels = menu_labels(window);
        assert_eq!(labels, [t!("cuemenu.paste"), t!("cuemenu.select_all"), t!("cuemenu.renumber")]);
    })
    .unwrap();
    assert!(store.read_with(cx, |store, _| store.selected()).is_empty());
    cx.update_window(window.into(), |_, window, cx| {
        // Add, paste, a separator.
        window.click(("menu-item", 3usize), cx);
    })
    .unwrap();
    assert_eq!(store.read_with(cx, |store, _| store.selected()), ids, "Select all");
}

/// "Save as preset …" opens its dialog for the one cue right-clicked (a wait cue can become a preset).
#[gpui_kit::test]
fn the_cue_menu_saves_a_cue_as_a_preset(cx: &mut TestAppContext) {
    let cues = vec![cue("1", "One"), cue("2", "Two")];
    let id = cues[1].id;
    let (store, window, _rx) = editing(cues, cx);
    let opened = Rc::new(Cell::new(None));
    let _watch = cx.update(|cx| {
        let opened = opened.clone();
        cx.subscribe(&store, move |_, event, _| {
            if let StoreEvent::OpenDialog(kind) = event {
                opened.set(Some(*kind));
            }
        })
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click(("cue", 1usize), cx);
        window.render_frame(cx);
        pick(&t!("cuemenu.save_preset"), window, cx);
    })
    .unwrap();
    assert_eq!(opened.take(), Some(crate::dialogs::DialogKind::SavePreset(id)));
}

/// "Copy OSC ID" puts the id of the cue right-clicked on the clipboard.
#[gpui_kit::test]
fn the_cue_menu_copies_a_cues_id(cx: &mut TestAppContext) {
    let cues = vec![cue("1", "One"), cue("2", "Two")];
    let id = cues[1].id;
    let (_store, window, _rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click(("cue", 1usize), cx);
        window.render_frame(cx);
        pick(&t!("cuemenu.copy_id"), window, cx);
    })
    .unwrap();
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied, Some(id.0.to_string()));
}

/// The edits sent.
fn edits(rx: &std::sync::mpsc::Receiver<jq_backend::backend::Request>) -> Vec<EditOp> {
    rx.try_iter()
        .filter_map(|request| match request {
            jq_backend::backend::Request::Edit(op, _) => Some(*op),
            _ => None,
        })
        .collect()
}

/// The middle of row `i`'s handle.
fn handle_of(window: &mut Window, i: usize) -> Point<Pixels> {
    window.within(("cue", i)).find(("col", Col::Handle.index())).bounds().center()
}

/// A finger drags a row by its handle; beside it, it scrolls the list.
#[gpui_kit::test]
fn only_the_handle_takes_a_finger(cx: &mut TestAppContext) {
    let (_store, window, _rx) = editing(vec![cue("1", "One"), cue("2", "Two")], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let handle = handle_of(window, 1);
        assert!(window.takes_touch_drag(handle));
        let row = window.find(("cue", 1usize)).bounds();
        assert!(!window.takes_touch_drag(row.center()));
    })
    .unwrap();
}

/// A row dragged by its handle: the gap moves among the others and a copy follows the pointer; let go, the cue
/// moves there and the list shows the new order until the show's answer. The release is no click.
#[gpui_kit::test]
fn a_row_dragged_by_its_handle_moves_where_the_gap_is(cx: &mut TestAppContext) {
    let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (store, window, rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let from = handle_of(window, 0);
        let top = window.find(("cue", 0usize)).bounds().top();
        window.pointer_down(from, MouseButton::Left, cx);
        // Within the tolerance: no drag yet.
        window.pointer_move(from + point(px(0.0), px(2.0)), Some(MouseButton::Left), cx);
        window.render_frame(cx);
        assert!(window.try_find("floating").is_none());
        // Past the middle of the second row.
        let to = from + point(px(0.0), px(60.0));
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.render_frame(cx);
        assert_eq!(window.find(("cue", 0usize)).bounds().top(), top + px(CUE_ROW), "the gap is second");
        assert_eq!(window.find(("cue", 1usize)).bounds().top(), top, "the second row made room");
        let floating = window.find("floating").bounds();
        assert_eq!(floating.top(), top + px(60.0), "the copy follows the pointer");
        window.pointer_up(to, MouseButton::Left, cx);
        window.render_frame(cx);
        assert!(window.try_find("floating").is_none());
        // Shown in the new order until the show answers.
        assert_eq!(window.find(("cue", 1usize)).bounds().top(), top);
    })
    .unwrap();
    assert!(
        matches!(&edits(&rx)[..], [EditOp::MoveInto { ids: moved, group: None, to: 1 }] if moved == &ids[..1])
    );
    assert!(store.read_with(cx, |store, _| store.selected()).is_empty(), "no click");
}

/// The cue list with the soundboard under it, in one window.
struct Beside {
    list: Entity<CueList>,
    board: Entity<crate::panels::board::Soundboard>,
}

impl Render for Beside {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(div().h(px(400.0)).w_full().child(self.list.clone()))
            .child(div().flex_1().w_full().child(self.board.clone()))
    }
}

/// Rows dragged by their handles onto a cell of the soundboard become buttons there, which start them, or with
/// Ctrl copies of their own; the list keeps its order, and its rows stay put while the pointer is over the board.
#[gpui_kit::test]
fn rows_dragged_onto_the_soundboard_become_buttons(cx: &mut TestAppContext) {
    let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    for copy in [false, true] {
        let (store, _, rx) = editing(cues.clone(), cx);
        let page = jq_show::BoardPage::new("Stings".into());
        let page_id = page.id;
        store.update(cx, |store, _| store.show.as_mut().unwrap().view.show.soundboard.push(page));
        let window = cx.add_window({
            let store = store.clone();
            |window, cx| Beside {
                list: cx.new(|cx| CueList::new(store.clone(), window, cx)),
                board: cx.new(|cx| crate::panels::board::Soundboard::new(store, window, cx)),
            }
        });
        // Each event an update of its own, as in the program: the board hears of the drag when one ends.
        let mut step = |act: &dyn Fn(&mut Window, &mut App)| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                act(window, cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        let found =
            std::rc::Rc::new(std::cell::Cell::new((Pixels::ZERO, Point::default(), Point::default())));
        let place = found.clone();
        step(&move |window, _| {
            let top = window.find(("cue", 0usize)).bounds().top();
            let cell = window.find(("board-cell", 6usize)).bounds().center();
            place.set((top, handle_of(window, 1), cell));
        });
        let (top, from, cell) = found.get();
        step(&|window, cx| window.pointer_down(from, MouseButton::Left, cx));
        step(&|window, cx| window.pointer_move(from + point(px(0.0), px(20.0)), Some(MouseButton::Left), cx));
        if copy {
            step(&|window, cx| window.change_modifiers(gpui_kit::Modifiers::secondary_key(cx), cx));
        }
        step(&|window, cx| window.pointer_move(cell, Some(MouseButton::Left), cx));
        step(&|window, cx| window.pointer_move(cell + point(px(1.0), px(0.0)), Some(MouseButton::Left), cx));
        step(&|window, _| {
            assert_eq!(window.find(("cue", 1usize)).bounds().top(), top + px(CUE_ROW), "the rows stay");
        });
        step(&|window, cx| window.pointer_up(cell, MouseButton::Left, cx));
        use jq_backend::session::BoardOp;
        let (to, onto) = (Some(page_id), jq_show::Cell::new(1, 1));
        let edits = edits(&rx);
        let added = match &edits[..] {
            [EditOp::Board(BoardOp::AddCopies { page, cell, cues })] if copy => (*page, *cell, cues.clone()),
            [EditOp::Board(BoardOp::AddLinks { page, cell, cues })] if !copy => (*page, *cell, cues.clone()),
            other => panic!("copy {copy}: {other:?}"),
        };
        assert_eq!(added, (to, onto, vec![ids[1]]));
    }
}

/// A chain arrow goes with the row it starts from: dragged by its start, it points into the row shown below the
/// gap; dragged by its end, it stays and points into the row now below its start.
#[gpui_kit::test]
fn a_chain_arrow_goes_with_the_row_it_starts_from(cx: &mut TestAppContext) {
    let mut cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
    cues[0].follow.active = true;
    // Also with a label of two lines.
    cues[0].follow.when = jq_show::FollowWhen::AfterEnd { secs: 2.0 };
    // The row pressed, and the row whose top the arrow's label is on while it is dragged one row down.
    for (pressed, below) in [(0usize, 2usize), (1, 2)] {
        let (_store, window, _rx) = editing(cues.clone(), cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let label = |window: &mut Window| window.find("chain-label").bounds().center().y;
            let at = |window: &mut Window, i: usize| window.find(("cue", i)).bounds().top();
            assert!((label(window) - at(window, 1)).abs() <= px(2.0), "on the line between 1 and 2");
            // Past the middle of the next row: the pressed row's gap moves one down.
            let from = handle_of(window, pressed);
            window.pointer_down(from, MouseButton::Left, cx);
            window.pointer_move(from + point(px(0.0), px(60.0)), Some(MouseButton::Left), cx);
            window.render_frame(cx);
            let line = at(window, below);
            assert!(
                (label(window) - line).abs() <= px(2.0),
                "pressed {pressed}: {:?} {line:?}",
                label(window)
            );
            // The copy of the arrow's start has it too, its label on the copy's bottom line.
            let copy = window.find("floating").bounds();
            let copied = window.try_find("floating-chain-label").map(|label| label.bounds().center().y);
            if pressed == 0 {
                assert!(copied.is_some_and(|y| (y - copy.bottom()).abs() <= px(2.0)), "{copied:?} {copy:?}");
            } else {
                assert_eq!(copied, None);
            }
            window.pointer_up(from + point(px(0.0), px(60.0)), MouseButton::Left, cx);
        })
        .unwrap();
    }
}

/// A scene marker dragged between two chained cues carries their chain across its gap as it would in its place,
/// and the cues it left are joined by a whole arrow again.
#[gpui_kit::test]
fn a_dragged_scene_marker_carries_the_chain_where_it_is_shown(cx: &mut TestAppContext) {
    let mut cues = vec![cue("1", "One"), scene("Act"), cue("2", "Two"), cue("3", "Three")];
    cues[0].follow.active = true;
    cues[2].follow.active = true;
    let (_store, window, _rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let has = |window: &mut Window, i: usize, id: &'static str| {
            window.within(("cue", i)).try_find(id).is_some()
        };
        assert!(has(window, 1, "chain-through") && has(window, 0, "chain-to-scene"));
        assert!(has(window, 3, "chain-label"), "2 into 3");
        // Down past the middle of the row below: shown 1, 2, Act, 3.
        let from = handle_of(window, 1);
        let to = from + point(px(0.0), px(CUE_ROW * 0.75));
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.render_frame(cx);
        let at = |window: &mut Window, i: usize| window.find(("cue", i)).bounds().top();
        assert!(at(window, 2) < at(window, 1) && at(window, 1) < at(window, 3), "the gap moved down");
        assert!(has(window, 1, "chain-through"), "2's chain across the gap");
        assert!(has(window, 2, "chain-to-scene") && !has(window, 0, "chain-to-scene"));
        assert!(has(window, 2, "chain-label"), "1 into 2, a whole arrow");
        assert!(!has(window, 3, "chain-label"), "2's chain goes into the marker");
        window.pointer_up(to, MouseButton::Left, cx);
    })
    .unwrap();
}

/// The selected cues move together, the others hidden while they do, the gap showing their count; a group is
/// moved even where it was.
#[gpui_kit::test]
fn the_selected_cues_move_together(cx: &mut TestAppContext) {
    let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (_store, window, rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("cue", 0usize), cx);
        window.click_with_modifiers(("cue", 2usize), gpui_kit::Modifiers::control(), cx);
        window.render_frame(cx);
        let from = handle_of(window, 2);
        window.pointer_down(from, MouseButton::Left, cx);
        let to = point(from.x, window.find(("cue", 0usize)).bounds().top() + px(4.0));
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.render_frame(cx);
        assert!(window.try_find(("cue", 0usize)).is_none(), "the other selected cue is hidden");
        window.pointer_up(to, MouseButton::Left, cx);
    })
    .unwrap();
    let moved = [ids[0], ids[2]];
    assert!(matches!(&edits(&rx)[..], [EditOp::MoveInto { ids, group: None, to: 0 }] if ids == &moved));
}

/// A press on the handle without a move is a click on the row; a drag let go where the window did not hear it
/// moves nothing.
#[gpui_kit::test]
fn a_handle_without_a_drag_is_a_click(cx: &mut TestAppContext) {
    let cues = vec![cue("1", "One"), cue("2", "Two")];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (store, window, rx) = editing(cues, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let at = handle_of(window, 1);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
        let from = handle_of(window, 0);
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(from + point(px(0.0), px(60.0)), Some(MouseButton::Left), cx);
        // The button came up outside the window.
        window.pointer_move(from + point(px(0.0), px(70.0)), None, cx);
        window.render_frame(cx);
        assert!(window.try_find("floating").is_none());
    })
    .unwrap();
    assert!(edits(&rx).is_empty());
    assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[1]]);
}

/// Audio files over the window show the hint; over the list a row stands where they would go, with the number the
/// cue gets, the rows below making room, and stays put while the pointer is over it; let go there, it stays until
/// the cue is shown, and the other files are left out with a warning. Without audio files nothing shows.
#[gpui_kit::test]
fn audio_files_dragged_over_the_list_show_where_they_go(cx: &mut TestAppContext) {
    use gpui_kit::PlatformInput;
    let cues = vec![cue("1", "One"), cue("2", "Two")];
    let (store, window, _rx) = editing(cues, cx);
    let paths = |names: &[&str]| ExternalPaths(names.iter().map(PathBuf::from).collect());
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let row = window.find(("cue", 1usize)).bounds();
        let at = point(row.center().x, row.top() + px(4.0));
        let enter = |paths| PlatformInput::FileDrop(FileDropEvent::Entered { position: at, paths });
        window.dispatch_event(enter(paths(&["notes.txt"])), cx);
        window.render_frame(cx);
        assert!(window.try_find("drop-zone").is_none(), "no audio file");
        window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Exited), cx);
        let entered = window.dispatch_event(enter(paths(&["/elsewhere/Thunder.wav", "notes.txt"])), cx);
        assert!(entered.default_prevented, "welcome over the list: the platform's cursor shows a copy");
        window.render_frame(cx);
        assert!(window.try_find("drop-zone").is_some());
        // Over the panel's title row: not welcome there.
        let title = PlatformInput::FileDrop(FileDropEvent::Pending { position: point(px(5.0), px(5.0)) });
        assert!(!window.dispatch_event(title, cx).default_prevented);
        window.render_frame(cx);
        assert!(window.try_find("files-row").is_none());
        for _ in 0..2 {
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Pending { position: at }), cx);
            window.render_frame(cx);
            assert_eq!(window.find("files-row").bounds().top(), row.top(), "between the two rows");
            assert_eq!(window.find(("cue", 1usize)).bounds().top(), row.top() + px(CUE_ROW), "made room");
        }
        // The number the new cue gets, and its title.
        assert_eq!(window.find("files-row").label(), Some("1.5 Thunder"));
        window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position: at }), cx);
        window.render_frame(cx);
        assert!(window.try_find("drop-zone").is_none(), "gone once dropped");
        // The row stays until the cue is shown: here the file waits for the copy question.
        assert_eq!(window.find("files-row").bounds().top(), row.top());
    })
    .unwrap();
    let notices = store.read_with(cx, |store, _| store.notices.shown().len());
    assert_eq!(notices, 1, "the text file is left out");
}

#[test]
fn the_count_leaves_out_scene_markers() {
    let list = vec![scene("A"), cue("1", "One"), cue("2", "Two")];
    assert_eq!(
        toolbar::count_text(&list),
        format!(
            "{} {}",
            crate::i18n::t!("status.cues", count = 2),
            crate::i18n::t!("toolbar.in_scenes", count = 1)
        )
    );
    assert_eq!(toolbar::count_text(&list[1..]), crate::i18n::t!("status.cues", count = 2));
}
