use std::path::PathBuf;

use jq_backend::redundancy::{
    Answer, Failure, LinkState, Lost, NoFolder, NotReady, Phase, Question, Trouble, VersionInfo,
};
use jq_core::{Action, RedundancyRole};

use super::super::fixtures::*;
use super::super::matter::{Matter, waiting};
use super::super::texts::clock;
use super::*;

const DIALOG: &str = "matter-dialog";

fn trouble(failure: Failure) -> Option<Trouble> {
    Some(Trouble { failure, since: evening(), asks: true })
}

fn on_its_own(view: &View) -> RedundancyState {
    let mut state = following(view);
    (state.phase, state.link) = (Phase::OnItsOwn, LinkState::Lost(Lost::Silent));
    state.lacks = vec![NotReady::NotConnected];
    state.trouble = trouble(Failure::Silent);
    state.unsent = unsent(view);
    state
}

fn versions() -> Option<Question> {
    let version = |changes| VersionInfo { at: 1_798_400_467_000, changes };
    Some(Question::Version { mine: version(0), theirs: version(14), diverged: false })
}

fn waits(window: &Window, cx: &TestAppContext) -> Option<Matter> {
    window.store.read_with(cx, |store, _| waiting(store))
}

#[gpui_kit::test]
fn a_lost_primary_is_asked_about(cx: &mut TestAppContext) {
    let view = show();
    let state = on_its_own(&view);
    let window = Window::new(Some(view), state, true, cx);
    assert!(window.found(DIALOG, cx));
    // GO keys, Esc and a click beside it are no answer.
    for key in ["space", "enter", "escape"] {
        window.press(key, cx);
    }
    let sent = window.sent(cx);
    assert_eq!(sent.calls, []);
    assert!(sent.actions.contains(&Action::Go));
    assert!(window.found(DIALOG, cx));
    window.click("matter-wait", cx);
    window.click("matter-take-over", cx);
    window.click("take-over", cx);
    let take = Call::TakeOver { by_control: false };
    assert_eq!(window.calls(cx), [Call::KeepWaiting, take.clone(), take], "the bar's is in reach, too");
}

#[gpui_kit::test]
fn it_says_what_was_received_what_plays_and_what_was_not_sent(cx: &mut TestAppContext) {
    let view = show();
    let state = on_its_own(&view);
    let window = Window::new(Some(view), state, true, cx);
    let said = cx
        .update_window(window.handle.into(), |_, window, _| {
            window.find("matter-said").label().unwrap().to_owned()
        })
        .unwrap();
    let last = format!("Last received: GO 14, {}", clock(evening()));
    let expected = [&last, "Playing here: 14 “Storm, loop”", "Not sent: 13 “Light desk”, 15 “Strobe”"];
    assert_eq!(said, expected.join(" · "));
}

/// A click that was meant for what was there before answers nothing.
#[gpui_kit::test]
fn a_dialog_that_just_came_takes_no_click(cx: &mut TestAppContext) {
    let view = show();
    let state = following(&view);
    let window = Window::new(Some(view), state, true, cx);
    assert!(!window.found(DIALOG, cx));
    window.arrives(|state| state.trouble = trouble(Failure::ToneGone), cx);
    assert!(window.found(DIALOG, cx));
    window.click("matter-take-over", cx);
    assert_eq!(window.calls(cx), []);
    window.settle(cx);
    window.click("matter-take-over", cx);
    assert_eq!(window.calls(cx).len(), 1);
}

#[gpui_kit::test]
fn it_goes_with_its_reason(cx: &mut TestAppContext) {
    let view = show();
    let state = on_its_own(&view);
    let window = Window::new(Some(view), state, true, cx);
    window.changed(
        |state| {
            (state.trouble, state.phase, state.link) = (None, Phase::Following, LinkState::Connected);
        },
        cx,
    );
    assert!(!window.found(DIALOG, cx));
    // Not asked for, it is only shown.
    window.changed(
        |state| state.trouble = Some(Trouble { failure: Failure::Hangs, since: evening(), asks: false }),
        cx,
    );
    assert!(!window.found(DIALOG, cx));
}

/// Of several the most urgent; what was there before comes again after it.
#[gpui_kit::test]
fn the_most_urgent_is_asked_first(cx: &mut TestAppContext) {
    let view = show();
    let mut state = following(&view);
    state.question = versions();
    let window = Window::new(Some(view), state, false, cx);
    assert!(window.found("matter-theirs", cx));
    window.arrives(|state| state.trouble = trouble(Failure::Crashed), cx);
    assert!(window.found("matter-take-over", cx) || window.found("matter-theirs", cx));
    window.settle(cx);
    window.changed(|state| state.question = None, cx);
    assert!(window.found("matter-take-over", cx));
    window.changed(
        |state| {
            state.trouble = None;
            state.question = versions();
        },
        cx,
    );
    assert!(window.found("matter-theirs", cx));
    window.click("matter-mine", cx);
    window.click("matter-theirs", cx);
    assert_eq!(window.calls(cx), [Call::Answer(Answer::Mine), Call::Answer(Answer::Theirs)]);
}

#[gpui_kit::test]
fn a_restarted_primary_leaves_three_ways(cx: &mut TestAppContext) {
    let view = show();
    let mut state = following(&view);
    state.phase = Phase::OnItsOwn;
    state.lacks = vec![NotReady::PlaysOn];
    state.question = Some(Question::PrimaryRestarted);
    let window = Window::new(Some(view), state, true, cx);
    window.click("matter-follow", cx);
    window.click("matter-take-over", cx);
    let take = Call::TakeOver { by_control: false };
    assert_eq!(window.calls(cx), [Call::Answer(Answer::Follow), take]);
    window.click("matter-wait", cx);
    window.settle(cx);
    assert_eq!(window.calls(cx), [], "waiting is what happens anyway");
    assert!(!window.found(DIALOG, cx));
    assert_eq!(waits(&window, cx), Some(Matter::Restarted));
    window.click("redundancy-question", cx);
    window.settle(cx);
    assert!(window.found(DIALOG, cx));
}

/// Where the show is run no question covers the controls: the bar has a button for it.
#[gpui_kit::test]
fn a_computer_in_control_is_only_asked_when_nothing_runs(cx: &mut TestAppContext) {
    let mut state = primary();
    state.question = versions();
    let window = Window::new(Some(show()), state.clone(), false, cx);
    assert!(!window.found(DIALOG, cx), "in show mode");
    assert_eq!(waits(&window, cx), Some(Matter::Version));
    window.click("redundancy-question", cx);
    window.settle(cx);
    assert!(window.found(DIALOG, cx), "asked for");

    let mut view = show();
    view.settings.show_mode = false;
    let window = Window::new(Some(view.clone()), state.clone(), true, cx);
    assert!(!window.found(DIALOG, cx), "a cue runs");
    let window = Window::new(Some(view), state, false, cx);
    assert!(window.found(DIALOG, cx));
}

/// Opened by the operator it stays while cues run, as after taking control back in the middle of one; what came up by
/// itself goes when one starts.
#[gpui_kit::test]
fn a_question_that_was_opened_stays_while_cues_run(cx: &mut TestAppContext) {
    for show_mode in [true, false] {
        let mut view = show();
        view.settings.show_mode = show_mode;
        let mut state = primary();
        state.question = versions();
        let window = Window::new(Some(view), state, true, cx);
        assert!(!window.found(DIALOG, cx));
        window.click("redundancy-question", cx);
        window.settle(cx);
        window.changed(|state| state.refused += 1, cx);
        assert!(window.found(DIALOG, cx), "show mode: {show_mode}");
        window.click("matter-theirs", cx);
        assert_eq!(window.calls(cx), [Call::Answer(Answer::Theirs)]);
        window.changed(|state| state.question = None, cx);
        assert!(!window.found(DIALOG, cx), "answered");
        // Asked anew, it is not open by itself.
        window.changed(|state| state.question = versions(), cx);
        assert!(!window.found(DIALOG, cx));
    }

    let mut view = show();
    view.settings.show_mode = false;
    let storm = view.show.cues[2].id;
    let mut state = primary();
    state.question = versions();
    let window = Window::new(Some(view), state, false, cx);
    assert!(window.found(DIALOG, cx));
    window.store.update(cx, |store, _| {
        store.state.active = vec![jq_core::ActiveState { cue: storm, ..Default::default() }];
    });
    window.changed(|_| {}, cx);
    assert!(!window.found(DIALOG, cx), "it came by itself");
}

#[gpui_kit::test]
fn the_folder_is_asked_for_and_can_be_put_off(cx: &mut TestAppContext) {
    let window = Window::new(Some(show()), folder_question(), false, cx);
    window.click("matter-accept", cx);
    assert_eq!(window.calls(cx), [Call::AcceptFolder]);
    window.click("dialog-close", cx);
    window.settle(cx);
    assert!(!window.found(DIALOG, cx));
    // The same question, further compared, does not come up again.
    window.changed(|state| state.refused += 1, cx);
    assert!(!window.found(DIALOG, cx));
    window.click("redundancy-question", cx);
    window.settle(cx);
    assert!(window.found(DIALOG, cx));
}

/// It is asked without a show as well: the backup has none before its files are there.
#[gpui_kit::test]
fn a_folder_without_room_cannot_be_used(cx: &mut TestAppContext) {
    let mut state = folder_question();
    {
        let question = state.media.as_mut().unwrap().question.as_mut().unwrap();
        question.error = Some(NoFolder::NoSpace { needed: 9_400_000_000, free: 1_000_000 });
        let trial = question.trial.as_mut().unwrap();
        trial.free = Some(1_000_000);
        assert!(trial.is_short());
    }
    let window = Window::new(None, state, false, cx);
    assert!(window.found(DIALOG, cx));
    window.click("matter-accept", cx);
    assert_eq!(window.calls(cx), []);
    window.click("matter-again", cx);
    assert_eq!(window.calls(cx), [Call::TryFolder(PathBuf::from("/media/shows/winters-tale"))]);
}

/// The bar stays in reach: no dialog lies over it, whatever is open.
#[gpui_kit::test]
fn dialogs_leave_the_bar_free(cx: &mut TestAppContext) {
    let view = show();
    let state = on_its_own(&view);
    let window = Window::new(Some(view), state, true, cx);
    for (width, height) in [(1280.0, 800.0), (640.0, 520.0), (480.0, 420.0)] {
        let size = gpui_kit::size(gpui_kit::px(width), gpui_kit::px(height));
        cx.simulate_window_resize(window.handle.into(), size);
        window.settle(cx);
        cx.update_window(window.handle.into(), |_, window, _| {
            let (bar, dialog) = (window.find("redundancy-bar").bounds(), window.find(DIALOG).bounds());
            assert!(!bar.intersects(&dialog), "{width}: {bar:?} {dialog:?}");
        })
        .unwrap();
    }
}

/// A backup that has taken over is asked nothing while it runs the show.
#[gpui_kit::test]
fn a_takeover_ends_the_question(cx: &mut TestAppContext) {
    let view = show();
    let state = on_its_own(&view);
    let window = Window::new(Some(view), state, true, cx);
    window.changed(
        |state| {
            let unsent = state.unsent.clone();
            *state = of_role(RedundancyRole::Backup, Phase::Leading);
            state.unsent = unsent;
        },
        cx,
    );
    assert!(!window.found(DIALOG, cx));
    assert!(window.found("redundancy-unsent", cx) && !window.found("unsent-send-all", cx));
}
