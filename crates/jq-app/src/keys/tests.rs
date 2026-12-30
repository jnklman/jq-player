use jq_core::keys::default_keys;
use jq_show::{BoardButton, BoardPage, Cell, Cue, CueKind, WaitCue};

use super::chord::code_of_name;
use super::names::key_label;
use super::*;

static NO_SHOW: std::sync::LazyLock<Show> = std::sync::LazyLock::new(Show::default);

fn situation<'a>(mode: Mode, focused: Focused, keys: &'a [KeyBinding]) -> Situation<'a> {
    Situation {
        mode,
        focused,
        keys,
        show: &NO_SHOW,
        selected: None,
        has_selection: false,
        on_board: false,
        noting: false,
        blank: false,
        in_dialog: false,
        dialog_undo: false,
        player: false,
    }
}

fn key(key: &'static str, mode: Mode, focused: Focused) -> Option<Key> {
    global_key(&press(key), &situation(mode, focused, &default_keys()))
}

fn action(name: &'static str, mode: Mode, focused: Focused) -> Option<Action> {
    match key(name, mode, focused) {
        Some(Key::Act(action)) => Some(action),
        _ => None,
    }
}

/// A press whose physical key is not known: matched by GPUI's name.
fn press(name: &'static str) -> Press {
    Press { keystroke: Keystroke::parse(name).unwrap(), physical: None }
}

fn bind(chord: Chord, action: ControlAction) -> KeyBinding {
    KeyBinding { chord, action }
}

/// A held key goes on doing the same on the remote page.
#[test]
fn the_page_repeats_the_same_actions() {
    let page = include_str!("../../../../remote/src/keys.ts");
    let actions = |list: &str| -> Vec<ControlAction> {
        let (_, after) = page.split_once(list).unwrap();
        let (names, _) = after.split_once(']').unwrap();
        let names = names.split('\'').skip(1).step_by(2);
        names.map(|name| serde_json::from_value(name.into()).unwrap()).collect()
    };
    let mut repeated = actions("REMOTE_ACTIONS = [");
    repeated.retain(|action| repeating(*action));
    assert_eq!(actions("REPEATING: readonly RemoteAction[] = ["), repeated);
}

#[test]
fn the_shows_own_keys_work_from_fields_and_not_behind_dialogs() {
    assert_eq!(key("ctrl-s", Mode::Edit, Focused::TextField), Some(Key::Save));
    assert_eq!(key("ctrl-s", Mode::Show, Focused::Control), Some(Key::Save));
    assert_eq!(key("ctrl-shift-s", Mode::Edit, Focused::Control), Some(Key::SaveAs));
    assert_eq!(key("ctrl-n", Mode::Edit, Focused::TextField), Some(Key::NewShow));
    assert_eq!(key("ctrl-o", Mode::Show, Focused::Control), Some(Key::OpenShow));
    assert_eq!(key("ctrl-w", Mode::Edit, Focused::TextField), Some(Key::CloseShow));
    assert_eq!(key("ctrl-w", Mode::Show, Focused::Control), Some(Key::CloseShow));
    assert_eq!(key("ctrl-alt-s", Mode::Edit, Focused::TextField), None, "AltGr types");
    assert_eq!(key("ctrl-f", Mode::Edit, Focused::TextField), Some(Key::Find));
    let mut in_dialog = situation(Mode::Edit, Focused::Control, &[]);
    in_dialog.in_dialog = true;
    let take = |name| global_key(&press(name), &in_dialog);
    assert_eq!(take("ctrl-f"), None, "the settings' search");
    assert_eq!(take("ctrl-o"), Some(Key::Nothing));
    assert_eq!(take("ctrl-n"), Some(Key::Nothing));
    assert_eq!(take("ctrl-w"), Some(Key::Nothing));
    assert_eq!(take("ctrl-s"), Some(Key::Save));
}

#[test]
fn go_panic_and_the_list_keys() {
    assert_eq!(action("space", Mode::Edit, Focused::Control), Some(Action::Go));
    assert_eq!(action("escape", Mode::Edit, Focused::Control), Some(Action::Panic));
    assert_eq!(action("shift-escape", Mode::Show, Focused::Control), Some(Action::Panic));
    assert_eq!(key("down", Mode::Show, Focused::Control), Some(Key::Move(Move::By(1), false)));
    assert_eq!(key("shift-up", Mode::Edit, Focused::Control), Some(Key::Move(Move::By(-1), true)));
    assert_eq!(key("shift-up", Mode::Show, Focused::Control), Some(Key::Move(Move::By(-1), true)));
    assert_eq!(key("home", Mode::Show, Focused::Control), Some(Key::Move(Move::Start, false)));
    assert_eq!(key("ctrl-down", Mode::Show, Focused::Control), Some(Key::Move(Move::NextScene, false)));
    assert_eq!(key("ctrl-space", Mode::Show, Focused::Control), None);
    assert_eq!(key("enter", Mode::Show, Focused::Control), None);
}

/// Left and Right open and close the selected group, unless a key binding has them; nothing without a selection.
#[test]
fn left_and_right_open_and_close_groups() {
    let mut now = situation(Mode::Show, Focused::Control, &[]);
    assert_eq!(global_key(&press("right"), &now), None, "nothing selected");
    now.selected = Some(CueId::new());
    assert_eq!(global_key(&press("right"), &now), Some(Key::OpenGroup(true)));
    assert_eq!(global_key(&press("left"), &now), Some(Key::OpenGroup(false)));
    let keys = [bind(Chord::new("ArrowLeft", ""), ControlAction::StopAll)];
    now.keys = &keys;
    assert_eq!(global_key(&press("left"), &now), Some(Key::OpenGroup(false)), "a fixed key, never bound");
}

#[test]
fn the_bound_transport_keys() {
    assert_eq!(action("f", Mode::Show, Focused::Control), Some(Action::FadeAll));
    assert_eq!(action("pause", Mode::Show, Focused::Control), Some(Action::TogglePauseAll));
    assert_eq!(action("shift-f", Mode::Show, Focused::Control), None);
    let keys = [
        bind(Chord::new("F12", ""), ControlAction::StopAll),
        bind(Chord::new("KeyP", "p").ctrl().shift(), ControlAction::PauseAll),
        bind(Chord::new("Digit1", "1"), ControlAction::ResumeAll),
    ];
    let take = |name| global_key(&press(name), &situation(Mode::Show, Focused::Control, &keys));
    assert_eq!(take("f12"), Some(Key::Act(Action::StopAll)));
    assert_eq!(take("ctrl-shift-p"), Some(Key::Act(Action::PauseAll)));
    assert_eq!(take("1"), Some(Key::Act(Action::ResumeAll)));
    assert_eq!(take("space"), None, "GO only where it is bound");
}

#[test]
fn actions_on_the_selected_cue() {
    let mut keys = default_keys();
    keys.push(bind(Chord::new("KeyV", "v"), ControlAction::VolumeUp));
    let cue = CueId::new();
    let take = |name, selected| {
        let now = Situation {
            selected,
            has_selection: selected.is_some(),
            ..situation(Mode::Show, Focused::Control, &keys)
        };
        global_key(&press(name), &now)
    };
    assert_eq!(take("k", None), None, "nothing to act on");
    assert_eq!(take("k", Some(cue)), Some(Key::Selected(ControlAction::TogglePauseCue)));
    assert_eq!(take("v", Some(cue)), Some(Key::Selected(ControlAction::VolumeUp)));
    assert_eq!(take("delete", Some(cue)), Some(Key::Selected(ControlAction::StopCue)));
    assert_eq!(take("ctrl-g", None), Some(Key::FocusGoto));
    // A load at a time only for a cue of the main list, not for one that is elsewhere.
    let listed = jq_show::Cue::new(jq_show::CueKind::Wait(jq_show::WaitCue { duration: 1.0 }));
    let id = listed.id;
    let show = Show { cues: vec![listed], ..Show::default() };
    let keys = [bind(Chord::new("F5", ""), ControlAction::LoadAtCue)];
    let load = |selected| {
        let now = Situation { selected, show: &show, ..situation(Mode::Show, Focused::Control, &keys) };
        global_key(&press("f5"), &now)
    };
    assert_eq!((load(Some(id)), load(Some(cue)), load(None)), (Some(Key::LoadAt(id)), None, None));
    assert_eq!(take("menu", Some(cue)), Some(Key::CueMenu));
}

/// A held key goes on stepping (playhead, scenes, soundboard pages, levels, undo), but starts, stops and jumps once.
#[test]
fn held_keys_repeat_only_steps() {
    use ControlAction as C;
    let cue = CueId::new();
    let repeats = |action| {
        let keys = [bind(Chord::new("F5", ""), action)];
        let now = Situation { selected: Some(cue), ..situation(Mode::Show, Focused::Control, &keys) };
        global_key(&press("f5"), &now).unwrap().repeats()
    };
    for action in
        [C::PlayheadNext, C::PlayheadPrev, C::SceneNext, C::ScenePrev, C::PageNext, C::PagePrev, C::VolumeUp]
    {
        assert!(repeats(action), "{action:?}");
    }
    for action in [C::Go, C::Panic, C::Oops, C::StopCue, C::NextItem, C::JumpForward, C::TogglePauseAll] {
        assert!(!repeats(action), "{action:?}");
    }
    assert!(Key::Undo.repeats() && Key::Redo.repeats() && Key::Move(Move::By(1), false).repeats());
    assert!(!Key::Delete.repeats() && !Key::Paste(false).repeats() && !Key::Duplicate(false).repeats());
}

/// In show mode Space is typed into the field that finds a cue and a flag's note; a GO key that types nothing still
/// GOes, and so does Space on the field's buttons or in another field.
#[test]
fn space_is_typed_into_the_find_and_note_fields() {
    let mut keys = default_keys();
    keys.push(bind(Chord::new("F5", ""), ControlAction::Go));
    let take = |name, focused, noting| {
        global_key(&press(name), &Situation { noting, ..situation(Mode::Show, focused, &keys) })
    };
    let go = Some(Key::Act(Action::Go));
    assert_eq!(take("space", Focused::TextField, true), None);
    assert_eq!(take("f5", Focused::TextField, true), go);
    assert_eq!(take("escape", Focused::TextField, true), Some(Key::Act(Action::Panic)));
    assert_eq!(take("space", Focused::Control, true), go);
    assert_eq!(take("space", Focused::TextField, false), go);
    // The command line with nothing typed: Space GOes, a GO on a letter is typed.
    keys.push(bind(Chord::new("KeyG", "g"), ControlAction::Go));
    let blank = |name, mode| {
        let now = Situation { noting: true, blank: true, ..situation(mode, Focused::TextField, &keys) };
        global_key(&press(name), &now)
    };
    assert_eq!(blank("space", Mode::Show), go);
    assert_eq!(blank("g", Mode::Show), None);
    assert_eq!(blank("space", Mode::Edit), None);
}

/// Ctrl+D duplicates while editing, Ctrl+Left and Right close and open all groups, Ctrl+comma opens the settings
/// (from a field too); none of them behind a dialog.
#[test]
fn the_fixed_ctrl_keys_of_the_list_and_the_settings() {
    let keys = default_keys();
    let take = |name, mode, focused, has_selection, in_dialog| {
        let now = Situation { has_selection, in_dialog, ..situation(mode, focused, &keys) };
        global_key(&press(name), &now)
    };
    let (control, field) = (Focused::Control, Focused::TextField);
    assert_eq!(take("ctrl-d", Mode::Edit, control, true, false), Some(Key::Duplicate(false)));
    assert_eq!(take("ctrl-shift-d", Mode::Edit, control, true, false), Some(Key::Duplicate(true)));
    assert_eq!(take("ctrl-shift-d", Mode::Edit, control, true, true), None);
    assert_eq!(take("ctrl-shift-d", Mode::Show, control, true, false), None);
    assert_eq!(take("ctrl-d", Mode::Edit, control, false, false), None);
    assert_eq!(take("ctrl-d", Mode::Edit, field, true, false), None);
    assert_eq!(take("ctrl-d", Mode::Show, control, true, false), None);
    for mode in [Mode::Edit, Mode::Show] {
        assert_eq!(take("ctrl-right", mode, control, false, false), Some(Key::OpenGroups(true)));
        assert_eq!(take("ctrl-left", mode, control, false, false), Some(Key::OpenGroups(false)));
        assert_eq!(take("ctrl-left", mode, field, false, false), None, "moves by words");
        assert_eq!(take("ctrl-,", mode, field, false, false), Some(Key::OpenSettings));
    }
    for name in ["ctrl-d", "ctrl-right", "ctrl-left", "ctrl-,"] {
        assert_eq!(take(name, Mode::Edit, control, true, true), None, "{name}");
    }
}

/// The UI's own actions: arming only while editing, flagging in both modes, each with a selection; none but full
/// screen behind a dialog, and only the window's from a text field, where the key types nothing.
#[test]
fn the_uis_own_actions() {
    use ControlAction as C;
    let mut keys = default_keys();
    let take = |keys: &[KeyBinding], name, mode, focused, selected: bool, in_dialog| {
        let now = Situation {
            selected: selected.then(CueId::new),
            has_selection: selected,
            in_dialog,
            ..situation(mode, focused, keys)
        };
        match global_key(&press(name), &now) {
            Some(Key::Ui(action)) => Some(action),
            _ => None,
        }
    };
    let (edit, show) = (Mode::Edit, Mode::Show);
    let (control, field) = (Focused::Control, Focused::TextField);
    assert_eq!(take(&keys, "d", edit, control, true, false), Some(C::ToggleArmed));
    assert_eq!(take(&keys, "d", edit, control, false, false), None);
    assert_eq!(take(&keys, "d", edit, field, true, false), None, "typed");
    assert_eq!(take(&keys, "d", show, control, true, false), None);
    for mode in [edit, show] {
        assert_eq!(take(&keys, "ctrl-m", mode, control, true, false), Some(C::ToggleFlag));
        assert_eq!(take(&keys, "ctrl-m", mode, control, false, false), None);
    }
    assert_eq!(take(&keys, "ctrl-j", show, control, true, false), Some(C::JumpToTarget));
    assert_eq!(take(&keys, "ctrl-i", edit, control, false, false), Some(C::ToggleInspector));
    assert_eq!(take(&keys, "ctrl-i", edit, field, false, false), None, "italic");
    for focused in [control, field] {
        assert_eq!(take(&keys, "ctrl-e", edit, focused, false, false), Some(C::ToggleMode));
        assert_eq!(take(&keys, "ctrl-e", show, focused, false, false), Some(C::ToggleMode));
        assert_eq!(take(&keys, "ctrl-e", edit, focused, false, true), None, "a dialog is open");
        assert_eq!(take(&keys, "f11", edit, focused, false, true), Some(C::FullScreen));
    }
    assert_eq!(take(&keys, "ctrl-b", edit, control, false, true), None);
    keys.push(bind(Chord::new("KeyM", "m"), C::ToggleMode));
    assert_eq!(take(&keys, "m", edit, control, false, false), Some(C::ToggleMode));
    assert_eq!(take(&keys, "m", edit, field, false, false), None, "typed");
}

/// The Menu key and Shift+F10 open the cue list's context menu in both modes, not behind a dialog; plain F10 does
/// not.
#[test]
fn the_context_menu_keys() {
    let keys = default_keys();
    for mode in [Mode::Edit, Mode::Show] {
        let take = |name, in_dialog| {
            let now = Situation { in_dialog, ..situation(mode, Focused::Control, &keys) };
            global_key(&press(name), &now)
        };
        assert_eq!(take("menu", false), Some(Key::CueMenu));
        assert_eq!(take("shift-menu", false), Some(Key::CueMenu));
        assert_eq!(take("shift-f10", false), Some(Key::CueMenu));
        assert_eq!(take("f10", false), None);
        assert_eq!(take("menu", true), None);
    }
}

#[test]
fn the_edit_shortcuts() {
    let keys = default_keys();
    let take = |name, has_selection| {
        let now = Situation { has_selection, ..situation(Mode::Edit, Focused::Control, &keys) };
        global_key(&press(name), &now)
    };
    assert_eq!(take("ctrl-z", false), Some(Key::Undo));
    assert_eq!(take("ctrl-shift-z", false), Some(Key::Redo));
    assert_eq!(take("ctrl-y", false), Some(Key::Redo));
    assert_eq!(take("ctrl-c", false), None);
    assert_eq!(take("ctrl-c", true), Some(Key::Copy));
    assert_eq!(take("ctrl-x", true), Some(Key::Cut));
    assert_eq!(take("ctrl-shift-v", false), Some(Key::Paste(true)));
    assert_eq!(take("ctrl-a", false), Some(Key::SelectAll));
    assert_eq!(take("delete", false), None);
    assert_eq!(take("delete", true), Some(Key::Delete));
    let show = situation(Mode::Show, Focused::Control, &keys);
    assert_eq!(global_key(&press("ctrl-z"), &show), None, "not in show mode");
    assert_eq!(global_key(&press("ctrl-a"), &show), Some(Key::SelectAll), "in both modes");
    assert_eq!(key("ctrl-a", Mode::Show, Focused::TextField), None, "the field's own");
}

#[test]
fn a_text_field_keeps_its_keys_but_not_go_in_show_mode() {
    assert_eq!(key("space", Mode::Edit, Focused::TextField), None);
    assert_eq!(key("down", Mode::Edit, Focused::TextField), None);
    assert_eq!(key("ctrl-a", Mode::Edit, Focused::TextField), None);
    assert_eq!(action("escape", Mode::Edit, Focused::TextField), Some(Action::Panic));
    assert_eq!(action("space", Mode::Show, Focused::TextField), Some(Action::Go));
    assert_eq!(key("f", Mode::Show, Focused::TextField), None);
    assert_eq!(key("down", Mode::Show, Focused::TextField), None);
}

/// Behind a dialog the list's keys, the clipboard and "Go to" do nothing; GO, panic and the transport keys still
/// act. A dialog's control reached with Tab keeps Space in edit mode, not in show mode, and never Esc.
#[test]
fn keys_behind_a_dialog() {
    let mut keys = default_keys();
    keys.push(bind(Chord::new("KeyG", "g").ctrl(), ControlAction::FocusGoto));
    let take = |name, mode, focused| {
        let now = Situation { in_dialog: true, has_selection: true, ..situation(mode, focused, &keys) };
        global_key(&press(name), &now)
    };
    for name in ["down", "home", "ctrl-up", "delete", "ctrl-a", "ctrl-c", "ctrl-v", "ctrl-z", "ctrl-g"] {
        assert_eq!(take(name, Mode::Edit, Focused::Control), None, "{name}");
    }
    assert_eq!(take("space", Mode::Edit, Focused::Control), Some(Key::Act(Action::Go)));
    assert_eq!(take("f", Mode::Edit, Focused::Control), Some(Key::Act(Action::FadeAll)));
    assert_eq!(take("space", Mode::Edit, Focused::Tabbed), None, "the button clicks");
    assert_eq!(take("f", Mode::Show, Focused::Tabbed), None);
    assert_eq!(take("space", Mode::Show, Focused::Tabbed), Some(Key::Act(Action::Go)));
    assert_eq!(take("escape", Mode::Edit, Focused::Tabbed), Some(Key::Act(Action::Panic)));
}

/// The waveform dialog: I, O, M and T set its times while editing; Space plays (not from a field, nor from a control
/// reached with Tab while editing; GO wins in show mode), Ctrl+Z/Y step through its draft.
#[test]
fn the_waveform_dialog_takes_space_and_undo() {
    let keys = default_keys();
    let take = |name, mode, focused| {
        let now =
            Situation { in_dialog: true, dialog_undo: true, player: true, ..situation(mode, focused, &keys) };
        global_key(&press(name), &now)
    };
    let play = Some(Key::Player(PlayerKey::Play));
    assert_eq!(take("space", Mode::Edit, Focused::Control), play);
    assert_eq!(take("shift-space", Mode::Edit, Focused::Control), play);
    assert_eq!(take("i", Mode::Edit, Focused::Control), Some(Key::Player(PlayerKey::Start)));
    assert_eq!(take("shift-o", Mode::Edit, Focused::Control), Some(Key::Player(PlayerKey::End)));
    assert_eq!(take("m", Mode::Edit, Focused::Control), Some(Key::Player(PlayerKey::Mark)));
    assert_eq!(take("t", Mode::Edit, Focused::Control), Some(Key::Player(PlayerKey::Trigger)));
    assert_eq!(take("t", Mode::Edit, Focused::TextField), None);
    assert_eq!(take("t", Mode::Show, Focused::Control), None);
    assert_eq!(take("m", Mode::Edit, Focused::TextField), None);
    assert_eq!(take("m", Mode::Show, Focused::Control), None, "nothing to set in show mode");
    assert_eq!(take("space", Mode::Edit, Focused::Tabbed), None);
    assert_eq!(take("space", Mode::Edit, Focused::TextField), None);
    assert_eq!(take("ctrl-space", Mode::Edit, Focused::Control), None);
    assert_eq!(take("space", Mode::Show, Focused::Control), Some(Key::Act(Action::Go)), "GO wins");
    assert_eq!(take("ctrl-z", Mode::Edit, Focused::Control), Some(Key::Undo));
    assert_eq!(take("ctrl-y", Mode::Edit, Focused::Control), Some(Key::Redo));
    assert_eq!(take("ctrl-c", Mode::Edit, Focused::Control), None);
    assert_eq!(take("f", Mode::Edit, Focused::Control), Some(Key::Act(Action::FadeAll)));
    // What is selected: also from the blocks reached with Tab, never in show mode nor from a field.
    let player = |key| Some(Key::Player(key));
    assert_eq!(take("s", Mode::Edit, Focused::Control), player(PlayerKey::Split));
    assert_eq!(take("v", Mode::Edit, Focused::Tabbed), player(PlayerKey::Vamp));
    assert_eq!(take("v", Mode::Show, Focused::Control), None);
    assert_eq!(take("v", Mode::Edit, Focused::TextField), None);
    assert_eq!(take("ctrl-v", Mode::Edit, Focused::Control), None);
    assert_eq!(take("delete", Mode::Edit, Focused::Tabbed), player(PlayerKey::Remove));
    assert_eq!(take("ctrl-d", Mode::Edit, Focused::Tabbed), player(PlayerKey::Duplicate));
    assert_eq!(take("alt-left", Mode::Edit, Focused::Control), player(PlayerKey::Earlier));
    assert_eq!(take("alt-right", Mode::Edit, Focused::Tabbed), player(PlayerKey::Later));
    assert_eq!(take("ctrl-alt-d", Mode::Edit, Focused::Control), None);
    assert_eq!(take("ctrl-d", Mode::Show, Focused::Control), None);
    assert_eq!(take("delete", Mode::Show, Focused::Control), None);
    assert_eq!(take("delete", Mode::Edit, Focused::TextField), None);
    assert_eq!(take("alt-left", Mode::Edit, Focused::TextField), None);
}

/// Hotkeys come after everything bound and the list's keys; not from a text field or a dialog's control reached
/// with Tab, but behind a dialog; several cues with the same key all start.
#[test]
fn cue_hotkeys() {
    let keys = default_keys();
    let cue =
        |chord: Option<Chord>| Cue { hotkey: chord, ..Cue::new(CueKind::Wait(WaitCue { duration: 1.0 })) };
    let cues = vec![
        cue(Some(Chord::new("KeyR", "r"))),
        cue(Some(Chord::new("F5", "").shift())),
        cue(Some(Chord::new("KeyR", "r"))),
        cue(None),
        // A bound key (FADE ALL) is never a hotkey.
        cue(Some(Chord::new("KeyF", "f"))),
    ];
    let show = Show { cues, ..Show::default() };
    let take = |name, mode, focused, in_dialog| {
        let now = Situation { show: &show, in_dialog, ..situation(mode, focused, &keys) };
        global_key(&press(name), &now)
    };
    assert_eq!(take("r", Mode::Show, Focused::Control, false), Some(Key::Hotkey));
    assert_eq!(take("r", Mode::Edit, Focused::Control, true), Some(Key::Hotkey));
    assert_eq!(take("shift-f5", Mode::Show, Focused::Control, false), Some(Key::Hotkey));
    assert_eq!(take("f5", Mode::Show, Focused::Control, false), None);
    assert_eq!(take("shift-r", Mode::Show, Focused::Control, false), None);
    assert_eq!(take("r", Mode::Show, Focused::TextField, false), None);
    assert_eq!(take("r", Mode::Edit, Focused::Tabbed, true), None);
    assert_eq!(take("f", Mode::Show, Focused::Control, false), Some(Key::Act(Action::FadeAll)));
    let started = hotkeys(&show, &press("r"));
    assert_eq!(started.cues, [(show.cues[0].id, false), (show.cues[2].id, false)]);
    assert_eq!(started.page, None);
}

/// A button's key starts its cue, its own or the list's, and a page's key opens it.
#[test]
fn soundboard_hotkeys() {
    let wait = || Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
    let key = |code: &str| Some(Chord::new(code, ""));
    let held = Cue { hotkey: key("KeyR"), release_trigger: true, ..wait() };
    let listed = Cue { hotkey: key("KeyT"), ..wait() };
    let mut page = BoardPage::new("Stings".into());
    page.hotkey = key("KeyR");
    let mut link = BoardButton::link(Cell::new(1, 0), listed.id);
    let jq_show::ButtonContent::Link(content) = &mut link.content else { unreachable!() };
    content.hotkey = key("KeyT");
    let mut fade = BoardButton::action(Cell::new(2, 0), jq_show::BoardAction::FadeAll);
    let jq_show::ButtonContent::Action(content) = &mut fade.content else { unreachable!() };
    content.hotkey = key("KeyR");
    page.buttons = vec![BoardButton::own(Cell::new(0, 0), held.clone()), link, fade];
    let id = page.id;
    let show = Show { cues: vec![listed.clone()], soundboard: vec![page], ..Show::default() };
    assert_eq!(
        hotkeys(&show, &press("r")),
        Hotkeys { actions: vec![Action::FadeAll], cues: vec![(held.id, true)], page: Some(id) },
        "its own cue, the action and the page"
    );
    assert_eq!(hotkeys(&show, &press("t")).cues, [(listed.id, false)], "the same cue only once");
    let now = Situation { show: &show, ..situation(Mode::Show, Focused::Control, &[]) };
    assert_eq!(global_key(&press("t"), &now), Some(Key::Hotkey));
}

/// With something of the soundboard selected, the arrows move that selection; not behind a dialog.
#[test]
fn the_arrows_on_the_soundboard() {
    let take = |name, on_board, in_dialog| {
        let now = Situation { on_board, in_dialog, ..situation(Mode::Edit, Focused::Control, &[]) };
        global_key(&press(name), &now)
    };
    assert_eq!(take("left", true, false), Some(Key::OnBoard(-1, 0)));
    assert_eq!(take("down", true, false), Some(Key::OnBoard(0, 1)));
    assert_eq!(take("left", false, false), None);
    assert_eq!(take("down", false, false), Some(Key::Move(Move::By(1), false)));
    assert_eq!(take("down", true, true), None);
}

#[test]
fn a_press_becomes_a_chord_that_matches_it() {
    let chord = |name| chord_of(&press(name)).unwrap();
    let f5 = chord("ctrl-shift-f5");
    assert_eq!((f5.code.as_str(), f5.ctrl, f5.shift, f5.alt), ("F5", true, true, false));
    assert_eq!((chord("space").code.as_str(), chord("space").label.as_str()), ("Space", " "));
    assert_eq!(chord("up").code, "ArrowUp");
    assert_eq!((chord("k").code.as_str(), chord("k").label.as_str()), ("KeyK", "k"));
    for name in ["ctrl-shift-f5", "space", "up", "delete", "alt-k", "1", "pause", "scrolllock"] {
        assert!(matches(&chord(name), &press(name)), "{name}");
    }
    assert_eq!(key_parts(&f5), [t!("key.ctrl"), t!("key.shift"), "F5".to_owned()]);
    assert_eq!(code_of_name("f13").as_deref(), Some("F13"));
    assert_eq!(code_of_name("scrolllock").as_deref(), Some("ScrollLock"));
    assert_eq!(code_of_name("ü"), None);
}

/// A press with its physical key, as the platform tells it.
fn physical(name: &'static str, key_char: Option<&str>, code: &'static str) -> Press {
    let mut keystroke = Keystroke::parse(name).unwrap();
    keystroke.key_char = key_char.map(str::to_owned);
    let modifiers = keystroke.modifiers;
    Press { keystroke, physical: Some(PhysicalKey { code, modifiers }) }
}

/// With the physical key a chord is recorded and matched by its code: the numpad's keys are not the top row's,
/// Numpad Enter is not Enter, a German Z is `KeyY` with "z" as its label.
#[test]
fn chords_by_the_physical_key() {
    let num_1 = physical("1", Some("1"), "Numpad1");
    let one = chord_of(&num_1).unwrap();
    assert_eq!((one.code.as_str(), one.label.as_str(), key_label(&one).as_str()), ("Numpad1", "1", "Num 1"));
    assert!(matches(&one, &num_1));
    assert!(!matches(&one, &physical("1", Some("1"), "Digit1")));
    assert!(!matches(&Chord::new("Digit1", "1"), &num_1));
    let numpad_enter = chord_of(&physical("enter", None, "NumpadEnter")).unwrap();
    assert_eq!(
        (numpad_enter.code.as_str(), key_label(&numpad_enter)),
        ("NumpadEnter", t!("key.numpad_enter"))
    );
    assert!(!matches(&numpad_enter, &physical("enter", None, "Enter")));
    assert!(!matches(&Chord::new("Enter", "Enter"), &physical("enter", None, "NumpadEnter")));
    let german_z = physical("z", Some("z"), "KeyY");
    let z = chord_of(&german_z).unwrap();
    assert_eq!((z.code.as_str(), z.label.as_str(), key_label(&z).as_str()), ("KeyY", "z", "Z"));
    assert!(matches(&Chord::new("KeyY", "z"), &german_z));
    assert!(!matches(&Chord::new("KeyZ", "z"), &german_z), "the place, not the letter");
    // Shift+1 types "!": GPUI's keystroke leaves Shift out, the physical key keeps it.
    let mut bang = physical("!", Some("!"), "Digit1");
    bang.physical = bang.physical.map(|key| PhysicalKey { modifiers: Modifiers::shift(), ..key });
    let shift_1 = chord_of(&bang).unwrap();
    assert_eq!((shift_1.code.as_str(), shift_1.shift, shift_1.label.as_str()), ("Digit1", true, "!"));
    assert!(matches(&Chord::new("Digit1", "!").shift(), &bang));
    assert!(!matches(&Chord::new("Digit1", "1"), &bang));
    // A key held is told by its code, whatever it typed at the time.
    assert_eq!(bang.id(), "Digit1");
    assert_eq!(press("r").id(), "r");
}

/// Bound keys and hotkeys go by the physical key; the fixed keys by GPUI's name.
#[test]
fn bound_keys_by_the_physical_key() {
    let keys = [
        bind(Chord::new("Numpad1", "1"), ControlAction::Go),
        bind(Chord::new("NumpadEnter", "Enter"), ControlAction::StopAll),
    ];
    let now = situation(Mode::Show, Focused::Control, &keys);
    assert_eq!(global_key(&physical("1", Some("1"), "Numpad1"), &now), Some(Key::Act(Action::Go)));
    assert_eq!(global_key(&physical("1", Some("1"), "Digit1"), &now), None);
    assert_eq!(global_key(&physical("enter", None, "NumpadEnter"), &now), Some(Key::Act(Action::StopAll)));
    assert_eq!(global_key(&physical("enter", None, "Enter"), &now), None);
    assert_eq!(global_key(&physical("down", None, "Numpad2"), &now), Some(Key::Move(Move::By(1), false)));
    let cues = vec![Cue {
        hotkey: Some(Chord::new("KeyY", "z")),
        ..Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))
    }];
    let show = Show { cues, ..Show::default() };
    let now = Situation { show: &show, ..situation(Mode::Show, Focused::Control, &[]) };
    assert_eq!(global_key(&physical("z", Some("z"), "KeyY"), &now), Some(Key::Hotkey));
    assert_eq!(global_key(&physical("y", Some("y"), "KeyZ"), &now), None);
}

#[test]
fn keys_are_named_like_the_web_ui() {
    let keys = default_keys();
    assert_eq!(bound_keys(&keys, &[ControlAction::Go]), t!("key.space"));
    assert_eq!(bound_keys(&keys, &[ControlAction::FadeAll]), "F");
    assert_eq!(bound_keys(&keys, &[ControlAction::TogglePauseAll, ControlAction::PauseAll]), t!("key.pause"));
    assert_eq!(bound_keys(&keys, &[ControlAction::StopAll, ControlAction::Panic]), t!("key.escape"));
    assert_eq!(bound_keys(&keys, &[ControlAction::StopAll]), "");
    let two = [
        bind(Chord::new("F1", ""), ControlAction::Go),
        bind(Chord { alt: true, ..Chord::new("Numpad1", "1").ctrl() }, ControlAction::Go),
    ];
    let (ctrl, alt) = (t!("key.ctrl"), t!("key.alt"));
    assert_eq!(bound_keys(&two, &[ControlAction::Go]), format!("F1 / {ctrl} + {alt} + Num 1"));
}
