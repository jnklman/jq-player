//! The `.jqlibrary` file: a library of presets of cues, curves and chains of effects.

use std::collections::BTreeMap;

use jq_show::{ChainRef, Effect, EffectId, FadeCurve, ParamValue, mend_effects};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const FORMAT: &str = "jqlibrary";
/// The file version this program reads. A library is written with the lowest
/// version that holds all of it ([`needed_version`]), so older programs open
/// what they know and refuse the rest as too new.
pub const VERSION: u32 = 7;
/// The lowest version read as it is and the lowest written; a file of a
/// version before is converted when it is read ([`jq_show::migrate`]). The
/// same as the show file's ([`jq_show::BASE_VERSION`]), whose cues and curves
/// it holds.
pub const BASE_VERSION: u32 = 7;

/// The lowest file version that knows everything `library` uses. Whatever is
/// added to a library or to what a preset's cue can be after the release of
/// [`BASE_VERSION`] is a case here, under the version raised for it, with a
/// line saying what it was.
pub fn needed_version(_library: &Library) -> u32 {
    BASE_VERSION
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
    /// Network devices its OSC presets send to.
    #[serde(default)]
    pub devices: Vec<DeviceTemplate>,
    #[serde(default)]
    pub categories: Vec<Category>,
    #[serde(default)]
    pub presets: Vec<Preset>,
    /// Fade curves to choose in the curve editor.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub curves: Vec<CurvePreset>,
    /// Chains of effects to choose for a cue or a bus.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chains: Vec<ChainPreset>,
}

impl Library {
    pub fn preset(&self, id: &str) -> Option<&Preset> {
        self.presets.iter().find(|preset| preset.id == id)
    }

    pub fn curve(&self, id: &str) -> Option<&CurvePreset> {
        self.curves.iter().find(|preset| preset.id == id)
    }

    pub fn chain(&self, id: &str) -> Option<&ChainPreset> {
        self.chains.iter().find(|preset| preset.id == id)
    }

    pub fn device(&self, id: &str) -> Option<&DeviceTemplate> {
        self.devices.iter().find(|device| device.id == id)
    }

    /// The languages its texts come in (from the library's name and the
    /// presets' titles and names).
    pub fn languages(&self) -> Vec<String> {
        let mut langs: Vec<String> = self
            .name
            .0
            .keys()
            .chain(self.presets.iter().flat_map(|preset| preset.title.0.keys()))
            .chain(self.curves.iter().flat_map(|preset| preset.name.0.keys()))
            .chain(self.chains.iter().flat_map(|preset| preset.name.0.keys()))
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

/// A chain of effects under a name. A cue or bus that takes it holds all of it, with a note of where it came from
/// ([`ChainPreset::noted`]), by which it follows later revisions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChainPreset {
    /// Stable within the library.
    pub id: String,
    /// Raised with every change.
    pub revision: u32,
    pub name: Text,
    /// Without ids ([`EffectId::NONE`]), as nothing sounds through them here.
    pub effects: Vec<Effect>,
}

impl ChainPreset {
    /// The chain for a cue or a bus, each effect with an id of its own, noted as from the library `library` by its name in
    /// `lang`.
    pub fn noted(&self, library: Uuid, lang: &str) -> ChainRef {
        ChainRef {
            library,
            preset: self.id.clone(),
            revision: self.revision,
            name: self.name.get(lang).to_owned(),
            declined: None,
            effects: self.effects.iter().map(Effect::copy).collect(),
        }
    }
}

/// `effects` as a library has them: as they can be set ([`mend_effects`]), without ids and
/// names of busses.
pub(crate) fn stored(mut effects: Vec<Effect>) -> Vec<Effect> {
    mend_effects(&mut effects);
    let nameless = |effect: Effect| Effect { id: EffectId::NONE, kind: effect.kind.nameless(), ..effect };
    effects.into_iter().map(nameless).collect()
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
