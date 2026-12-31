//! Cues made from the presets of libraries.

use super::*;

/// A preset has no input: a cue made from it takes the show's only one, and one that is there keeps its own.
#[test]
fn a_live_cue_of_a_preset_plays_an_input_of_the_show() {
    let dir = tempdir("preset-live");
    let (writer, _) = Writer::spawn();
    let libraries = Libraries::load(Some(dir.join("libraries")), None, None);
    let mut session = open_session_with(&dir, &writer, libraries, &mut Vec::new());
    let inputs =
        |ids: &[&str]| EditOp::SetInputs { inputs: ids.iter().map(|id| Input::new(*id, *id)).collect() };
    edit(&mut session, inputs(&["mic"])).unwrap();
    edit(&mut session, EditOp::AddLive { index: None, group: None }).unwrap();
    let id = session.editor.show().cues[0].id;
    let name = jq_library::Text(BTreeMap::from([("en".into(), "Mine".into())]));
    let library = session.libraries.create(name, String::new()).unwrap();
    let draft = serde_json::from_value(serde_json::json!({ "title": { "en": "Host" } })).unwrap();
    edit(&mut session, EditOp::SavePreset { id, library, draft, link: true }).unwrap();
    let input = |session: &Session, id: CueId| match &session.editor.show().cue(id).unwrap().kind {
        CueKind::Live(live) => live.input.clone(),
        _ => panic!("a live cue"),
    };
    let add = |session: &mut Session| {
        let params = BTreeMap::new();
        let op = EditOp::AddPreset { library, preset: "host".into(), params, index: None, group: None };
        edit(session, op).unwrap();
        session.editor.show().cues.last().unwrap().id
    };
    let only = add(&mut session);
    assert_eq!(input(&session, only), "mic");
    edit(&mut session, inputs(&["mic", "line"])).unwrap();
    let open = add(&mut session);
    assert_eq!(input(&session, open), "", "which one is not known");
    for (id, own) in [(id, "mic"), (only, "mic"), (open, "")] {
        let reference = session.editor.show().cue(id).unwrap().preset.clone().unwrap();
        let state =
            session.preset_state(session.editor.show(), session.editor.show().cue(id).unwrap(), &reference);
        let PresetState::Linked { modified, .. } = state else { panic!("{state:?}") };
        assert!(modified.iter().all(|field| field == "title"), "{modified:?}");
        edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: None }).unwrap();
        assert_eq!(input(&session, id), own);
    }
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

const X32: &str = "ddad2594-fb4e-4094-9c37-e7f283ecf29f";

fn add_preset(
    session: &mut Session,
    preset: &str,
    params: &[(&str, f64)],
    notices: &mut Vec<Notice>,
) -> CueId {
    let params = params.iter().map(|(key, value)| (key.to_string(), ParamValue::Number(*value))).collect();
    let op = EditOp::AddPreset {
        library: X32.parse().unwrap(),
        preset: preset.into(),
        params,
        index: None,
        group: None,
    };
    session.edit(op, notices).unwrap();
    session.editor.show().cues.last().unwrap().id
}

fn osc_of(session: &Session, id: CueId) -> OscCue {
    match &session.editor.show().cue(id).unwrap().kind {
        CueKind::Osc(osc) => osc.clone(),
        other => panic!("{other:?}"),
    }
}

fn preset_state(session: &Session, id: CueId) -> PresetState {
    session.cue_info(session.looked(), session.editor.show().cue(id).unwrap()).unwrap().preset.unwrap()
}

#[test]
fn presets_add_cues_and_their_device_in_one_step() {
    let dir = tempdir("preset-add");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let mut notices = Vec::new();
    let mute = add_preset(&mut session, "ch-mute", &[("ch", 5.0)], &mut notices);
    let cue = session.editor.show().cue(mute).unwrap();
    assert_eq!((cue.number.as_str(), cue.title.as_str()), ("1", "Ch 5: Mute"));
    assert_eq!(osc_of(&session, mute).messages[0].address, "/ch/05/mix/on");
    let devices = &session.editor.show().devices;
    assert_eq!(devices.len(), 1);
    assert_eq!((devices[0].id.as_str(), devices[0].host.as_str(), devices[0].port), ("x32", "", 10023));
    assert_eq!(osc_of(&session, mute).device.as_deref(), Some("x32"));
    assert!(matches!(&notices[..], [Notice::LibraryDeviceAdded { port: 10023, .. }]));
    // The next one goes to the same device.
    notices.clear();
    let scene = add_preset(&mut session, "scene", &[("scene", 3.0)], &mut notices);
    assert_eq!(osc_of(&session, scene).device.as_deref(), Some("x32"));
    assert_eq!(session.editor.show().devices.len(), 1);
    assert!(notices.is_empty());
    assert!(
        matches!(preset_state(&session, scene), PresetState::Linked { ref modified, update: None, .. } if modified.is_empty())
    );
    // Undo takes the cue and the device it brought.
    edit(&mut session, EditOp::Undo).unwrap();
    edit(&mut session, EditOp::Undo).unwrap();
    assert!(session.editor.show().cues.is_empty() && session.editor.show().devices.is_empty());
    // Out-of-range parameters change nothing.
    let op = EditOp::AddPreset {
        library: X32.parse().unwrap(),
        preset: "ch-mute".into(),
        params: BTreeMap::from([("ch".to_string(), ParamValue::Number(33.0))]),
        index: None,
        group: None,
    };
    assert!(matches!(edit(&mut session, op), Err(Error::App(AppError::Preset { .. }))));
    assert!(session.editor.show().cues.is_empty());
}

#[test]
fn preset_cues_reset_per_field_or_whole_and_take_new_parameters() {
    let dir = tempdir("preset-reset");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = add_preset(&mut session, "ch-fader", &[("ch", 2.0), ("level", -10.0)], &mut Vec::new());
    let mut cue = session.editor.show().cue(id).unwrap().clone();
    cue.notes = "check".into();
    cue.pre_wait = 2.0;
    if let CueKind::Osc(osc) = &mut cue.kind {
        osc.messages[0].address = "/ch/03/mix/fader".into();
    }
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    let PresetState::Linked { modified, .. } = preset_state(&session, id) else { panic!() };
    assert_eq!(modified, vec!["messages", "notes", "pre_wait"]);
    edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: Some(vec!["messages".into()]) })
        .unwrap();
    assert_eq!(osc_of(&session, id).messages[0].address, "/ch/02/mix/fader");
    assert_eq!(session.editor.show().cue(id).unwrap().notes, "check");
    edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: None }).unwrap();
    let cue = session.editor.show().cue(id).unwrap();
    assert_eq!((cue.notes.as_str(), cue.pre_wait, cue.number.as_str()), ("", 0.0, "1"));
    // Other parameters: the address and title follow, the rest stays.
    let mut with_notes = cue.clone();
    with_notes.notes = "kept".into();
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(with_notes) }).unwrap();
    let params = BTreeMap::from([
        ("ch".to_string(), ParamValue::Number(7.0)),
        ("level".into(), ParamValue::Number(0.0)),
    ]);
    edit(&mut session, EditOp::SetPresetParams { id, params }).unwrap();
    let cue = session.editor.show().cue(id).unwrap();
    assert_eq!((cue.title.as_str(), cue.notes.as_str()), ("Ch 7 fader to 0 dB", "kept"));
    assert_eq!(osc_of(&session, id).messages[0].args, vec![jq_show::OscArg::Float(0.75)]);
    assert_eq!(cue.preset.as_ref().unwrap().params["ch"], ParamValue::Number(7.0));
    // Detached, it is a plain cue.
    edit(&mut session, EditOp::DetachPreset { ids: vec![id] }).unwrap();
    assert!(session.editor.show().cue(id).unwrap().preset.is_none());
    assert!(matches!(
        edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: None }),
        Err(Error::App(AppError::NotFromPreset))
    ));
}

#[test]
fn a_show_works_without_the_library_its_cues_came_from() {
    let dir = tempdir("preset-missing");
    let (writer, _) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = add_preset(&mut session, "dca-mute", &[("n", 4.0)], &mut Vec::new());
    let made = session.editor.show().clone();
    save(&mut session, &writer).unwrap();
    drop(session);
    // Another machine: no libraries at all.
    let mut elsewhere = open_session_with(&dir, &writer, Libraries::none(), &mut Vec::new());
    let show = elsewhere.editor.show();
    assert_eq!(show.cues, made.cues, "the cue is all in the show file");
    assert_eq!(show.devices, made.devices);
    assert_eq!(osc_of(&elsewhere, id).messages[0].address, "/dca/4/on");
    assert!(matches!(preset_state(&elsewhere, id), PresetState::Missing));
    // It edits like any cue; only resetting needs the library.
    let mut cue = elsewhere.editor.show().cue(id).unwrap().clone();
    cue.title = "Band off".into();
    edit(&mut elsewhere, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    assert!(matches!(
        edit(&mut elsewhere, EditOp::ResetToPreset { ids: vec![id], fields: None }),
        Err(Error::App(AppError::LibraryNotFound))
    ));
    assert_eq!(elsewhere.editor.show().cue(id).unwrap().preset, made.cues[0].preset);
}

#[test]
fn a_cue_saved_as_a_preset_links_to_it_and_its_cues_reuse_the_device() {
    let dir = tempdir("preset-save");
    let libraries_dir = dir.join("libraries");
    let (writer, _) = Writer::spawn();
    let mut session =
        open_session_with(&dir, &writer, Libraries::load(Some(libraries_dir), None, None), &mut Vec::new());
    edit(
        &mut session,
        EditOp::SetDevices {
            devices: vec![NetDevice {
                id: "lx".into(),
                name: "Desk".into(),
                host: "10.0.0.9".into(),
                port: 9000,
                template: None,
            }],
        },
    )
    .unwrap();
    edit(&mut session, EditOp::AddOsc { index: None, group: None }).unwrap();
    let id = session.editor.show().cues[0].id;
    let library = session
        .libraries
        .create(jq_library::Text(BTreeMap::from([("en".into(), "Mine".into())])), String::new())
        .unwrap();
    let draft: jq_library::PresetDraft = serde_json::from_value(serde_json::json!({
        "title": { "en": "Go {pb}" },
        "params": [{
            "id": "pb", "label": { "en": "Playback" }, "type": "int", "min": 1, "max": 10, "default": 1,
            "targets": [{ "pointer": "/messages/0/address", "segment": 2 }]
        }]
    }))
    .unwrap();
    // The default cue sends "/pb/1/go".
    edit(&mut session, EditOp::SavePreset { id, library, draft, link: true }).unwrap();
    let cue = session.editor.show().cue(id).unwrap();
    let reference = cue.preset.clone().unwrap();
    assert_eq!(
        (reference.preset.as_str(), reference.params["pb"].clone()),
        ("go-pb", ParamValue::Number(1.0))
    );
    assert_eq!(
        session.editor.show().devices[0].template,
        Some(DeviceTemplateRef { library, device: "desk".into() })
    );
    // A cue from the new preset goes to the same device, adding none.
    let mut notices = Vec::new();
    let op = EditOp::AddPreset {
        library,
        preset: "go-pb".into(),
        params: BTreeMap::from([("pb".to_string(), ParamValue::Number(4.0))]),
        index: None,
        group: None,
    };
    session.edit(op, &mut notices).unwrap();
    assert!(notices.is_empty());
    let added = session.editor.show().cues.last().unwrap().id;
    assert_eq!(osc_of(&session, added).device.as_deref(), Some("lx"));
    assert_eq!(osc_of(&session, added).messages[0].address, "/pb/4/go");
    assert_eq!(session.editor.show().devices.len(), 1);
    // Bundled libraries are not changed in place.
    let x32: uuid::Uuid = X32.parse().unwrap();
    let draft = serde_json::from_value(serde_json::json!({ "title": { "en": "X" } })).unwrap();
    assert!(matches!(
        edit(&mut session, EditOp::SavePreset { id, library: x32, draft, link: false }),
        Err(Error::App(AppError::LibraryNotOwn))
    ));
}
