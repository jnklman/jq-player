//! What goes out to a device, field by field.

use std::collections::BTreeSet;

use jq_core::{
    ActiveState, FadingState, GapState, InputPatch, InputSource, ItemState, LoopGapState, RemoteSettings,
};
use serde_json::{Value, json};

use super::*;

/// Where the show and its files are, in no text a device gets.
const SECRET: &str = "secret";

/// One cue of every type, every field filled in, and every MIDI message.
fn cues() -> Vec<jq_show::Cue> {
    let id = "00000000-0000-0000-0000-000000000001";
    let alone = "00000000-0000-0000-0000-000000000002";
    let kinds = json!([
        { "type": "sound", "file": "secret/rain.wav", "busses": [{ "bus": "secret", "level_db": -3.0 }], "normalize_db": 1.0, "start": 1.0, "end": 9.0,
          "loop": "forever", "loop_gap": 1.0, "vamps": [{ "start": 2.0, "end": 3.0 }], "marks": [4.0],
          "rate": 80.0, "transpose": 2.0, "preserve_pitch": false,
          "parts": [{ "from": 0.0, "to": 4.0, "times": 2, "gain_db": -3.0, "fade": 1.0, "fade_before": 0.5 },
                       { "silence": 1.0 }] },
        { "type": "live", "input": "secret", "duration": 60.0, "busses": [{ "bus": "secret", "level_db": -3.0 }],
          "volume_db": -3.0, "fade_in": 1.0, "fade_out": 2.0, "end_fade": true },
        { "type": "timecode", "start": "02:00:00:00", "duration": 60.0 },
        { "type": "playlist", "items": [{ "file": "secret/a.wav", "normalize_db": 1.0 }, { "file": "secret/b.wav" }] },
        { "type": "group", "cues": [] },
        { "type": "wait", "duration": 2.0 },
        { "type": "osc", "device": "desk", "messages": [{ "address": "/go", "args": [{ "string": "secret" }] }] },
        { "type": "midi", "messages": [
            { "kind": "program_change", "channel": 0, "program": 1 },
            { "kind": "control_change", "channel": 0, "controller": 1, "value": 2 },
            { "kind": "note_on", "channel": 0, "note": 1, "velocity": 2 },
            { "kind": "note_off", "channel": 0, "note": 1 },
            { "kind": "msc", "device": 1, "command": "go", "cue": "1", "list": "secret" }] },
        { "type": "goto", "target": id, "start": true },
        { "type": "scene" },
        { "type": "start_stop", "targets": [id], "action": "start", "from": 1.0 },
        { "type": "pause", "targets": "all", "action": "toggle" },
        { "type": "volume", "targets": "previous", "action": "fade_to", "volume_db": -6.0, "duration": 1.0,
          "sends": [{ "bus": "main", "level_db": -3.0 }] },
        { "type": "volume", "targets": { "bus_fader": "main" }, "action": "fade_by", "volume_db": -6.0 },
        { "type": "pan", "targets": { "bus": "main" }, "pan": 0.5, "duration": 1.0 },
        { "type": "rate", "targets": "all", "rate": 90.0, "transpose": 1.0, "duration": 1.0 },
        { "type": "position", "targets": "all", "to": { "kind": "mark", "index": 1 } },
        { "type": "exit_loop", "targets": "all" },
        { "type": "effect", "targets": { "bus_effects": "main" }, "duration": 1.0,
          "effects": [{ "id": alone, "kind": "reverb" }, { "id": "00000000-0000-0000-0000-000000000003", "kind": "reverb" }],
          "left_alone": [alone] },
        { "type": "reset", "targets": "all", "duration": 1.0 },
        { "type": "stopwatch", "stopwatch": "w", "action": "start" },
    ]);
    let cue = |fields: &Value| {
        let mut cue = fields.clone();
        cue["id"] = json!(CueId::new());
        cue["hotkey"] = json!({ "code": "F1" });
        cue["midi_trigger"] = json!({ "kind": "note", "channel": 0, "note": 1 });
        cue["follow"] = json!({ "active": true, "when": { "at": "after", "secs": 1.0 } });
        serde_json::from_value(cue).unwrap()
    };
    kinds.as_array().unwrap().iter().map(cue).collect()
}

/// A view with everything filled in that says where something is, and more
/// that concerns only the program.
fn full_view() -> ShowView {
    let cues = cues();
    let cue_info = cues.iter().map(|cue| (cue.id, session::CueInfo::default())).collect();
    let device = json!({ "id": "desk", "name": "Desk", "host": "secret.example", "port": 8000 });
    let show = jq_show::Show {
        name: "Show".into(),
        media_root: "../secret".into(),
        devices: vec![serde_json::from_value(device).unwrap()],
        stopwatches: vec![Stopwatch { id: "w".into(), name: "Interval".into(), countdown: Some(60.0) }],
        cues,
        ..jq_show::Show::default()
    };
    let key = |code: &str, action| KeyBinding { chord: jq_show::Chord::new(code, ""), action };
    use jq_core::keys::ControlAction as A;
    let program = InputSource::Program { name: "secret.exe".into(), take_over: false };
    let settings = LocalSettings {
        host: Some("secret host".into()),
        device: Some("secret interface".into()),
        preview_device: Some("secret headphones".into()),
        midi_in: Some("secret in".into()),
        midi_out: Some("secret out".into()),
        last_show: Some("/secret/show.jqshow".into()),
        audio_dir: Some("/secret".into()),
        layout: Some(json!({ "panels": "secret" })),
        input_routing: [("secret".to_owned(), InputPatch::new(program))].into(),
        input_names: [("program:secret.exe".to_owned(), "secret desk".to_owned())].into(),
        osc_hosts: [("desk".to_owned(), "secret.example".to_owned())].into(),
        remote: RemoteSettings { enabled: true, ..RemoteSettings::default() },
        keys: vec![key("Space", A::Go), key("KeyP", A::Preview)],
        ..LocalSettings::default()
    };
    ShowView {
        path: "/secret/show.jqshow".into(),
        name: "Show".into(),
        media_dir: "/secret/media".into(),
        audio_error: Some(jq_i18n::Detail::AudioDeviceNotFound { name: "secret interface".into() }),
        midi: session::MidiView { port: Some("secret in".into()), ..Default::default() },
        preview: session::PreviewView { device: Some("secret headphones".into()), ..Default::default() },
        show,
        settings,
        cue_info,
        ..ShowView::default()
    }
}

fn full_state(show: &jq_show::Show) -> RuntimeState {
    let cue = show.cues[0].id;
    let active = ActiveState {
        item: Some(ItemState::default()),
        pass: Some(PassState::default()),
        loop_gap: Some(LoopGapState::default()),
        ..ActiveState::default()
    };
    let run = jq_core::State {
        playhead: Some(cue),
        active: vec![active],
        waiting: vec![WaitingState::default()],
        fading: vec![FadingState::default()],
        gaps: vec![GapState::default()],
        following: vec![FollowState::default()],
        stopwatches: vec![StopwatchState::default()],
        // Not for the devices.
        busses: vec![jq_core::BusState::default()],
        ..jq_core::State::default()
    };
    // The second is for a cue that was deleted meanwhile.
    let imports = ["secret/rain.wav", "secret/gone.wav"];
    let imports = imports.map(|file| ImportState { file: file.into(), progress: 0.5 }).into();
    let device = jq_audio::CaptureInfo { device: "secret desk".into(), ..Default::default() };
    let input = session::InputState { device: Some(device), ..Default::default() };
    let inputs = std::sync::Arc::new([("mic".to_owned(), input)].into());
    // Of a second computer only that this one is the backup, and how it is called.
    let redundancy = crate::redundancy::RedundancyState {
        role: jq_core::RedundancyRole::Backup,
        phase: Phase::Following,
        name: "FOH-2".into(),
        peer: Some(crate::redundancy::PeerState {
            name: "secret computer".into(),
            address: Some("secret address".into()),
            latency_ms: None,
            leads: true,
            lacks: None,
            health: None,
        }),
        addresses: vec!["secret address".into()],
        pairing_code: Some("secret code".into()),
        ..Default::default()
    };
    RuntimeState { run, imports, inputs, redundancy: redundancy.into(), ..RuntimeState::default() }
}

/// The path of every field in `value`: `[]` stands for an array's entries
/// (a cue's with its type, a MIDI message's with its kind), `*` for a cue's
/// id.
fn fields(value: &Value, at: &str, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(object) => {
            let tag = ["type", "kind"].iter().find_map(|tag| object.get(*tag)?.as_str());
            let at = match tag {
                Some(tag) => format!("{}[{tag}]", at.trim_end_matches("[]")),
                None => at.to_owned(),
            };
            for (key, value) in object {
                let key = if at.ends_with("cue_info") { "*" } else { key };
                fields(value, &format!("{at}.{key}"), found);
            }
        }
        Value::Array(entries) if !entries.is_empty() => {
            entries.iter().for_each(|entry| fields(entry, &format!("{at}[]"), found));
        }
        _ => drop(found.insert(at.to_owned())),
    }
}

/// `value` has exactly the fields `expected`; those of every cue are given
/// as `cue.<field>`.
#[track_caller]
fn check_fields(value: &Value, expected: &str) {
    let mut found = BTreeSet::new();
    fields(value, "", &mut found);
    let found: BTreeSet<&str> = found.iter().map(|path| path.trim_start_matches('.')).collect();
    let expected: BTreeSet<&str> = expected.split_whitespace().collect();
    let more: Vec<_> = found.difference(&expected).collect();
    let fewer: Vec<_> = expected.difference(&found).collect();
    assert!(
        more.is_empty() && fewer.is_empty(),
        "The devices get other fields. Add one only if the page shows it, and then in api.ts as well.\n\
         new: {more:#?}\ngone: {fewer:#?}"
    );
}

/// The fields every cue has, taken out of `view` after checking them.
fn take_common_fields(view: &mut Value) {
    for cue in view["view"]["show"]["cues"].as_array_mut().unwrap() {
        let cue = cue.as_object_mut().unwrap();
        for field in ["id", "number", "title", "script_ref", "notes", "color", "disarmed"] {
            assert!(cue.remove(field).is_some(), "{field}");
        }
        let follow = cue.remove("follow").unwrap();
        assert_eq!(follow, json!({ "active": true, "when": { "at": "after", "secs": 1.0 } }));
    }
}

#[test]
fn a_device_gets_these_fields_of_the_show_and_no_others() {
    let event = backend::ShowEvent { revision: 7, view: Some(Box::new(full_view())), settings: None };
    let mut sent = serde_json::to_value(ShowEvent::of(&event, true)).unwrap();
    take_common_fields(&mut sent);
    check_fields(
        &sent,
        "revision
        view.name
        view.settings.fade_all view.settings.jump_back view.settings.jump_forward view.settings.jump_end
        view.settings.end_warning view.settings.go_resets_at_end view.settings.escape
        view.settings.keys[].action view.settings.keys[].chord.code view.settings.keys[].chord.label
        view.settings.keys[].chord.ctrl view.settings.keys[].chord.shift view.settings.keys[].chord.alt
        view.cue_info.*.file_duration view.cue_info.*.duration view.cue_info.*.missing view.cue_info.*.probing
        view.cue_info.*.importing view.cue_info.*.target_missing view.cue_info.*.warning
        view.show.busses[].id view.show.busses[].name
        view.show.devices[].id view.show.devices[].name
        view.show.stopwatches[].id view.show.stopwatches[].name view.show.stopwatches[].countdown
        view.show.level_limits.max_db view.show.level_limits.min_db
        view.show.board view.show.triggered
        view.show.cues[sound].type view.show.cues[sound].placeholder view.show.cues[sound].start
        view.show.cues[sound].end view.show.cues[sound].loop view.show.cues[sound].vamps[].start
        view.show.cues[sound].vamps[].end view.show.cues[sound].fade_in view.show.cues[sound].fade_out
        view.show.cues[sound].end_fade view.show.cues[sound].rate view.show.cues[sound].transpose
        view.show.cues[live].type view.show.cues[live].duration view.show.cues[live].fade_in
        view.show.cues[live].fade_out
        view.show.cues[timecode].type view.show.cues[timecode].start view.show.cues[timecode].duration
        view.show.cues[playlist].type view.show.cues[playlist].items view.show.cues[playlist].fade_in
        view.show.cues[playlist].loop view.show.cues[playlist].rate view.show.cues[playlist].transpose
        view.show.cues[group].type view.show.cues[group].mode view.show.cues[group].cues
        view.show.cues[wait].type view.show.cues[wait].duration
        view.show.cues[osc].type view.show.cues[osc].device view.show.cues[osc].address
        view.show.cues[midi].type
        view.show.cues[midi].messages[program_change].kind view.show.cues[midi].messages[program_change].channel
        view.show.cues[midi].messages[program_change].program
        view.show.cues[midi].messages[control_change].kind view.show.cues[midi].messages[control_change].channel
        view.show.cues[midi].messages[control_change].controller
        view.show.cues[midi].messages[control_change].value
        view.show.cues[midi].messages[note_on].kind view.show.cues[midi].messages[note_on].channel
        view.show.cues[midi].messages[note_on].note
        view.show.cues[midi].messages[note_off].kind view.show.cues[midi].messages[note_off].channel
        view.show.cues[midi].messages[note_off].note
        view.show.cues[midi].messages[msc].kind view.show.cues[midi].messages[msc].command
        view.show.cues[midi].messages[msc].cue
        view.show.cues[goto].type view.show.cues[goto].target view.show.cues[goto].start
        view.show.cues[scene].type
        view.show.cues[start_stop].type view.show.cues[start_stop].targets[] view.show.cues[start_stop].action
        view.show.cues[start_stop].from
        view.show.cues[pause].type view.show.cues[pause].targets view.show.cues[pause].action
        view.show.cues[volume].type view.show.cues[volume].targets view.show.cues[volume].action
        view.show.cues[volume].volume_db view.show.cues[volume].duration view.show.cues[volume].keep_level
        view.show.cues[volume].sends view.show.cues[volume].sends[].bus view.show.cues[volume].sends[].level_db
        view.show.cues[volume].targets.bus_fader
        view.show.cues[pan].type view.show.cues[pan].targets.bus view.show.cues[pan].pan
        view.show.cues[pan].relative view.show.cues[pan].duration
        view.show.cues[rate].type view.show.cues[rate].targets view.show.cues[rate].rate
        view.show.cues[rate].transpose view.show.cues[rate].relative view.show.cues[rate].duration
        view.show.cues[position].type view.show.cues[position].targets view.show.cues[position].to[mark].kind
        view.show.cues[position].to[mark].index
        view.show.cues[exit_loop].type view.show.cues[exit_loop].targets view.show.cues[exit_loop].mode
        view.show.cues[exit_loop].level
        view.show.cues[effect].type view.show.cues[effect].targets.bus_effects
        view.show.cues[effect].effects[reverb].kind view.show.cues[effect].effects[reverb].number
        view.show.cues[effect].duration
        view.show.cues[reset].type view.show.cues[reset].targets view.show.cues[reset].duration
        view.show.cues[stopwatch].type view.show.cues[stopwatch].stopwatch view.show.cues[stopwatch].action",
    );
}

/// Only that a live cue is not heard goes out, not why.
#[test]
fn a_live_cue_that_is_not_heard_is_dry_unless_it_is_paused() {
    let dry = |live: Option<jq_core::LiveState>, paused| {
        Active::of(&ActiveState { live, paused, ..ActiveState::default() }).dry
    };
    let live = |dry| Some(jq_core::LiveState { dry });
    assert!(dry(live(true), false));
    assert!(!dry(live(true), true) && !dry(live(false), false) && !dry(None, false));
}

/// What a volume cue has saved but does not fade, as in a file edited by hand, does not go out.
#[test]
fn a_volume_cue_comes_with_what_it_fades() {
    let sent = |targets: Value, action: &str, keep_level: bool| {
        let cue = json!({
            "id": CueId::new(), "type": "volume", "targets": targets, "action": action, "volume_db": -6.0,
            "sends": [{ "bus": "foyer", "level_db": -3.0 }], "keep_level": keep_level
        });
        let cue: jq_show::Cue = serde_json::from_value(cue).unwrap();
        let sent = serde_json::to_value(Cue::of(&cue)).unwrap();
        ["volume_db", "keep_level", "sends"].map(|field| sent[field].clone())
    };
    let sends = json!([{ "bus": "foyer", "level_db": -3.0 }]);
    for action in ["fade_to", "fade_by"] {
        assert_eq!(sent(json!("all"), action, false), [json!(-6.0), json!(false), sends.clone()]);
        assert_eq!(sent(json!("all"), action, true), [Value::Null, json!(true), sends.clone()]);
        assert_eq!(
            sent(json!({ "bus_fader": "main" }), action, true),
            [json!(-6.0), json!(false), json!([])]
        );
    }
    assert_eq!(sent(json!("all"), "fade_out", true), [json!(-6.0), json!(false), json!([])]);
}

#[test]
fn a_device_gets_these_fields_of_the_state_and_no_others() {
    let show = full_view().show;
    let state = full_state(&show);
    let sent = serde_json::to_value(State::of(&state, &show)).unwrap();
    check_fields(
        &sent,
        "playhead playhead_armed go_rejected any_paused
        active[].cue active[].elapsed active[].remaining active[].progress active[].level_db active[].pan
        active[].rate active[].transpose active[].looping active[].has_next active[].paused active[].loading
        active[].fading_out active[].dry
        active[].item.index active[].item.count active[].pass.pass active[].pass.count active[].pass.vamp
        active[].loop_gap.remaining active[].loop_gap.progress
        waiting[].cue waiting[].remaining waiting[].paused waiting[].root
        fading[].cue fading[].elapsed fading[].remaining fading[].progress fading[].paused
        gaps[].cue gaps[].remaining gaps[].next.index gaps[].next.count gaps[].paused
        following[].cue following[].after following[].root following[].paused following[].remaining
        stopwatches[].id stopwatches[].elapsed stopwatches[].remaining stopwatches[].running
        imports[].cue imports[].progress preview_busy page standby computer",
    );
    assert_eq!(sent["active"][0]["level_db"], Value::Null, "silence");
    assert_eq!((&sent["standby"], &sent["computer"]), (&json!("backup"), &json!("FOH-2")));
    assert_eq!(
        sent["imports"],
        json!([{ "cue": show.cues[0].id, "progress": 0.5 }]),
        "by the cue, not the file"
    );
}

#[test]
fn nothing_a_device_gets_says_where_the_show_is_or_what_is_connected() {
    let view = full_view();
    let state = serde_json::to_string(&State::of(&full_state(&view.show), &view.show)).unwrap();
    let event = backend::ShowEvent { revision: 7, view: Some(Box::new(view)), settings: None };
    let show = serde_json::to_string(&ShowEvent::of(&event, true)).unwrap();
    for sent in [show, state] {
        assert!(!sent.contains(SECRET), "{sent}");
        assert!(!sent.contains(".wav"), "{sent}");
    }
}

#[test]
fn a_device_gets_only_the_keys_it_may_use() {
    let settings = full_view().settings;
    let sent = serde_json::to_value(Settings::of(&settings)).unwrap();
    let actions: Vec<_> = sent["keys"].as_array().unwrap().iter().map(|key| key["action"].clone()).collect();
    assert_eq!(actions, ["go"], "not the preview's");
}

#[test]
fn a_cue_that_cannot_play_as_set_carries_a_warning() {
    let warning = |info: session::CueInfo| CueInfo::of(&info).warning;
    let fine = session::CueInfo::default;
    assert!(!warning(session::CueInfo { probing: true, importing: true, ..fine() }));
    for info in [
        session::CueInfo { missing: true, ..fine() },
        session::CueInfo { timing: vec![jq_show::TimingIssue::EndPastFile], ..fine() },
        session::CueInfo { problems: vec![session::Problem::Cue(session::CueProblem::NoPrevious)], ..fine() },
        session::CueInfo { case_mismatch: Some("Rain.wav".into()), ..fine() },
        session::CueInfo { level_silenced: true, ..fine() },
        session::CueInfo { level_capped: true, ..fine() },
    ] {
        assert!(warning(info.clone()), "{info:?}");
    }
}

/// A sound cue with parts: its length is theirs, which its start, end
/// and vamps count in; the file's own and the parts stay with the program.
#[test]
fn a_cue_with_parts_is_as_long_as_they_are() {
    let info =
        session::CueInfo { file_duration: Some(30.0), cue_length: Some(9.0), ..session::CueInfo::default() };
    assert_eq!(CueInfo::of(&info).file_duration, Some(9.0));
    let without = session::CueInfo { file_duration: Some(30.0), ..session::CueInfo::default() };
    assert_eq!(CueInfo::of(&without).file_duration, Some(30.0));
}

#[test]
fn without_a_show_the_view_is_null() {
    let event = backend::ShowEvent { revision: 8, view: None, settings: None };
    assert_eq!(serde_json::to_string(&ShowEvent::of(&event, true)).unwrap(), r#"{"revision":8,"view":null}"#);
}

#[test]
fn the_cues_of_buttons_come_by_page_without_their_triggers() {
    let mut view = full_view();
    let mut cue = jq_show::Cue::new(CueKind::GoTo(jq_show::GoToCue::default()));
    cue.title = "Back".into();
    cue.hotkey = Some(jq_show::Chord::new("KeyB", "secret"));
    let mut page = jq_show::BoardPage::new("Stings".into());
    page.buttons.push(jq_show::BoardButton::own(jq_show::Cell::new(0, 0), cue));
    view.show.soundboard = vec![jq_show::BoardPage::new("Empty".into()), page];
    let event = backend::ShowEvent { revision: 7, view: Some(Box::new(view)), settings: None };
    let sent = serde_json::to_value(ShowEvent::of(&event, true)).unwrap();
    let board = &sent["view"]["show"]["board"];
    assert_eq!((board.as_array().unwrap().len(), &board[0]["name"]), (1, &json!("Stings")));
    assert_eq!(board[0]["cues"][0]["title"], "Back");
    assert!(!board.to_string().contains("secret"), "{board}");
}

/// The own cues of triggers, with the cue that has them and no more than of any other.
#[test]
fn the_own_cues_of_triggers_are_known_by_whose_they_are() {
    let mut view = full_view();
    let mut own = jq_show::Cue::new(CueKind::Sound(jq_show::SoundCue::new("secret.wav")));
    own.title = "Thunder".into();
    let start = jq_show::CueStart::Own(Box::new(own.clone()));
    let marks = vec![jq_show::Mark::trigger(2.0, Some(start))];
    let rain = CueKind::Sound(jq_show::SoundCue { marks, ..jq_show::SoundCue::placeholder() });
    view.show.cues = vec![jq_show::Cue::new(rain)];
    let of = view.show.cues[0].id;
    let event = backend::ShowEvent { revision: 7, view: Some(Box::new(view)), settings: None };
    let sent = serde_json::to_value(ShowEvent::of(&event, false)).unwrap();
    let show = &sent["view"]["show"];
    let triggered = show["triggered"].as_array().unwrap();
    assert_eq!(triggered.len(), 1);
    assert_eq!(triggered[0]["of"], json!(of));
    assert_eq!(
        (&triggered[0]["cue"]["id"], &triggered[0]["cue"]["title"]),
        (&json!(own.id), &json!("Thunder"))
    );
    assert!(!show["cues"].to_string().contains("Thunder"), "the triggers of a cue stay here");
    assert!(!sent.to_string().contains("secret"), "{sent}");
}

/// Page "Stings" with a button of each kind, all their fields filled in.
fn with_buttons() -> backend::ShowEvent {
    let mut view = full_view();
    let chord = Some(jq_show::Chord::new("KeyB", "secret"));
    let goto = CueKind::GoTo(jq_show::GoToCue::default());
    let own = jq_show::Cue { hotkey: chord.clone(), ..jq_show::Cue::new(goto) };
    let mut page = jq_show::BoardPage::new("Stings".into());
    (page.color, page.hotkey) = (Some("#336699".into()), chord.clone());
    let button = |content| BoardButton { id: ButtonId::new(), cell: Cell::new(2, 1), content };
    page.buttons = vec![
        BoardButton::own(Cell::new(0, 0), own),
        button(ButtonContent::Link(jq_show::ButtonLink {
            label: Some("Rain".into()),
            color: Some("#ff0000".into()),
            hotkey: chord.clone(),
            ..jq_show::ButtonLink::new(view.show.cues[0].id)
        })),
        button(ButtonContent::Action(jq_show::ButtonAction {
            hotkey: chord,
            ..jq_show::ButtonAction::new(BoardAction::OpenPage(page.id))
        })),
    ];
    view.show.soundboard = vec![page];
    backend::ShowEvent { revision: 7, view: Some(Box::new(view)), settings: None }
}

#[test]
fn only_a_device_that_operates_gets_the_buttons() {
    let mut event = with_buttons();
    let sent = |event: &backend::ShowEvent, operates| {
        let sent = serde_json::to_value(ShowEvent::of(event, operates)).unwrap();
        sent["view"]["show"].clone()
    };
    let watching = sent(&event, false);
    assert!(watching.get("soundboard").is_none());
    assert_eq!(watching["board"][0]["name"], "Stings", "the names of what runs");

    let board = &sent(&event, true)["soundboard"];
    check_fields(
        board,
        "show pages[].id pages[].name pages[].color pages[].columns pages[].rows
        pages[].buttons[].id pages[].buttons[].column pages[].buttons[].row pages[].buttons[].label
        pages[].buttons[].color pages[].buttons[].cue pages[].buttons[].link pages[].buttons[].action.open_page",
    );
    assert!(!board.to_string().contains(SECRET), "no keys: {board}");

    event.view.as_mut().unwrap().show.soundboard[0].buttons.clear();
    assert!(!has_board(&event));
    assert!(sent(&event, true).get("soundboard").is_none(), "nothing to press");
}
