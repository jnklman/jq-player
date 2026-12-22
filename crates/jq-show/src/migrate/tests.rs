//! The fixtures were written by the serializers of released programs: `format-1` to `format-5` by 0.10.0's, which writes
//! the lowest version that holds a show, `format-6` by a development build's after it.

use std::collections::HashMap;

use super::*;
use crate::model::show_file_json;
use crate::{Cue, CueKind, FadeCurve, FadeDomain, FadeShape, Show, ShowFile};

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

/// Whatever is no curve is in the converted file as it was in the old one.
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
    for (version, _) in OLD {
        let show = opened(version);
        let written = show_file_json(&show);
        let (mut old, mut new) = (raw(version), serde_json::from_slice::<Value>(&written).unwrap());
        assert_eq!((&old["version"], &new["version"]), (&version.into(), &crate::BASE_VERSION.into()));
        new["version"] = version.into();
        without_curves(&mut old);
        without_curves(&mut new);
        assert_eq!(new, old, "format {version}");
        assert_eq!(serde_json::from_slice::<Show>(&written).unwrap().cues, show.cues, "and reads back");
    }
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
    assert_eq!(show.others.curve, Some(of(Decibel, EaseOut)));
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
    ] {
        let mut converted = broken.clone();
        show(&mut converted);
        assert_eq!(converted, broken);
    }
}
