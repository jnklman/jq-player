//! The mixer in a window: its strips, what moving them sends in either mode, what the state does to them, the meters.

use std::cell::RefCell;
use std::sync::mpsc::Receiver;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    App, AppContext, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    Point, TestAppContext, WindowHandle, point, size,
};
use jq_backend::backend::Request;
use jq_core::error::{AppError, Error};
use jq_core::{BusState, LevelMeter};

use jq_show::SILENCE_DB;

use super::*;
use crate::meters::shared_meters;
use crate::model::{ShowModel, View};

/// What the mixer sent.
#[derive(Clone, Debug, PartialEq)]
enum Sent {
    /// A bus moved live.
    Live(String, f64),
    /// The saved level, with the run of steps it belongs to.
    Saved(String, f64, Option<u64>),
    Mute(String, Option<bool>),
    Reset(Option<String>),
}

fn moved(bus: &str, level: f64) -> Sent {
    Sent::Live(bus.into(), level)
}

fn saved(bus: &str, level: f64) -> Sent {
    Sent::Saved(bus.into(), level, None)
}

struct Rig {
    window: WindowHandle<Mixer>,
    store: Entity<Store>,
    rx: Receiver<Request>,
    sent: RefCell<Vec<Sent>>,
    /// Edits are refused.
    refuse: Cell<bool>,
}

/// A mixer 900 × 500 px, for a show with these busses, all at 0 dB.
fn rig(ids: &[&str], show_mode: bool, cx: &mut TestAppContext) -> Rig {
    let mut view = View::default();
    view.show.busses = ids.iter().map(|id| Bus::new(*id, id.to_uppercase())).collect();
    view.settings.show_mode = show_mode;
    let (store, rx) = crate::testing::store_of(view, cx);
    let window = cx.add_window({
        let store = store.clone();
        |window, cx| Mixer::new(store, window, cx)
    });
    cx.update_window(window.into(), |_, window, _| window.activate_window()).unwrap();
    cx.simulate_window_resize(window.into(), size(px(900.0), px(500.0)));
    let rig = Rig { window, store, rx, sent: RefCell::default(), refuse: Cell::new(false) };
    // One frame measures, the next draws.
    rig.act(cx, |_, _| {});
    rig.act(cx, |_, _| {});
    rig
}

impl Rig {
    /// Lets the tasks run. The requests are taken out of the queue first, and answered or their reply channels
    /// dropped: the task that waits for a reply blocks its thread, which in a test is this one.
    fn settle(&self, cx: &mut TestAppContext) {
        for request in self.rx.try_iter() {
            let (op, run, reply) = match request {
                Request::Edit(op, reply) => (op, None, reply),
                Request::EditInRun(op, run, reply) => (op, Some(run), reply),
                Request::Control(control) => {
                    self.sent.borrow_mut().push(match control {
                        Control::BusLevel { bus, db, fade, relative } => {
                            assert!(fade == 0.0 && !relative);
                            Sent::Live(bus, db)
                        }
                        Control::BusMute { bus, muted } => Sent::Mute(bus, muted),
                        Control::BusReset { bus } => Sent::Reset(bus),
                        other => panic!("another control: {other:?}"),
                    });
                    continue;
                }
                _ => continue,
            };
            let EditOp::SetBusLevel { bus, level_db } = *op else { panic!("another edit") };
            self.sent.borrow_mut().push(Sent::Saved(bus, level_db, run));
            if self.refuse.get() {
                let _ = reply.send(Err(Error::from(AppError::NoShow)));
            }
        }
        cx.run_until_parked();
    }

    /// Draws a frame, does something in the window, lets it take effect and draws again.
    fn act<T>(&self, cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut App) -> T) -> T {
        let done = cx
            .update_window(self.window.into(), |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .unwrap();
        self.settle(cx);
        cx.update_window(self.window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        done
    }

    /// What was sent since the last call.
    fn sent(&self, cx: &mut TestAppContext) -> Vec<Sent> {
        self.settle(cx);
        self.sent.take()
    }

    /// A state in which the busses are at these levels, differing from the saved ones or not.
    fn state(&self, busses: &[(&str, f64, bool, bool)], cx: &mut TestAppContext) {
        self.store.update(cx, |store, cx| {
            store.state.busses = busses
                .iter()
                .map(|&(id, level_db, muted, differs)| BusState {
                    id: id.into(),
                    level_db,
                    muted,
                    differs,
                    ..BusState::default()
                })
                .collect();
            cx.notify();
        });
        self.act(cx, |_, _| {});
    }

    fn change(&self, cx: &mut TestAppContext, change: impl FnOnce(&mut View)) {
        self.store.update(cx, |store, cx| {
            let mut view = store.show.as_ref().unwrap().view.clone();
            change(&mut view);
            store.show = Some(ShowModel::new(view));
            cx.notify();
        });
        self.act(cx, |_, _| {});
    }

    /// The middle of the cap of strip `at`, and `up` px above it.
    fn cap(&self, at: usize, up: f32, cx: &mut TestAppContext) -> Point<Pixels> {
        self.act(cx, |window, _| {
            window.within(("bus-strip", at)).find("fader-cap").bounds().center() - point(px(0.0), px(up))
        })
    }

    fn down(&self, position: Point<Pixels>, cx: &mut TestAppContext) {
        self.act(cx, |window, cx| {
            let event = MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            };
            window.dispatch_event(PlatformInput::MouseDown(event), cx);
        });
    }

    fn drag_to(&self, position: Point<Pixels>, button: Option<MouseButton>, cx: &mut TestAppContext) {
        self.act(cx, |window, cx| {
            let event = MouseMoveEvent { position, pressed_button: button, modifiers: Modifiers::default() };
            window.dispatch_event(PlatformInput::MouseMove(event), cx);
        });
    }

    fn up(&self, position: Point<Pixels>, cx: &mut TestAppContext) {
        self.act(cx, |window, cx| {
            let event = MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
            };
            window.dispatch_event(PlatformInput::MouseUp(event), cx);
        });
    }

    /// Presses the cap of strip `at` and moves it `up` px: the level it says to go to.
    fn pull(&self, at: usize, up: f32, cx: &mut TestAppContext) -> f64 {
        let cap = self.cap(at, 0.0, cx);
        self.down(cap, cx);
        self.drag_to(cap - point(px(0.0), px(up)), Some(MouseButton::Left), cx);
        match self.sent(cx).last() {
            Some(Sent::Live(_, level)) => *level,
            other => panic!("not moved: {other:?}"),
        }
    }

    /// The level the fader of `bus` shows.
    fn shown(&self, bus: &str, cx: &mut TestAppContext) -> f64 {
        self.act(cx, |_, _| {});
        self.window
            .read_with(cx, |mixer, cx| {
                let bus = bus_of(mixer.store.read(cx), bus).unwrap().clone();
                mixer.level(&bus, cx)
            })
            .unwrap()
    }

    fn focus_fader(&self, bus: &str, cx: &mut TestAppContext) {
        let fader = self.window.read_with(cx, |mixer, _| mixer.strips[bus].fader.clone()).unwrap();
        self.act(cx, |window, cx| {
            let focus = fader.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
    }

    fn strips(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.act(cx, |window, _| {
            (0..jq_show::MAX_BUSSES)
                .filter_map(|at| window.try_find(("bus-strip", at))?.label().map(str::to_owned))
                .collect()
        })
    }
}

#[gpui_kit::test]
fn a_strip_per_bus_in_the_shows_order(cx: &mut TestAppContext) {
    let rig = rig(&["main", "side", "foyer"], false, cx);
    let names = |ids: &[&str]| -> Vec<String> { ids.iter().map(|id| t!("mixer.name", bus = id)).collect() };
    assert_eq!(rig.strips(cx), names(&["MAIN", "SIDE", "FOYER"]));
    rig.change(cx, |view| view.show.busses.swap(1, 2));
    assert_eq!(rig.strips(cx), names(&["MAIN", "FOYER", "SIDE"]));
    rig.change(cx, |view| view.show.busses.truncate(1));
    assert_eq!(rig.strips(cx), names(&["MAIN"]));
    assert_eq!(rig.window.read_with(cx, |mixer, _| mixer.strips.len()).unwrap(), 1);
    rig.store.update(cx, |store, cx| {
        store.show = None;
        cx.notify();
    });
    assert!(rig.act(cx, |window, _| window.try_find("mixer-none").is_some()));
}

/// Pressed at its edge the cap stays under the pointer: nothing jumps, and a press alone sends nothing.
#[gpui_kit::test]
fn a_press_on_the_cap_moves_nothing(cx: &mut TestAppContext) {
    let rig = rig(&["main"], true, cx);
    let edge = rig.cap(0, 9.0, cx);
    rig.down(edge, cx);
    rig.up(edge, cx);
    assert_eq!(rig.sent(cx), []);
    rig.down(edge, cx);
    rig.drag_to(edge - point(px(0.0), px(1.0)), Some(MouseButton::Left), cx);
    rig.up(edge, cx);
    let sent = rig.sent(cx);
    let [Sent::Live(_, level)] = sent[..] else { panic!("{sent:?}") };
    assert!(level > 0.0 && level < 1.0, "a pixel, not the way to the pointer: {level}");
}

/// In edit mode a drag is heard at once and becomes one edit where it ends.
#[gpui_kit::test]
fn a_drag_in_edit_mode_is_one_edit(cx: &mut TestAppContext) {
    let rig = rig(&["main", "side"], false, cx);
    let cap = rig.cap(1, 0.0, cx);
    rig.down(cap, cx);
    for step in 1..=4 {
        rig.drag_to(cap + point(px(200.0), px(20.0 * step as f32)), Some(MouseButton::Left), cx);
    }
    let on_the_way = rig.sent(cx);
    assert_eq!(on_the_way.len(), 4);
    let levels: Vec<f64> = on_the_way
        .iter()
        .map(|sent| match sent {
            Sent::Live(bus, level) if bus == "side" => *level,
            other => panic!("{other:?}"),
        })
        .collect();
    assert!(levels.is_sorted_by(|a, b| a > b), "{levels:?}");
    rig.up(cap, cx);
    assert_eq!(rig.sent(cx), [saved("side", levels[3])]);
}

/// In show mode nothing is ever saved.
#[gpui_kit::test]
fn show_mode_only_moves_the_bus(cx: &mut TestAppContext) {
    let rig = rig(&["main"], true, cx);
    let level = rig.pull(0, -60.0, cx);
    assert!(level < -3.0, "{level}");
    rig.up(point(px(0.0), px(0.0)), cx);
    assert_eq!(rig.sent(cx), [], "it is there already");
    assert_eq!(rig.shown("main", cx), level);
    rig.focus_fader("main", cx);
    rig.act(cx, |window, cx| window.press("up", cx));
    assert_eq!(rig.sent(cx), [moved("main", round(level + 0.1))]);
}

fn round(level: f64) -> f64 {
    crate::fader::round_fader_db(level)
}

/// The bottom of the travel is silence.
#[gpui_kit::test]
fn the_bottom_is_silence(cx: &mut TestAppContext) {
    let rig = rig(&["main"], true, cx);
    assert_eq!(rig.pull(0, -2000.0, cx), SILENCE_DB);
    rig.drag_to(point(px(0.0), px(-2000.0)), Some(MouseButton::Left), cx);
    let limits = jq_show::LevelLimits::default().of_busses();
    assert_eq!(rig.sent(cx), [moved("main", limits.max_db)]);
}

/// A drag that ends unseen leaves nothing behind in edit mode, not even an undo step; in show mode the bus stays.
#[gpui_kit::test]
fn an_aborted_drag_leaves_no_level_behind(cx: &mut TestAppContext) {
    let rig = rig(&["main"], false, cx);
    // Moved by a cue before: it goes back there, not to the saved level.
    rig.state(&[("main", -7.0, false, true)], cx);
    type End = fn(&Rig, &mut TestAppContext);
    let ends: [(&str, End); 4] = [
        ("the button came up unseen", |rig, cx| rig.drag_to(point(px(1.0), px(1.0)), None, cx)),
        ("the window lost the keyboard", |rig, cx| {
            gpui_kit::VisualTestContext::from_window(rig.window.into(), cx).deactivate_window();
            rig.act(cx, |_, _| {});
            cx.update_window(rig.window.into(), |_, window, _| window.activate_window()).unwrap();
        }),
        ("the panel is hidden", |rig, cx| {
            rig.store.update(cx, |store, cx| {
                store.layout.toggle(PanelId::Mixer);
                cx.notify();
            })
        }),
        ("show mode came", |rig, cx| rig.change(cx, |view| view.settings.show_mode = true)),
    ];
    for (what, end) in ends {
        rig.pull(0, 30.0, cx);
        end(&rig, cx);
        assert_eq!(rig.sent(cx), [moved("main", -7.0)], "{what}");
        rig.drag_to(point(px(5.0), px(5.0)), Some(MouseButton::Left), cx);
        rig.up(point(px(5.0), px(5.0)), cx);
        assert_eq!(rig.sent(cx), [], "{what}: it is over");
        rig.state(&[("main", -7.0, false, true)], cx);
    }
    // In show mode now.
    let level = rig.pull(0, 30.0, cx);
    rig.drag_to(point(px(1.0), px(1.0)), None, cx);
    assert_eq!(rig.sent(cx), []);
    assert_eq!(rig.shown("main", cx), level);
}

/// The view going (a panel window closed) aborts too.
#[gpui_kit::test]
fn a_mixer_that_goes_ends_its_drag(cx: &mut TestAppContext) {
    let rig = rig(&["main"], false, cx);
    rig.pull(0, 30.0, cx);
    cx.update_window(rig.window.into(), |_, window, _| window.remove_window()).unwrap();
    assert_eq!(rig.sent(cx), [moved("main", 0.0)]);
}

/// Another show takes a level tried in the old one with it: nothing of it is sent to the new one.
#[gpui_kit::test]
fn another_show_is_left_alone(cx: &mut TestAppContext) {
    let rig = rig(&["main"], false, cx);
    rig.pull(0, 30.0, cx);
    rig.store.update(cx, |store, cx| store.show_replaced(cx));
    rig.act(cx, |_, _| {});
    rig.up(point(px(1.0), px(1.0)), cx);
    assert_eq!(rig.sent(cx), []);
    assert_eq!(rig.shown("main", cx), 0.0);
}

/// An edit that is refused puts the bus back.
#[gpui_kit::test]
fn a_refused_level_goes_back(cx: &mut TestAppContext) {
    let rig = rig(&["main"], false, cx);
    rig.refuse.set(true);
    let level = rig.pull(0, 30.0, cx);
    rig.up(point(px(1.0), px(1.0)), cx);
    assert_eq!(rig.sent(cx), [saved("main", level), moved("main", 0.0)]);
    assert_eq!(rig.shown("main", cx), 0.0);
}

/// States do not pull a fader away while it is dragged, nor the late ones after; then it follows them again.
#[gpui_kit::test]
fn states_wait_for_the_drag(cx: &mut TestAppContext) {
    let rig = rig(&["main"], true, cx);
    let level = rig.pull(0, 30.0, cx);
    let cap = rig.cap(0, 0.0, cx);
    rig.state(&[("main", -40.0, false, true)], cx);
    assert_eq!(rig.shown("main", cx), level);
    assert_eq!(rig.cap(0, 0.0, cx), cap);
    rig.up(cap, cx);
    rig.state(&[("main", -39.0, false, true)], cx);
    assert_eq!(rig.shown("main", cx), level, "one that was on its way");
    rig.state(&[("main", level, false, true)], cx);
    rig.state(&[("main", -20.0, false, true)], cx);
    assert_eq!(rig.shown("main", cx), -20.0);
    assert!(rig.cap(0, 0.0, cx).y > cap.y);
    // One the state never says is not shown for ever.
    let level = rig.pull(0, 30.0, cx);
    rig.up(cap, cx);
    assert_eq!(rig.shown("main", cx), level);
    cx.executor().advance_clock(SETTLE * 2);
    assert_eq!(rig.shown("main", cx), -20.0);
}

/// The keys: quick steps in edit mode are one run (one undo step), of one bus.
#[gpui_kit::test]
fn the_keys_step_the_level(cx: &mut TestAppContext) {
    let rig = rig(&["main", "side"], false, cx);
    let press = |key: &str, cx: &mut TestAppContext| {
        rig.act(cx, |window, cx| window.press(key, cx));
        let sent = rig.sent(cx);
        let [Sent::Saved(bus, level, Some(run))] = &sent[..] else { panic!("{key}: {sent:?}") };
        (bus.clone(), *level, *run)
    };
    rig.focus_fader("main", cx);
    let (_, level, first) = press("down", cx);
    assert_eq!(level, -0.1);
    for (key, level) in [
        ("pagedown", -1.1),
        ("pageup", -0.1),
        ("up", 0.0),
        ("end", jq_show::LevelLimits::default().of_busses().max_db),
        ("home", SILENCE_DB),
    ] {
        assert_eq!(press(key, cx), ("main".into(), level, first), "{key}");
    }
    cx.executor().advance_clock(RUN_GAP * 2);
    let (_, _, second) = press("up", cx);
    assert_ne!(second, first, "after a pause");
    rig.focus_fader("side", cx);
    let (bus, level, third) = press("up", cx);
    assert_eq!((bus.as_str(), level), ("side", 0.1));
    assert_ne!(third, second, "another bus");
}

#[gpui_kit::test]
fn a_double_click_goes_to_0_db_or_back(cx: &mut TestAppContext) {
    for show_mode in [false, true] {
        let rig = rig(&["main"], show_mode, cx);
        // Between the fader's steps, as it can be typed.
        rig.change(cx, |view| view.show.busses[0].level_db = -3.25);
        rig.state(&[("main", -20.0, true, true)], cx);
        rig.act(cx, |window, cx| window.within(("bus-strip", 0usize)).double_click("fader-cap", cx));
        let sent = rig.sent(cx);
        if show_mode {
            // Only the level: a muted bus must not be heard for it.
            assert_eq!(sent, [moved("main", -3.25)]);
            assert_eq!(rig.shown("main", cx), -3.25);
        } else {
            assert!(matches!(&sent[..], [Sent::Saved(bus, 0.0, _)] if bus == "main"), "{sent:?}");
        }
    }
}

/// The wheel is the panel's, not the fader's.
#[gpui_kit::test]
fn the_wheel_scrolls_the_strips(cx: &mut TestAppContext) {
    let ids: Vec<String> = (0..20).map(|i| format!("b{i}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let rig = rig(&ids, false, cx);
    rig.act(cx, |window, cx| {
        let delta = gpui_kit::ScrollDelta::Pixels(point(px(0.0), px(-150.0)));
        window.within(("bus-strip", 0usize)).scroll("fader-cap", delta, cx);
    });
    assert_eq!(rig.sent(cx), []);
    let scrolled = rig.window.read_with(cx, |mixer, _| mixer.scroll.offset().x).unwrap();
    assert_eq!(scrolled, px(-150.0));
}

#[gpui_kit::test]
fn mute_says_what_it_does(cx: &mut TestAppContext) {
    let rig = rig(&["main", "side"], true, cx);
    let mute = |cx: &mut TestAppContext| {
        rig.act(cx, |window, cx| {
            let mut strip = window.within(("bus-strip", 1usize));
            let toggled = strip.find("mute").checked();
            strip.click("mute", cx);
            toggled
        })
    };
    assert_eq!(mute(cx), Some(false));
    assert_eq!(rig.sent(cx), [Sent::Mute("side".into(), Some(true))]);
    rig.state(&[("main", 0.0, false, false), ("side", 0.0, true, false)], cx);
    assert_eq!(mute(cx), Some(true));
    assert_eq!(rig.sent(cx), [Sent::Mute("side".into(), Some(false))]);
}

/// In edit mode a drag is on its way into the show: nothing offers to take it back. In show mode the button for all does.
#[gpui_kit::test]
fn a_drag_in_edit_mode_is_nothing_to_take_back(cx: &mut TestAppContext) {
    for show_mode in [false, true] {
        let rig = rig(&["main"], show_mode, cx);
        let offered = |cx: &mut TestAppContext| {
            rig.act(cx, |window, _| window.find("mixer-reset").disabled() != Some(true))
        };
        assert!(!offered(cx));
        let level = rig.pull(0, 40.0, cx);
        rig.state(&[("main", level, false, true)], cx);
        assert_eq!(offered(cx), show_mode, "dragged");
        let cap = rig.cap(0, 0.0, cx);
        rig.up(cap, cx);
        assert_eq!(offered(cx), show_mode, "let go");
        rig.state(&[("main", level, true, false)], cx);
        assert!(offered(cx), "muted");
    }
}

/// Only Tab brings the keyboard to a fader: after a drag the keys are still the window's.
#[gpui_kit::test]
fn a_drag_takes_no_focus(cx: &mut TestAppContext) {
    let rig = rig(&["main"], true, cx);
    rig.pull(0, 40.0, cx);
    let cap = rig.cap(0, 0.0, cx);
    rig.up(cap, cx);
    let fader = rig.window.read_with(cx, |mixer, _| mixer.strips["main"].fader.clone()).unwrap();
    assert!(!rig.act(cx, |window, cx| fader.read(cx).focus.is_focused(window)));
    rig.sent(cx);
    rig.act(cx, |window, cx| window.press("up", cx));
    assert_eq!(rig.sent(cx), []);
}

/// "FX" and the mute are side by side in the middle under the fader and the level, and muting does not move it.
#[gpui_kit::test]
fn the_mute_stays_where_it_is(cx: &mut TestAppContext) {
    let rig = rig(&["main"], true, cx);
    let place = |cx: &mut TestAppContext| {
        rig.act(cx, |window, _| {
            let strip = window.find(("bus-strip", 0usize)).bounds();
            let scope = window.within(("bus-strip", 0usize));
            (strip, scope.find("mute").bounds(), scope.find("effects").bounds())
        })
    };
    let (strip, mute, effects) = place(cx);
    // (The line on the strip's right is part of it.)
    let middle = (effects.left() + mute.right()) / 2.0;
    assert!((middle - strip.center().x).abs() <= px(1.0), "{effects:?}, {mute:?} in {strip:?}");
    assert!(effects.right() < mute.left() && effects.size == mute.size);
    assert_eq!(mute.size.height, space(7.0));
    for (muted, differs) in [(true, false), (true, true), (false, true)] {
        rig.state(&[("main", -5.0, muted, differs)], cx);
        assert_eq!(place(cx).1, mute, "muted {muted}, moved {differs}");
    }
}

/// The way back for all is there once a bus was moved or muted.
#[gpui_kit::test]
fn all_busses_go_back_to_their_saved_levels(cx: &mut TestAppContext) {
    let rig = rig(&["main", "side"], true, cx);
    let disabled = |cx: &mut TestAppContext| rig.act(cx, |window, _| window.find("mixer-reset").disabled());
    for (muted, differs) in [(false, true), (true, false)] {
        rig.state(&[("main", 0.0, false, false), ("side", -3.0, false, false)], cx);
        assert_eq!(disabled(cx), Some(true));
        rig.state(&[("main", 0.0, false, false), ("side", -10.0, muted, differs)], cx);
        rig.act(cx, |window, cx| window.click("mixer-reset", cx));
        assert_eq!(rig.sent(cx), [Sent::Reset(None)], "muted {muted}, moved {differs}");
    }
}

#[gpui_kit::test]
fn a_level_is_typed(cx: &mut TestAppContext) {
    let rig = rig(&["main"], false, cx);
    let number = rig.window.read_with(cx, |mixer, _| mixer.strips["main"].number.clone()).unwrap();
    let typed = |text: &str, cx: &mut TestAppContext| {
        rig.act(cx, |window, cx| number.update(cx, |field, cx| field.focus(window, cx)));
        rig.act(cx, |window, cx| {
            window.input(text, cx);
            window.press("enter", cx);
        });
        rig.sent(cx)
    };
    assert_eq!(typed("-12.5", cx), [saved("main", -12.5)]);
    assert_eq!(typed("-90", cx), [saved("main", SILENCE_DB)], "below the fader's way");
    let shown = number.read_with(cx, |field, cx| field.shown_text(cx));
    assert_eq!((shown.0.as_ref(), shown.1.as_ref()), ("", "\u{2212}∞"));
}

/// With 64 busses only the strips in view are drawn, and the one with the focus wherever it is.
#[gpui_kit::test]
fn sixty_four_busses_draw_what_is_in_view(cx: &mut TestAppContext) {
    let ids: Vec<String> = (0..64).map(|i| format!("b{i}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let rig = rig(&ids, true, cx);
    let count = rig.strips(cx).len();
    assert!((9..=13).contains(&count), "{count}");
    rig.focus_fader("b1", cx);
    rig.window
        .update(cx, |mixer, _, cx| {
            mixer.scroll.set_offset(point(px(-4000.0), px(0.0)));
            cx.notify();
        })
        .unwrap();
    let strips = rig.strips(cx);
    assert!(strips.len() < 18, "{strips:?}");
    assert_eq!(strips[0], t!("mixer.name", bus = "B1"));
    assert!(strips.contains(&t!("mixer.name", bus = "B42")));
    assert_eq!(in_view(6000.0, 900.0, 100.0, 64), 58..64);
    assert_eq!(in_view(0.0, 900.0, 100.0, 0), 0..0);
}

/// In a low panel the parts of a strip are beside the fader, which keeps the height; all of them stay inside.
#[gpui_kit::test]
fn a_low_panel_puts_the_parts_beside_the_fader(cx: &mut TestAppContext) {
    let rig = rig(&["main", "side"], true, cx);
    rig.state(&[("main", -5.0, false, true), ("side", 0.0, false, false)], cx);
    for (height, beside) in [(700.0, false), (190.0, true)] {
        cx.simulate_window_resize(rig.window.into(), size(px(900.0), px(height)));
        rig.act(cx, |_, _| {});
        rig.act(cx, |window, _| {
            let strip = window.within(("bus-strip", 0usize));
            let (fader, meter) = (strip.find("fader").bounds(), strip.find("meter").bounds());
            let mute = strip.find("mute").bounds();
            let strip = window.find(("bus-strip", 0usize)).bounds();
            assert_eq!(mute.right() < fader.left(), beside, "{height}");
            assert!(fader.size.height > px(80.0), "{height}: {fader:?}");
            for part in [fader, meter, mute] {
                assert!(part.top() >= strip.top() && part.bottom() <= strip.bottom(), "{height}: {part:?}");
                assert!(part.left() >= strip.left() && part.right() <= strip.right(), "{height}: {part:?}");
            }
            assert!(meter.left() >= fader.right());
        });
    }
}

/// A report has only the meter of its bus drawn again; neither the store nor the mixer hears of it.
#[gpui_kit::test]
fn the_meters_wake_nothing_else(cx: &mut TestAppContext) {
    let rig = rig(&["main", "side"], true, cx);
    let (mixer, meters) = (rig.window.root(cx).unwrap(), cx.update(shared_meters));
    let views = rig
        .window
        .read_with(cx, |mixer, _| ["main", "side"].map(|id| mixer.strips[id].meter.clone().unwrap()));
    let [main, side] = views.unwrap();
    let told = Rc::new(RefCell::new(Vec::new()));
    let _subscriptions = cx.update(|cx| {
        fn note<T: 'static>(
            entity: &Entity<T>,
            name: &'static str,
            told: &Rc<RefCell<Vec<&'static str>>>,
            cx: &mut App,
        ) -> Subscription {
            let told = told.clone();
            cx.observe(entity, move |_, _| told.borrow_mut().push(name))
        }
        [
            note(&rig.store, "store", &told, cx),
            note(&mixer, "mixer", &told, cx),
            note(&main, "main", &told, cx),
            note(&side, "side", &told, cx),
        ]
    });
    let report = |left: f32, cx: &mut TestAppContext| {
        let meter = LevelMeter { of: MeterOf::Bus("side".into()), left, right: 0.0, down: false };
        meters.update(cx, |meters, cx| meters.receive(vec![meter], cx));
        cx.run_until_parked();
        told.take()
    };
    assert_eq!(report(0.5, cx), ["side"]);
    assert_eq!(report(0.0, cx), [""; 0], "it falls by itself");
    // The line goes, the bar is down, and then nothing is drawn any more.
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert_eq!(told.take(), ["side", "side"]);
    cx.executor().advance_clock(Duration::from_secs(100));
    cx.run_until_parked();
    assert_eq!(told.take(), [""; 0]);
}

/// The clip mark is a button while it is lit, in every window that shows the bus.
#[gpui_kit::test]
fn the_clip_mark_is_taken_off_by_a_click(cx: &mut TestAppContext) {
    let rig = rig(&["main"], true, cx);
    let meters = cx.update(shared_meters);
    let lit = |cx: &mut TestAppContext| rig.act(cx, |window, _| window.try_find("clip").is_some());
    assert!(!lit(cx));
    meters.update(cx, |meters, cx| {
        meters.receive(
            vec![LevelMeter { of: MeterOf::Bus("main".into()), left: 1.2, right: 0.1, down: false }],
            cx,
        );
    });
    assert!(lit(cx));
    rig.act(cx, |window, cx| window.click("clip", cx));
    assert!(!lit(cx));
}

#[gpui_kit::test]
fn the_title_row_leads_to_the_busses_and_their_channels(cx: &mut TestAppContext) {
    let rig = rig(&["main"], false, cx);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|cx| {
        let opened = opened.clone();
        cx.subscribe(&rig.store, move |_, event: &StoreEvent, _| opened.borrow_mut().push(*event))
    });
    rig.act(cx, |window, cx| window.click("mixer-busses", cx));
    rig.act(cx, |window, cx| window.click("mixer-routing", cx));
    let kinds = [DialogKind::Busses, DialogKind::Settings(Some(SettingsTab::Routing))];
    assert_eq!(opened.take(), kinds.map(StoreEvent::OpenDialog));
}

/// "FX" opens the bus in the inspector, tells how many effects are on, and closes it again.
#[gpui_kit::test]
fn a_strip_opens_the_effects_of_its_bus(cx: &mut TestAppContext) {
    use jq_show::{Effect, EffectKind, EffectType};
    let rig = rig(&["main", "b"], false, cx);
    rig.change(cx, |view| {
        let effect = |kind| Effect::new(EffectKind::new(kind, true));
        view.show.busses[1].effects = vec![effect(EffectType::Reverb), effect(EffectType::Limiter)];
        view.show.busses[1].effects[0].off = true;
    });
    let press = |cx: &mut TestAppContext| {
        rig.act(cx, |window, cx| window.within(("bus-strip", 1usize)).click("effects", cx));
        let checked = rig.act(cx, |window, _| window.within(("bus-strip", 1usize)).find("effects").checked());
        (rig.store.read_with(cx, |store, _| store.bus.clone()), checked)
    };
    assert_eq!(press(cx), (Some("b".into()), Some(true)));
    assert_eq!(press(cx), (None, Some(false)));
}
