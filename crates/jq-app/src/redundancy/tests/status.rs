use jq_backend::redundancy::{
    Failure, Hears, Limit, Limits, LinkState, Listens, Lost, NotReady, Phase, Pilot, Question, Sends,
    Silence, Taken, TakenBy, Trouble,
};
use jq_core::{Action, RedundancyRole};

use super::super::fixtures::*;
use super::super::status::{Look, Overview, TakeOver, in_one_line};
use super::super::texts::clock;
use super::*;

fn bar(view: Option<View>, state: RedundancyState, cx: &mut TestAppContext) -> Option<Overview> {
    let guided = !state.phase.leads();
    let with = |mut store: Store| {
        put(&mut store, state, true);
        store
    };
    let (store, _sent) = testing::store_with(view.map(|view| model(view, guided)), with, cx);
    store.read_with(cx, |store, _| Overview::of(store))
}

fn said(bar: &Overview) -> Vec<&str> {
    bar.said.iter().map(|(_, text)| text.as_str()).collect()
}

#[gpui_kit::test]
fn one_computer_alone_has_no_indicator(cx: &mut TestAppContext) {
    assert_eq!(bar(Some(show()), of_role(RedundancyRole::Standalone, Phase::Alone), cx), None);
}

#[gpui_kit::test]
fn the_primary_says_how_the_backup_is(cx: &mut TestAppContext) {
    let quiet = bar(Some(show()), primary(), cx).unwrap();
    assert_eq!((quiet.look, quiet.headline.as_str()), (Look::Quiet, "Primary"));
    assert_eq!(quiet.computer, "Primary · FOH-1");
    assert_eq!(quiet.connection.as_deref(), Some("FOH-2 · 192.168.10.3 · Latency < 1 ms"));
    assert_eq!(said(&quiet), ["Backup FOH-2 ready"]);
    assert_eq!(quiet.take_over, None);

    let mut state = primary();
    let copying = NotReady::MediaCopying { files: 9, bytes: 180_000_000 };
    state.peer.as_mut().unwrap().lacks = Some(vec![NotReady::MediaMissing(9), copying, NotReady::NoAudio]);
    let (own, other) = (Some(9), Some(6));
    state.limits = Some(Limits {
        reverbs: Limit { own, other },
        // More room there than here is nothing to say.
        stretchers: Limit { own: Some(20), other: Some(24) },
    });
    let copies = bar(Some(show()), state, cx).unwrap();
    let [lacks, limit] = &said(&copies)[..] else { panic!("{copies:?}") };
    assert!(lacks.starts_with("Backup FOH-2 not ready: ") && lacks.contains("9 files"), "{lacks}");
    assert!(!lacks.contains("missing"), "said once: {lacks}");
    assert_eq!(*limit, "Reverbs limited to 6 (9 here)");

    let mut state = primary();
    state.link = LinkState::Lost(Lost::Silent);
    assert_eq!(said(&bar(Some(show()), state.clone(), cx).unwrap()), ["FOH-2 not connected"]);
    state.also_primary = Some("FOH-2".into());
    assert_eq!(said(&bar(Some(show()), state, cx).unwrap()), ["FOH-2 is also set to Primary"]);
    let mut state = primary();
    (state.paired, state.peer, state.link) = (false, None, LinkState::Listening);
    assert_eq!(said(&bar(Some(show()), state, cx).unwrap()), ["No backup paired"]);
}

#[gpui_kit::test]
fn the_backup_says_whether_it_is_ready(cx: &mut TestAppContext) {
    let view = show();
    let mut state = following(&view);
    state.unsaved_there = true;
    let follows = bar(Some(view), state, cx).unwrap();
    assert_eq!((follows.look, follows.headline.as_str()), (Look::Backup, "Backup · following FOH-1"));
    assert_eq!(said(&follows), ["Ready", "6 ms apart", "Last GO: 14", "Unsaved changes on FOH-1"]);
    assert_eq!(follows.take_over, Some(TakeOver::First));

    let view = show();
    let mut state = following(&view);
    (state.phase, state.link) = (Phase::OnItsOwn, LinkState::Lost(Lost::Silent));
    state.lacks = vec![NotReady::NotConnected];
    state.unsent = unsent(&view);
    let alone = bar(Some(view), state, cx).unwrap();
    assert_eq!(alone.headline, "Backup · on its own");
    assert_eq!(alone.connection, None);
    assert_eq!(said(&alone), ["FOH-1 not connected", "2 messages possibly not sent", "Last GO: 14"]);
    assert_eq!(alone.unsent, 0, "nothing can be sent before it leads");

    // The primary is back, started anew, and this one plays on.
    let view = show();
    let mut state = following(&view);
    (state.phase, state.lacks) = (Phase::OnItsOwn, vec![NotReady::PlaysOn]);
    let back = bar(Some(view), state, cx).unwrap();
    assert_eq!(said(&back), ["Cues from before the restart still running", "Last GO: 14"]);

    // Whether to take over is asked by its dialog; here "Take over" alone is enough.
    let view = show();
    let mut state = following(&view);
    state.trouble = Some(Trouble { failure: Failure::Hangs, since: evening(), asks: true });
    let asked = bar(Some(view), state, cx).unwrap();
    assert_eq!((asked.question, asked.take_over), (None, Some(TakeOver::First)));

    let mut state = of_role(RedundancyRole::Backup, Phase::Preparing);
    state.lacks = vec![NotReady::NoShow];
    let waits = bar(None, state.clone(), cx).unwrap();
    assert_eq!((waits.headline.as_str(), waits.take_over), ("Backup", None), "nothing to take over with");
    assert_eq!(bar(Some(show()), state, cx).unwrap().take_over, Some(TakeOver::Second));
}

#[gpui_kit::test]
fn after_a_takeover_each_says_who_leads(cx: &mut TestAppContext) {
    let view = show();
    let mut state = of_role(RedundancyRole::Backup, Phase::Leading);
    state.taken = Some(Taken { by: TakenBy::User, at: evening() });
    state.unsent = unsent(&view);
    let leads = bar(Some(view), state, cx).unwrap();
    assert_eq!(leads.headline, "Backup · in control");
    assert!(said(&leads).contains(&format!("Took over at {}", clock(evening())).as_str()));
    assert_eq!((leads.look, leads.take_over, leads.unsent), (Look::Backup, None, 2));

    let locked = bar(Some(show()), stood_down(), cx).unwrap();
    assert_eq!((locked.look, locked.headline.as_str()), (Look::Alarm, "FOH-2 has taken over"));
    let (line, warnings) = in_one_line(&locked.said);
    assert_eq!(line, "FOH-2 has taken over · Controls locked, MIDI and OSC held");
    let warnings: Vec<_> = warnings.into_iter().map(|range| &line[range]).collect();
    assert_eq!(warnings, ["FOH-2 has taken over"]);
    assert_eq!(locked.take_over, Some(TakeOver::Second));

    // The two have changed places.
    let mut state = primary();
    state.taken = Some(Taken { by: TakenBy::User, at: evening() });
    let leads = bar(Some(show()), state, cx).unwrap();
    assert_eq!((leads.look, leads.headline.as_str()), (Look::Quiet, "Primary"));
    assert!(said(&leads).contains(&format!("Took over at {}", clock(evening())).as_str()));
}

/// A tone that has no channel yet, or pauses for a reason, is no warning; one that ought to be there is.
#[gpui_kit::test]
fn only_what_is_wrong_with_the_pilot_tone_is_said(cx: &mut TestAppContext) {
    let with = |sends, hears, cx: &mut TestAppContext| {
        let mut state = primary();
        let listens = Some(Listens { input: Default::default(), hears, level_db: None });
        state.pilot = Some(Pilot { sends, listens, crossed: Vec::new() });
        bar(Some(show()), state, cx).unwrap().said.len() - 1
    };
    assert_eq!(with(Sends::On, Hears::Other, cx), 0);
    assert_eq!(with(Sends::Off(Silence::NoChannelSet), Hears::Nothing, cx), 0);
    assert_eq!(with(Sends::Off(Silence::NoDevice), Hears::Other, cx), 1);
    assert_eq!(with(Sends::On, Hears::Gone, cx), 1);
}

/// The colour of the dot: what is wrong first, then what this computer is.
#[gpui_kit::test]
fn the_dot_says_what_matters_most(cx: &mut TestAppContext) {
    let view = show();
    assert_eq!(bar(Some(view.clone()), primary(), cx).unwrap().dot(), crate::theme::color::GO);
    assert_eq!(bar(Some(view.clone()), following(&view), cx).unwrap().dot(), crate::theme::color::VAMP);
    let mut state = following(&view);
    state.lacks = vec![NotReady::NoAudio];
    assert_eq!(bar(Some(view.clone()), state, cx).unwrap().dot(), crate::theme::color::FADE);
    assert_eq!(bar(Some(view), stood_down(), cx).unwrap().dot(), crate::theme::color::STOP_SOFT);
}

#[gpui_kit::test]
fn the_buttons_send_what_they_say(cx: &mut TestAppContext) {
    let view = show();
    let state = following(&view);
    let window = Window::new(Some(view), state, true, cx);
    assert!(!window.found("take-over", cx), "in the popover");
    window.open_popover(cx);
    window.click("take-over", cx);
    assert_eq!(window.calls(cx), [Call::TakeOver { by_control: false }]);
    window.settle(cx);
    assert!(!window.found("redundancy-panel", cx), "it closes");

    let window = Window::new(Some(show()), stood_down(), true, cx);
    window.open_popover(cx);
    window.click("take-over", cx);
    assert_eq!(window.calls(cx), [Call::TakeOver { by_control: false }]);
}

/// The popover offers the settings, at the tab of the two computers.
#[gpui_kit::test]
fn the_popover_leads_to_the_settings(cx: &mut TestAppContext) {
    let window = Window::new(Some(show()), primary(), false, cx);
    window.open_popover(cx);
    window.click("redundancy-settings", cx);
    window.settle(cx);
    assert!(!window.found("redundancy-panel", cx));
    assert!(window.found("settings-panel-redundancy", cx), "the settings are open at the tab");
}

/// Space and Enter are GO even when the button was just clicked; the keys of the show go to the backend, which refuses them.
#[gpui_kit::test]
fn no_go_key_takes_over(cx: &mut TestAppContext) {
    let view = show();
    let state = following(&view);
    let window = Window::new(Some(view), state, true, cx);
    window.open_popover(cx);
    window.click("take-over", cx);
    window.settle(cx);
    window.sent(cx);
    window.open_popover(cx);
    window.press("space", cx);
    window.press("enter", cx);
    let sent = window.sent(cx);
    assert_eq!(sent.calls, []);
    assert!(sent.actions.contains(&Action::Go), "{sent:?}");
    // Tab does not lead there either.
    for _ in 0..20 {
        window.press("tab", cx);
        let focused = cx
            .update_window(window.handle.into(), |_, window, _| {
                window.try_find("take-over").and_then(|button| button.focused())
            })
            .unwrap();
        assert_ne!(focused, Some(true));
    }
    assert_eq!(window.sent(cx).calls, []);
}

/// The indicator lights up when something was refused, and only then.
#[gpui_kit::test]
fn a_refused_press_lights_the_indicator_up(cx: &mut TestAppContext) {
    let view = show();
    let state = following(&view);
    let (store, _sent) = testing::store_with(
        Some(model(view, true)),
        |mut store| {
            put(&mut store, state, true);
            store
        },
        cx,
    );
    let status = cx.new(|cx| crate::redundancy::RedundancyStatus::new(store.clone(), cx));
    let lit = |cx: &mut TestAppContext| status.update(cx, |status, cx| status.is_lit(cx));
    let refused = |count, cx: &mut TestAppContext| {
        store.update(cx, |store, cx| {
            let mut state = (*store.state.redundancy).clone();
            state.refused = count;
            store.state.redundancy = Arc::new(state);
            cx.notify();
        });
        cx.run_until_parked();
    };
    refused(0, cx);
    assert!(!lit(cx));
    refused(1, cx);
    assert!(lit(cx));
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    assert!(!lit(cx));
}

/// The indicator sits left of the audio device, and what comes and goes in it does not move the panels.
#[gpui_kit::test]
fn the_header_keeps_its_height(cx: &mut TestAppContext) {
    let view = show();
    let messages = unsent(&view);
    let window = Window::new(Some(view), primary(), true, cx);
    let bounds = |id: &'static str, cx: &mut TestAppContext| {
        cx.update_window(window.handle.into(), |_, window, _| window.find(id).bounds()).unwrap()
    };
    let (indicator, audio) = (bounds("redundancy", cx), bounds("audio", cx));
    assert!(indicator.right() <= audio.left() && indicator.top() < audio.bottom(), "{indicator:?} {audio:?}");
    let before = bounds("header", cx).size.height;
    window.changed(|state| state.question = Some(Question::PrimaryRestarted), cx);
    window.changed(|state| state.unsent = messages, cx);
    assert_eq!(bounds("header", cx).size.height, before);
}

/// Keep awake is in the title row now, left of the window's buttons.
#[gpui_kit::test]
fn keep_awake_is_beside_the_window_buttons(cx: &mut TestAppContext) {
    let window = Window::new(Some(show()), primary(), false, cx);
    cx.update_window(window.handle.into(), |_, window, _| {
        let (keep, close, audio) = (
            window.find("keep-awake").bounds(),
            window.find("window-Close").bounds(),
            window.find("audio").bounds(),
        );
        assert!(keep.bottom() <= audio.top() && keep.right() <= close.left(), "{keep:?} {close:?} {audio:?}");
    })
    .unwrap();
}

/// In a narrow window the indicator stays inside, and so does the popover with its button.
fn has_room(state: RedundancyState, cx: &mut TestAppContext) {
    let window = Window::new(Some(show()), state, true, cx);
    let size = gpui_kit::size(gpui_kit::px(480.0), gpui_kit::px(400.0));
    cx.simulate_window_resize(window.handle.into(), size);
    window.settle(cx);
    window.open_popover(cx);
    cx.update_window(window.handle.into(), |_, window, _| {
        let inside = gpui_kit::Bounds::new(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(0.0)), size);
        for id in ["redundancy", "take-over"] {
            let bounds = window.find(id).bounds();
            assert!(
                inside.contains(&bounds.origin) && inside.contains(&bounds.bottom_right()),
                "{id}: {bounds:?}"
            );
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_narrow_window_has_room_for_the_backups_button(cx: &mut TestAppContext) {
    has_room(following(&show()), cx);
}

#[gpui_kit::test]
fn a_narrow_window_has_room_for_the_way_back(cx: &mut TestAppContext) {
    has_room(stood_down(), cx);
}

/// The messages that may not have been sent, in the popover, only once this computer leads.
#[gpui_kit::test]
fn unsent_messages_are_sent_or_dismissed_by_hand(cx: &mut TestAppContext) {
    let view = show();
    let mut state = of_role(RedundancyRole::Backup, Phase::Leading);
    state.unsent = unsent(&view);
    let window = Window::new(Some(view), state, true, cx);
    assert!(!window.found("unsent", cx));
    window.open_popover(cx);
    assert_eq!(window.calls(cx), [], "nothing by itself");
    window.click(("unsent-send", 2usize), cx);
    window.click(("unsent-dismiss", 1usize), cx);
    window.click("unsent-send-all", cx);
    window.click("unsent-dismiss-all", cx);
    let calls = window.calls(cx);
    assert_eq!(
        calls,
        [
            Call::SendUnsent(Some(2)),
            Call::DismissUnsent(Some(1)),
            Call::SendUnsent(None),
            Call::DismissUnsent(None)
        ]
    );
    window.changed(|state| state.unsent = Arc::default(), cx);
    assert!(!window.found("unsent", cx));
}

/// Many of them in a small window: the popover scrolls and stays in the window.
#[gpui_kit::test]
fn a_long_list_of_unsent_messages_stays_in_the_window(cx: &mut TestAppContext) {
    let view = show();
    let mut state = of_role(RedundancyRole::Backup, Phase::Leading);
    let two = unsent(&view);
    let many = (0..40).map(|i| jq_backend::redundancy::Unsent { id: i, ..two[i as usize % 2].clone() });
    state.unsent = Arc::new(many.collect());
    let window = Window::new(Some(view), state, true, cx);
    cx.simulate_window_resize(window.handle.into(), gpui_kit::size(gpui_kit::px(960.0), gpui_kit::px(600.0)));
    window.settle(cx);
    window.open_popover(cx);
    cx.update_window(window.handle.into(), |_, window, _| {
        let panel = window.find("redundancy-panel").bounds();
        assert!(panel.bottom() <= gpui_kit::px(600.0), "{panel:?}");
    })
    .unwrap();
}

/// Without a show the indicator is on the start screen, beside the window's buttons.
#[gpui_kit::test]
fn the_start_screen_shows_the_indicator(cx: &mut TestAppContext) {
    let window = Window::new(None, of_role(RedundancyRole::Backup, Phase::Preparing), false, cx);
    assert!(window.found("redundancy", cx));
    window.open_popover(cx);
    assert!(!window.found("take-over", cx), "nothing to take over with");
    let window = Window::new(None, of_role(RedundancyRole::Standalone, Phase::Alone), false, cx);
    assert!(!window.found("redundancy", cx));
}

/// GO goes to the backend all the same, which refuses it: so the indicator can say who is in control.
#[gpui_kit::test]
fn a_go_on_a_locked_computer_is_not_swallowed(cx: &mut TestAppContext) {
    let window = Window::new(Some(show()), stood_down(), true, cx);
    window.click("go", cx);
    assert_eq!(window.sent(cx).actions, [Action::Go]);
}
/// Running cues are shown, but not stopped here; no show is opened or made either.
#[gpui_kit::test]
fn the_controls_of_a_locked_computer_are_disabled(cx: &mut TestAppContext) {
    let disabled = |window: &Window, id: &'static str, cx: &mut TestAppContext| {
        cx.update_window(window.handle.into(), |_, window, _| window.find(id).disabled() == Some(true))
            .unwrap()
    };
    let window = Window::new(Some(show()), stood_down(), true, cx);
    let controls = ["stop", "fade", "pause", "jump-back"];
    assert!(controls.iter().all(|id| disabled(&window, id, cx)));
    window.changed(|state| state.phase = Phase::Leading, cx);
    assert!(controls.iter().all(|id| !disabled(&window, id, cx)));
    let window = Window::new(None, of_role(RedundancyRole::Backup, Phase::Preparing), false, cx);
    assert!(disabled(&window, "welcome-open", cx) && disabled(&window, "welcome-create", cx));
}

/// What the backend refuses looks disabled, and the modes and the list keep still.
#[gpui_kit::test]
fn a_computer_not_in_control_shows_the_show_and_edits_nothing(cx: &mut TestAppContext) {
    let mut view = show();
    view.settings.show_mode = false;
    let state = following(&view);
    let window = Window::new(Some(view), state, true, cx);
    let modes = |cx: &mut TestAppContext| {
        window.store.read_with(cx, |store, _| (store.operated(), store.editing(), store.locked()))
    };
    assert_eq!(modes(cx), (false, false, true));
    window.changed(|state| state.phase = Phase::Leading, cx);
    assert_eq!(modes(cx), (true, true, false), "it leads: the mode it is in");
    window.changed(|state| state.phase = Phase::StoodDown, cx);
    assert_eq!(modes(cx), (false, false, true));
}

/// Drawn as the audio device's status, with the connection's state in its tooltip.
#[gpui_kit::test]
fn the_indicator_has_a_tooltip(cx: &mut TestAppContext) {
    let window = Window::new(Some(show()), primary(), false, cx);
    assert!(!window.found("tip", cx));
    cx.update_window(window.handle.into(), |_, window, cx| window.hover("redundancy", cx)).unwrap();
    for _ in 0..4 {
        cx.executor().advance_clock(std::time::Duration::from_millis(250));
        cx.run_until_parked();
    }
    assert!(window.found("tip", cx), "the tooltip is open");
}
