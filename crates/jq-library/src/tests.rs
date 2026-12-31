use std::collections::BTreeMap;

use jq_show::{
    ControlKind, Cue, CueKind, Effect, EffectId, EffectKind, EffectType, EffectValue, MAX_EFFECTS,
    MidiMessage, MscCommand, OscArg, ParamValue,
};
use serde_json::json;

use super::*;

fn bundled(name: &str) -> Library {
    let path = format!("{}/../jq-backend/libraries/{name}", env!("CARGO_MANIFEST_DIR"));
    parse(&std::fs::read(&path).unwrap()).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn library(presets: serde_json::Value) -> serde_json::Value {
    json!({
        "format": "jqlibrary", "version": 1, "id": "6c1e5c8e-0000-4000-8000-000000000001", "revision": 1,
        "name": { "en": "Test", "de": "Test DE" },
        "devices": [{ "id": "desk", "name": { "en": "Desk" }, "port": 9000 }],
        "categories": [{ "id": "c", "name": { "en": "C" } }],
        "presets": presets,
    })
}

fn mute_preset() -> serde_json::Value {
    json!({
        "id": "mute", "revision": 2, "category": "c",
        "title": { "en": "Mute {ch}", "de": "Kanal {ch} stumm" },
        "params": [
            { "id": "ch", "label": { "en": "Channel" }, "type": "int", "min": 1, "max": 32, "default": 1 },
            { "id": "level", "label": { "en": "Level" }, "type": "float", "min": -90, "max": 10, "default": 0,
              "map": [[-90, 0], [-60, 0.0625], [-30, 0.25], [-10, 0.5], [10, 1]] }
        ],
        "cue": { "type": "osc", "device": "desk", "messages": [
            { "address": "/ch/{ch:02}/mix/on", "args": [{ "int": 0 }] },
            { "address": "/ch/{ch:02}/mix/fader", "args": [{ "float": "{level}" }] }
        ] }
    })
}

fn parse_json(value: serde_json::Value) -> Result<Library, LibraryError> {
    parse(&serde_json::to_vec(&value).unwrap())
}

fn params(list: &[(&str, ParamValue)]) -> BTreeMap<String, ParamValue> {
    list.iter().map(|(key, value)| (key.to_string(), value.clone())).collect()
}

#[test]
fn text_falls_back_to_english_then_the_first() {
    let text = Text(BTreeMap::from([("de".into(), "Hallo".into()), ("en".into(), "Hello".into())]));
    assert_eq!(text.get("de"), "Hallo");
    assert_eq!(text.get("fr"), "Hello");
    let only = Text(BTreeMap::from([("fr".into(), "Bonjour".into())]));
    assert_eq!(only.get("de"), "Bonjour");
    assert_eq!(Text::default().get("en"), "");
}

#[test]
fn maps_values_piecewise() {
    let map = [[-90.0, 0.0], [-60.0, 0.0625], [-30.0, 0.25], [-10.0, 0.5], [10.0, 1.0]];
    assert_eq!(map_value(&map, 0.0), 0.75);
    assert_eq!(map_value(&map, -10.0), 0.5);
    assert_eq!(map_value(&map, -100.0), 0.0);
    assert_eq!(map_value(&map, 20.0), 1.0);
    assert_eq!(map_value(&[], 3.0), 3.0);
}

#[test]
fn instantiates_a_preset() {
    let lib = parse_json(library(json!([mute_preset()]))).unwrap();
    let preset = lib.preset("mute").unwrap();
    let cue = instantiate(&lib, preset, &params(&[("ch", ParamValue::Number(5.0))]), "de").unwrap();
    assert_eq!(cue.title, "Kanal 5 stumm");
    let CueKind::Osc(osc) = &cue.kind else { panic!("{cue:?}") };
    assert_eq!(osc.device.as_deref(), Some("desk"));
    assert_eq!(osc.messages[0].address, "/ch/05/mix/on");
    assert_eq!(osc.messages[0].args, vec![OscArg::Int(0)]);
    assert_eq!(osc.messages[1].args, vec![OscArg::Float(0.75)]);
    let reference = cue.preset.as_ref().unwrap();
    assert_eq!((reference.library, reference.preset.as_str(), reference.revision), (lib.id, "mute", 2));
    assert_eq!(reference.params["ch"], ParamValue::Number(5.0));
    assert_eq!(reference.params["level"], ParamValue::Number(0.0));
    assert_eq!(device_templates(&cue), vec!["desk"]);
    // Each insert makes a cue of its own.
    let again = instantiate(&lib, preset, &BTreeMap::new(), "en").unwrap();
    assert_ne!(again.id, cue.id);
    assert_eq!(again.title, "Mute 1");
}

#[test]
fn refuses_parameters_out_of_range() {
    let lib = parse_json(library(json!([mute_preset()]))).unwrap();
    let preset = lib.preset("mute").unwrap();
    for bad in [ParamValue::Number(33.0), ParamValue::Number(1.5), ParamValue::Text("1".into())] {
        let err = instantiate(&lib, preset, &params(&[("ch", bad.clone())]), "en").unwrap_err();
        assert!(matches!(err, LibraryError::Param { ref param, .. } if param == "ch"), "{bad:?}: {err:?}");
    }
}

#[test]
fn checks_texts_and_choices() {
    let preset = json!({
        "id": "p", "revision": 1, "title": { "en": "{name} {mode:label}" },
        "params": [
            { "id": "name", "label": { "en": "Name" }, "type": "text", "default": "", "required": true,
              "max_len": 4, "pattern": "[a-z]+" },
            { "id": "mode", "label": { "en": "Mode" }, "type": "choice", "default": "a",
              "values": [{ "value": "a", "label": { "en": "Alpha" } }, { "value": 2, "label": { "en": "Two" } }] }
        ],
        "cue": { "type": "osc", "messages": [{ "address": "/{name}/{mode}" }] }
    });
    let lib = parse_json(library(json!([preset]))).unwrap();
    let preset = lib.preset("p").unwrap();
    let make = |list: &[(&str, ParamValue)]| instantiate(&lib, preset, &params(list), "en");
    let problem = |result: Result<Cue, LibraryError>| match result {
        Err(LibraryError::Param { problem, .. }) => problem,
        other => panic!("{other:?}"),
    };
    assert_eq!(problem(make(&[])), ParamProblem::Required);
    assert_eq!(
        problem(make(&[("name", ParamValue::Text("abcde".into()))])),
        ParamProblem::TooLong { max: 4 }
    );
    assert_eq!(problem(make(&[("name", ParamValue::Text("AB".into()))])), ParamProblem::NoMatch);
    assert_eq!(
        problem(make(&[("name", ParamValue::Text("ab".into())), ("mode", ParamValue::Text("x".into()))])),
        ParamProblem::NotAChoice
    );
    let cue = make(&[("name", ParamValue::Text("ab".into())), ("mode", ParamValue::Number(2.0))]).unwrap();
    assert_eq!(cue.title, "ab Two");
    let CueKind::Osc(osc) = &cue.kind else { panic!() };
    assert_eq!(osc.messages[0].address, "/ab/2");
}

#[test]
fn refuses_broken_libraries() {
    let with = |preset: serde_json::Value| parse_json(library(json!([preset])));
    let marked = [b"\xEF\xBB\xBF".as_slice(), library(json!([])).to_string().as_bytes()].concat();
    assert!(parse(&marked).is_ok(), "a byte order mark is none of the content");
    assert!(matches!(parse(b"{"), Err(LibraryError::Invalid { .. })));
    assert!(matches!(
        parse_json(json!({ "format": "jqshow", "version": 1 })),
        Err(LibraryError::WrongFormat { found }) if found == "jqshow"
    ));
    let mut newer = library(json!([]));
    newer["version"] = json!(99);
    assert!(matches!(parse_json(newer), Err(LibraryError::TooNew { found: 99, .. })));
    assert!(matches!(
        parse_json(library(json!([mute_preset(), mute_preset()]))),
        Err(LibraryError::Duplicate { part: Part::Preset, .. })
    ));
    let mut preset = mute_preset();
    preset["category"] = json!("nope");
    assert!(matches!(with(preset), Err(LibraryError::UnknownCategory { .. })));
    let mut preset = mute_preset();
    preset["params"][0]["default"] = json!(40);
    assert!(matches!(
        with(preset),
        Err(LibraryError::Param { problem: ParamProblem::OutOfRange { .. }, .. })
    ));
    let mut preset = mute_preset();
    preset["params"][1]["map"] = json!([[0, 0], [0, 1]]);
    assert!(matches!(with(preset), Err(LibraryError::Param { problem: ParamProblem::Map, .. })));
    let mut preset = mute_preset();
    preset["cue"]["device"] = json!("other");
    assert!(matches!(with(preset), Err(LibraryError::Cue { problem: CueProblem::UnknownDevice { .. }, .. })));
    let mut preset = mute_preset();
    preset["cue"]["messages"][0]["address"] = json!("/ch/{chan}");
    assert!(matches!(
        with(preset),
        Err(LibraryError::Template { error: TemplateError::UnknownParam { .. }, .. })
    ));
    let mut preset = mute_preset();
    preset["title"]["de"] = json!("{ch:label}");
    assert!(matches!(with(preset), Err(LibraryError::Template { error: TemplateError::NoLabel { .. }, .. })));
    // A value only out of range at a parameter's end: MIDI channels are u8.
    let midi = json!({ "id": "m", "revision": 1, "title": { "en": "M" },
        "params": [{ "id": "ch", "label": { "en": "Ch" }, "type": "int", "min": 0, "max": 300, "default": 0 }],
        "cue": { "type": "midi", "messages": [{ "kind": "program_change", "channel": "{ch}", "program": 0 }] } });
    assert!(matches!(with(midi), Err(LibraryError::Cue { problem: CueProblem::Invalid { .. }, .. })));
    let media = json!({ "id": "s", "revision": 1, "title": { "en": "S" }, "cue": { "type": "sound", "file": "a.wav" } });
    assert!(matches!(with(media), Err(LibraryError::Cue { problem: CueProblem::Media, .. })));
    let hotkey = json!({ "id": "h", "revision": 1, "title": { "en": "H" },
        "cue": { "type": "wait", "duration": 1.0, "hotkey": { "code": "KeyA" } } });
    assert!(matches!(with(hotkey), Err(LibraryError::Cue { problem: CueProblem::Trigger, .. })));
}

#[test]
fn groups_get_ids_and_keep_their_inner_references() {
    let inner = "00000000-0000-4000-8000-0000000000aa";
    let preset = json!({ "id": "g", "revision": 1, "title": { "en": "G" }, "cue": {
        "type": "group", "cues": [
            { "id": inner, "type": "wait", "duration": 1.0 },
            { "type": "goto", "target": inner },
        ] } });
    let lib = parse_json(library(json!([preset]))).unwrap();
    let cue = instantiate(&lib, lib.preset("g").unwrap(), &BTreeMap::new(), "en").unwrap();
    let CueKind::Group(group) = &cue.kind else { panic!() };
    assert_ne!(group.cues[0].id.0.to_string(), inner, "ids are renewed");
    let CueKind::GoTo(goto) = &group.cues[1].kind else { panic!() };
    assert_eq!(goto.target, Some(group.cues[0].id));
    // A reference outside the preset is refused.
    let outside = json!({ "id": "o", "revision": 1, "title": { "en": "O" }, "cue": { "type": "goto", "target": inner } });
    assert!(matches!(
        parse_json(library(json!([outside]))),
        Err(LibraryError::Cue { problem: CueProblem::OutsideTarget, .. })
    ));
}

/// A case of `needed_version` (none yet) goes here with a library that needs it and one that does not.
#[test]
fn a_library_needs_the_lowest_version_that_holds_it() {
    let cut = json!({ "type": "sound", "parts": [{ "from": 0, "to": 1 }] });
    let preset = json!({ "id": "p", "revision": 1, "title": { "en": "P" }, "cue": cut });
    let mut lib = library(json!([preset]));
    assert_eq!(needed_version(&parse_json(lib.clone()).unwrap()), BASE_VERSION);
    lib["version"] = (VERSION + 1).into();
    assert_eq!(parse_json(lib), Err(LibraryError::TooNew { found: VERSION + 1, current: VERSION }));
}

/// `format-5` is a library saved in 0.10.0, `format-6` one of a development build after it.
#[test]
fn libraries_of_older_programs_are_converted() {
    use jq_show::{FadeCurve, FadeCurves, FadeDomain, FadeShape};
    let old = parse(include_bytes!("fixtures/format-5.jqlibrary")).unwrap();
    assert_eq!(old.version, VERSION);
    let make = |lib: &Library, id: &str| {
        instantiate(lib, lib.preset(id).unwrap(), &BTreeMap::new(), "en").unwrap().kind
    };
    let fades = |kind: &CueKind| {
        let CueKind::Sound(sound) = kind else { panic!("{kind:?}") };
        sound.curves.clone()
    };
    let volume = |kind: &CueKind| {
        let CueKind::Volume(volume) = kind else { panic!("{kind:?}") };
        volume.clone()
    };
    let ease = |shape| FadeCurve::new(FadeDomain::Decibel, shape);
    assert_eq!(fades(&make(&old, "sound-linear")), FadeCurves::both(FadeCurve::LINEAR));
    assert_eq!(fades(&make(&old, "sound-missing")), FadeCurves::default());
    let CueKind::Group(group) = make(&old, "group") else { panic!() };
    let bottom = FadeCurves { fade_in: ease(FadeShape::EaseIn), fade_out: ease(FadeShape::EaseOut) };
    assert_eq!(fades(&group.cues[0].kind), bottom);
    assert_eq!(volume(&group.cues[1].kind).curve, FadeCurve::DECIBEL);
    // A level stays a parameter.
    let fade = volume(&make(&old, "fade"));
    assert_eq!((fade.volume_db, fade.curve), (Some(-10.0), ease(FadeShape::EaseOut)));
    let louder = params(&[("level", ParamValue::Number(-3.0))]);
    let louder = instantiate(&old, old.preset("fade").unwrap(), &louder, "en").unwrap();
    assert_eq!(volume(&louder.kind).volume_db, Some(-3.0));
    // Converted once: what it is now reads back the same.
    assert_eq!(parse(&serde_json::to_vec(&old).unwrap()).unwrap(), old);

    let new = parse(include_bytes!("fixtures/format-6.jqlibrary")).unwrap();
    let curves: Vec<_> = new.curves.iter().map(|preset| preset.curve.clone()).collect();
    let fader = FadeCurve::new(FadeDomain::Fader, FadeShape::EaseOut);
    assert_eq!(curves, [FadeCurve::LINEAR, fader, FadeCurve::SLOW_TOP]);
}

/// Nothing ever went by the program version an older library named (`min_app`).
#[test]
fn an_older_library_loses_only_its_program_version() {
    let mut old = library(json!([]));
    let without = parse_json(old.clone()).unwrap();
    old["min_app"] = json!("0.5.0");
    let read = parse_json(old).unwrap();
    assert_eq!(read, without);
    assert!(serde_json::to_value(&read).unwrap().get("min_app").is_none());
}

/// Where a preset's cues play and what they act on, also given by a parameter.
#[test]
fn outputs_of_older_presets_become_busses() {
    use jq_show::BusSend;
    let preset = json!({
        "id": "p", "revision": 1, "title": { "en": "P" },
        "params": [{ "id": "out", "label": { "en": "Output" }, "type": "text", "default": "foyer" }],
        "cue": { "type": "group", "cues": [
            { "type": "sound", "output": "{out}", "others": { "effect": "duck", "scope": "output" } },
            { "type": "volume", "targets": { "output": "{out}" }, "action": "fade_stop" },
            { "type": "sound" },
        ] },
    });
    let lib = parse_json(library(json!([preset]))).unwrap();
    let made = |given: &[(&str, ParamValue)]| {
        let made = instantiate(&lib, &lib.presets[0], &params(given), "en").unwrap();
        let CueKind::Group(group) = made.kind else { panic!() };
        group.cues
    };
    for (given, bus) in [(vec![], "foyer"), (vec![("out", ParamValue::Text("side".into()))], "side")] {
        let cues = made(&given);
        assert_eq!(cues[0].kind.busses().unwrap(), [BusSend::new(bus)]);
        assert_eq!(cues[0].others.as_ref().unwrap().scope, jq_show::OthersScope::Bus);
        assert_eq!(cues[1].kind.targets(), Some(&Targets::Bus { bus: bus.into() }));
        assert_eq!(cues[2].kind.busses().unwrap(), [BusSend::new("main")]);
    }
}

/// Which input a live cue plays is the show's: a preset that names one all the same (made by hand) does not bring it.
#[test]
fn a_live_cue_of_a_preset_has_no_input() {
    let cue = json!({ "type": "live", "input": "mic", "duration": 30.0, "fade_in": 1.0 });
    let preset = json!({ "id": "p", "revision": 1, "title": { "en": "P" }, "cue": cue });
    let lib = parse_json(library(json!([preset]))).unwrap();
    let made = instantiate(&lib, &lib.presets[0], &params(&[]), "en").unwrap();
    let live = jq_show::LiveCue { duration: Some(30.0), fade_in: 1.0, ..jq_show::LiveCue::new("") };
    assert_eq!(made.kind, CueKind::Live(live));
}

/// Neither is the input saved with a preset, nor is it a difference from it, nor changed by an update.
#[test]
fn the_input_of_a_live_cue_is_not_the_presets() {
    let live = |input: &str, volume_db| {
        Cue::new(CueKind::Live(jq_show::LiveCue { volume_db, ..jq_show::LiveCue::new(input) }))
    };
    let group = |cues| Cue::new(CueKind::Group(jq_show::GroupCue { cues, ..Default::default() }));
    let named = |name: &str| Text(BTreeMap::from([("en".to_owned(), name.to_owned())]));
    let draft = || PresetDraft {
        replace: None,
        category: None,
        new_category: None,
        title: named("Host"),
        description: Text::default(),
        keywords: BTreeMap::new(),
        params: Vec::new(),
    };
    for own in [live("mic", -6.0), group(vec![live("mic", -6.0), live("", 0.0)])] {
        let mut lib = new_library(named("Mine"), String::new());
        let saved = add_preset_from_cue(&mut lib, &own, &[], draft(), "en").unwrap();
        let preset = lib.preset(&saved.preset).unwrap();
        assert!(!preset.cue.to_string().contains("input"), "{}", preset.cue);
        let mut made = instantiate(&lib, preset, &params(&[]), "en").unwrap();
        // What the caller gives new live cues does not reach one that is there.
        made.change_live(&mut |live| live.input = "line".into());
        let titles = titles(preset, &params(&[]));
        let mut cue = Cue { title: made.title.clone(), ..own };
        assert_eq!(diff(&cue, &made, &titles), Vec::<String>::new());
        cue.change_live(&mut |live| live.volume_db = -20.0);
        assert_eq!(diff(&cue, &made, &titles).len(), 1);
        let inputs = |cue: &Cue| {
            let mut found = Vec::new();
            cue.clone().change_live(&mut |live| found.push((live.input.clone(), live.volume_db)));
            found
        };
        let updated = inputs(&apply(&cue, &made, None).unwrap());
        assert_eq!(updated[0], ("mic".into(), -6.0));
        assert!(updated.len() == 1 || updated[1] == (String::new(), 0.0), "none stays none");
    }
}

/// What the triggers of a sound cue start is the show's, as an input is: a preset has none of it, and an update keeps it.
#[test]
fn a_trigger_of_a_preset_starts_none_of_the_lists_cues() {
    use jq_show::{CueStart, Mark, Passes, SoundCue};
    let started = CueStart::Link(jq_show::CueId::new());
    let mut trigger = Mark::trigger(2.0, Some(started.clone()));
    trigger.as_trigger_mut().unwrap().passes = Passes::only([2]);
    let marks = vec![Mark::jump(1.0), trigger];
    let own = Cue::new(CueKind::Sound(SoundCue { marks: marks.clone(), ..SoundCue::placeholder() }));
    let mut lib = new_library(Text(BTreeMap::from([("en".into(), "Mine".into())])), String::new());
    let draft = PresetDraft {
        replace: None,
        category: None,
        new_category: None,
        title: Text(BTreeMap::from([("en".into(), "Song".into())])),
        description: Text::default(),
        keywords: BTreeMap::new(),
        params: Vec::new(),
    };
    let saved = add_preset_from_cue(&mut lib, &own, &[], draft, "en").unwrap();
    let preset = lib.preset(&saved.preset).unwrap();
    assert!(!preset.cue.to_string().contains("link"), "{}", preset.cue);
    // Nor one written into the library by hand.
    let mut by_hand = preset.clone();
    by_hand.cue["marks"] = serde_json::to_value(&marks).unwrap();
    for preset in [preset, &by_hand] {
        let made = instantiate(&lib, preset, &params(&[]), "en").unwrap();
        let found: Vec<_> =
            made.triggers().map(|(place, own)| (place.at, own.starts.clone(), own.passes.clone())).collect();
        assert_eq!(found, [(2.0, None, Passes::only([2]))]);
        let titles = titles(preset, &params(&[]));
        let mut cue = Cue { title: made.title.clone(), ..own.clone() };
        assert_eq!(diff(&cue, &made, &titles), Vec::<String>::new());
        cue.change_triggers(&mut |trigger| trigger.passes = Passes::Every);
        assert_eq!(diff(&cue, &made, &titles), ["marks"]);
        assert_eq!(apply(&cue, &made, None).unwrap().kind, own.kind);
    }
}

/// The own cues of triggers are part of a preset, with what they do to the cue and to each other. Each cue made has them
/// with ids of its own, which an update keeps.
#[test]
fn a_preset_brings_the_own_cues_of_its_triggers() {
    use jq_show::{CueStart, GroupCue, Mark, SoundCue};
    let inner = Cue::new(CueKind::Sound(SoundCue {
        marks: vec![Mark::trigger(1.0, Some(CueStart::Link(CueId::new())))],
        ..SoundCue::placeholder()
    }));
    let inner_id = inner.id;
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner], ..GroupCue::default() }));
    let mut own = Cue::new(CueKind::Sound(SoundCue::placeholder()));
    let fade = json!({ "type": "volume", "targets": [own.id, inner_id], "action": "fade_out" });
    let fade = Cue::new(serde_json::from_value(fade).unwrap());
    let CueKind::Sound(sound) = &mut own.kind else { unreachable!() };
    sound.marks = [(1.0, group), (2.0, fade)]
        .map(|(at, cue)| Mark::trigger(at, Some(CueStart::Own(Box::new(cue)))))
        .into();
    let mut lib = new_library(Text(BTreeMap::from([("en".into(), "Mine".into())])), String::new());
    let draft = PresetDraft {
        replace: None,
        category: None,
        new_category: None,
        title: Text(BTreeMap::from([("en".into(), "Song".into())])),
        description: Text::default(),
        keywords: BTreeMap::new(),
        params: Vec::new(),
    };
    let saved = add_preset_from_cue(&mut lib, &own, &[], draft, "en").unwrap();
    let preset = lib.preset(&saved.preset).unwrap();
    assert!(!preset.cue.to_string().contains("link"), "{}", preset.cue);

    let ids = |cue: &Cue| -> Vec<CueId> { cue.with_own().into_iter().map(|cue| cue.id).collect() };
    let targets = |cue: &Cue| match &cue.own_cues()[1].kind {
        CueKind::Volume(volume) => volume.targets.clone(),
        other => panic!("{other:?}"),
    };
    let made = [(); 2].map(|()| instantiate(&lib, preset, &params(&[]), "en").unwrap());
    let all: HashSet<CueId> = [&own, &made[0], &made[1]].into_iter().flat_map(ids).collect();
    assert_eq!(all.len(), 3 * 4, "each has ids of its own");
    for cue in &made {
        let own = cue.own_cues();
        let CueKind::Group(group) = &own[0].kind else { panic!("{own:?}") };
        let inner = &group.cues[0];
        assert!(inner.triggers().all(|(_, trigger)| trigger.starts.is_none()));
        assert_eq!(targets(cue), Targets::Cues(vec![cue.id, inner.id]));
    }

    let [first, second] = made;
    let titles = titles(preset, &params(&[]));
    assert_eq!(diff(&first, &second, &titles), Vec::<String>::new());
    let mut changed = first.clone();
    changed.change_triggers(&mut |trigger| {
        if let Some(own) = trigger.own_cue_mut() {
            own.title = "Mine".into();
        }
    });
    assert_eq!(diff(&changed, &second, &titles), ["marks"]);
    let updated = apply(&changed, &second, None).unwrap();
    assert_eq!(ids(&updated), ids(&first));
    assert_eq!(targets(&updated), targets(&first));
    assert_eq!(updated.kind, first.kind);
}

/// The devices own cues of triggers send to and the inputs they play are seen to as those of any other cue.
#[test]
fn own_cues_of_a_preset_reach_the_shows_devices_and_inputs() {
    let send = json!({ "at": 1.0, "trigger": { "starts": { "cue": { "id": CueId::new(), "type": "osc", "device": "desk", "messages": [] } } } });
    let mic = json!({ "at": 2.0, "trigger": { "starts": { "cue": { "id": CueId::new(), "type": "live", "input": "mic" } } } });
    let mut cue: Cue = serde_json::from_value(json!({
        "id": CueId::new(), "type": "sound", "file": "", "marks": [
            send, mic,
        ],
    }))
    .unwrap();
    assert_eq!(device_templates(&cue), ["desk"]);
    let devices = [jq_show::NetDevice {
        id: "desk".into(),
        name: "Lights".into(),
        host: "10.0.0.2".into(),
        port: 8000,
        template: None,
    }];
    let mut lib = new_library(Text(BTreeMap::from([("en".into(), "Mine".into())])), String::new());
    let draft = PresetDraft {
        replace: None,
        category: None,
        new_category: None,
        title: Text(BTreeMap::from([("en".into(), "Song".into())])),
        description: Text::default(),
        keywords: BTreeMap::new(),
        params: Vec::new(),
    };
    let saved = add_preset_from_cue(&mut lib, &cue, &devices, draft, "en").unwrap();
    let made = instantiate(&lib, lib.preset(&saved.preset).unwrap(), &params(&[]), "en").unwrap();
    assert_eq!(device_templates(&made), [lib.devices[0].id.clone()]);
    let input = |cue: &Cue| match &cue.own_cues()[1].kind {
        CueKind::Live(live) => live.input.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(input(&made), "", "which one is the show's");
    cue.title.clone_from(&made.title);
    assert_eq!(input(&apply(&cue, &made, None).unwrap()), "mic", "an update keeps it");
    map_devices(&mut cue, &|device| Some(format!("{device}-2")));
    assert_eq!(device_templates(&cue), ["desk-2"]);
}

/// What a preset cannot have (media files, keys, cues of the show) it cannot have in an own cue of a trigger either.
#[test]
fn own_cues_of_a_preset_are_checked_like_any() {
    let made = |own: Value| {
        let marks = json!([{ "at": 1.0, "trigger": { "starts": { "cue": own } } }]);
        let preset = json!({
            "id": "p", "revision": 1, "title": { "en": "P" }, "cue": { "type": "sound", "marks": marks },
        });
        parse_json(library(json!([preset])))
    };
    for good in
        [json!({ "type": "sound" }), json!({ "type": "volume", "targets": "all", "action": "fade_out" })]
    {
        made(good).unwrap();
    }
    for bad in [
        json!({ "type": "sound", "file": "a.wav" }),
        json!({ "type": "sound", "hotkey": "F5" }),
        json!({ "type": "volume", "targets": [CueId::new()], "action": "fade_out" }),
        json!({ "type": "group", "cues": [{ "type": "sound", "file": "a.wav" }] }),
    ] {
        assert!(made(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn a_preset_brings_the_key_of_its_duck() {
    let duck = json!({ "effect": "duck", "key": { "threshold_db": -25.0 } });
    let preset = json!({
        "id": "p", "revision": 1, "title": { "en": "P" },
        "cue": { "type": "sound", "others": duck },
    });
    let lib = parse_json(library(json!([preset]))).unwrap();
    let made = instantiate(&lib, &lib.presets[0], &params(&[]), "en").unwrap();
    let key = jq_show::DuckKey { threshold_db: -25.0, ..Default::default() };
    assert_eq!(made.others.unwrap().key, Some(key));
}

/// A preset made by hand may have a parameter for its curve; it cannot choose one any more, but the library stays.
#[test]
fn a_parameter_for_a_curve_becomes_its_default() {
    let label = json!({ "en": "Curve" });
    let choice = |value: &str| json!({ "value": value, "label": { "en": value } });
    let preset = json!({
        "id": "p", "revision": 1, "title": { "en": "P" },
        "params": [{ "id": "curve", "label": label, "type": "choice", "default": "decibel",
                     "values": [choice("linear"), choice("decibel")] }],
        "cue": { "type": "volume", "targets": "all", "action": "fade_stop", "curve": "{curve}" },
    });
    let lib = parse_json(library(json!([preset]))).unwrap();
    let CueKind::Volume(fade) =
        instantiate(&lib, &lib.presets[0], &params(&[("curve", ParamValue::Text("linear".into()))]), "en")
            .unwrap()
            .kind
    else {
        panic!()
    };
    assert_eq!(fade.curve, jq_show::FadeCurve::DECIBEL);
}

#[test]
fn diff_and_apply_work_per_field() {
    let lib = parse_json(library(json!([mute_preset()]))).unwrap();
    let preset = lib.preset("mute").unwrap();
    let given = params(&[("ch", ParamValue::Number(3.0))]);
    let made = instantiate(&lib, preset, &given, "en").unwrap();
    let mut cue = made.clone();
    cue.number = "7".into();
    cue.notes = "mine".into();
    cue.pre_wait = 1.0;
    let titles = titles(preset, &cue.preset.as_ref().unwrap().params);
    assert_eq!(diff(&cue, &made, &titles), vec!["notes", "pre_wait"]);
    // The title in another language of the preset is still the preset's.
    cue.title = "Kanal 3 stumm".into();
    assert_eq!(diff(&cue, &made, &titles), vec!["notes", "pre_wait"]);
    let fresh = instantiate(&lib, preset, &given, "en").unwrap();
    let reset = apply(&cue, &fresh, Some(&["pre_wait".into()])).unwrap();
    assert_eq!(
        (reset.id, reset.number.as_str(), reset.pre_wait, reset.notes.as_str()),
        (cue.id, "7", 0.0, "mine")
    );
    let all = apply(&cue, &fresh, None).unwrap();
    assert_eq!((all.id, all.notes.as_str(), all.title.as_str()), (cue.id, "", "Mute 3"));
    // Taking a type field from a cue of another type takes the whole type.
    let mut other = cue.clone();
    other.kind = CueKind::Wait(jq_show::WaitCue { duration: 2.0 });
    let back = apply(&other, &fresh, Some(&["messages".into()])).unwrap();
    assert_eq!(back.kind, fresh.kind);
    assert_eq!(param_fields(preset), vec!["messages", "title"]);
}

#[test]
fn a_groups_cues_are_compared_and_reset_by_position() {
    let inner = "00000000-0000-4000-8000-0000000000aa";
    let preset = json!({ "id": "g", "revision": 1, "title": { "en": "G" }, "cue": { "type": "group", "cues": [
        { "id": inner, "type": "wait", "duration": 1.0 },
        { "type": "pause", "targets": [inner], "action": "pause" },
    ] } });
    let lib = parse_json(library(json!([preset]))).unwrap();
    let make = || instantiate(&lib, lib.preset("g").unwrap(), &BTreeMap::new(), "en").unwrap();
    fn inner_of(cue: &mut Cue) -> &mut Vec<Cue> {
        let CueKind::Group(group) = &mut cue.kind else { panic!() };
        &mut group.cues
    }
    let mut cue = make();
    inner_of(&mut cue)[0].number = "3.1".into();
    assert_eq!(diff(&cue, &make(), &["G".into()]), Vec::<String>::new(), "as the preset makes it");

    let before = cue.clone();
    inner_of(&mut cue)[0].kind = CueKind::Wait(jq_show::WaitCue { duration: 5.0 });
    assert_eq!(diff(&cue, &make(), &["G".into()]), ["cues"]);
    assert_eq!(apply(&cue, &make(), None).unwrap(), before, "ids, numbers and references stay");
}

#[test]
fn bundled_x32_library_makes_its_cues() {
    let lib = bundled("x32.jqlibrary");
    assert_eq!(lib.presets.len(), 25);
    assert_eq!(lib.languages(), vec!["de", "en"]);
    let make = |id: &str, list: &[(&str, ParamValue)]| {
        let cue = instantiate(&lib, lib.preset(id).unwrap(), &params(list), "en").unwrap();
        let CueKind::Osc(osc) = cue.kind else { panic!() };
        assert_eq!(osc.device.as_deref(), Some("x32"));
        (cue.title, osc.messages[0].address.clone(), osc.messages[0].args.clone())
    };
    let number = ParamValue::Number;
    assert_eq!(
        make("ch-mute", &[("ch", number(5.0))]),
        ("Ch 5: Mute".into(), "/ch/05/mix/on".into(), vec![OscArg::Int(0)])
    );
    assert_eq!(make("dca-mute", &[("n", number(3.0)), ("state", number(1.0))]).1, "/dca/3/on");
    assert_eq!(
        make("bus-fader", &[("n", number(12.0)), ("level", number(-10.0))]),
        ("Bus 12 fader to -10 dB".into(), "/bus/12/mix/fader".into(), vec![OscArg::Float(0.5)])
    );
    assert_eq!(make("main-fader", &[]).2, vec![OscArg::Float(0.75)]);
    assert_eq!(make("ch-send-level", &[("ch", number(2.0)), ("bus", number(16.0))]).1, "/ch/02/mix/16/level");
    assert_eq!(
        make("scene", &[("scene", number(7.0))]),
        ("Recall scene 07".into(), "/-action/goscene".into(), vec![OscArg::Int(7)])
    );
    assert_eq!(make("talkback", &[("talk", ParamValue::Text("B".into()))]).1, "/-stat/talk/B");
    assert!(
        instantiate(&lib, lib.preset("ch-name").unwrap(), &BTreeMap::new(), "en").is_err(),
        "name is required"
    );
}

#[test]
fn bundled_magicq_library_makes_its_cues() {
    let lib = bundled("magicq.jqlibrary");
    assert_eq!(lib.presets.len(), 14);
    let number = ParamValue::Number;
    let osc = |id: &str, list: &[(&str, ParamValue)]| {
        let cue = instantiate(&lib, lib.preset(id).unwrap(), &params(list), "de").unwrap();
        let CueKind::Osc(osc) = cue.kind else { panic!() };
        (cue.title, osc.messages[0].address.clone(), osc.messages[0].args.clone())
    };
    assert_eq!(osc("pb-go", &[("pb", number(4.0))]), ("PB 4 GO".into(), "/pb/4/go".into(), vec![]));
    assert_eq!(osc("pb-level", &[("pct", number(50.0))]).2, vec![OscArg::Int(50)]);
    assert_eq!(osc("pb-jump", &[("cue", ParamValue::Text("5.5".into()))]).1, "/pb/1/5.5");
    assert!(
        instantiate(
            &lib,
            lib.preset("pb-jump").unwrap(),
            &params(&[("cue", ParamValue::Text("x".into()))]),
            "en"
        )
        .is_err()
    );
    assert_eq!(
        osc("exec", &[("page", number(2.0)), ("item", number(15.0)), ("pct", number(40.0))]),
        ("Execute 2/15 auf 40 %".into(), "/exec/2/15".into(), vec![OscArg::Float(0.4)])
    );
    let cue = instantiate(
        &lib,
        lib.preset("msc-go").unwrap(),
        &params(&[("cue", ParamValue::Text("12.5".into()))]),
        "en",
    )
    .unwrap();
    assert_eq!(cue.title, "MSC GO 12.5");
    let CueKind::Midi(midi) = cue.kind else { panic!() };
    assert_eq!(
        midi.messages,
        vec![MidiMessage::Msc {
            device: 127,
            command: MscCommand::Go,
            cue: "12.5".into(),
            list: String::new()
        }]
    );
    let stop = instantiate(&lib, lib.preset("msc-stop").unwrap(), &BTreeMap::new(), "en").unwrap();
    assert_eq!(stop.title, "MSC STOP");
}

#[test]
fn curves_are_added_replaced_by_name_and_removed() {
    use jq_show::{CurveRef, FadeCurve, FadeDomain, FadeShape};
    let mut lib = new_library(Text(BTreeMap::from([("en".into(), "Mine".into())])), String::new());
    let noted = FadeCurve {
        preset: Some(CurveRef { library: lib.id, preset: "x".into(), name: "X".into() }),
        ..FadeCurve::new(FadeDomain::Fader, FadeShape::EaseIn)
    };
    let id = add_curve(&mut lib, " Slow burn ", noted.clone(), "en").unwrap();
    assert_eq!((id.as_str(), lib.revision), ("slow-burn", 2));
    assert_eq!(lib.curve(&id).unwrap().curve, noted.unnoted(), "without the note of another preset");
    assert_eq!(
        add_curve(&mut lib, "Slow burn", FadeCurve::LINEAR, "de").unwrap(),
        id,
        "replaced by its name"
    );
    let preset = lib.curve(&id).unwrap();
    assert_eq!((preset.revision, &preset.curve, lib.curves.len()), (2, &FadeCurve::LINEAR, 1));
    assert_eq!(add_curve(&mut lib, "Slow-burn!", FadeCurve::LINEAR, "en").unwrap(), "slow-burn-2");
    assert!(add_curve(&mut lib, " ", FadeCurve::LINEAR, "en").is_err());
    let read = parse(&serde_json::to_vec(&lib).unwrap()).unwrap();
    assert_eq!(read, lib);
    let mut twice = lib.clone();
    twice.curves[1].id = id.clone();
    assert!(matches!(validate(&twice), Err(LibraryError::Duplicate { part: Part::Curve, .. })));
    let mut edited = lib.clone();
    edited.curves[1].curve = FadeCurve::S_CURVE;
    raise_revisions(&lib, &mut edited);
    assert_eq!((edited.curves[0].revision, edited.curves[1].revision), (2, 2));
    assert!(remove_curve(&mut lib, &id) && !remove_curve(&mut lib, &id));
}

#[test]
fn the_curves_of_a_cue_are_one_field() {
    use jq_show::{FadeCurve, FadeCurves};
    let preset = json!({ "id": "s", "revision": 1, "title": { "en": "S" }, "cue": { "type": "sound" } });
    let lib = parse_json(library(json!([preset]))).unwrap();
    let made = instantiate(&lib, lib.preset("s").unwrap(), &BTreeMap::new(), "en").unwrap();
    let mut cue = made.clone();
    let CueKind::Sound(sound) = &mut cue.kind else { panic!() };
    sound.curves = FadeCurves { fade_in: FadeCurve::LINEAR, ..FadeCurves::default() };
    assert_eq!(diff(&cue, &made, &[]), ["curve"]);
    assert_eq!(apply(&cue, &made, Some(&["curve".into()])).unwrap().kind, made.kind);
    assert_eq!(apply(&made, &cue, Some(&["curve".into()])).unwrap().kind, cue.kind);
}

fn effects() -> Vec<Effect> {
    [EffectType::Eq, EffectType::Reverb].map(|kind| Effect::new(EffectKind::new(kind, false))).to_vec()
}

/// Whether two chains are set alike, whatever the ids.
fn alike(one: &[Effect], other: &[Effect]) -> bool {
    let set = |effects: &[Effect]| {
        effects.iter().map(|effect| (effect.off, effect.kind.clone())).collect::<Vec<_>>()
    };
    set(one) == set(other)
}

#[test]
fn chains_of_effects_are_added_replaced_by_name_and_removed() {
    let mut lib = new_library(Text(BTreeMap::from([("en".into(), "Mine".into())])), String::new());
    let before = serde_json::to_value(&lib).unwrap();
    assert!(before.get("chains").is_none(), "left out while there is none");
    let mut own = effects();
    own[0].off = true;
    let id = add_chain(&mut lib, " Big hall ", &own, "en").unwrap();
    assert_eq!((id.as_str(), lib.revision), ("big-hall", 2));
    let stored = &lib.chain(&id).unwrap().effects;
    assert!(alike(stored, &own) && stored.iter().all(|effect| effect.id == EffectId::NONE));
    let [one, two] = [0, 1].map(|_| lib.chain(&id).unwrap().noted(lib.id, "de"));
    assert!(alike(&one.effects, &own));
    assert_eq!(
        (one.library, one.preset.as_str(), one.revision, one.name.as_str()),
        (lib.id, "big-hall", 2, "Big hall")
    );
    let ids: HashSet<_> = one.effects.iter().chain(&two.effects).map(|effect| effect.id).collect();
    assert_eq!(ids.len(), 4, "each copy has its own");

    assert_eq!(add_chain(&mut lib, "Big hall", &own[1..], "de").unwrap(), id, "replaced by its name");
    let preset = lib.chain(&id).unwrap();
    assert_eq!((preset.revision, preset.effects.len(), lib.chains.len()), (3, 1, 1));
    assert_eq!(add_chain(&mut lib, "Big-hall!", &own, "de").unwrap(), "big-hall-2");
    assert_eq!(lib.languages(), ["de", "en"]);
    let unchanged = lib.clone();
    assert!(add_chain(&mut lib, " ", &own, "en").is_err());
    assert_eq!(lib, unchanged);
    let file = serde_json::to_value(&lib).unwrap();
    assert!(file["chains"][0]["effects"][0].get("id").is_none());
    assert_eq!(parse_json(file.clone()).unwrap(), lib);

    // Made by hand: too much and out of range.
    let mut wild = file.clone();
    wild["chains"][0]["effects"] = json!(vec![json!({ "id": own[0].id, "kind": "delay", "time": 99 }); 10]);
    let read = parse_json(wild).unwrap().chains[0].effects.clone();
    assert!(read.len() == MAX_EFFECTS && read.iter().all(|effect| effect.id == EffectId::NONE));
    assert_eq!(read[0].kind.value(EffectValue::Time), Some(4.0));
    let mut twice = lib.clone();
    twice.chains[1].id.clone_from(&id);
    assert!(matches!(validate(&twice), Err(LibraryError::Duplicate { part: Part::Chain, .. })));
    let mut unnamed = lib.clone();
    unnamed.chains[1].name = Text::default();
    assert_eq!(validate(&unnamed), Err(LibraryError::NoTitle { preset: "big-hall-2".into() }));

    let mut edited = lib.clone();
    edited.chains[1].effects.clear();
    raise_revisions(&lib, &mut edited);
    assert_eq!((edited.chains[0].revision, edited.chains[1].revision), (3, 5));
    assert!(replace_chain(&mut lib, &id, &own) && !replace_chain(&mut lib, "none", &own));
    assert_eq!((lib.chain(&id).unwrap().revision, lib.revision), (4, 5));
    assert!(remove_chain(&mut lib, &id) && !remove_chain(&mut lib, &id));
    // One stored under the name of one that is gone is a later one.
    assert_eq!(add_chain(&mut lib, "Big hall", &own, "en").unwrap(), id);
    assert_eq!(lib.chain(&id).unwrap().revision, 7);
}

/// An effect cue as a preset: what it holds, and what of it is left alone.
#[test]
fn a_preset_of_an_effect_cue_brings_its_state() {
    let mut lib = new_library(Text(BTreeMap::from([("en".into(), "Mine".into())])), String::new());
    let mut held = jq_show::EffectCue::new(jq_show::Targets::All(jq_show::AllKeyword::All));
    held.take_state(&effects().into());
    held.set_included(held.chain[1].id, false);
    let own = Cue { title: "Far".into(), ..Cue::new(CueKind::Effect(held)) };
    let draft = PresetDraft {
        replace: None,
        category: None,
        new_category: None,
        title: Text(BTreeMap::from([("en".into(), "Far".into())])),
        description: Text::default(),
        keywords: BTreeMap::new(),
        params: vec![],
    };
    let id = add_preset_from_cue(&mut lib, &own, &[], draft, "en").unwrap().preset;
    let made = instantiate(&lib, lib.preset(&id).unwrap(), &BTreeMap::new(), "en").unwrap();
    let state = |cue: &Cue| match &cue.kind {
        CueKind::Effect(effect) => effect.clone(),
        other => panic!("{other:?}"),
    };
    let included = |cue: &Cue| state(cue).included().iter().map(|(name, _)| *name).collect::<Vec<_>>();
    assert!(alike(&state(&made).chain, &effects()));
    assert_eq!((included(&made), included(&made).len()), (included(&own), effects().len() - 1));

    // One placed from it keeps the ids it has, and what it leaves alone is compared by them.
    let mut placed = made.clone();
    let CueKind::Effect(effect) = &mut placed.kind else { panic!() };
    effect.take_state(&effects().into());
    let other = effect.chain.copy();
    (effect.chain, effect.left_alone) = (other, Vec::new());
    effect.set_included(effect.chain[1].id, false);
    assert_eq!(diff(&placed, &made, &[]), [""; 0]);
    let ids = |cue: &Cue| state(cue).chain.iter().map(|effect| effect.id).collect::<Vec<_>>();
    let before = ids(&placed);
    let CueKind::Effect(effect) = &mut placed.kind else { panic!() };
    effect.set_included(before[1], true);
    effect.set_included(before[0], false);
    assert_eq!(diff(&placed, &made, &[]), ["left_alone"]);
    let taken = apply(&placed, &made, None).unwrap();
    assert_eq!((ids(&taken), included(&taken)), (before, included(&made)));
}

#[test]
fn a_preset_brings_its_effects_and_those_at_its_place_go_on() {
    let mut lib = new_library(Text(BTreeMap::from([("en".into(), "Mine".into())])), String::new());
    let from = ChainPreset { id: "x".into(), revision: 1, name: Text::default(), effects: effects() };
    let noted = jq_show::Chain::from(from.noted(uuid::Uuid::new_v4(), "en"));
    let live = jq_show::LiveCue { effects: noted, ..jq_show::LiveCue::new("mic") };
    let mut cue = Cue::new(CueKind::Live(live));
    cue.title = "Voice".into();
    let fade = CueKind::control(ControlKind::Effect, jq_show::Targets::All(jq_show::AllKeyword::All));
    let inner = vec![cue.clone(), Cue::new(fade)];
    let group = Cue::new(CueKind::Group(jq_show::GroupCue { cues: inner, ..Default::default() }));
    let draft = |title: &str| PresetDraft {
        replace: None,
        category: None,
        new_category: None,
        title: Text(BTreeMap::from([("en".into(), title.into())])),
        description: Text::default(),
        keywords: BTreeMap::new(),
        params: vec![],
    };
    let id = add_preset_from_cue(&mut lib, &cue, &[], draft("Voice"), "en").unwrap().preset;
    let grouped = add_preset_from_cue(&mut lib, &group, &[], draft("Voices"), "en").unwrap().preset;
    let preset = lib.preset(&id).unwrap();
    assert!(
        preset.cue["effects"][0].get("id").is_none() && !preset.cue.to_string().contains("effect_presets")
    );
    assert!(lib.preset(&grouped).unwrap().cue["cues"][0]["effects"][0].get("id").is_none());
    let make = || instantiate(&lib, preset, &BTreeMap::new(), "en").unwrap();
    let of = |cue: &Cue| cue.kind.effects().unwrap().to_vec();
    let [mut placed, made] = [make(), make()];
    assert!(alike(&of(&made), &effects()));
    assert!(
        of(&placed)[0].id != of(&made)[0].id && of(&made).iter().all(|effect| effect.id != EffectId::NONE)
    );

    // Other ids alone are no change; taken over, the effects that are there keep theirs.
    assert_eq!(diff(&placed, &made, &[]), [""; 0]);
    let chain = |cue: &Cue| cue.kind.chain().unwrap().clone();
    assert!(chain(&placed).presets().is_empty());
    // Nor is it one that they are from a preset of their own, which only other effects make forgotten.
    assert!(placed.kind.effects_mut().unwrap().attach(&from.noted(lib.id, "en")));
    assert_eq!(diff(&placed, &made, &[]), [""; 0]);
    assert_eq!(chain(&apply(&placed, &made, None).unwrap()).presets().len(), 1);
    let ids = |cue: &Cue| of(cue).iter().map(|effect| effect.id).collect::<Vec<_>>();
    let before = ids(&placed);
    let own = placed.kind.effects_mut().unwrap();
    assert!(own[1].kind.set_value(EffectValue::Wet, 0.9));
    assert_eq!(diff(&placed, &made, &[]), ["effects"]);
    let taken = apply(&placed, &made, Some(&["effects".into()])).unwrap();
    assert!(alike(&of(&taken), &of(&made)));
    assert_eq!(ids(&taken), before);
    assert!(chain(&taken).presets().is_empty());
    placed.kind.effects_mut().unwrap().remove(0);
    let taken = apply(&placed, &made, None).unwrap();
    assert!(alike(&of(&taken), &of(&made)));
    assert!(ids(&taken)[1] == before[1] && !before.contains(&ids(&taken)[0]));

    let make = || instantiate(&lib, lib.preset(&grouped).unwrap(), &BTreeMap::new(), "en").unwrap();
    assert_eq!(diff(&make(), &make(), &[]), [""; 0], "in a group too");
}

#[test]
fn a_parameter_id_is_what_a_placeholder_can_name() {
    use crate::template::is_param_id;
    assert!(is_param_id("ch_2") && !is_param_id("ch 2") && !is_param_id(""));
}

/// The busses are the show's: neither a chain nor a cue is stored with the name of one, and a cue goes by its own.
#[test]
fn a_side_chain_is_stored_without_its_bus() {
    let side_chain = |effects: &[Effect]| effects[0].kind.side_chain().map(String::from);
    let mut own = Effect::new(EffectKind::Compressor(jq_show::Compressor::default()));
    own.kind.set_side_chain(Some("foyer".into()));
    let mut lib = new_library(Text(BTreeMap::from([("en".into(), "Mine".into())])), String::new());
    let id = add_chain(&mut lib, "Ducker", std::slice::from_ref(&own), "en").unwrap();
    assert_eq!(side_chain(&lib.chain(&id).unwrap().effects).as_deref(), Some(""));

    let held = jq_show::EffectCue::new(jq_show::Targets::All(jq_show::AllKeyword::All));
    let held = jq_show::EffectCue { chain: vec![own.clone()].into(), ..held };
    let live = jq_show::LiveCue { effects: vec![own].into(), ..jq_show::LiveCue::new("mic") };
    for kind in [CueKind::Effect(held), CueKind::Live(live)] {
        let cue = Cue { title: "Music".into(), ..Cue::new(kind) };
        let draft = PresetDraft {
            replace: None,
            category: None,
            new_category: None,
            title: Text(BTreeMap::from([("en".into(), "Music".into())])),
            description: Text::default(),
            keywords: BTreeMap::new(),
            params: vec![],
        };
        let id = add_preset_from_cue(&mut lib, &cue, &[], draft, "en").unwrap().preset;
        assert!(!lib.preset(&id).unwrap().cue.to_string().contains("foyer"));
        let made = instantiate(&lib, lib.preset(&id).unwrap(), &BTreeMap::new(), "en").unwrap();
        let mut placed = made.clone();
        let of = |cue: &Cue| side_chain(cue.kind.own_chain().unwrap());
        assert_eq!(of(&made).as_deref(), Some(""));
        placed.kind.own_chain_mut().unwrap()[0].kind.set_side_chain(Some("hall".into()));
        assert_eq!(diff(&placed, &made, &[]), [""; 0], "the bus is no change");
        assert_eq!(of(&apply(&placed, &made, None).unwrap()).as_deref(), Some("hall"));
    }
}
