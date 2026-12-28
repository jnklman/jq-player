use jq_backend::redundancy::{
    Hears, Limit, Limits, LinkState, Listens, Lost, NotReady, Phase, Pilot, Question, Sends, Silence, Taken,
    TakenBy,
};
use jq_core::{Action, RedundancyRole};

use super::super::bar::{Bar, Look, TakeOver};
use super::super::fixtures::*;
use super::super::texts::clock;
use super::*;

fn bar(view: Option<View>, state: RedundancyState, cx: &mut TestAppContext) -> Option<Bar> {
    let guided = !state.phase.leads();
    let with = |mut store: Store| {
        put(&mut store, state, true);
        store
    };
    let (store, _sent) = testing::store_with(view.map(|view| model(view, guided)), with, cx);
    store.read_with(cx, |store, _| Bar::of(store))
}

fn said(bar: &Bar) -> Vec<&str> {
    bar.said.iter().map(|(_, text)| text.as_str()).collect()
}

#[gpui_kit::test]
fn one_computer_alone_has_no_bar(cx: &mut TestAppContext) {
    assert_eq!(bar(Some(show()), of_role(RedundancyRole::Standalone, Phase::Alone), cx), None);
}

#[gpui_kit::test]
fn the_primary_says_how_the_backup_is(cx: &mut TestAppContext) {
    let quiet = bar(Some(show()), primary(), cx).unwrap();
    assert_eq!((quiet.look, quiet.headline.as_str()), (Look::Quiet, "Primary"));
    assert_eq!(said(&quiet), ["Backup FOH-2 ready"]);
    assert_eq!((quiet.take_over, quiet.join), (None, None));

    let mut state = primary();
    let copying = NotReady::MediaCopying { files: 9, bytes: 180_000_000 };
    state.peer.as_mut().unwrap().lacks = Some(vec![NotReady::MediaMissing(9), copying, NotReady::NoAudio]);
    let (own, other) = (Some(9), Some(6));
    state.limits = Some(Limits {
        reverbs: Limit { own, other },
        // More room there than here is nothing for the bar.
        stretchers: Limit { own: Some(20), other: Some(24) },
    });
    let copies = bar(Some(show()), state, cx).unwrap();
    let [lacks, limit] = &said(&copies)[..] else { panic!("{copies:?}") };
    assert!(lacks.starts_with("Backup FOH-2 not ready: ") && lacks.contains("9 files"), "{lacks}");
    assert!(!lacks.contains("missing"), "said once: {lacks}");
    assert_eq!(*limit, "Limits reverbs to 6 (9 here)");

    let mut state = primary();
    state.link = LinkState::Lost(Lost::Silent);
    assert_eq!(said(&bar(Some(show()), state.clone(), cx).unwrap()), ["FOH-2 not connected"]);
    state.also_primary = Some("FOH-2".into());
    assert_eq!(said(&bar(Some(show()), state, cx).unwrap()), ["FOH-2 is also set as Primary"]);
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
    assert_eq!((follows.look, follows.headline.as_str()), (Look::Backup, "Backup, following FOH-1"));
    assert_eq!(said(&follows), ["Ready", "6 ms apart", "Last GO 14", "Changes not saved on FOH-1"]);
    assert_eq!(follows.take_over, Some(TakeOver::First));

    let view = show();
    let mut state = following(&view);
    (state.phase, state.link) = (Phase::OnItsOwn, LinkState::Lost(Lost::Silent));
    state.lacks = vec![NotReady::NotConnected];
    state.unsent = unsent(&view);
    let alone = bar(Some(view), state, cx).unwrap();
    assert_eq!(alone.headline, "Backup, on its own");
    assert_eq!(said(&alone), ["FOH-1 not connected", "2 messages not sent", "Last GO 14"]);
    assert_eq!(alone.unsent, 0, "nothing can be sent before it leads");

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
    assert_eq!(leads.headline, format!("Backup, in control since {}", clock(evening())));
    assert_eq!((leads.look, leads.take_over, leads.unsent), (Look::Backup, None, 2));

    let locked = bar(Some(show()), stood_down(), cx).unwrap();
    assert_eq!((locked.look, locked.headline.as_str()), (Look::Alarm, "FOH-2 has taken over"));
    assert_eq!((locked.join, locked.take_over), (Some(true), Some(TakeOver::Second)));
    let mut state = stood_down();
    state.link = LinkState::Lost(Lost::Silent);
    assert_eq!(bar(Some(show()), state, cx).unwrap().join, Some(false), "nobody to join");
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
    assert_eq!(with(Sends::On, Hears::Itself, cx), 1);
}

#[gpui_kit::test]
fn the_buttons_send_what_they_say(cx: &mut TestAppContext) {
    let view = show();
    let state = following(&view);
    let window = Window::new(Some(view), state, true, cx);
    window.click("take-over", cx);
    assert_eq!(window.calls(cx), [Call::TakeOver { by_control: false }], "one click");

    let window = Window::new(Some(show()), stood_down(), true, cx);
    window.click("redundancy-join", cx);
    window.click("take-over", cx);
    assert_eq!(window.calls(cx), [Call::Join, Call::TakeOver { by_control: false }]);
    window.changed(|state| state.link = LinkState::Lost(Lost::Silent), cx);
    window.click("redundancy-join", cx);
    assert_eq!(window.calls(cx), [], "not connected");
}

/// Space and Enter are GO even when the button was just clicked; the keys of the show go to the backend, which refuses them.
#[gpui_kit::test]
fn no_go_key_takes_over(cx: &mut TestAppContext) {
    let view = show();
    let state = following(&view);
    let window = Window::new(Some(view), state, true, cx);
    window.click("take-over", cx);
    window.sent(cx);
    window.press("space", cx);
    window.press("enter", cx);
    let sent = window.sent(cx);
    assert_eq!(sent.calls, []);
    assert!(sent.actions.contains(&Action::Go), "{sent:?}");
    // Tab does not lead there either.
    for _ in 0..60 {
        window.press("tab", cx);
        let focused = cx
            .update_window(window.handle.into(), |_, window, _| window.find("take-over").focused())
            .unwrap();
        assert_ne!(focused, Some(true));
    }
    window.sent(cx);
}

/// The bar lights up when something was refused, and only then.
#[gpui_kit::test]
fn a_refused_press_lights_the_bar_up(cx: &mut TestAppContext) {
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
    let dialogs = cx.new(|_| crate::widgets::DialogHost::default());
    let bar = cx.new(|cx| crate::redundancy::RedundancyBar::new(store.clone(), dialogs, true, cx));
    let lit = |cx: &mut TestAppContext| bar.update(cx, |bar, cx| bar.is_lit(cx));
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

/// The buttons that come and go in the primary's bar move nothing below it.
#[gpui_kit::test]
fn the_quiet_bar_keeps_its_height(cx: &mut TestAppContext) {
    let view = show();
    let messages = unsent(&view);
    let window = Window::new(Some(view), primary(), true, cx);
    let height = |cx: &mut TestAppContext| {
        cx.update_window(window.handle.into(), |_, window, _| {
            window.find("redundancy-bar").bounds().size.height
        })
        .unwrap()
    };
    let before = height(cx);
    window.changed(|state| state.question = Some(Question::PrimaryRestarted), cx);
    assert!(window.found("redundancy-question", cx));
    assert_eq!(height(cx), before);
    window.changed(|state| state.unsent = messages, cx);
    assert!(window.found("redundancy-unsent", cx));
    assert_eq!(height(cx), before);
}

/// In a narrow window everything stays inside, and the button keeps its size.
fn has_room(state: RedundancyState, cx: &mut TestAppContext) {
    let window = Window::new(Some(show()), state, true, cx);
    cx.simulate_window_resize(window.handle.into(), gpui_kit::size(gpui_kit::px(480.0), gpui_kit::px(400.0)));
    window.settle(cx);
    cx.update_window(window.handle.into(), |_, window, _| {
        let (bar, button) = (window.find("redundancy-bar").bounds(), window.find("take-over").bounds());
        assert!(bar.contains(&button.origin) && bar.contains(&button.bottom_right()), "{bar:?} {button:?}");
        assert!(button.size.height >= gpui_kit::px(44.0), "{button:?}");
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_narrow_window_has_room_for_the_backups_button(cx: &mut TestAppContext) {
    has_room(following(&show()), cx);
}

#[gpui_kit::test]
fn a_narrow_window_has_room_for_both_ways_back(cx: &mut TestAppContext) {
    has_room(stood_down(), cx);
}

/// The messages that may not have been sent, only once this computer leads.
#[gpui_kit::test]
fn unsent_messages_are_sent_or_dismissed_by_hand(cx: &mut TestAppContext) {
    let view = show();
    let mut state = of_role(RedundancyRole::Backup, Phase::Leading);
    state.unsent = unsent(&view);
    let window = Window::new(Some(view), state, true, cx);
    let top_of = |id: &'static str, cx: &mut TestAppContext| {
        cx.update_window(window.handle.into(), |_, window, _| window.find(id).bounds().top()).unwrap()
    };
    let go = top_of("go", cx);
    window.click("redundancy-unsent", cx);
    window.settle(cx);
    let (list, below) = cx
        .update_window(window.handle.into(), |_, window, _| {
            (window.find("unsent").bounds(), window.find("go").bounds())
        })
        .unwrap();
    assert!(below.top() > go && below.top() >= list.bottom(), "it covers nothing: {list:?} {below:?}");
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
    window.click("redundancy-unsent", cx);
    window.settle(cx);
    assert!(!window.found("unsent-send-all", cx) && top_of("go", cx) == go, "folded");
    window.click("redundancy-unsent", cx);
    window.changed(|state| state.unsent = Arc::default(), cx);
    assert!(!window.found("unsent-send-all", cx) && !window.found("redundancy-unsent", cx));
}

/// Many of them in a small window: they scroll, and the transport stays in it.
#[gpui_kit::test]
fn a_long_list_of_unsent_messages_leaves_the_transport_room(cx: &mut TestAppContext) {
    let view = show();
    let mut state = of_role(RedundancyRole::Backup, Phase::Leading);
    let two = unsent(&view);
    let many = (0..40).map(|i| jq_backend::redundancy::Unsent { id: i, ..two[i as usize % 2].clone() });
    state.unsent = Arc::new(many.collect());
    let window = Window::new(Some(view), state, true, cx);
    cx.simulate_window_resize(window.handle.into(), gpui_kit::size(gpui_kit::px(960.0), gpui_kit::px(600.0)));
    window.settle(cx);
    window.click("redundancy-unsent", cx);
    window.settle(cx);
    cx.update_window(window.handle.into(), |_, window, _| {
        let (list, stop) = (window.find("unsent").bounds(), window.find("stop-all").bounds());
        assert!(stop.top() >= list.bottom() && stop.bottom() <= gpui_kit::px(600.0), "{list:?} {stop:?}");
    })
    .unwrap();
}

/// GO goes to the backend all the same, which refuses it: so the bar can say who is in control.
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
