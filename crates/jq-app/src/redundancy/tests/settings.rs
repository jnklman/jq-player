//! Settings › Redundancy: what acts at once, what is applied, and what asks first.

use gpui_kit::Role;
use gpui_kit::test::TestQueryExt;
use jq_backend::redundancy::{Found, LinkState, PairingError};
use jq_core::{PilotTone, RedundancyRole, RedundancySettings, TakeoverMode};

use super::super::fixtures::*;
use super::*;
use crate::dialogs::DialogKind;
use crate::dialogs::settings::SettingsTab;
use crate::i18n::t;

fn alone() -> RedundancyState {
    of_role(RedundancyRole::Standalone, Default::default())
}

fn open(view: Option<View>, state: RedundancyState, runs: bool, cx: &mut TestAppContext) -> Window {
    let window = Window::new(view, state, runs, cx);
    window.store.update(cx, |store, cx| {
        store.open_dialog(DialogKind::Settings(Some(SettingsTab::Redundancy)), cx);
    });
    window.settle(cx);
    assert!(window.found("settings-panel-redundancy", cx));
    window
}

/// Clicks what is named `name`.
fn choose(window: &Window, name: &str, cx: &mut TestAppContext) {
    let at = cx
        .update_window(window.handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let named = window.find_all_by_label(name);
            named.first().unwrap_or_else(|| panic!("no {name}")).bounds().center()
        })
        .unwrap();
    let mut visual = gpui_kit::VisualTestContext::from_window(window.handle.into(), cx);
    visual.simulate_click(at, gpui_kit::Modifiers::default());
    window.settle(cx);
}

/// The field or button named `name`.
fn named(
    window: &Window,
    name: &str,
    cx: &mut TestAppContext,
) -> gpui_kit::base::test_support::ElementSnapshot {
    cx.update_window(window.handle.into(), |_, window, cx| {
        window.render_frame(cx);
        // Not the row, which has the setting's name as well.
        let named = window.find_all_by_label(name);
        named
            .into_iter()
            .find(|element| element.role() != Some(Role::Group))
            .unwrap_or_else(|| panic!("no {name}"))
    })
    .unwrap()
}

fn set(calls: &[Call]) -> &RedundancySettings {
    let [Call::Set(settings)] = calls else { panic!("{calls:?}") };
    settings
}

/// Redundancy is turned on and a role chosen in the draft: nothing happens before "Apply", which works without a
/// show too.
#[gpui_kit::test]
fn a_role_is_applied_with_the_dialog(cx: &mut TestAppContext) {
    let window = open(None, alone(), false, cx);
    window.click("redundancy-enabled-row", cx);
    window.settle(cx);
    choose(&window, "Backup", cx);
    assert_eq!(window.calls(cx), []);
    window.click("dialog-apply", cx);
    let calls = window.calls(cx);
    assert_eq!(set(&calls).role, RedundancyRole::Backup);
}

/// While redundancy is off the rest is there, disabled, with the role it had last, which turning it on takes again.
#[gpui_kit::test]
fn the_settings_stay_in_view_while_redundancy_is_off(cx: &mut TestAppContext) {
    let window = open(None, alone(), false, cx);
    assert_eq!(named(&window, "Backup", cx).disabled(), Some(true));
    assert_eq!(named(&window, &t!("midi_tab.port"), cx).disabled(), Some(true));
    window.click("redundancy-enabled-row", cx);
    window.settle(cx);
    choose(&window, "Backup", cx);
    window.click("redundancy-enabled-row", cx);
    window.settle(cx);
    assert_eq!(named(&window, &t!("redundancy.tab.primary_address"), cx).disabled(), Some(true));
    window.click("redundancy-search", cx);
    assert_eq!(window.calls(cx), [], "no search while off");
    window.click("redundancy-enabled-row", cx);
    window.settle(cx);
    window.click("dialog-apply", cx);
    let calls = window.calls(cx);
    assert_eq!(set(&calls).role, RedundancyRole::Backup, "the role chosen last");
}

/// This computer's name is applied with the dialog, as the rest is.
#[gpui_kit::test]
fn the_name_is_applied_with_the_dialog(cx: &mut TestAppContext) {
    let window = open(Some(show()), primary(), false, cx);
    crate::testing::type_into_field(window.handle, &t!("redundancy.tab.name"), " Stage left ", cx);
    window.press("enter", cx);
    window.settle(cx);
    assert_eq!(window.calls(cx), [], "not before Apply");
    window.click("dialog-apply", cx);
    window.settle(cx);
    assert_eq!(window.calls(cx), [Call::Rename(Some("Stage left".into()))]);
}

/// While cues run or the other computer is connected another role asks first, and Cancel has the focus.
#[gpui_kit::test]
fn another_role_asks_while_something_depends_on_it(cx: &mut TestAppContext) {
    for (state, runs) in [(alone(), true), (primary(), false)] {
        let mut app = cx.new_app();
        let is_off = state.role == RedundancyRole::Standalone;
        let window = open(Some(show()), state, runs, &mut app);
        if is_off {
            window.click("redundancy-enabled-row", &mut app);
            window.settle(&mut app);
        }
        choose(&window, "Backup", &mut app);
        window.click("dialog-apply", &mut app);
        window.settle(&mut app);
        assert_eq!(window.calls(&app), []);
        assert!(window.found("question", &mut app), "{runs}");
        window.press("enter", &mut app);
        window.settle(&mut app);
        assert_eq!(window.calls(&app), [], "Enter cancels");
        window.click("dialog-apply", &mut app);
        window.settle(&mut app);
        window.click(("answer", 1usize), &mut app);
        let calls = window.calls(&app);
        assert_eq!(set(&calls).role, RedundancyRole::Backup);
    }
}

/// Turning redundancy off is no change of roles: the question says what it does.
#[gpui_kit::test]
fn turning_it_off_asks_whether_to_disconnect(cx: &mut TestAppContext) {
    let cases = [
        (LinkState::Connected, t!("redundancy.tab.disconnect_now")),
        (LinkState::Listening, t!("redundancy.tab.turn_off_now")),
    ];
    for (link, answer) in cases {
        let mut app = cx.new_app();
        let state = RedundancyState { link, ..primary() };
        let window = open(Some(show()), state, true, &mut app);
        window.click("redundancy-enabled-row", &mut app);
        window.settle(&mut app);
        window.click("dialog-apply", &mut app);
        window.settle(&mut app);
        assert_eq!(window.calls(&app), []);
        choose(&window, &answer, &mut app);
        let calls = window.calls(&app);
        assert_eq!(set(&calls).role, RedundancyRole::Standalone);
    }
}

/// Another port or address cuts the other computer off as another role does.
#[gpui_kit::test]
fn another_connection_asks_while_there_is_one(cx: &mut TestAppContext) {
    for is_connected in [true, false] {
        let mut app = cx.new_app();
        let mut state = primary();
        if !is_connected {
            state.link = LinkState::Listening;
        }
        let window = open(Some(show()), state, false, &mut app);
        testing::type_into_field(window.handle, &t!("midi_tab.port"), "47651", &mut app);
        window.click("dialog-apply", &mut app);
        window.settle(&mut app);
        assert_eq!(window.found("question", &mut app), is_connected);
        if is_connected {
            assert_eq!(window.calls(&app), []);
            window.click(("answer", 1usize), &mut app);
        }
        let calls = window.calls(&app);
        assert_eq!(set(&calls).port, 47_651);
    }
}

#[gpui_kit::test]
fn the_takeover_mode_needs_no_question(cx: &mut TestAppContext) {
    let view = show();
    let state = following(&view);
    let window = open(Some(view), state, true, cx);
    choose(&window, &t!("redundancy.tab.automatic"), cx);
    window.click("dialog-apply", cx);
    let calls = window.calls(cx);
    assert_eq!(set(&calls).takeover, TakeoverMode::Automatic);
}

/// The code is shown at once and hidden again when the tab is left.
#[gpui_kit::test]
fn the_primary_shows_its_code_as_long_as_the_tab_is_open(cx: &mut TestAppContext) {
    let mut state = primary();
    (state.paired, state.peer, state.link) = (false, None, LinkState::Listening);
    let window = open(Some(show()), state, false, cx);
    window.click("redundancy-code", cx);
    assert_eq!(window.calls(cx), [Call::ShowCode(true)]);
    window.changed(|state| state.pairing_code = Some("4821 7730".into()), cx);
    window.click("dialog-close", cx);
    window.settle(cx);
    assert_eq!(window.calls(cx), [Call::ShowCode(false)]);
}

/// Search, choose, apply, pair: a chosen address has to be applied before a code goes there.
#[gpui_kit::test]
fn the_backup_finds_the_primary_and_pairs(cx: &mut TestAppContext) {
    let mut state = of_role(RedundancyRole::Backup, jq_backend::redundancy::Phase::Preparing);
    (state.paired, state.peer, state.link) = (false, None, LinkState::Off);
    state.settings.address = None;
    let window = open(None, state, false, cx);
    let address = t!("redundancy.tab.primary_address");
    assert_eq!(named(&window, &address, cx).placeholder().unwrap_or_default(), "", "no address made up");
    window.click("redundancy-search", cx);
    assert_eq!(window.calls(cx), [Call::Search(true)]);
    let found = Found {
        machine: "m".into(),
        name: "FOH-1".into(),
        address: "192.168.10.2".parse().unwrap(),
        port: 50_000,
        version: env!("CARGO_PKG_VERSION").into(),
    };
    window.changed(|state| state.found = vec![found], cx);
    window.click(("redundancy-found", 0usize), cx);
    assert_eq!(window.calls(cx), [Call::Search(false)]);
    window.click("dialog-apply", cx);
    let calls = window.calls(cx);
    let settings = set(&calls).clone();
    assert_eq!((settings.address.as_deref(), settings.address_port), (Some("192.168.10.2"), 50_000));

    window.changed(|state| state.settings = settings, cx);
    testing::type_into_field(window.handle, &t!("redundancy.tab.code"), "48217730", cx);
    window.click("redundancy-pair", cx);
    assert_eq!(window.calls(cx), [Call::Pair("48217730".into())]);
    window.changed(|state| state.pairing_error = Some(PairingError::WrongCode { left: 3 }), cx);
}

#[gpui_kit::test]
fn removing_the_other_computer_asks(cx: &mut TestAppContext) {
    let window = open(Some(show()), primary(), false, cx);
    window.click("redundancy-unpair", cx);
    window.settle(cx);
    assert_eq!(window.calls(cx), []);
    window.click(("answer", 1usize), cx);
    assert_eq!(window.calls(cx), [Call::Unpair]);
}

/// What the other parts of the dialog hold is not thrown away when the backend changes these settings meanwhile, nor
/// when the backup gets another show.
#[gpui_kit::test]
fn the_tab_stays_open_when_the_show_changes(cx: &mut TestAppContext) {
    let view = show();
    let state = following(&view);
    let window = open(Some(view), state, false, cx);
    choose(&window, &t!("redundancy.tab.manual"), cx);
    window.store.update(cx, |store, cx| {
        store.set_show(Some(model(show(), true)), cx);
        cx.notify();
    });
    window.settle(cx);
    assert!(window.found("settings-panel-redundancy", cx));
    window.click("dialog-apply", cx);
    let calls = window.calls(cx);
    assert_eq!(set(&calls).takeover, TakeoverMode::Manual, "kept");
}

/// The tone's channel is marked where busses are routed.
#[gpui_kit::test]
fn the_tones_channel_is_marked_in_the_matrix(cx: &mut TestAppContext) {
    let mut view = show();
    view.settings.show_mode = false;
    view.settings.channels = Some(8);
    view.show.busses = vec![jq_show::Bus::new(jq_show::Bus::MAIN, "Main")];
    let mut state = primary();
    state.settings.tone = PilotTone { on: true, channel: Some(8), ..PilotTone::default() };
    let window = Window::new(Some(view), state, false, cx);
    window.store.update(cx, |store, cx| {
        store.open_dialog(DialogKind::Settings(Some(SettingsTab::Routing)), cx);
    });
    window.settle(cx);
    let label = |id: &'static str, cx: &mut TestAppContext| {
        cx.update_window(window.handle.into(), |_, window, _| {
            window.find(ElementId::Name(id.into())).label().unwrap().to_owned()
        })
        .unwrap()
    };
    let note = t!("routing.is_tone");
    assert!(label("matrix-0-8", cx).contains(&note), "{}", label("matrix-0-8", cx));
    assert!(!label("matrix-0-7", cx).contains(&note));
}
