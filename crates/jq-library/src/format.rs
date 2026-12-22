//! The `.jqlibrary` file: a library of cue and curve presets.

use std::collections::BTreeMap;

use jq_show::{FadeCurve, ParamValue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const FORMAT: &str = "jqlibrary";
/// The file version this program reads. A library is written with the lowest
/// version that holds all of it ([`needed_version`]), so older programs open
/// what they know and refuse the rest as too new.
pub const VERSION: u32 = 6;

/// The lowest file version that knows everything `library` uses. Whatever is
/// added to what a preset's cue can be is added here, under the version
/// raised for it:
/// - 2: a next cue some time after the end.
/// - 3: an effect on the others that reaches only the soundboard.
/// - 4: volume, pan and rate cues that change by a step.
/// - 5: sound cues that play parts of their file.
/// - 6: curve presets; cues with the fade curves of show file version 6.
pub fn needed_version(library: &Library) -> u32 {
    fn any(cue: &serde_json::Value, test: &dyn Fn(&serde_json::Value) -> bool) -> bool {
        test(cue)
            || cue
                .get("cues")
                .and_then(|cues| cues.as_array())
                .is_some_and(|cues| cues.iter().any(|cue| any(cue, test)))
    }
    let version_2 =
        |cue: &serde_json::Value| cue.pointer("/advance/at/at").is_some_and(|at| at == "after_end");
    let version_3 =
        |cue: &serde_json::Value| cue.pointer("/others/scope").is_some_and(|scope| scope == "board");
    let version_4 = |cue: &serde_json::Value| {
        cue.get("action").is_some_and(|action| action == "fade_by")
            || cue.get("relative").is_some_and(|relative| relative != false)
    };
    let version_5 =
        |cue: &serde_json::Value| cue.get("parts").and_then(|s| s.as_array()).is_some_and(|s| !s.is_empty());
    let new_curve =
        |cue: &serde_json::Value, at: &str| cue.pointer(at).is_some_and(|curve| curve.is_object());
    let version_6 = |cue: &serde_json::Value| {
        let plain = cue.get("type").is_some_and(|kind| kind == "pan" || kind == "rate");
        new_curve(cue, "/curve")
            || cue.get("fade_in_curve").is_some()
            || cue.get("fade_out_curve").is_some()
            || cue.pointer("/others/curve").is_some_and(|curve| !curve.is_null())
            || plain && cue.get("curve").is_some_and(|curve| curve != "linear" && curve != "s_curve")
    };
    let uses = |test: &dyn Fn(&serde_json::Value) -> bool| {
        library.presets.iter().any(|preset| any(&preset.cue, test))
    };
    if !library.curves.is_empty() || uses(&version_6) {
        6
    } else if uses(&version_5) {
        5
    } else if uses(&version_4) {
        4
    } else if uses(&version_3) {
        3
    } else if uses(&version_2) {
        2
    } else {
        1
    }
}

/// Text in several languages, by language code ("en", "de").
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Text(pub BTreeMap<String, String>);

impl Text {
    /// The text in `lang`, else in English, else in the first language it
    /// has; empty if it has none.
    pub fn get(&self, lang: &str) -> &str {
        self.0
            .get(lang)
            .or_else(|| self.0.get("en"))
            .or_else(|| self.0.values().next())
            .map_or("", String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.0.values().all(|text| text.trim().is_empty())
    }

    /// The text in each of its languages.
    pub fn variants(&self) -> impl Iterator<Item = &str> {
        self.0.values().map(String::as_str)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Library {
    pub format: String,
    pub version: u32,
    /// Stable identity; cues made from its presets refer to it.
    pub id: Uuid,
    /// Raised with every published change.
    pub revision: u32,
    pub name: Text,
    #[serde(default)]
    pub description: Text,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub homepage: String,
    /// Oldest program version the library is meant for (informational).
    #[serde(default)]
    pub min_app: String,
    /// Network devices its OSC presets send to.
    #[serde(default)]
    pub devices: Vec<DeviceTemplate>,
    #[serde(default)]
    pub categories: Vec<Category>,
    #[serde(default)]
    pub presets: Vec<Preset>,
    /// Fade curves to choose in the curve editor (file version 6).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub curves: Vec<CurvePreset>,
}

impl Library {
    pub fn preset(&self, id: &str) -> Option<&Preset> {
        self.presets.iter().find(|preset| preset.id == id)
    }

    pub fn curve(&self, id: &str) -> Option<&CurvePreset> {
        self.curves.iter().find(|preset| preset.id == id)
    }

    pub fn device(&self, id: &str) -> Option<&DeviceTemplate> {
        self.devices.iter().find(|device| device.id == id)
    }

    /// The languages its texts come in (from the library's name and the
    /// presets' titles).
    pub fn languages(&self) -> Vec<String> {
        let mut langs: Vec<String> = self
            .name
            .0
            .keys()
            .chain(self.presets.iter().flat_map(|preset| preset.title.0.keys()))
            .chain(self.curves.iter().flat_map(|preset| preset.name.0.keys()))
            .cloned()
            .collect();
        langs.sort();
        langs.dedup();
        langs
    }
}

/// A network device a library's OSC presets address, e.g. "X32" on port
/// 10023; the address is the operator's to set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceTemplate {
    pub id: String,
    pub name: Text,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: Text,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    /// Stable within the library.
    pub id: String,
    /// Raised with every change; a cue made from an older one can be updated.
    pub revision: u32,
    #[serde(default)]
    pub category: Option<String>,
    pub title: Text,
    #[serde(default)]
    pub description: Text,
    /// Search words, by language.
    #[serde(default)]
    pub keywords: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub params: Vec<Param>,
    /// The cue, as in a show file, without `id`; strings may hold
    /// placeholders (see [`crate::template`]). An OSC cue's `device` names
    /// one of the library's [`DeviceTemplate`]s.
    pub cue: serde_json::Value,
}

/// A fade curve under a name. Whatever takes it holds all of it, with a note of where it came from
/// ([`jq_show::CurveRef`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurvePreset {
    /// Stable within the library.
    pub id: String,
    /// Raised with every change.
    pub revision: u32,
    pub name: Text,
    pub curve: FadeCurve,
}

impl Preset {
    pub fn param(&self, id: &str) -> Option<&Param> {
        self.params.iter().find(|param| param.id == id)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Param {
    pub id: String,
    pub label: Text,
    #[serde(flatten)]
    pub kind: ParamKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ParamKind {
    Int {
        min: i64,
        max: i64,
        default: i64,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        unit: String,
        /// Piecewise-linear map applied to the value: points by rising input, its ends for values beyond them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        map: Vec<[f64; 2]>,
    },
    Float {
        min: f64,
        max: f64,
        default: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<f64>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        unit: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        map: Vec<[f64; 2]>,
    },
    Text {
        #[serde(default)]
        default: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_len: Option<usize>,
        /// Regular expression the whole text must match.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
        #[serde(default)]
        required: bool,
    },
    Choice {
        values: Vec<Choice>,
        default: ParamValue,
    },
}

impl ParamKind {
    pub fn default_value(&self) -> ParamValue {
        match self {
            ParamKind::Int { default, .. } => ParamValue::Number(*default as f64),
            ParamKind::Float { default, .. } => ParamValue::Number(*default),
            ParamKind::Text { default, .. } => ParamValue::Text(default.clone()),
            ParamKind::Choice { default, .. } => default.clone(),
        }
    }

    /// Whether a number's default lies between its minimum and maximum; always for other kinds.
    pub fn default_in_range(&self) -> bool {
        match self {
            ParamKind::Int { min, max, default, .. } => (min..=max).contains(&default),
            ParamKind::Float { min, max, default, .. } => (min..=max).contains(&default),
            ParamKind::Text { .. } | ParamKind::Choice { .. } => true,
        }
    }

    pub fn map(&self) -> &[[f64; 2]] {
        match self {
            ParamKind::Int { map, .. } | ParamKind::Float { map, .. } => map,
            _ => &[],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub value: ParamValue,
    pub label: Text,
}

/// `input` through the piecewise-linear `map` (points by ascending input),
/// clamped to its ends; `input` itself without a map.
pub(crate) fn map_value(map: &[[f64; 2]], input: f64) -> f64 {
    let (Some(first), Some(last)) = (map.first(), map.last()) else {
        return input;
    };
    if input <= first[0] {
        return first[1];
    }
    if input >= last[0] {
        return last[1];
    }
    for pair in map.windows(2) {
        let ([from_in, from_out], [to_in, to_out]) = (pair[0], pair[1]);
        if input <= to_in {
            if to_in == from_in {
                return to_out;
            }
            return from_out + (to_out - from_out) * (input - from_in) / (to_in - from_in);
        }
    }
    last[1]
}
