use std::sync::mpsc::Receiver;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, WindowHandle};
use jq_backend::channel::Backend;
use jq_backend::session::EditOp;
use jq_core::command::{Done, Field, keys};
use jq_core::{BusState, EffectState, EffectValueState};
use jq_show::{
    Bus, BusSend, ControlKind, CueKind, Effect, EffectKind, EffectType, EffectValue, Input, LiveCue,
    PreviousKeyword, SoundCue, Targets, VolumeAction, WaitCue,
};

use super::*;
use crate::dialogs::DialogKind;
use crate::dialogs::settings::SettingsTab;
use crate::i18n::translate;
use crate::model::View;
use crate::store::StoreEvent;

fn cue(number: &str, title: &str, kind: CueKind) -> Cue {
    Cue { number: number.into(), title: title.into(), ..Cue::new(kind) }
}

/// The panel over a show in edit mode with the sound cue 1 "Rain" at −8 dB and the wait cue 2 "Break".
fn panel(cx: &mut TestAppContext) -> (WindowHandle<CommandLine>, Entity<Store>, Receiver<Request>) {
    crate::theme::init_test(cx);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut view = View::default();
    let sound = SoundCue { volume_db: -8.0, ..SoundCue::new("a.wav") };
    view.show.cues = vec![
        cue("1", "Rain", CueKind::Sound(sound)),
        cue("2", "Break", CueKind::Wait(WaitCue { duration: 1.0 })),
    ];
    let store = cx.new(|_| {
        let mut store = Store::new(Backend::new(tx), Some(ShowModel::new(view)));
        store.focus_commands = true;
        store
    });
    let window = cx.add_window({
        let store = store.clone();
        |window, cx| CommandLine::new(store, window, cx)
    });
    cx.update(crate::keys::bind_overlay_keys);
    (window, store, rx)
}

/// Types `text` and then presses `keys`; returns the line and the status after it.
/// Does not run the tasks: one that waits for an answer would block the test before [`answer`] gives it.
fn press(
    window: WindowHandle<CommandLine>,
    text: &str,
    keys: &[&str],
    cx: &mut TestAppContext,
) -> (String, (String, bool)) {
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        if !text.is_empty() {
            window.input(text, cx);
        }
        for key in keys {
            window.press(key, cx);
        }
        window.render_frame(cx);
    })
    .unwrap();
    window
        .update(cx, |line, _, cx| {
            let completion = line.completion(cx);
            (line.input.read(cx).value().to_string(), line.status(&completion, cx))
        })
        .unwrap()
}

/// Answers the command that was sent as the show thread does it for a show like `store`'s.
fn answer(store: &Entity<Store>, requests: &Receiver<Request>, cx: &mut TestAppContext) {
    let Ok(Request::Command(command, _, reply)) = requests.try_recv() else { panic!("a command") };
    let plan = store.read_with(cx, |store, _| with_scene(store, |_, _, scene| command.check(scene)).unwrap());
    reply.send(Ok(plan.map(|plan| Done { plan, ..Done::default() }))).unwrap();
    cx.run_until_parked();
}

/// A sound cue's parts are said one by one: a range of the file, how often it plays, silence.
#[gpui_kit::test]
fn parts_are_said_one_by_one(cx: &mut TestAppContext) {
    let (window, _, _) = panel(cx);
    let (_, (status, wrong)) =
        press(window, "cue 1 set parts 0 thru 16 + 24 thru 40 x2 + silence 1.5", &[], cx);
    assert!(!wrong, "{status}");
    for part in [
        translate("command.field.parts", &[]),
        "0\u{a0}s–16\u{a0}s".into(),
        "24\u{a0}s–40\u{a0}s \u{d7}2".into(),
        translate("command.part.silence", &[("time", &"1.5\u{a0}s")]),
    ] {
        assert!(status.contains(&part), "{part} in {status}");
    }
}

#[gpui_kit::test]
fn a_line_says_what_it_does_is_sent_and_logged(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx);
    let (_, (status, wrong)) = press(window, "cue 1 set volume 5", &[], cx);
    assert!(!wrong);
    for part in ["1", "Rain", "\u{2212}8.0\u{a0}dB", "+5.0\u{a0}dB"] {
        assert!(status.contains(part), "{status}");
    }
    let (line, _) = press(window, "", &["enter", "enter"], cx);
    assert_eq!(line, "cue 1 set volume 5", "until it is done");
    answer(&store, &requests, cx);
    assert!(requests.try_recv().is_err(), "once");
    assert_eq!(press(window, "", &[], cx).0, "");
    store.read_with(cx, |store, _| {
        let [entry] = &store.commands[..] else { panic!("one line") };
        assert_eq!(entry.line, "cue 1 set volume 5");
        let text = text::entry_text(entry, store.show.as_ref().unwrap());
        assert_eq!(text, status, "the same once it is done");
    });
    cx.update_window(window.into(), |_, window, _| {
        assert!(window.try_find(("command-done", 0usize)).is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_refused_line_stays_with_the_wrong_word_selected(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx);
    assert!(!press(window, "cue 1 set vol", &[], cx).1.1, "it can still be completed");
    let (line, (status, wrong)) = press(window, "xme 5", &["enter"], cx);
    assert_eq!(line, "cue 1 set volxme 5");
    assert!(wrong && status.contains("volume"), "{status}");
    assert!(requests.try_recv().is_err());
    let selected = window.update(cx, |line, _, cx| line.input.read(cx).selected_range()).unwrap();
    assert_eq!(selected, 10..16);
    let (line, _) = press(window, "pan", &[], cx);
    assert_eq!(line, "cue 1 set pan 5", "typed over");
    // What only the show thread refuses.
    window.update(cx, |line, window, cx| line.set("cue 1 stop".into(), window, cx)).unwrap();
    press(window, "", &["enter"], cx);
    answer(&store, &requests, cx);
    let (line, (_, wrong)) = press(window, "", &[], cx);
    assert!(wrong && line == "cue 1 stop");
}

#[gpui_kit::test]
fn suggestions_are_taken_with_tab_and_the_arrows(cx: &mut TestAppContext) {
    let (window, _store, requests) = panel(cx);
    assert_eq!(press(window, "cu", &["tab"], cx).0, "cue ");
    assert_eq!(press(window, "rain", &["tab"], cx).0, "cue 1 ", "a cue by its title");
    assert_eq!(press(window, "se", &["tab"], cx).0, "cue 1 set ");
    assert_eq!(press(window, "vol", &["tab"], cx).0, "cue 1 set volume ");
    // Enter takes only one that is marked.
    assert_eq!(press(window, "", &["down", "enter"], cx).0, "cue 1 set volume by ");
    assert!(requests.try_recv().is_err());
    press(window, "-3", &["enter"], cx);
    assert!(matches!(requests.try_recv(), Ok(Request::Command(..))));
}

/// Enter puts the likeliest correction of a wrong line into the field and does nothing else; the others can be marked.
#[gpui_kit::test]
fn a_wrong_line_is_corrected_but_not_done(cx: &mut TestAppContext) {
    let (window, _store, requests) = panel(cx);
    let (_, (status, _)) = press(window, "stop", &[], cx);
    assert!(status.contains("cue 12 stop"), "{status}");
    assert_eq!(press(window, "", &["enter"], cx).0, "stop-all");
    assert!(requests.try_recv().is_err(), "only offered");
    press(window, "", &["enter"], cx);
    assert!(matches!(requests.try_recv(), Ok(Request::Command(..))), "now it is meant");
    for (line, keys, after) in [
        ("stop", &["down", "down", "enter"][..], "selected stop"),
        ("cue 1 set title Heavy rain", &["tab"], "cue 1 set title \"Heavy rain\""),
        ("cue 1 volume -6", &["enter"], "cue 1 set volume -6"),
    ] {
        window.update(cx, |panel, window, cx| panel.set(line.into(), window, cx)).unwrap();
        assert_eq!(press(window, "", keys, cx).0, after, "{line}");
        assert!(requests.try_recv().is_err(), "{line}");
    }
}

/// What a property is now is there as soon as it is typed.
#[gpui_kit::test]
fn the_present_value_is_shown(cx: &mut TestAppContext) {
    let (window, store, _requests) = panel(cx);
    let (_, (status, wrong)) = press(window, "cue 1 set volume", &[], cx);
    assert!(!wrong && status.contains("Rain") && status.contains("\u{2212}8.0\u{a0}dB"), "{status}");
    store.update(cx, commands::select_every_cue);
    window.update(cx, |panel, window, cx| panel.set("set pre-wait ".into(), window, cx)).unwrap();
    let (_, (status, _)) = press(window, "", &[], cx);
    assert!(status.contains("cues 1, 2") && status.contains("0\u{a0}s"), "{status}");
}

/// Cues a property is not for are named with it.
#[gpui_kit::test]
fn what_is_left_out_is_named(cx: &mut TestAppContext) {
    let (window, _store, _requests) = panel(cx);
    let (_, (status, wrong)) = press(window, "cue 1 + 2 set pre-wait 2 and volume by -3", &[], cx);
    let out = translate("command.left_out_of", &[("name", &"Level"), ("cues", &"cue 2 “Break”")]);
    assert!(!wrong && status.ends_with(&out), "{status}");
    assert!(status.starts_with("cues 1, 2: "), "{status}");
}

#[gpui_kit::test]
fn earlier_lines_come_back(cx: &mut TestAppContext) {
    let (window, store, _requests) = panel(cx);
    store.update(cx, |store, _| {
        store.commands = ["go", "stop-all", "stop-all"]
            .map(|line| Entry { line: line.into(), done: Done::default(), before: Before::default() })
            .into();
    });
    assert_eq!(press(window, "", &["up"], cx).0, "stop-all");
    assert_eq!(press(window, "", &["up"], cx).0, "go", "the same line only once");
    assert_eq!(press(window, "", &["up"], cx).0, "go");
    assert_eq!(press(window, "", &["down"], cx).0, "stop-all");
    assert_eq!(press(window, "", &["down", "down"], cx).0, "");
}

/// What was changed is still named in the log when it is another, or gone.
#[gpui_kit::test]
fn the_log_names_what_was_there(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx);
    let (_, (status, _)) = press(window, "cue 1 set title \"Heavy rain\"", &["enter"], cx);
    assert!(status.contains("Rain") && status.contains("Heavy rain"), "{status}");
    answer(&store, &requests, cx);
    press(window, "cue 1 delete", &["enter"], cx);
    answer(&store, &requests, cx);
    store.update(cx, |store, _| {
        let mut view = View::default();
        view.show.cues = Vec::new();
        store.show = Some(ShowModel::new(view));
    });
    store.read_with(cx, |store, _| {
        let show = store.show.as_ref().unwrap();
        let texts: Vec<String> = store.commands.iter().map(|entry| text::entry_text(entry, show)).collect();
        assert!(texts[0].contains("Rain") && texts[0].contains("Heavy rain"), "{texts:?}");
        assert!(texts[1].contains("Rain"), "{texts:?}");
    });
}

/// A suggestion takes the place of the whole word the cursor is in, and the line stays readable.
#[gpui_kit::test]
fn a_word_inside_the_line_is_replaced(cx: &mut TestAppContext) {
    let (window, _store, _requests) = panel(cx);
    for (line, cursor, after) in [
        ("cue 1 set volume -6", 12, "cue 1 set volume -6"),
        ("cue 1 fa over 3", 8, "cue 1 fade over 3"),
        ("cue 1 set volu", 14, "cue 1 set volume "),
    ] {
        window
            .update(cx, |panel, window, cx| {
                panel.set(line.into(), window, cx);
                panel.input.update(cx, |input, cx| input.set_selected_range(cursor..cursor, cx));
            })
            .unwrap();
        assert_eq!(press(window, "", &["tab"], cx).0, after);
    }
    assert_eq!((rest_of_word("\"ac", "t 1\" start"), rest_of_word("\"Act\"", " x")), (4, 0));
    assert_eq!(rest_of_word("'ac", "t 1' start"), 4);
    assert_eq!((rest_of_word("", "volume"), rest_of_word("vo", "lume")), (0, 4));
}

/// Tab completes: with nothing to complete the field keeps the focus, unless it is empty.
#[gpui_kit::test]
fn tab_stays_in_a_line(cx: &mut TestAppContext) {
    let (window, _store, _requests) = panel(cx);
    let (line, _) = press(window, "cue 1 set volume 5", &["tab"], cx);
    assert_eq!(line, "cue 1 set volume 5");
    assert_eq!(press(window, "5", &[], cx).0, "cue 1 set volume 55", "still typing in it");
}

/// Another line can be sent while one is on its way, and what came of the first is not lost.
#[gpui_kit::test]
fn a_line_under_way_holds_nothing_up(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx);
    press(window, "cue 1 stop", &["enter", "enter"], cx);
    window.update(cx, |panel, window, cx| panel.set("stop-all".into(), window, cx)).unwrap();
    press(window, "", &["enter"], cx);
    let sent: Vec<Request> = requests.try_iter().collect();
    assert_eq!(sent.len(), 2, "each once");
    let mut sent = sent.into_iter();
    let Some(Request::Command(_, _, first)) = sent.next() else { panic!("a command") };
    first.send(Ok(Err(Problem::NoLevel))).unwrap();
    drop(sent);
    cx.run_until_parked();
    let (line, (_, wrong)) = press(window, "", &[], cx);
    assert!(line == "stop-all" && !wrong, "the refusal is not about this line");
    store.read_with(cx, |store, _| assert_eq!(store.notices.shown().len(), 1));
}

/// Deleting the selected cue selects the one in its place, as the key does; deleting another leaves the selection.
#[gpui_kit::test]
fn the_cue_after_a_deleted_one_is_selected(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx);
    let cues: Vec<Cue> = store.update(cx, |store, _| {
        let show = &mut store.show.as_mut().unwrap().view.show;
        show.cues.push(cue("3", "Wind", CueKind::Wait(WaitCue { duration: 1.0 })));
        show.cues.push(cue("4", "End", CueKind::Wait(WaitCue { duration: 1.0 })));
        show.cues.clone()
    });
    let mut deleting = |line: &str, selected: usize, gone: &[usize]| {
        store.update(cx, |store, cx| {
            let mut view = store.show.as_ref().unwrap().view.clone();
            view.show.cues.clone_from(&cues);
            store.show = Some(ShowModel::new(view));
            store.select(Some(cues[selected].id), cx);
        });
        while requests.try_recv().is_ok() {}
        press(window, line, &["enter"], cx);
        let Ok(Request::Command(command, _, reply)) = requests.try_recv() else { panic!("a command") };
        let plan =
            store.read_with(cx, |store, _| with_scene(store, |_, _, scene| command.check(scene)).unwrap());
        store.update(cx, |store, cx| {
            let mut view = store.show.as_ref().unwrap().view.clone();
            let ids: Vec<CueId> = gone.iter().map(|&i| cues[i].id).collect();
            view.show.cues.retain(|cue| !ids.contains(&cue.id));
            store.set_show(Some(ShowModel::new(view)), cx);
        });
        reply.send(Ok(plan.map(|plan| Done { plan, ..Done::default() }))).unwrap();
        cx.run_until_parked();
        let now = store.read_with(cx, |store, _| store.selected());
        now.iter().filter_map(|id| cues.iter().position(|cue| cue.id == *id)).collect::<Vec<_>>()
    };
    assert_eq!(deleting("cue 2 delete", 1, &[1]), [2]);
    assert_eq!(deleting("cue 1 thru 3 delete", 1, &[0, 1, 2]), [3], "what is left in its place");
    assert_eq!(deleting("cue 4 delete", 3, &[3]), [2], "else the last");
    assert_eq!(deleting("cue 1 delete", 2, &[0]), [2], "another one: as it was");
}

/// Copies are selected once they are shown, as after the keys.
#[gpui_kit::test]
fn copies_are_selected(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx);
    press(window, "cue 1 duplicate", &["enter"], cx);
    let Ok(Request::Command(.., reply)) = requests.try_recv() else { panic!("a command") };
    let second = store.read_with(cx, |store, _| store.show.as_ref().unwrap().view.show.cues[1].id);
    reply.send(Ok(Ok(Done { added: vec![second], ..Done::default() }))).unwrap();
    cx.run_until_parked();
    store.read_with(cx, |store, _| assert_eq!(store.selected(), [second]));
}

/// `show save` goes the way of the save button, which says when it is done: the line is free at once.
#[gpui_kit::test]
fn save_holds_nothing_up(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx);
    press(window, "show save", &["enter"], cx);
    store.read_with(cx, |store, _| assert_eq!(store.commands.len(), 1));
    assert_eq!(press(window, "stop-all", &["enter"], cx).0, "stop-all");
    assert!(matches!(requests.try_recv(), Ok(Request::Command(..))), "sent at once");
}

/// `clear` leaves no line, itself included, and none to bring back.
#[gpui_kit::test]
fn clear_empties_the_list(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx);
    press(window, "cue 1 select", &["enter"], cx);
    store.read_with(cx, |store, _| assert_eq!(store.commands.len(), 1));
    assert_eq!(press(window, "clear", &["enter"], cx).0, "");
    store.read_with(cx, |store, _| assert!(store.commands.is_empty()));
    assert_eq!(press(window, "", &["up"], cx).0, "");
    assert!(requests.try_recv().is_err());
}

#[gpui_kit::test]
fn help_is_shown_without_the_show_thread(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx);
    assert_eq!(press(window, "help volume", &["enter"], cx).0, "");
    assert!(requests.try_recv().is_err());
    store.read_with(cx, |store, _| assert_eq!(store.commands.len(), 1));
    let rows = text::help_rows(Some("volume"));
    assert!(rows.iter().any(|(typed, _)| typed == "set volume <dB>"), "{rows:?}");
    let moving = text::help_rows(Some("move"));
    assert!(
        moving.iter().any(|(typed, _)| typed == "[cue <cue>] move after|before [cue <cue>]"),
        "{moving:?}"
    );
    press(window, "help", &["enter"], cx);
}

/// A setting says what it was and what it will be, in the words of the inspector.
#[gpui_kit::test]
fn settings_say_from_what_to_what(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx);
    let cases: [(&str, &[&str]); 8] = [
        ("cue 1 set second-trigger pause", &["Rain", &translate("second_trigger.pause", &[])]),
        ("cue 1 set follow start by 2.5", &["Rain", "2.5\u{a0}s after the start"]),
        ("cue 1 set pan -10 and fade-in 2", &["Rain", "L\u{a0}10\u{a0}%", "2\u{a0}s"]),
        ("cue 2 set duration by 1", &["Break", "1\u{a0}s", "2\u{a0}s"]),
        ("cue 1 set loop forever", &["Rain", &translate("command.choice.forever", &[])]),
        ("cue 1 set volume -8", &["Rain", "is \u{2212}8.0\u{a0}dB already"]),
        ("cue 1 + 2 set pre-wait by 3", &["cues 1, 2", "0\u{a0}s → 3\u{a0}s"]),
        ("cue 1 set color #336699", &["Rain", "#336699"]),
    ];
    for (line, parts) in cases {
        window.update(cx, |panel, window, cx| panel.set(line.into(), window, cx)).unwrap();
        let (_, (status, wrong)) = press(window, "", &[], cx);
        assert!(!wrong, "{line}: {status}");
        for part in parts {
            assert!(status.contains(part), "{line}: {status}");
        }
    }
    press(window, "", &["enter"], cx);
    answer(&store, &requests, cx);
    store.read_with(cx, |store, _| {
        let text = text::entry_text(&store.commands[0], store.show.as_ref().unwrap());
        assert!(text.contains("#336699"), "{text}");
    });
}

/// What `line` says before Enter, and whether that is a problem.
fn status(window: WindowHandle<CommandLine>, line: &str, cx: &mut TestAppContext) -> (String, bool) {
    window.update(cx, |panel, window, cx| panel.set(line.into(), window, cx)).unwrap();
    press(window, "", &[], cx).1
}

/// Lines about live cues say the input by its name, until when they play, and whom a line is not for.
#[gpui_kit::test]
fn lines_about_live_cues_are_worded(cx: &mut TestAppContext) {
    let (window, store, _requests) = panel(cx);
    store.update(cx, |store, _| {
        let mut view = store.show.as_ref().unwrap().view.clone();
        view.show.inputs = vec![Input::new("i1", "Mic 1"), Input::new("i2", "Player")];
        view.show.cues.push(cue("3", "Host", CueKind::Live(LiveCue::new("i1"))));
        let running = [&view.show.cues[0], &view.show.cues[2]].map(|cue| cue.id);
        store.show = Some(ShowModel::new(view));
        store.state.active =
            running.map(|cue| jq_core::ActiveState { cue, ..Default::default() }).into_iter().collect();
    });
    let forever = translate("command.choice.forever", &[]);
    let expects = translate("command.expect.duration", &[]);
    let unfit = translate("command.left_out", &[("cues", &"cue 3 “Host”")]);
    for (line, parts) in [
        ("cue 3 set input 'player'", &["Mic 1", "Player"][..]),
        ("cue 3 set input 'Mic 7' ", &["no input “Mic 7”"]),
        ("cue 3 set duration 90", &[&forever, "1:30"]),
        ("cue 3 set duration ", &[&expects]),
        ("cue 1 + 3 jump to 5", &[&unfit]),
        ("cue 1 + 3 live rate 90", &["without Rate", "Host"]),
    ] {
        let (status, _) = status(window, line, cx);
        assert!(parts.iter().all(|part| status.contains(part)), "{line}: {status}");
    }
    let rows = text::help_rows(Some("duration"));
    assert!(rows.iter().any(|(typed, _)| typed == "set duration <seconds>|forever"), "{rows:?}");
}

/// The panel with a second bus "Foyer", at −3 dB in the show and at −20 dB and muted now, and a volume cue 3 on both.
fn panel_with_busses(
    cx: &mut TestAppContext,
) -> (WindowHandle<CommandLine>, Entity<Store>, Receiver<Request>) {
    let (window, store, requests) = panel(cx);
    store.update(cx, |store, _| {
        let mut view = store.show.as_ref().unwrap().view.clone();
        view.show.busses = vec![Bus::new("main", "Main"), Bus { level_db: -3.0, ..Bus::new("b", "Foyer") }];
        let previous = Targets::Previous(PreviousKeyword::Previous);
        view.show.cues.push(cue("3", "Down", CueKind::control(ControlKind::Volume, previous.clone())));
        let CueKind::Volume(mut volume) = CueKind::control(ControlKind::Volume, previous) else { panic!() };
        for (number, action) in [("4", VolumeAction::FadeTo), ("5", VolumeAction::FadeBy)] {
            volume.set_action(action);
            (volume.volume_db, volume.sends) = (Some(-6.0), vec![BusSend::new("b")]);
            view.show.cues.push(cue(number, "", CueKind::Volume(volume.clone())));
        }
        store.show = Some(ShowModel::new(view));
        let state = |id: &str, level_db, muted| BusState {
            id: id.into(),
            level_db,
            muted,
            differs: muted,
            ..BusState::default()
        };
        store.state.busses = vec![state("main", 0.0, false), state("b", -20.0, true)];
    });
    (window, store, requests)
}

/// Lines about busses say which one, from where it is now or in the show, and that only `set` changes the show.
#[gpui_kit::test]
fn lines_about_busses_are_worded(cx: &mut TestAppContext) {
    let (window, store, requests) = panel_with_busses(cx);
    for (line, says) in [
        (
            "bus 'foyer' live volume -6 over 2",
            "Bus “Foyer”: Level −20.0\u{a0}dB → −6.0\u{a0}dB · over 2\u{a0}s · only as it plays now",
        ),
        (
            "bus 'foyer' live volume by 3",
            "Bus “Foyer”: Level −20.0\u{a0}dB → −17.0\u{a0}dB · only as it plays now",
        ),
        ("bus 'foyer' mute", "Bus “Foyer”: Mute"),
        ("bus 'foyer' mute off", "Bus “Foyer”: Unmute"),
        ("bus 'foyer' mute toggle", "Bus “Foyer”: Unmute"),
        ("bus 'main' mute toggle", "Bus “Main”: Mute"),
        ("bus 'foyer' reset", "Bus “Foyer”: Back to the saved level and effects, no longer muted"),
        ("bus 'foyer' set volume -6", "Bus “Foyer”: Level −3.0\u{a0}dB → −6.0\u{a0}dB · changes the show"),
        ("bus 'foyer' set volume", "Bus “Foyer”: Level is −3.0\u{a0}dB · dB, or by and a step"),
        ("bus 'foyer' live volume", "Bus “Foyer”: Level is −20.0\u{a0}dB · dB, or by and a step"),
        (
            "cue 1 add bus 'foyer' at -6",
            "cue 1 “Rain”: Bus “Main” → “Main”, “Foyer” at −6.0\u{a0}dB · changes the show",
        ),
        ("cue 1 set bus 'main'", "cue 1 “Rain”: Bus is “Main” already · changes the show"),
        (
            "cue 3 set targets bus 'foyer'",
            "cue 3 “Down”: Targets previous cue with sound → all running cues of bus “Foyer” · changes the show",
        ),
        (
            "cue 3 set action fade-to and targets bus-fader 'foyer'",
            "Targets previous cue with sound → fader of bus “Foyer” · changes the show",
        ),
        ("cue 4 set bus none", "cue 4: Bus “Foyer” → none · changes the show"),
        (
            "cue 1 + 4 + 5 set bus 'foyer'",
            "cue 1 “Rain”: Bus “Main” → “Foyer” · changes the show · without Bus: cues 4, 5",
        ),
        ("cue 4 set volume none", "cue 4: Level −6.0\u{a0}dB → not faded · changes the show"),
        (
            "cue 5 add bus 'foyer' at -124",
            "cue 5: Bus “Foyer” by 0.0\u{a0}dB → “Foyer” by −124.0\u{a0}dB · changes the show",
        ),
    ] {
        let (status, wrong) = status(window, line, cx);
        assert!(!wrong && status.ends_with(says), "{line}: {status}");
    }
    let (over, _) = status(window, "bus 'foyer' live volume 90", cx);
    assert!(over.contains("→ +6.0\u{a0}dB · up to the show’s limit of +6.0\u{a0}dB"), "{over}");
    for (line, says) in [
        ("bus 'Balcony' mute ", "The show has no bus “Balcony”"),
        ("cue 1 remove bus 'Main' ", "A cue stays on at least one bus"),
        ("cue 1 set bus 'Main' at 13 ", "Level on a bus goes from −∞\u{a0}dB to +12.0\u{a0}dB"),
        ("cue 3 set targets bus-fader 'Main' ", "set action fade-to"),
        ("cue 3 set bus 'Main' ", "None of the cues has this: Bus"),
        ("cue 4 set bus none and volume none ", "The volume cue would change nothing then"),
        ("cue 5 set bus 'Main' at 125 ", "Step on a bus goes from −124.0\u{a0}dB to +124.0\u{a0}dB"),
    ] {
        let (status, _) = status(window, line, cx);
        assert!(status.contains(says), "{line}: {status}");
    }
    // Done, it is still said from where it was then.
    status(window, "bus 'foyer' mute toggle", cx);
    press(window, "", &["enter"], cx);
    answer(&store, &requests, cx);
    store.update(cx, |store, _| {
        store.state.busses[1].muted = false;
        let text = text::entry_text(&store.commands[0], store.show.as_ref().unwrap());
        assert_eq!(text, "Bus “Foyer”: Unmute");
    });
    // The old word is offered with the new one and not done.
    assert!(status(window, "cue 1 set output 'Foyer'", cx).1);
    assert_eq!(press(window, "", &["enter"], cx).0, "cue 1 set bus 'Foyer'");
    assert!(requests.try_recv().is_err());
    let rows = text::help_rows(Some("bus"));
    for typed in ["bus \"name\" live <property>", "bus \"name\" mute", "bus \"name\" reset"] {
        assert!(rows.iter().any(|(row, _)| row.starts_with(typed)), "{typed} in {rows:?}");
    }
}

/// Lines about effects name the effect and what of it, with its units, from how it is now or in the show.
#[gpui_kit::test]
fn lines_about_effects_are_worded(cx: &mut TestAppContext) {
    let (window, store, _requests) = panel_with_busses(cx);
    store.update(cx, |store, _| {
        let effect = |kind| Effect::new(EffectKind::new(kind, false));
        let mut view = store.show.as_ref().unwrap().view.clone();
        let reverb = effect(EffectType::Reverb);
        let id = reverb.id;
        view.show.busses[1].effects = vec![effect(EffectType::Eq), reverb].into();
        *view.show.cues[0].kind.effects_mut().unwrap() = vec![effect(EffectType::Reverb)].into();
        let previous = Targets::Previous(PreviousKeyword::Previous);
        view.show.cues.push(cue("6", "Far", CueKind::control(ControlKind::Effect, previous)));
        store.show = Some(ShowModel::new(view));
        // Its reverb is moved, the equalizer as saved.
        let moved = EffectValueState { value: EffectValue::Wet, now: 0.6 };
        let state = EffectState {
            id,
            off: true,
            share: 0.0,
            differs: true,
            values: vec![moved],
            added: None,
            kind: None,
        };
        store.state.busses[1].effects = vec![state];
    });
    for (line, says) in [
        ("bus 'foyer' live reverb toggle", "Bus “Foyer”: Reverb off → on · only as it plays now"),
        ("bus 'foyer' live eq off", "Bus “Foyer”: EQ on → off · only as it plays now"),
        ("bus 'foyer' live reverb wet by -20", "Reverb Wet 60\u{a0}% → 40\u{a0}% · only as it plays now"),
        ("bus 'foyer' live reverb wet by 90", "Reverb Wet 60\u{a0}% → 100\u{a0}% · only as it plays now"),
        ("bus 'foyer' set eq band 2 freq 2.5k", "→ 2.5\u{a0}kHz · changes the show"),
        ("bus 'foyer' remove effects eq", "Effects EQ, Reverb → Reverb · changes the show"),
        ("cue 1 set reverb decay 4", "→ 4.0\u{a0}s · changes the show"),
        ("cue 1 add effects eq + telephone", "changes the show"),
        ("cue 6 set reverb wet 40", "cue 6 “Far”: Reverb Wet left as it is → 40\u{a0}% · changes the show"),
        ("cue 6 set targets bus-effects 'foyer'", "→ effects of bus “Foyer” · changes the show"),
    ] {
        let (status, wrong) = status(window, line, cx);
        assert!(!wrong && status.ends_with(says), "{line}: {status}");
    }
    for (line, says) in [
        ("cue 1 set reverb wet 140 ", "Reverb Wet goes from 0\u{a0}% to 100\u{a0}%"),
        ("cue 1 add effects 'Hall' ", "No library has an effect chain called “Hall”"),
        ("bus 'main' set reverb off ", "The bus has no such effect: Reverb"),
        ("cue 1 set reverb wet loud ", "0\u{a0}% to 100\u{a0}%, or by and a step"),
        ("cue 6 set reverb ", "also none, which leaves the effect as it is"),
    ] {
        let (status, _) = status(window, line, cx);
        assert!(status.contains(says), "{line}: {status}");
    }
    let (status, _) = status(window, "cue 6 set reverb wet none ", cx);
    assert!(!status.contains("also none"), "only a whole effect can be left alone: {status}");
    let rows = text::help_rows(Some("eq"));
    let band = "set eq band <number> freq <Hz>";
    assert!(rows.iter().any(|(typed, _)| typed == band), "{rows:?}");
}

#[gpui_kit::test]
fn lines_about_busses_are_worded_in_german(cx: &mut TestAppContext) {
    crate::i18n::testing::speak(jq_i18n::Lang::De);
    let (window, _store, _requests) = panel_with_busses(cx);
    for (line, parts) in [
        ("bus 'foyer' live volume -6", &["Bus „Foyer“", "Pegel"][..]),
        ("bus 'foyer' mute toggle", &["Bus „Foyer“: Stummschaltung aufheben"]),
        ("cue 1 add bus 'foyer' at -6", &["„Main“, „Foyer“ mit"]),
        ("cue 3 set targets bus 'foyer'", &["alle laufenden Cues von Bus „Foyer“"]),
        ("bus 'Balkon' mute ", &["Die Show hat keinen Bus „Balkon“"]),
        ("cue 1 remove bus 'Main' ", &["Ein Cue bleibt auf mindestens einem Bus"]),
        ("cue 5 set bus 'foyer' at 3 and volume none", &["„Foyer“ um +3,0\u{a0}dB", "→ nicht gefadet"]),
    ] {
        let (status, _) = status(window, line, cx);
        assert!(parts.iter().all(|part| status.contains(part)), "{line}: {status}");
    }
}

/// What only the UI can do is done at once and logged, without the show thread.
#[gpui_kit::test]
fn the_ui_does_its_own_commands(cx: &mut TestAppContext) {
    let (window, store, requests) = panel(cx);
    assert_eq!(press(window, "cue 2 select", &["enter"], cx).0, "");
    let second = store.read_with(cx, |store, _| store.show.as_ref().unwrap().view.show.cues[1].id);
    store.read_with(cx, |store, _| assert_eq!(store.selected(), [second]));
    press(window, "cue 1 select", &["enter"], cx);
    let first = store.read_with(cx, |store, _| store.show.as_ref().unwrap().view.show.cues[0].id);
    store.read_with(cx, |store, _| assert_eq!(store.selected(), [first]));
    press(window, "cue * select", &["enter"], cx);
    store.read_with(cx, |store, _| assert_eq!(store.selected().len(), 2));
    press(window, "cue 2 deselect", &["enter"], cx);
    store.read_with(cx, |store, _| assert_eq!(store.selected(), [first]));
    press(window, "cue * deselect", &["enter"], cx);
    store.read_with(cx, |store, _| assert!(store.selected().is_empty()));
    assert!(requests.try_recv().is_err());
    press(window, "insert wait before cue 2", &["enter"], cx);
    let Ok(Request::Edit(op, ..)) = requests.try_recv() else { panic!("the edit the menu sends") };
    assert!(matches!(*op, EditOp::AddWait { index: Some(1), group: None }), "{op:?}");
    store.read_with(cx, |store, _| {
        let text = text::entry_text(store.commands.last().unwrap(), store.show.as_ref().unwrap());
        assert!(text.contains("Break"), "{text}");
    });
    store.read_with(cx, |store, _| assert_eq!(store.commands.len(), 6));
    press(window, "insert live after cue 1", &["enter"], cx);
    let Ok(Request::Edit(op, ..)) = requests.try_recv() else { panic!("the edit the menu sends") };
    assert!(matches!(*op, EditOp::AddLive { index: Some(1), group: None }), "{op:?}");
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = cx.update(|cx| {
        let opened = opened.clone();
        cx.subscribe(&store, move |_, event: &StoreEvent, _| {
            if let StoreEvent::OpenDialog(kind) = event {
                opened.borrow_mut().push(*kind);
            }
        })
    });
    press(window, "settings inputs open", &["enter"], cx);
    press(window, "settings input-routing open", &["enter"], cx);
    press(window, "settings output-routing open", &["enter"], cx);
    let tab = |tab| DialogKind::Settings(Some(tab));
    assert_eq!(opened.take(), [DialogKind::Inputs, tab(SettingsTab::Inputs), tab(SettingsTab::Routing)]);
    drop(seen);
}

/// `open` and `close` leave a panel that is as they say alone.
#[gpui_kit::test]
fn panels_open_and_close(cx: &mut TestAppContext) {
    let (window, store, _requests) = panel(cx);
    let shown = |cx: &mut TestAppContext| {
        store.read_with(cx, |store, _| {
            store.layout.placement(PanelId::Stopwatches) != crate::layout::Placement::Hidden
        })
    };
    for (verb, after) in [
        ("open", true),
        ("open", true),
        ("close", false),
        ("close", false),
        ("toggle", true),
        ("toggle", false),
    ] {
        press(window, &format!("panel stopwatches {verb}"), &["enter"], cx);
        assert_eq!(shown(cx), after, "{verb}");
    }
}

/// Every word that is suggested says what it does, and every property has a name.
#[test]
fn every_command_is_explained() {
    for field in Field::all() {
        let text = text::field_text(field);
        assert!(!text.is_empty() && !text.starts_with("command.field"), "{text}");
    }
    for key in keys() {
        let key = format!("command.about.{key}");
        assert_ne!(translate(&key, &[]), key);
    }
}

#[gpui_kit::test]
fn the_panel_follows_the_language(cx: &mut TestAppContext) {
    let (store, _rx) = crate::testing::store_of(View::default(), cx);
    crate::i18n::testing::follows_the_language(cx, |window, cx| CommandLine::new(store.clone(), window, cx));
}
