use std::sync::mpsc::Receiver;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, WindowHandle};
use jq_backend::backend::Request;
use jq_backend::channel::Backend;
use jq_core::{OutputLevel, OutputLevels, OutputMatrix};

use super::super::SettingsTab;
use super::super::outputs::OutputFaders;
use super::*;
use crate::dialogs::DialogKind;
use crate::model::{ShowModel, View};
use crate::store::{Store, StoreEvent};
use crate::widgets::{DialogView, FaderEvent, LevelStrip};

/// The settings at the matrix of `busses` on a device set to `channels`, routed as `settings` says.
fn matrix_with(
    cx: &mut TestAppContext,
    busses: Vec<Bus>,
    channels: Option<u16>,
    settings: impl FnOnce(&mut LocalSettings),
) -> (WindowHandle<SettingsDialog>, Receiver<Request>) {
    crate::theme::init_test(cx);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut view = View::default();
    view.show.busses = busses;
    view.settings.channels = channels;
    settings(&mut view.settings);
    let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
    let window = cx.add_window(|window, cx| {
        SettingsDialog::new(store, WeakEntity::new_invalid(), Some(SettingsTab::Routing), window, cx)
    });
    // Fields are left only in an active window.
    cx.update_window(window.into(), |_, window, _| window.activate_window()).unwrap();
    draw(window, cx);
    (window, rx)
}

fn two_busses() -> Vec<Bus> {
    vec![Bus::new(Bus::MAIN, "Main"), Bus::new("foyer", "Foyer")]
}

type Dialog = WindowHandle<SettingsDialog>;

fn draw(window: Dialog, cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
}

fn id(id: &str) -> ElementId {
    ElementId::Name(id.to_owned().into())
}

fn there(window: Dialog, cx: &mut TestAppContext, name: &str) -> bool {
    cx.update_window(window.into(), |_, window, _| window.try_find(id(name)).is_some()).unwrap()
}

fn label(window: Dialog, cx: &mut TestAppContext, name: &str) -> String {
    cx.update_window(window.into(), |_, window, _| {
        window.find(id(name)).label().unwrap_or_default().to_owned()
    })
    .unwrap()
}

fn click(window: Dialog, cx: &mut TestAppContext, name: &str) {
    cx.update_window(window.into(), |_, window, cx| window.click(id(name), cx)).unwrap();
    draw(window, cx);
}

/// Clicks "Apply" and gives what it sent. The answers' senders go before the app runs on, which would wait for them.
fn apply(window: Dialog, cx: &mut TestAppContext, rx: &Receiver<Request>) -> Vec<LocalSettings> {
    cx.update_window(window.into(), |_, window, cx| window.click("dialog-apply", cx)).unwrap();
    let sent = sent(rx);
    draw(window, cx);
    sent
}

/// Presses keys one after the other, as from the keyboard.
fn press(window: Dialog, cx: &mut TestAppContext, keys: &str) {
    for key in keys.split(' ') {
        cx.update_window(window.into(), |_, window, cx| window.press(key, cx)).unwrap();
        draw(window, cx);
    }
}

fn focus_matrix(window: Dialog, cx: &mut TestAppContext) {
    window.update(cx, |dialog, window, cx| window.focus(&dialog.fields.routing.matrix.focus, cx)).unwrap();
    draw(window, cx);
}

fn levels(window: Dialog, cx: &mut TestAppContext, bus: &str) -> Vec<(BusSide, usize, f64)> {
    window
        .update(cx, |dialog, _, _| {
            dialog.draft.routes(bus).iter().map(|route| (route.side, route.channel, route.level_db)).collect()
        })
        .unwrap()
}

fn cursor(window: Dialog, cx: &mut TestAppContext) -> (usize, usize) {
    window.update(cx, |dialog, _, _| dialog.fields.routing.matrix.cursor).unwrap()
}

fn editing(window: Dialog, cx: &mut TestAppContext) -> bool {
    window.update(cx, |dialog, _, _| dialog.fields.routing.matrix.editing()).unwrap()
}

fn sent(rx: &Receiver<Request>) -> Vec<LocalSettings> {
    rx.try_iter()
        .filter_map(|request| match request {
            Request::SetSettings(settings, _) => Some(*settings),
            _ => None,
        })
        .collect()
}

const LEFT: BusSide = BusSide::Left;
const RIGHT: BusSide = BusSide::Right;

/// A click switches a crosspoint between off and 0 dB in the draft; back as it was, nothing is changed. "Apply" sends
/// it.
#[gpui_kit::test]
fn a_click_switches_a_crosspoint(cx: &mut TestAppContext) {
    let (window, rx) = matrix_with(cx, two_busses(), Some(4), |_| {});
    let name = |level: String| {
        t!("routing.point_name", bus = "Main", side = t!("routing.side_left"), channel = 3, level = level)
    };
    assert_eq!(label(window, cx, "matrix-0-3"), name(t!("common.off")));
    click(window, cx, "matrix-0-3");
    assert_eq!(levels(window, cx, "main"), [(LEFT, 1, 0.0), (LEFT, 3, 0.0), (RIGHT, 2, 0.0)]);
    assert_eq!(label(window, cx, "matrix-0-3"), name(db(Some(0.0))));
    assert_eq!(cursor(window, cx), (0, 2));
    let dirty =
        |cx: &mut TestAppContext| window.update(cx, |dialog, _, cx| dialog.draft_state(cx).dirty).unwrap();
    assert!(dirty(cx));
    click(window, cx, "matrix-0-3");
    assert!(!dirty(cx));
    click(window, cx, "matrix-0-1");
    assert!(sent(&rx).is_empty(), "only with Apply");
    let sent = apply(window, cx, &rx);
    let [settings] = &sent[..] else {
        panic!("one change: {sent:?}");
    };
    assert_eq!(settings.routes("main").to_vec(), [Route { side: RIGHT, channel: 2, level_db: 0.0 }]);
}

/// The link beside the title leads to the dialog of the busses.
#[gpui_kit::test]
fn a_link_leads_to_the_list(cx: &mut TestAppContext) {
    let (window, _rx) = matrix_with(cx, two_busses(), Some(4), |_| {});
    let store = window.update(cx, |dialog, _, _| dialog.store.clone()).unwrap();
    let opened = std::rc::Rc::new(std::cell::Cell::new(None));
    let _subscription = cx.update(|cx| {
        let opened = opened.clone();
        cx.subscribe(&store, move |_, event: &StoreEvent, _| {
            if let StoreEvent::OpenDialog(kind) = event {
                opened.set(Some(*kind));
            }
        })
    });
    click(window, cx, "open-busses");
    assert_eq!(opened.get(), Some(DialogKind::Busses));
}

/// Arrows, Home and End move between the crosspoints, no further than the edge; Space switches, Delete switches off.
#[gpui_kit::test]
fn the_keyboard_moves_and_switches(cx: &mut TestAppContext) {
    let (window, _rx) = matrix_with(cx, two_busses(), Some(4), |_| {});
    focus_matrix(window, cx);
    press(window, cx, "left up");
    assert_eq!(cursor(window, cx), (0, 0));
    press(window, cx, "down down right");
    assert_eq!(cursor(window, cx), (2, 1), "the left side of the second bus");
    press(window, cx, "end right down down down");
    assert_eq!(cursor(window, cx), (3, 3));
    press(window, cx, "space");
    assert!(levels(window, cx, "foyer").contains(&(RIGHT, 4, 0.0)));
    press(window, cx, "delete");
    assert!(!levels(window, cx, "foyer").contains(&(RIGHT, 4, 0.0)));
    press(window, cx, "home");
    assert_eq!(cursor(window, cx), (3, 0));
}

/// Typing a number, Enter or the right button open the field for a level. Enter and leaving it take what was typed, no
/// louder than can be, empty is off; Esc closes only the field.
#[gpui_kit::test]
fn a_level_is_typed(cx: &mut TestAppContext) {
    let (window, _rx) = matrix_with(cx, two_busses(), Some(4), |_| {});
    let left = |cx: &mut TestAppContext| {
        window.update(cx, |dialog, _, _| level(&dialog.draft, "main", LEFT, 1)).unwrap()
    };
    let write = |cx: &mut TestAppContext, typed: &str| {
        cx.update_window(window.into(), |_, window, cx| window.input(typed, cx)).unwrap();
        draw(window, cx);
    };
    focus_matrix(window, cx);
    press(window, cx, "-");
    assert!(editing(window, cx));
    write(cx, "6.5");
    press(window, cx, "enter");
    assert_eq!((left(cx), editing(window, cx)), (Some(-6.5), false));
    // The keys are the matrix's again.
    press(window, cx, "right left enter");
    assert!(editing(window, cx));
    // The level it has is selected: typing replaces it.
    write(cx, "99");
    press(window, cx, "enter");
    assert_eq!(left(cx), Some(Route::MAX_DB));
    // Esc closes the field, nothing else, and takes nothing.
    press(window, cx, "3");
    window
        .update(cx, |dialog, window, cx| {
            dialog.escape(window, cx);
            assert!(!dialog.fields.routing.matrix.editing());
            assert!(dialog.fields.routing.matrix.focus.is_focused(window));
        })
        .unwrap();
    draw(window, cx);
    assert_eq!(left(cx), Some(Route::MAX_DB));
    // Another one's field takes what this one holds.
    press(window, cx, "2");
    cx.update_window(window.into(), |_, window, cx| window.right_click(id("matrix-1-1"), cx)).unwrap();
    draw(window, cx);
    assert_eq!(left(cx), Some(2.0));
    assert_eq!((cursor(window, cx), editing(window, cx)), ((1, 0), true));
    write(cx, "-3");
    click(window, cx, "matrix-0-4");
    assert!(!editing(window, cx));
    assert!(levels(window, cx, "main").contains(&(RIGHT, 1, -3.0)), "taken when left");
    // Emptied, it is off.
    window
        .update(cx, |dialog, window, cx| {
            let at = Crosspoint { bus: "main".into(), side: LEFT, channel: 1 };
            dialog.open_level(at, Some(""), window, cx);
        })
        .unwrap();
    press(window, cx, "enter");
    assert_eq!(left(cx), None);
}

/// Only Tab gives the matrix the keys, and with them the ring: neither a click nor a level typed into a field that the
/// mouse opened.
#[gpui_kit::test]
fn the_mouse_gives_the_matrix_no_focus(cx: &mut TestAppContext) {
    let (window, _rx) = matrix_with(cx, two_busses(), Some(4), |_| {});
    let focused = |cx: &mut TestAppContext| {
        window.update(cx, |dialog, window, _| dialog.fields.routing.matrix.focus.is_focused(window)).unwrap()
    };
    let open = |cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| window.right_click(id("matrix-0-1"), cx)).unwrap();
        draw(window, cx);
        assert!(editing(window, cx));
    };
    click(window, cx, "matrix-0-3");
    assert!(!focused(cx), "clicked");
    open(cx);
    cx.update_window(window.into(), |_, window, cx| window.input("-4", cx)).unwrap();
    press(window, cx, "enter");
    assert!(!editing(window, cx) && !focused(cx), "typed");
    assert!(levels(window, cx, "main").contains(&(LEFT, 1, -4.0)));
    open(cx);
    window.update(cx, |dialog, window, cx| dialog.escape(window, cx)).unwrap();
    draw(window, cx);
    assert!(!editing(window, cx) && !focused(cx), "closed");
    // With the keys it is as it was before.
    focus_matrix(window, cx);
    press(window, cx, "enter");
    assert!(editing(window, cx) && !focused(cx));
    press(window, cx, "enter");
    assert!(!editing(window, cx) && focused(cx));
}

/// "Apply" takes the level still in the field.
#[gpui_kit::test]
fn apply_takes_the_open_field(cx: &mut TestAppContext) {
    let (window, rx) = matrix_with(cx, two_busses(), Some(4), |_| {});
    focus_matrix(window, cx);
    press(window, cx, "-");
    cx.update_window(window.into(), |_, window, cx| window.input("9", cx)).unwrap();
    draw(window, cx);
    window
        .update(cx, |dialog, window, cx| {
            crate::dialogs::edit::after_typing(window, cx, |dialog: &mut SettingsDialog, _, _| {
                assert_eq!(level(&dialog.draft, "main", LEFT, 1), Some(-9.0));
            });
            dialog.saving = false;
        })
        .unwrap();
    draw(window, cx);
    let sent = apply(window, cx, &rx);
    assert_eq!(sent.len(), 1);
    assert_eq!(level(&sent[0], "main", LEFT, 1), Some(-9.0));
}

/// The menu of a bus lays it onto a pair, both sides onto one channel, or onto none.
#[gpui_kit::test]
fn the_menu_of_a_bus_routes_it(cx: &mut TestAppContext) {
    let (window, _rx) = matrix_with(cx, two_busses(), Some(4), |_| {});
    // Clicks an entry, or one of a submenu.
    let choose = |cx: &mut TestAppContext, entry: usize, sub: Option<(usize, String)>| {
        click(window, cx, "matrix-bus-1");
        cx.update_window(window.into(), |_, window, cx| {
            let Some((at, label)) = sub else {
                assert_eq!(window.find(("menu-item", entry)).label(), Some(t!("routing.clear").as_str()));
                return window.click(("menu-item", entry), cx);
            };
            window.click(("menu-sub-trigger", entry), cx);
            window.render_frame(cx);
            let mut items = window.within(("menu-sub", entry));
            assert_eq!(items.find(("menu-sub-item", at)).label(), Some(label.as_str()));
            items.click(("menu-sub-item", at), cx);
        })
        .unwrap();
        cx.run_until_parked();
        // Until the menu has faded out.
        cx.executor().advance_clock(crate::widgets::MOTION * 2);
        draw(window, cx);
    };
    let (off, mono, stereo) = (0, 1, 2);
    choose(cx, stereo, Some((1, t!("routing.pair", first = 3, second = 4))));
    assert_eq!(levels(window, cx, "foyer"), [(LEFT, 3, 0.0), (RIGHT, 4, 0.0)]);
    choose(cx, off, None);
    assert!(levels(window, cx, "foyer").is_empty());
    choose(cx, mono, Some((1, t!("routing.channel", channel = 2))));
    assert_eq!(levels(window, cx, "foyer"), [(LEFT, 2, -6.0), (RIGHT, 2, -6.0)]);
    // The entries line up, whether they open a submenu or not.
    click(window, cx, "matrix-bus-1");
    cx.update_window(window.into(), |_, window, _| {
        let item = window.find(("menu-item", off)).bounds();
        for entry in [mono, stereo] {
            let trigger = window.find(("menu-sub-trigger", entry)).bounds();
            assert_eq!((trigger.left(), trigger.size), (item.left(), item.size));
        }
    })
    .unwrap();
}

/// Channels the device lacks are shown while routing uses them, marked, and hold back "Apply" once the routing is
/// changed; those of the preview are marked too.
#[gpui_kit::test]
fn missing_and_preview_channels_are_marked(cx: &mut TestAppContext) {
    let (window, rx) = matrix_with(cx, two_busses(), Some(4), |settings| {
        settings.output_routing.insert("foyer".into(), Route::pair(7).to_vec());
        settings.preview_channel = Some(3);
    });
    let missing = t!("routing.is_missing");
    assert!(label(window, cx, "matrix-channel-7").contains(&missing));
    assert!(label(window, cx, "matrix-2-7").contains(&missing));
    assert!(!there(window, cx, "matrix-channel-5"), "only those in use");
    assert!(there(window, cx, "matrix-missing"));
    assert!(label(window, cx, "matrix-channel-3").contains(&t!("routing.is_preview")));
    assert!(!label(window, cx, "matrix-channel-2").contains(&t!("routing.is_preview")));
    click(window, cx, "matrix-0-4");
    assert!(apply(window, cx, &rx).is_empty(), "new routing must fit");
    click(window, cx, "matrix-2-7");
    click(window, cx, "matrix-3-8");
    assert!(!there(window, cx, "matrix-channel-7") && !there(window, cx, "matrix-missing"));
    assert_eq!(apply(window, cx, &rx).len(), 1);
}

/// Where the number of channels is unknown, there are as many columns as the routing needs.
#[gpui_kit::test]
fn unknown_channels(cx: &mut TestAppContext) {
    let (window, _rx) = matrix_with(cx, two_busses(), None, |settings| {
        settings.output_routing.insert("foyer".into(), Route::pair(5).to_vec());
    });
    assert!(there(window, cx, "matrix-channel-4") && there(window, cx, "matrix-channel-6"));
    assert!(!there(window, cx, "matrix-channel-7") && !there(window, cx, "matrix-missing"));
}

/// The matrices that were let be heard; nothing may be set.
fn heard_matrices(rx: &Receiver<Request>) -> Vec<Option<OutputMatrix>> {
    let heard = rx.try_iter().filter_map(|request| match request {
        Request::HearMatrix(matrix) => Some(matrix.map(|matrix| *matrix)),
        Request::SetSettings(..) => panic!("set without “Apply”"),
        _ => None,
    });
    heard.collect()
}

/// [`heard_matrices`]: the levels over them.
fn heard(rx: &Receiver<Request>) -> Vec<Option<OutputLevels>> {
    heard_matrices(rx).into_iter().map(|matrix| matrix.map(|matrix| matrix.levels)).collect()
}

/// A crosspoint is heard as it is switched, "back as it was" too; one for a device that is only chosen is not.
#[gpui_kit::test]
fn crosspoints_are_heard_at_once(cx: &mut TestAppContext) {
    let (window, rx) = matrix_with(cx, two_busses(), Some(4), |_| {});
    let routes = |matrix: &Option<OutputMatrix>| {
        let matrix = matrix.as_ref()?;
        Some(matrix.routing["main"].iter().map(|route| (route.side, route.channel)).collect::<Vec<_>>())
    };
    assert!(heard_matrices(&rx).is_empty());
    click(window, cx, "matrix-0-3");
    let tried = heard_matrices(&rx);
    assert_eq!(tried.iter().map(routes).collect::<Vec<_>>(), [Some(vec![(LEFT, 1), (LEFT, 3), (RIGHT, 2)])]);
    click(window, cx, "matrix-0-3");
    assert_eq!(heard_matrices(&rx), [None]);
    click(window, cx, "matrix-0-1");
    assert_eq!(heard_matrices(&rx).iter().map(routes).collect::<Vec<_>>(), [Some(vec![(RIGHT, 2)])]);
    let choose = |cx: &mut TestAppContext, device: Option<&str>| {
        window
            .update(cx, |dialog, _, cx| {
                dialog.draft.device = device.map(str::to_owned);
                cx.notify();
            })
            .unwrap();
        draw(window, cx);
    };
    choose(cx, Some("other"));
    assert_eq!(heard_matrices(&rx), [None]);
    click(window, cx, "matrix-0-4");
    assert!(heard_matrices(&rx).is_empty(), "its channels are others");
    choose(cx, None);
    let tried = heard_matrices(&rx);
    assert_eq!(tried.iter().map(routes).collect::<Vec<_>>(), [Some(vec![(LEFT, 4), (RIGHT, 2)])]);
    cx.update_window(window.into(), |_, window, _| window.remove_window()).unwrap();
    assert_eq!(heard_matrices(&rx), [None]);
}

fn output_strip<T>(
    window: Dialog,
    cx: &mut TestAppContext,
    of: OutputLevel,
    act: impl FnOnce(&LevelStrip, &mut Window, &mut gpui_kit::App) -> T,
) -> T {
    let outputs = window.read_with(cx, |dialog, _| dialog.fields.routing.outputs.clone()).unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        outputs.update(cx, |outputs: &mut OutputFaders, cx| act(&outputs.strips[&of], window, cx))
    })
    .unwrap()
}

/// The faders under the matrix are heard as they move, but only "Apply" sets their levels: a dialog that goes takes back
/// what was tried. The number says where the fader is.
#[gpui_kit::test]
fn the_outputs_have_faders(cx: &mut TestAppContext) {
    let (window, rx) = matrix_with(cx, two_busses(), Some(4), |settings| {
        settings.output_levels.set_channel(2, -6.0);
    });
    let (overall, second) = (OutputLevel::Overall, OutputLevel::Channel(2));
    let number = |cx: &mut TestAppContext, of| {
        output_strip(window, cx, of, |strip, _, cx| strip.number.read(cx).shown_text(cx).0.to_string())
    };
    let emit = |cx: &mut TestAppContext, of, event| {
        output_strip(window, cx, of, |strip, _, cx| strip.fader.update(cx, |_, cx| cx.emit(event)));
    };
    let dirty =
        |cx: &mut TestAppContext| window.update(cx, |dialog, _, cx| dialog.draft_state(cx).dirty).unwrap();
    let levels = |all: f64, second: f64| {
        let mut levels = OutputLevels { overall: all, ..OutputLevels::default() };
        levels.set_channel(2, second);
        Some(levels)
    };
    assert_eq!((number(cx, second), number(cx, overall)), ("-6".into(), "0".into()));
    emit(cx, second, FaderEvent::Dragged(-7.5));
    emit(cx, second, FaderEvent::Dragged(-8.0));
    emit(cx, second, FaderEvent::Dropped(-8.0));
    assert_eq!(heard(&rx), [levels(0.0, -7.5), levels(0.0, -8.0)]);
    draw(window, cx);
    assert_eq!(number(cx, second), "-8");
    assert!(dirty(cx));
    emit(cx, second, FaderEvent::Set(-6.0));
    assert!(!dirty(cx), "back where it was");
    assert_eq!(heard(&rx), [None]);

    output_strip(window, cx, overall, |strip, window, cx| {
        strip.number.update(cx, |field, cx| field.focus(window, cx));
    });
    draw(window, cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.input("-3", cx);
        window.press("enter", cx);
    })
    .unwrap();
    assert_eq!(heard(&rx), [levels(-3.0, -6.0)]);
    // The bottom is silence. A drag whose end is not seen stays where it is heard.
    emit(cx, overall, FaderEvent::Dragged(SILENCE_DB));
    emit(cx, overall, FaderEvent::Aborted);
    assert_eq!(heard(&rx), [levels(SILENCE_DB, -6.0)]);
    draw(window, cx);
    assert_eq!(number(cx, overall), "");

    window.update(cx, |dialog, window, cx| dialog.apply(window, cx)).unwrap();
    // (Taken out unanswered: its reply goes, so nothing waits for it.)
    let set = rx.try_iter().find_map(|request| match request {
        Request::SetSettings(settings, _) => Some(settings.output_levels),
        _ => None,
    });
    assert_eq!(set, levels(SILENCE_DB, -6.0));
    cx.update_window(window.into(), |_, window, _| window.remove_window()).unwrap();
    assert_eq!(heard(&rx), [None]);
}

/// A dialog that goes while a fader is dragged takes its level back; one that tried none says nothing.
#[gpui_kit::test]
fn a_dialog_that_goes_takes_back_what_was_tried(cx: &mut TestAppContext) {
    for tried in [true, false] {
        let (window, rx) = matrix_with(cx, two_busses(), Some(4), |_| {});
        if tried {
            output_strip(window, cx, OutputLevel::Channel(1), |strip, _, cx| {
                strip.fader.update(cx, |_, cx| cx.emit(FaderEvent::Dragged(-20.0)));
            });
            assert_eq!(heard(&rx).len(), 1);
        }
        cx.update_window(window.into(), |_, window, _| window.remove_window()).unwrap();
        assert_eq!(heard(&rx), if tried { vec![None] } else { vec![] });
    }
}

/// Each channel's fader lies under its column and has a meter, the overall one has none.
#[gpui_kit::test]
fn a_channels_fader_lies_under_its_column(cx: &mut TestAppContext) {
    let (window, _rx) = matrix_with(cx, two_busses(), Some(4), |_| {});
    cx.update_window(window.into(), |_, window, _| {
        for channel in 1..=4 {
            let head = window.find(id(&format!("matrix-channel-{channel}"))).bounds();
            let strip = window.within(id(&format!("matrix-output-{channel}")));
            let (fader, meter) = (strip.find("fader").bounds(), strip.find("meter").bounds());
            assert!(fader.left() >= head.left() && meter.right() <= head.right());
            assert!(fader.right() < meter.left() && fader.size.height == meter.size.height);
        }
    })
    .unwrap();
    assert!(output_strip(window, cx, OutputLevel::Overall, |strip, _, _| strip.meter.is_none()));
}

/// 64 busses on 64 channels: only what is in view is drawn, and the keyboard brings the rest there, with its bus and
/// its channel.
#[gpui_kit::test]
fn many_busses_and_channels(cx: &mut TestAppContext) {
    let busses = (0..64).map(|i| {
        if i == 0 { Bus::new(Bus::MAIN, "Main") } else { Bus::new(format!("b{i}"), format!("Bus {i}")) }
    });
    let (window, _rx) = matrix_with(cx, busses.collect(), Some(64), |_| {});
    let drawn = |cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, _| {
            let all = (0..128).flat_map(|line| (1..=64).map(move |channel| (line, channel)));
            all.filter(|(line, channel)| window.try_find(id(&format!("matrix-{line}-{channel}"))).is_some())
                .count()
        })
        .unwrap()
    };
    assert!(drawn(cx) < 600);
    focus_matrix(window, cx);
    press(window, cx, "end");
    for _ in 0..127 {
        cx.update_window(window.into(), |_, window, cx| window.press("down", cx)).unwrap();
    }
    draw(window, cx);
    draw(window, cx);
    assert_eq!(cursor(window, cx), (127, 63));
    assert!(there(window, cx, "matrix-127-64") && !there(window, cx, "matrix-0-1"));
    assert!(drawn(cx) < 600);
    cx.update_window(window.into(), |_, window, _| {
        let (cell, head) =
            (window.find(id("matrix-127-64")).bounds(), window.find(id("matrix-channel-64")).bounds());
        assert_eq!(cell.origin.x, head.origin.x, "the numbers go along");
        let output = window.find(id("matrix-output-64")).bounds();
        assert_eq!(cell.origin.x, output.origin.x, "the faders too");
        assert!(window.try_find(id("matrix-output-1")).is_none());
        let name = window.find(id("matrix-bus-63")).bounds();
        assert!(name.top() < cell.top() && name.bottom() <= cell.bottom(), "and the names");
        let table = window.find("matrix").bounds();
        assert!(cell.right() <= table.right() && cell.bottom() <= table.bottom(), "in view");
    })
    .unwrap();
}

#[test]
fn only_what_is_in_view_is_drawn() {
    assert_eq!(in_view(px(0.0), 350.0, LINE, 128), 0..18);
    assert_eq!(in_view(px(2800.0), 350.0, LINE, 128), 96..118);
    assert_eq!(in_view(px(-5.0), 350.0, LINE, 4), 0..4);
    // Scrolled beyond the end (busses were removed), until the next frame.
    assert_eq!(in_view(px(2800.0), 350.0, LINE, 4), 4..4);
}

#[test]
fn levels_are_short() {
    let dot = |level| short_level(level).replace(',', ".");
    assert_eq!([dot(-6.0), dot(1.5), dot(-12.34), dot(0.01)], ["\u{2212}6", "+1.5", "\u{2212}12.3", "0"]);
}

#[test]
fn keys_that_are_the_matrixs_after_a_click() {
    assert!(["up", "home"].iter().all(|key| keeps_key(key, false) && keeps_key(key, true)));
    assert!(["6", "-", "enter", "delete"].iter().all(|key| keeps_key(key, true) && !keeps_key(key, false)));
    assert!(["space", "escape", "a", "f5", "12"].iter().all(|key| !keeps_key(key, true)));
}

/// A matrix that is in view as a whole has nothing to scroll, however the display's scale rounds its lines and widths.
#[gpui_kit::test]
fn a_matrix_that_fits_does_not_scroll(cx: &mut TestAppContext) {
    for channels in [2, 8] {
        let (window, _rx) = matrix_with(cx, two_busses(), Some(channels), |_| {});
        // 100 % to 300 % in steps of 5 %.
        for scale in (20..=60).map(|step| step as f32 / 20.0) {
            cx.update_window(window.into(), |_, window, _| window.set_scale_factor(scale)).unwrap();
            draw(window, cx);
            let max =
                window.update(cx, |dialog, _, _| dialog.fields.routing.matrix.scroll.max_offset()).unwrap();
            assert_eq!(max, point(px(0.0), px(0.0)), "{channels} channels at {scale}");
        }
    }
}

/// The open field for a level stays within its crosspoint, empty, typed into and with a long number.
#[gpui_kit::test]
fn the_field_for_a_level_keeps_to_its_crosspoint(cx: &mut TestAppContext) {
    let (window, _rx) = matrix_with(cx, two_busses(), Some(4), |_| {});
    let place =
        cx.update_window(window.into(), |_, window, _| window.find(id("matrix-0-1")).bounds()).unwrap();
    focus_matrix(window, cx);
    press(window, cx, "enter");
    for keys in ["backspace", "- 1 2", ". 2 5"] {
        press(window, cx, keys);
        let field = window
            .update(cx, |dialog, _, _| ("input", dialog.fields.routing.matrix.level.entity_id()))
            .unwrap();
        let field = cx.update_window(window.into(), |_, window, _| window.find(field).bounds()).unwrap();
        assert!(
            field.top() >= place.top() && field.bottom() <= place.bottom(),
            "{keys}: {field:?} in {place:?}"
        );
        assert!(field.left() >= place.left() && field.right() <= place.right(), "{keys}: {field:?}");
    }
}
