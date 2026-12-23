//! The fixtures were written by the serializers of released programs: `format-1` to `format-5` by 0.10.0's, which writes
//! the lowest version that holds a show, `format-6` by a development build's after it.

use std::collections::{BTreeMap, HashMap};

use super::*;
use crate::model::show_file_json;
use crate::{
    Bus, BusSend, Cue, CueKind, FadeCurve, FadeDomain, FadeShape, OthersScope, Show, ShowFile, Targets,
};

const OLD: [(u32, &str); 6] = [
    (1, include_str!("fixtures/format-1.jqshow")),
    (2, include_str!("fixtures/format-2.jqshow")),
    (3, include_str!("fixtures/format-3.jqshow")),
    (4, include_str!("fixtures/format-4.jqshow")),
    (5, include_str!("fixtures/format-5.jqshow")),
    (6, include_str!("fixtures/format-6.jqshow")),
];

/// The show of a fixture as the program opens it.
fn opened(version: u32) -> Show {
    let path = format!("{}/src/migrate/fixtures/format-{version}.jqshow", env!("CARGO_MANIFEST_DIR"));
    let file = ShowFile::load(path.as_ref()).unwrap();
    assert_eq!(file.converted, Some(version));
    file.show
}

fn raw(version: u32) -> Value {
    serde_json::from_str(OLD.iter().find(|(of, _)| *of == version).unwrap().1).unwrap()
}

/// Every cue of a file's JSON by its id, those in groups too.
fn raw_cues(show: &mut Value) -> HashMap<String, Value> {
    fn walk(cue: &Value, found: &mut HashMap<String, Value>) {
        found.insert(cue["id"].as_str().unwrap().to_owned(), cue.clone());
        for inner in cue.get("cues").and_then(Value::as_array).into_iter().flatten() {
            walk(inner, found);
        }
    }
    let mut found = HashMap::new();
    every_cue(show.as_object_mut().unwrap(), &mut |cue| walk(cue, &mut found));
    found
}

/// How 0.10 played the curve `name`: the domain, and the share of the way at `t`.
fn played(name: &str, t: f64, rising: bool) -> (FadeDomain, f64) {
    let (ease_in, ease_out) = (t * t, t * (2.0 - t));
    let smooth = t * t * (3.0 - 2.0 * t);
    match name {
        "linear" => (FadeDomain::Amplitude, t),
        "s_curve" => (FadeDomain::Amplitude, smooth),
        "decibel" => (FadeDomain::Decibel, t),
        "decibel_s" => (FadeDomain::Decibel, smooth),
        "decibel_slow_top" => (FadeDomain::Decibel, if rising { ease_out } else { ease_in }),
        "decibel_slow_bottom" => (FadeDomain::Decibel, if rising { ease_in } else { ease_out }),
        _ => panic!("{name}"),
    }
}

/// `curve` sounds as `name` did in 0.10 in a fade that goes up (`rising`) or down.
fn same(curve: &FadeCurve, name: &str, rising: bool, at: &str) {
    for i in 0..=20 {
        let t = f64::from(i) / 20.0;
        assert_eq!((curve.domain, curve.shape.at(t, rising)), played(name, t, rising), "{at}: {name} at {t}");
    }
}

#[test]
fn the_curves_of_released_formats_sound_as_they_did() {
    let mut compared = HashMap::new();
    for version in 1..=5 {
        let show = opened(version);
        let raw = raw_cues(&mut raw(version));
        assert_eq!(raw.len(), show.all().len());
        for cue in show.all() {
            let old = &raw[&cue.id.0.to_string()];
            let name =
                |missing: &'static str| old.get("curve").map_or(missing, |name| name.as_str().unwrap());
            let at = format!("format {version}, {}", cue.title);
            let name = match &cue.kind {
                CueKind::Sound(crate::SoundCue { curves, .. })
                | CueKind::Playlist(crate::PlaylistCue { curves, .. }) => {
                    let name = name("decibel_slow_top");
                    same(&curves.fade_in, name, true, &at);
                    same(&curves.fade_out, name, false, &at);
                    assert!(![&curves.fade_in.shape, &curves.fade_out.shape].contains(&&FadeShape::SlowTop));
                    name
                }
                CueKind::Volume(volume) => {
                    let name = name("decibel_slow_top");
                    // The one that cannot be kept both ways is right for the way the cue goes, or else down.
                    let up = volume.action == crate::VolumeAction::FadeBy && volume.volume_db > Some(0.0);
                    let ways = if name == "decibel_slow_bottom" { vec![up] } else { vec![true, false] };
                    ways.into_iter().for_each(|rising| same(&volume.curve, name, rising, &at));
                    name
                }
                CueKind::Pan(crate::PanCue { curve, .. }) | CueKind::Rate(crate::RateCue { curve, .. }) => {
                    let name = name("s_curve");
                    same(curve, name, true, &at);
                    name
                }
                _ => continue,
            };
            *compared
                .entry((cue.kind.type_name(), name.to_owned(), old.get("curve").is_some()))
                .or_insert(0) += 1;
        }
    }
    for kind in ["sound", "volume"] {
        for name in ["linear", "s_curve", "decibel", "decibel_s", "decibel_slow_bottom"] {
            assert!(compared.contains_key(&(kind, name.to_owned(), true)), "{kind} {name}: {compared:?}");
        }
        assert!(compared.contains_key(&(kind, "decibel_slow_top".into(), false)), "{kind}: a missing one");
    }
}

/// Whatever is no curve is in the converted file as it was in the old one, but for the new names.
#[test]
fn nothing_else_changes() {
    fn without_curves(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                for key in ["curve", "fade_in_curve", "fade_out_curve"] {
                    fields.remove(key);
                }
                fields.values_mut().for_each(without_curves);
            }
            Value::Array(items) => items.iter_mut().for_each(without_curves),
            _ => {}
        }
    }
    let mut renamed = BTreeMap::new();
    for (version, _) in OLD {
        let show = opened(version);
        let written = show_file_json(&show);
        let (mut old, mut new) = (raw(version), serde_json::from_slice::<Value>(&written).unwrap());
        assert_eq!((&old["version"], &new["version"]), (&version.into(), &crate::BASE_VERSION.into()));
        new["version"] = version.into();
        without_curves(&mut old);
        without_curves(&mut new);
        // The show's effect on others is now its exclusive mode (see `the_shows_effect_becomes_its_exclusive_mode`).
        old.as_object_mut().unwrap().remove("others");
        new.as_object_mut().unwrap().remove("exclusive");
        // The new file with the old names again, told apart by where they are: every cue's own way back.
        old_outputs(&mut new, &mut renamed);
        every_cue(new.as_object_mut().unwrap(), &mut |cue| old_names(cue, &mut renamed));
        assert_eq!(new, old, "format {version}");
        assert_eq!(serde_json::from_slice::<Show>(&written).unwrap().cues, show.cues, "and reads back");
    }
    let all = [
        "action",
        "active",
        "bus",
        "busses",
        "effect",
        "follow",
        "kind",
        "loop",
        "loop_gap",
        "repeat",
        "scope",
        "sends",
        "stopwatch",
        "when",
    ];
    assert_eq!(renamed.keys().copied().collect::<Vec<_>>(), all, "the fixtures have every one: {renamed:?}");
}

/// The show's effect on others of every old format: fading out is exclusive mode on, ducking and nothing are off. Cues
/// keep theirs.
#[test]
fn the_shows_effect_becomes_its_exclusive_mode() {
    for version in 1..=4 {
        let exclusive = opened(version).exclusive;
        assert_eq!((exclusive.on, &exclusive.curve), (false, &None), "duck, format {version}");
    }
    for version in 5..=6 {
        let exclusive = opened(version).exclusive;
        assert_eq!(
            (exclusive.on, exclusive.fade, exclusive.scope),
            (true, 2.5, OthersScope::All),
            "{version}"
        );
    }
    assert_eq!(opened(5).exclusive.curve, None);
    // An old curve name.
    let curve = Some(FadeCurve::new(FadeDomain::Decibel, FadeShape::EaseOut));
    assert_eq!(opened(6).exclusive.curve, curve);

    let converted = |others: Value| {
        let mut file = json!({ "others": others });
        show(&mut file);
        file
    };
    let with_curve =
        |effect: &str| json!({ "effect": effect, "fade": 1.0, "scope": "output", "curve": "linear" });
    let linear = json!({ "domain": "amplitude", "shape": "linear" });
    let on = json!({ "on": true, "fade": 1.0, "scope": "bus", "curve": linear });
    assert_eq!(converted(with_curve("fade_stop")), json!({ "exclusive": on }));
    for effect in ["duck", "none"] {
        let off = json!({ "on": false, "fade": 1.0, "scope": "bus" });
        assert_eq!(converted(with_curve(effect)), json!({ "exclusive": off }), "{effect}");
    }

    let cue = json!({ "type": "sound", "others": { "effect": "duck", "duck_db": -6.0, "fade": 1.0 } });
    let mut file = json!({ "others": { "effect": "duck" }, "cues": [cue] });
    show(&mut file);
    assert_eq!(file, json!({ "exclusive": { "on": false }, "cues": [cue] }));
}

/// Puts the names of the old formats back into a cue of the present one and those in it, counting them by the new name.
/// Written out here, not with the conversion's own functions.
fn old_names(cue: &mut Value, renamed: &mut BTreeMap<&'static str, usize>) {
    old_effect(cue, renamed);
    let kind = cue["type"].as_str().unwrap().to_owned();
    let fields = cue.as_object_mut().unwrap();
    let mut back = |fields: &mut Map<String, Value>, new: &'static str, old: &str| {
        assert!(
            !fields.contains_key(old) || (old, kind.as_str()) == ("to", "position"),
            "{old} in {fields:?}"
        );
        if let Some(value) = fields.remove(new) {
            fields.insert(old.into(), value);
            *renamed.entry(new).or_insert(0) += 1;
        }
    };
    back(fields, "repeat", "passes");
    back(fields, "follow", "advance");
    if let Some(advance) = fields.get_mut("advance") {
        back(advance.as_object_mut().unwrap(), "active", "start_next");
        back(advance.as_object_mut().unwrap(), "when", "at");
    }
    if let Some(targets) = fields.get_mut("targets").and_then(Value::as_object_mut) {
        back(targets, "bus", "output");
        assert_eq!(targets.keys().collect::<Vec<_>>(), ["output"]);
    }
    match kind.as_str() {
        "playlist" => back(fields, "loop", "repeat"),
        "sound" => back(fields, "loop_gap", "loop_delay"),
        "position" => back(fields["to"].as_object_mut().unwrap(), "kind", "to"),
        "stopwatch" => back(fields, "stopwatch", "watch"),
        "volume" if fields["action"] == "fade_out" => {
            fields.insert("action".into(), "fade_stop".into());
            *renamed.entry("action").or_insert(0) += 1;
        }
        "group" => {
            for inner in fields["cues"].as_array_mut().unwrap() {
                old_names(inner, renamed);
            }
        }
        _ => {}
    }
    if let Some(sends) = fields.remove("busses") {
        assert!(["sound", "playlist"].contains(&kind.as_str()) && !fields.contains_key("output"));
        // One send at 0 dB, which has no level in the file.
        let output = sends[0]["bus"].clone();
        assert_eq!(sends, json!([{ "bus": output }]));
        fields.insert("output".into(), output);
        *renamed.entry("sends").or_insert(0) += 1;
    }
}

fn old_effect(of: &mut Value, renamed: &mut BTreeMap<&'static str, usize>) {
    if let Some(effect) = of.get_mut("others").and_then(|others| others.get_mut("effect"))
        && *effect == "fade_out"
    {
        *effect = "fade_stop".into();
        *renamed.entry("effect").or_insert(0) += 1;
    }
    if let Some(scope) = of.get_mut("others").and_then(|others| others.get_mut("scope"))
        && *scope == "bus"
    {
        *scope = "output".into();
        *renamed.entry("scope").or_insert(0) += 1;
    }
}

fn old_outputs(show: &mut Value, renamed: &mut BTreeMap<&'static str, usize>) {
    let show = show.as_object_mut().unwrap();
    assert!(!show.contains_key("outputs"));
    if let Some(busses) = show.remove("busses") {
        assert!(busses.as_array().unwrap().iter().all(|bus| bus.get("level_db").is_none()));
        show.insert("outputs".into(), busses);
        *renamed.entry("busses").or_insert(0) += 1;
    }
}

/// What the fixtures have of outputs, read off them by hand.
#[test]
fn outputs_become_busses_at_0_db() {
    let (main, foyer) = (Bus::new("main", "Main"), Bus::new("foyer", "Foyer"));
    for version in 1..=6 {
        let show = opened(version);
        let old = raw(version);
        let two = old.get("outputs").is_some();
        assert_eq!(two, version <= 4);
        assert_eq!(show.busses, if two { vec![main.clone(), foyer.clone()] } else { vec![main.clone()] });
        assert_eq!(show.exclusive.scope, if two { OthersScope::Bus } else { OthersScope::All }, "{version}");
        let old_cues = raw_cues(&mut raw(version));
        let mut to_foyer = 0;
        for cue in show.all() {
            let old = &old_cues[&cue.id.0.to_string()];
            if let Some(sends) = cue.kind.busses() {
                let output = old.get("output").map_or("main", |output| output.as_str().unwrap());
                assert_eq!(sends, [BusSend { bus: output.into(), level_db: 0.0 }], "{version} {}", cue.title);
                to_foyer += usize::from(output == "foyer");
            }
            let target = old.get("targets").and_then(|targets| targets.get("output"));
            let bus = match cue.kind.targets() {
                Some(Targets::Bus { bus }) => Some(bus.as_str()),
                _ => None,
            };
            assert_eq!(bus, target.map(|output| output.as_str().unwrap()));
        }
        assert_eq!(to_foyer > 0, two);
    }
}

/// Outputs wherever a cue is, what no fixture has among it: a group's cues, a button's, every control cue, outputs the
/// show does not have.
#[test]
fn outputs_change_wherever_a_cue_is() {
    let old = json!({
        "type": "group", "others": { "scope": "output" }, "cues": [
            { "type": "sound", "output": "foyer" },
            { "type": "playlist", "output": "gone", "others": { "effect": "duck", "scope": "output" } },
            { "type": "sound", "others": { "scope": "board" } },
            { "type": "group", "cues": [{ "type": "pause", "targets": { "output": "gone" } }] },
        ],
    });
    let new = json!({
        "type": "group", "others": { "scope": "bus" }, "cues": [
            { "type": "sound", "busses": [{ "bus": "foyer" }] },
            { "type": "playlist", "busses": [{ "bus": "gone" }], "others": { "effect": "duck", "scope": "bus" } },
            { "type": "sound", "others": { "scope": "board" } },
            { "type": "group", "cues": [{ "type": "pause", "targets": { "bus": "gone" } }] },
        ],
    });
    let mut file = json!({
        "outputs": [{ "id": "main", "name": "Hall" }], "others": { "scope": "output" },
        "cues": [old], "soundboard": [{ "buttons": [{ "cue": old }] }],
    });
    show(&mut file);
    let expected = json!({
        "busses": [{ "id": "main", "name": "Hall" }], "others": { "scope": "bus" },
        "cues": [new], "soundboard": [{ "buttons": [{ "cue": new }] }],
    });
    assert_eq!(file, expected);

    for kind in ["volume", "exit_loop", "start_stop", "pause", "pan", "rate", "position", "reset"] {
        let mut control = json!({ "type": kind, "targets": { "output": "foyer" } });
        cue(&mut control, &as_it_is);
        assert_eq!(control["targets"], json!({ "bus": "foyer" }), "{kind}");
        for targets in [json!("all"), json!("previous"), json!([]), json!(["output"])] {
            let mut control = json!({ "type": kind, "targets": targets });
            cue(&mut control, &as_it_is);
            assert_eq!(control["targets"], targets, "{kind}");
        }
    }
}

/// An unknown output is an unknown bus, which the check reports as before.
#[test]
fn an_unknown_output_stays_one() {
    let sound = |output: &str| json!({ "id": uuid::Uuid::new_v4(), "type": "sound", "file": "a.wav", "output": output });
    let mut old = raw(5);
    old["cues"] = json!([sound("gone"), sound(""), sound("main")]);
    show(&mut old);
    let show: Show = serde_json::from_value(old).unwrap();
    let unknown = |bus: &str| vec![crate::ValueIssue::BusUnknown { bus: bus.into() }];
    let issues: Vec<_> = show.cues.iter().map(|cue| crate::check_values(cue, &show)).collect();
    assert_eq!(issues, [unknown("gone"), unknown(""), vec![]]);
}

/// A playlist has all the names that move on to another field; a sound cue's own `loop` is not among them.
#[test]
fn names_move_on_by_the_type_of_the_cue() {
    let converted = |mut old: Value| {
        cue(&mut old, &as_it_is);
        old
    };
    let list = json!({ "type": "playlist", "repeat": true, "passes": 3 });
    assert_eq!(converted(list), json!({ "type": "playlist", "loop": true, "repeat": 3 }));
    let list = json!({ "type": "playlist", "repeat": true });
    assert_eq!(converted(list), json!({ "type": "playlist", "loop": true }), "not the cue's repeat");
    let list = json!({ "type": "playlist", "passes": "forever" });
    assert_eq!(converted(list), json!({ "type": "playlist", "repeat": "forever" }), "nor the list's loop");
    let sound = json!({ "type": "sound", "loop": "forever", "loop_delay": -0.5, "passes": 2 });
    assert_eq!(
        converted(sound),
        json!({ "type": "sound", "loop": "forever", "loop_gap": -0.5, "repeat": 2 })
    );
    // A second trigger and the parts of a file have names that stay.
    let kept = json!({
        "type": "sound", "second_trigger": { "action": "fade_out" }, "parts": [{ "from": 1.0, "to": 2.0 }],
    });
    assert_eq!(converted(kept.clone()), kept);
}

/// What is in no fixture: groups and buttons of the soundboard, and a point kept while it is not in use.
#[test]
fn names_change_wherever_a_cue_is() {
    let old = json!({
        "type": "group", "passes": 2, "others": { "effect": "fade_stop" }, "cues": [
            { "type": "playlist", "repeat": true, "advance": { "start_next": false, "at": { "at": "after", "secs": 2.0 } } },
            { "type": "stopwatch", "watch": "w", "action": "start" },
            { "type": "volume", "action": "fade_stop" },
            { "type": "position", "to": { "to": "mark", "index": 2 } },
        ],
    });
    let new = json!({
        "type": "group", "repeat": 2, "others": { "effect": "fade_out" }, "cues": [
            { "type": "playlist", "loop": true, "follow": { "active": false, "when": { "at": "after", "secs": 2.0 } } },
            { "type": "stopwatch", "stopwatch": "w", "action": "start" },
            { "type": "volume", "action": "fade_out" },
            { "type": "position", "to": { "kind": "mark", "index": 2 } },
        ],
    });
    let file = |cue: &Value| json!({ "cues": [cue], "soundboard": [{ "buttons": [{ "cue": cue }] }] });
    let mut converted = file(&old);
    converted["others"] = json!({ "effect": "fade_stop" });
    show(&mut converted);
    let mut expected = file(&new);
    expected["exclusive"] = json!({ "on": true });
    assert_eq!(converted, expected);
}

/// A field the old programs did not know was ignored; under a name that means something now it must not come to life.
#[test]
fn a_new_name_in_an_old_file_means_nothing() {
    let mut sound = json!({ "type": "sound", "repeat": true, "follow": { "active": true }, "loop_gap": 2.0 });
    cue(&mut sound, &as_it_is);
    assert_eq!(sound, json!({ "type": "sound" }));
    let mut list = json!({ "type": "playlist", "repeat": false, "loop": true, "passes": 2 });
    cue(&mut list, &as_it_is);
    assert_eq!(list, json!({ "type": "playlist", "loop": false, "repeat": 2 }));

    let sends = json!([{ "bus": "foyer", "level_db": -6.0 }]);
    let mut sound = json!({ "type": "sound", "busses": sends });
    cue(&mut sound, &as_it_is);
    assert_eq!(sound, json!({ "type": "sound" }));
    let mut sound = json!({ "type": "sound", "busses": sends, "output": "main" });
    cue(&mut sound, &as_it_is);
    assert_eq!(sound, json!({ "type": "sound", "busses": [{ "bus": "main" }] }));
    let targets = json!({ "bus": "foyer", "bus_fader": "foyer", "output": "main" });
    let mut stop = json!({ "type": "volume", "targets": targets });
    cue(&mut stop, &as_it_is);
    assert_eq!(stop["targets"], json!({ "bus": "main" }));
    let mut file = json!({
        "busses": [{ "id": "x", "name": "X" }], "outputs": [{ "id": "main", "name": "Main", "level_db": -9.0 }],
    });
    show(&mut file);
    assert_eq!(file, json!({ "busses": [{ "id": "main", "name": "Main" }] }));
    let mut file = json!({ "busses": [{ "id": "x", "name": "X" }] });
    show(&mut file);
    assert_eq!(file, json!({}));
}

/// Placeholders stay under a field's new name; one that gives a renamed value by default is filled in.
#[test]
fn a_presets_placeholders_keep_their_place() {
    let filled = |text: &str| {
        let text = text.replace("{action}", "fade_stop").replace("{other}", "fade_to");
        text.replace("{scope}", "output").replace("{board}", "board")
    };
    let mut group = json!({ "type": "group", "passes": "{times}", "cues": [
        { "type": "volume", "action": "{action}", "advance": { "start_next": true, "at": { "at": "after", "secs": "{t}" } } },
        { "type": "volume", "action": "{other}" },
        { "type": "sound", "loop_delay": "{gap}", "output": "{out}", "others": { "scope": "{scope}" } },
        { "type": "pause", "targets": { "output": "{out}" }, "others": { "scope": "{board}" } },
    ] });
    cue(&mut group, &filled);
    let expected = json!({ "type": "group", "repeat": "{times}", "cues": [
        { "type": "volume", "action": "fade_out", "follow": { "active": true, "when": { "at": "after", "secs": "{t}" } } },
        { "type": "volume", "action": "{other}" },
        { "type": "sound", "loop_gap": "{gap}", "busses": [{ "bus": "{out}" }], "others": { "scope": "bus" } },
        { "type": "pause", "targets": { "bus": "{out}" }, "others": { "scope": "{board}" } },
    ] });
    assert_eq!(group, expected);
}

#[test]
fn the_curves_of_format_6_are_kept_but_for_slow_bottom() {
    use FadeDomain::{Amplitude, Decibel, Fader};
    use FadeShape::{EaseIn, EaseOut, Linear, SlowTop};
    let show = opened(6);
    let cue = |title: &str| -> &Cue { show.all().into_iter().find(|cue| cue.title == title).unwrap() };
    let of = |domain, shape| FadeCurve::new(domain, shape);
    let fades = |title| {
        let CueKind::Sound(sound) = &cue(title).kind else { panic!("{title}") };
        (sound.curves.fade_in.clone(), sound.curves.fade_out.clone())
    };
    assert_eq!(fades("fader bottom"), (of(Fader, EaseIn), of(Fader, EaseOut)));
    assert_eq!(fades("fader top"), (of(Fader, EaseOut), of(Fader, EaseIn)));
    assert_eq!(fades("only in"), (of(Amplitude, Linear), FadeCurve::FADE_OUT));
    assert_eq!(fades("only out"), (FadeCurve::FADE_IN, of(Decibel, Linear)));
    let volume = |title| {
        let CueKind::Volume(volume) = &cue(title).kind else { panic!("{title}") };
        volume.curve.clone()
    };
    assert_eq!(volume("to fader bottom"), of(Fader, EaseOut));
    assert_eq!(volume("up fader bottom"), of(Fader, EaseIn));
    assert_eq!(volume("to fader top"), of(Fader, SlowTop));
    let others = &cue("others bottom").others;
    assert_eq!(others.as_ref().unwrap().curve, Some(of(Fader, EaseOut)));
    assert_eq!(show.exclusive.curve, Some(of(Decibel, EaseOut)));
    let CueKind::Pan(pan) = &cue("pan ease").kind else { panic!() };
    assert_eq!(pan.curve, of(Amplitude, EaseIn));
    // A drawn one from a library, for one fade.
    let drawn = show.all().into_iter().find_map(|cue| match &cue.kind {
        CueKind::Sound(sound) if sound.file == "y.wav" => Some(sound.curves.clone()),
        _ => None,
    });
    let drawn = drawn.unwrap();
    assert_eq!(drawn.fade_out, FadeCurve::LINEAR);
    assert_eq!(drawn.fade_in.preset.unwrap().name, "Slow burn");
    assert!(matches!(drawn.fade_in.shape, FadeShape::Custom(points) if points.len() == 3));
}

#[test]
fn an_own_curve_goes_before_the_one_for_both() {
    let mut sound = json!({
        "type": "sound", "curve": "decibel_slow_bottom", "fade_in_curve": "linear", "fade_out_curve": null,
    });
    cue(&mut sound, &as_it_is);
    let linear = json!({ "domain": "amplitude", "shape": "linear" });
    let bottom = json!({ "domain": "decibel", "shape": "ease_out" });
    assert_eq!(sound, json!({ "type": "sound", "fade_in_curve": linear, "fade_out_curve": bottom }));

    let mut plain = json!({ "type": "playlist", "curve": null });
    cue(&mut plain, &as_it_is);
    assert_eq!(plain, json!({ "type": "playlist" }), "a missing one stays the default");
}

#[test]
fn a_presets_placeholder_for_a_curve_is_filled_in() {
    let filled = |text: &str| text.replace("{curve}", "decibel_s");
    let mut group = json!({ "type": "group", "cues": [
        { "type": "volume", "curve": "{curve}", "volume_db": "{level}" },
    ] });
    cue(&mut group, &filled);
    let curve = json!({ "domain": "decibel", "shape": "s_curve" });
    assert_eq!(
        group,
        json!({ "type": "group", "cues": [{ "type": "volume", "curve": curve, "volume_db": "{level}" }] })
    );
}

/// A file that was broken before stays so: reading it says what is wrong.
#[test]
fn what_no_format_allowed_is_left_alone() {
    for broken in [
        json!([]),
        json!({ "cues": 3, "soundboard": [{ "buttons": [{ "cue": 1 }] }, 2], "others": [] }),
        json!({ "cues": [{ "type": "volume", "curve": "wavy" }, { "curve": "linear" }, null] }),
        json!({ "others": { "scope": 1 }, "cues": [{ "type": "pan", "targets": 1 }, { "type": "pan", "targets": null }] }),
    ] {
        let mut converted = broken.clone();
        show(&mut converted);
        assert_eq!(converted, broken);
    }
}
