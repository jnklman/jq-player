//! The busses of sound and playlist cues in the inspector's first tab.

use gpui_kit::{Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point};
use jq_show::{Bus, BusSend, SILENCE_DB};

use super::*;
use crate::dialogs::DialogKind;
use crate::format::db;
use crate::store::StoreEvent;

fn send(bus: &str, level_db: f64) -> BusSend {
    BusSend { bus: bus.into(), level_db }
}

/// A sound cue that goes to `busses`.
fn on(number: &str, busses: &[BusSend]) -> Cue {
    let mut cue = sound(number, "Rain", "main");
    *cue.kind.busses_mut().unwrap() = busses.to_vec();
    cue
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

/// The changed cues' sends, one entry per edit sent; the show takes them, as the backend's answer.
fn taken(rig: &Rig, cx: &mut TestAppContext) -> Vec<Vec<Vec<BusSend>>> {
    let sends = |cue: &Cue| cue.kind.busses().unwrap().to_vec();
    let mut found = Vec::new();
    for sent in rig.sent(cx) {
        let Sent::Edit(op) = sent else { continue };
        let cues = match *op {
            EditOp::UpdateCue { cue } => vec![*cue],
            EditOp::UpdateCues { cues } => cues,
            other => panic!("another edit: {other:?}"),
        };
        found.push(cues.iter().map(sends).collect());
        rig.store.update(cx, |store, cx| {
            let mut view = store.show.as_ref().unwrap().view.clone();
            for cue in cues {
                let id = cue.id;
                *view.show.cue_mut(id).unwrap() = cue;
            }
            store.show = Some(ShowModel::new(view));
            cx.notify();
        });
    }
    cx.run_until_parked();
    frame(rig.window, cx);
    found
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

fn line(at: usize) -> ElementId {
    ("bus-send", at).into()
}

/// The names of the lines' selects.
fn shown(rig: &Rig, cx: &mut TestAppContext) -> Vec<String> {
    in_window(rig, cx, |window, _| {
        (0..)
            .map_while(|at| {
                window.try_find(line(at))?;
                window.within(line(at)).find("select-bus").label().map(str::to_owned)
            })
            .collect()
    })
}

/// Opens the select of line `at`: what it offers; then picks `pick`.
fn pick(rig: &Rig, at: usize, pick: &str, cx: &mut TestAppContext) -> Vec<String> {
    in_window(rig, cx, |window, cx| window.within(line(at)).click("select-bus", cx));
    in_window(rig, cx, |window, cx| {
        let offered: Vec<String> = (0..)
            .map_while(|i| window.try_find(("menu-item", i as usize))?.label().map(str::to_owned))
            .collect();
        let i = offered.iter().position(|label| label == pick).unwrap_or_else(|| panic!("{offered:?}"));
        window.click(("menu-item", i), cx);
        offered
    })
}

/// Whether line `at` has `id`.
fn has(rig: &Rig, at: usize, id: &'static str, cx: &mut TestAppContext) -> bool {
    in_window(rig, cx, |window, _| window.within(line(at)).try_find(id).is_some())
}

fn add(rig: &Rig, cx: &mut TestAppContext) {
    in_window(rig, cx, |window, cx| window.click("send-add", cx));
}

fn remove(rig: &Rig, at: usize, cx: &mut TestAppContext) {
    in_window(rig, cx, |window, cx| window.within(line(at)).click("send-remove", cx));
}

/// Types `text` over the number of line `at` and leaves the field.
fn type_level(rig: &Rig, at: usize, text: &str, cx: &mut TestAppContext) {
    in_window(rig, cx, |window, cx| {
        window.within(line(at)).click("number-field", cx);
        window.render_frame(cx);
        window.press(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }, cx);
        window.input(text, cx);
        window.blur(cx);
        window.render_frame(cx);
    });
    frame(rig.window, cx);
}

#[gpui_kit::test]
fn one_bus_is_a_select_and_more_are_added_changed_and_removed(cx: &mut TestAppContext) {
    let rig = rig(vec![on("1", &[send("main", 0.0)])], &["main", "side", "foyer"], cx);
    assert_eq!(shown(&rig, cx), [t!("sends.bus", bus = "MAIN")]);
    for id in ["slider", "send-remove", "send-some"] {
        assert!(!has(&rig, 0, id, cx), "{id}");
    }
    assert!(in_window(&rig, cx, |window, _| window.try_find("open-busses").is_none()));

    add(&rig, cx);
    assert_eq!(taken(&rig, cx), [[[send("main", 0.0), send("side", 0.0)]]]);
    assert_eq!(shown(&rig, cx), [t!("sends.bus", bus = "MAIN"), t!("sends.bus", bus = "SIDE")]);
    in_window(&rig, cx, |window, _| {
        let line = window.within(line(1));
        assert_eq!(line.find("send-remove").label(), Some(t!("sends.remove", bus = "SIDE").as_str()));
        assert_eq!(line.find("send-level-shown").label(), Some(db(Some(0.0)).as_str()));
        assert!(line.try_find("slider").is_some());
    });
    // Its own and the one not in use.
    assert_eq!(pick(&rig, 0, "FOYER", cx), ["MAIN", "FOYER"]);
    assert_eq!(taken(&rig, cx), [[[send("foyer", 0.0), send("side", 0.0)]]]);

    remove(&rig, 0, cx);
    assert_eq!(taken(&rig, cx), [[[send("side", 0.0)]]]);
    assert!(!has(&rig, 0, "send-remove", cx), "the last one stays");
    assert!(!has(&rig, 0, "slider", cx));
}

/// The only bus shows its level while that is not 0 dB, and keeps it on another bus.
#[gpui_kit::test]
fn another_level_of_the_only_bus_is_shown(cx: &mut TestAppContext) {
    let rig = rig(vec![on("1", &[send("main", -6.0)])], &["main", "side"], cx);
    let shown = |rig: &Rig, cx: &mut TestAppContext| {
        in_window(rig, cx, |window, _| {
            window.within(line(0)).find("send-level-shown").label().map(str::to_owned)
        })
    };
    assert_eq!(shown(&rig, cx), Some(db(Some(-6.0))));
    assert_eq!(pick(&rig, 0, "SIDE", cx), ["MAIN", "SIDE"]);
    assert_eq!(taken(&rig, cx), [[[send("side", -6.0)]]]);
    assert_eq!(shown(&rig, cx), Some(db(Some(-6.0))));
}

#[gpui_kit::test]
fn without_a_bus_left_the_way_leads_to_the_busses(cx: &mut TestAppContext) {
    for (sends, ids) in [
        (vec![send("main", 0.0)], vec!["main"]),
        (vec![send("side", 0.0), send("main", 0.0)], vec!["main", "side"]),
    ] {
        let rig = rig(vec![on("1", &sends)], &ids, cx);
        let opened = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = opened.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&rig.store, move |_, event: &StoreEvent, _| {
                seen.set(*event == StoreEvent::OpenDialog(DialogKind::Busses))
            })
        });
        in_window(&rig, cx, |window, cx| {
            assert_eq!(window.find("send-add").disabled(), Some(true));
            window.click("send-add", cx);
            window.click("open-busses", cx);
        });
        assert!(opened.get());
        assert!(rig.sent(cx).is_empty());
    }
}

/// A bus the show does not have goes by its id; it can be replaced or removed.
#[gpui_kit::test]
fn an_unknown_bus_is_named_by_its_id(cx: &mut TestAppContext) {
    let rig = rig(vec![on("1", &[send("gone", -3.0)])], &["main", "side"], cx);
    assert_eq!(shown(&rig, cx), [t!("sends.bus", bus = "gone")]);
    add(&rig, cx);
    assert_eq!(taken(&rig, cx), [[[send("gone", -3.0), send("main", 0.0)]]]);
    assert_eq!(pick(&rig, 0, "SIDE", cx), ["SIDE", "gone"]);
    assert_eq!(taken(&rig, cx), [[[send("side", -3.0), send("main", 0.0)]]]);

    let rig = self::rig(vec![on("1", &[send("gone", 0.0), send("main", 0.0)])], &["main", "side"], cx);
    remove(&rig, 0, cx);
    assert_eq!(taken(&rig, cx), [[[send("main", 0.0)]]]);
}

/// A drag is heard as it goes, also across 0 dB, where the only bus's level would not show; it is one edit.
#[gpui_kit::test]
fn a_dragged_level_is_heard_and_one_edit(cx: &mut TestAppContext) {
    let list = serde_json::json!({ "type": "playlist", "items": [{ "file": "a.wav" }],
        "busses": [{ "bus": "main", "level_db": -20.0 }] });
    let rig = rig(vec![cue_of("1", list)], &["main", "side"], cx);
    let area = in_window(&rig, cx, |window, _| window.within(line(0)).find("slider").bounds());
    // 0 dB is at three quarters of what a cue's volume has up to +6 dB; +12 dB at 1.25.
    let at =
        |share: f32| point(area.left() + px(6.0) + (area.size.width - px(12.0)) * share, area.center().y);
    let dispatch = |event: PlatformInput, cx: &mut TestAppContext| {
        in_window(&rig, cx, |window, cx| _ = window.dispatch_event(event, cx));
        frame(rig.window, cx);
    };
    let modifiers = Modifiers::default();
    let button = MouseButton::Left;
    let moved = |share: f32, pressed_button: Option<MouseButton>| {
        PlatformInput::MouseMove(MouseMoveEvent { position: at(share), pressed_button, modifiers })
    };
    let live = |cx: &mut TestAppContext| -> Vec<f64> {
        frame(rig.window, cx);
        let level = |sent: Sent| match sent {
            Sent::Live(cue) => cue.kind.busses().unwrap()[0].level_db,
            Sent::Edit(op) => panic!("nothing written yet: {op:?}"),
        };
        rig.sent(cx).into_iter().map(level).collect()
    };
    dispatch(moved(0.3, None), cx);
    dispatch(
        PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: at(0.3),
            modifiers,
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    // The first move only begins the drag.
    dispatch(moved(0.35, Some(button)), cx);
    let mut heard = live(cx);
    for share in [0.5, 0.6, 0.8, 0.0, 1.0] {
        dispatch(moved(share, Some(button)), cx);
        let now = live(cx);
        assert!(!now.is_empty(), "{share}: still dragged");
        heard.extend(now);
        assert!(has(&rig, 0, "slider", cx));
    }
    assert!(heard.contains(&0.0), "{heard:?}");
    assert!(heard.contains(&SILENCE_DB), "{heard:?}");
    dispatch(
        PlatformInput::MouseUp(MouseUpEvent { button, position: at(1.0), modifiers, click_count: 1 }),
        cx,
    );
    assert_eq!(taken(&rig, cx), [[[send("main", BusSend::MAX_DB)]]]);
}

/// Typed levels stay within the range; one typed as its bus goes is not lost to another, and the field stays at 0 dB
/// while it has the focus.
#[gpui_kit::test]
fn a_level_is_typed_and_stepped(cx: &mut TestAppContext) {
    let rig = rig(vec![on("1", &[send("main", 0.0), send("side", 0.0)])], &["main", "side"], cx);
    for at in [0, 1] {
        in_window(&rig, cx, |window, cx| window.within(line(at)).click("slider-mode", cx));
    }
    assert!(!has(&rig, 0, "send-level-shown", cx), "the field says it");
    type_level(&rig, 0, "-4,5", cx);
    assert_eq!(taken(&rig, cx), [[[send("main", -4.5), send("side", 0.0)]]]);
    type_level(&rig, 0, "50", cx);
    assert_eq!(taken(&rig, cx), [[[send("main", 12.0), send("side", 0.0)]]]);
    type_level(&rig, 0, "-500", cx);
    assert_eq!(taken(&rig, cx), [[[send("main", SILENCE_DB), send("side", 0.0)]]]);

    remove(&rig, 0, cx);
    assert_eq!(taken(&rig, cx), [[[send("side", 0.0)]]]);
    add(&rig, cx);
    taken(&rig, cx);
    type_level(&rig, 0, "-0.5", cx);
    remove(&rig, 1, cx);
    assert_eq!(taken(&rig, cx).last().unwrap(), &[[send("side", -0.5)]]);
    in_window(&rig, cx, |window, cx| {
        window.within(line(0)).click("number-field", cx);
        window.press("up", cx);
    });
    assert_eq!(taken(&rig, cx), [[[send("side", 0.0)]]]);
    assert!(has(&rig, 0, "number-field", cx), "stepped on from here");
    in_window(&rig, cx, |window, cx| window.press("up", cx));
    assert_eq!(taken(&rig, cx), [[[send("side", 0.5)]]]);
    in_window(&rig, cx, |window, cx| window.press("down", cx));
    taken(&rig, cx);
    in_window(&rig, cx, |window, cx| window.blur(cx));
    assert!(!has(&rig, 0, "number-field", cx), "0 dB, and left");
}

/// Cues on one bus each: one line, whatever the busses; a choice puts all on one bus, each at its level.
#[gpui_kit::test]
fn several_cues_on_one_bus_each_are_one_line(cx: &mut TestAppContext) {
    let list = serde_json::json!({ "type": "playlist", "items": [], "busses": [{ "bus": "side" }] });
    let cues = vec![on("1", &[send("main", -6.0)]), cue_of("2", list)];
    let rig = rig(cues, &["main", "side", "foyer"], cx);
    assert_eq!(shown(&rig, cx), [t!("field.bus")]);
    assert!(has(&rig, 0, "number-field", cx), "the levels differ");
    assert!(!has(&rig, 0, "slider", cx) && !has(&rig, 0, "send-remove", cx));
    assert_eq!(pick(&rig, 0, "SIDE", cx), ["MAIN", "SIDE", "FOYER"]);
    assert_eq!(taken(&rig, cx), [[[send("side", -6.0)], [send("side", 0.0)]]]);
    assert_eq!(shown(&rig, cx), [t!("sends.bus", bus = "SIDE")]);
    // Left empty, the mixed field changes nothing.
    in_window(&rig, cx, |window, cx| window.within(line(0)).click("number-field", cx));
    in_window(&rig, cx, |window, cx| window.blur(cx));
    assert!(taken(&rig, cx).is_empty());
    type_level(&rig, 0, "-2", cx);
    assert_eq!(taken(&rig, cx), [[[send("side", -2.0)], [send("side", -2.0)]]]);
    add(&rig, cx);
    let both = [send("side", -2.0), send("main", 0.0)];
    assert_eq!(taken(&rig, cx), [[both.clone(), both]]);
    assert!(!has(&rig, 0, "send-some", cx));
}

/// Cues on different busses: each line changes only the cues that go there, and none loses its last bus.
#[gpui_kit::test]
fn several_cues_on_different_busses_keep_theirs(cx: &mut TestAppContext) {
    let (one, two) = (vec![send("main", 0.0)], vec![send("side", -3.0), send("main", -6.0)]);
    let cues = vec![on("1", &one), on("2", &two)];
    let rig = rig(cues, &["main", "side", "foyer"], cx);
    assert_eq!(shown(&rig, cx), [t!("sends.bus", bus = "MAIN"), t!("sends.bus", bus = "SIDE")]);
    assert!(!has(&rig, 0, "send-some", cx));
    let some =
        in_window(&rig, cx, |window, _| window.within(line(1)).find("send-some").label().map(str::to_owned));
    assert_eq!(some, Some(t!("sends.some", count = 1, total = 2)));

    // Only the second cue goes to the side.
    type_level(&rig, 1, "1", cx);
    let two = vec![send("side", 1.0), send("main", -6.0)];
    assert_eq!(taken(&rig, cx), [[one.clone(), two]]);
    assert_eq!(pick(&rig, 1, "FOYER", cx), ["SIDE", "FOYER"]);
    let two = vec![send("foyer", 1.0), send("main", -6.0)];
    assert_eq!(taken(&rig, cx), [[one.clone(), two]]);
    // The first bus one of them lacks; the other keeps its order and levels.
    add(&rig, cx);
    let two = vec![send("foyer", 1.0), send("main", -6.0), send("side", 0.0)];
    assert_eq!(taken(&rig, cx), [[vec![send("main", 0.0), send("side", 0.0)], two]]);
    remove(&rig, 1, cx);
    let two = vec![send("foyer", 1.0), send("main", -6.0)];
    assert_eq!(taken(&rig, cx), [[one.clone(), two]]);
    // The first cue has no other bus than the main one.
    remove(&rig, 0, cx);
    assert_eq!(taken(&rig, cx), [[one, vec![send("foyer", 1.0)]]]);
    assert_eq!(shown(&rig, cx), [t!("field.bus")], "one bus each now");
}

/// A bus that is the only one of all cues on it cannot be removed.
#[gpui_kit::test]
fn the_only_bus_of_its_cues_stays(cx: &mut TestAppContext) {
    let cues = vec![on("1", &[send("main", 0.0)]), on("2", &[send("side", 0.0), send("foyer", 0.0)])];
    let rig = rig(cues, &["main", "side", "foyer"], cx);
    in_window(&rig, cx, |window, _| {
        assert_eq!(window.within(line(0)).find("send-remove").disabled(), Some(true));
        assert_ne!(window.within(line(1)).find("send-remove").disabled(), Some(true));
    });
    remove(&rig, 0, cx);
    assert!(taken(&rig, cx).is_empty());
}

#[gpui_kit::test]
fn show_mode_locks_the_busses(cx: &mut TestAppContext) {
    let rig = rig(vec![on("1", &[send("main", 0.0), send("side", -6.0)])], &["main", "side", "foyer"], cx);
    rig.store.update(cx, |store, cx| {
        store.show.as_mut().unwrap().view.settings.show_mode = true;
        cx.notify();
    });
    in_window(&rig, cx, |window, cx| {
        assert_eq!(window.find("send-add").disabled(), Some(true));
        for id in ["select-bus", "send-remove"] {
            assert_eq!(window.within(line(1)).find(id).disabled(), Some(true), "{id}");
        }
        window.click("send-add", cx);
        window.within(line(1)).click("send-remove", cx);
        window.within(line(1)).click("slider", cx);
        window.within(line(1)).click("select-bus", cx);
    });
    in_window(&rig, cx, |window, _| assert!(window.try_find("menu").is_none()));
    assert!(rig.sent(cx).is_empty());
}

/// In a narrow inspector the level goes under the select; the button to remove stays beside them, inside.
#[gpui_kit::test]
fn the_level_wraps_where_there_is_no_room(cx: &mut TestAppContext) {
    let rig = rig(vec![on("1", &[send("main", 0.0), send("side", 0.0)])], &["main", "side"], cx);
    for (width, beside) in [(700.0, true), (260.0, false)] {
        cx.simulate_window_resize(rig.window.into(), size(px(width), px(900.0)));
        frame(rig.window, cx);
        in_window(&rig, cx, |window, _| {
            let row = window.find(line(0)).bounds();
            let line = window.within(line(0));
            let (bus, slider) = (line.find("select-bus").bounds(), line.find("slider").bounds());
            let remove = line.find("send-remove").bounds();
            assert_eq!(slider.top() < bus.bottom(), beside, "{width}: {bus:?} {slider:?}");
            assert!(slider.size.width > px(40.0), "{width}: {slider:?}");
            assert!(remove.left() >= slider.right() && remove.right() <= row.right() + px(0.5), "{remove:?}");
        });
    }
}
