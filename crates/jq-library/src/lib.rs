//! Cue libraries (`.jqlibrary`): ready-made cue presets, e.g. OSC cues for a
//! mixing desk, with parameters filled in when one is inserted.
//!
//! A cue made from a preset holds all of its data; the show never needs the
//! library again. [`jq_show::PresetRef`] only notes where it came from, so it
//! can be reset to its preset or updated from a newer revision.

mod authoring;
mod format;
pub mod template;

use std::collections::{BTreeMap, HashMap, HashSet};

use jq_show::{Cue, CueId, CueKind, FollowWhen, Mark, ParamValue, PresetRef, Targets, keep_triggers};
use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value};

pub use authoring::*;
pub use format::*;
use template::{Filled, TemplateError, Values};

pub const EXTENSION: &str = "jqlibrary";
/// Larger files are refused unread.
pub const MAX_FILE_SIZE: u64 = 5 * 1024 * 1024;

/// What is wrong with a library or a preset's parameters (the UI words it).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LibraryError {
    TooLarge {
        max: u64,
    },
    /// Not readable as a library (JSON or structure).
    Invalid {
        error: String,
    },
    /// Some other file (its `format` field says `found`).
    WrongFormat {
        found: String,
    },
    /// Made for a newer program.
    TooNew {
        found: u32,
        current: u32,
    },
    Duplicate {
        part: Part,
        id: String,
    },
    UnknownCategory {
        preset: String,
        category: String,
    },
    Param {
        preset: String,
        param: String,
        problem: ParamProblem,
    },
    Template {
        preset: String,
        error: TemplateError,
    },
    Cue {
        preset: String,
        problem: CueProblem,
    },
    /// The library has no name in any language.
    NoName,
    /// Saving a cue as a preset: the draft does not fit the cue.
    Draft {
        problem: DraftProblem,
    },
    /// A preset has no title in any language.
    NoTitle {
        preset: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Preset,
    Curve,
    Chain,
    Param,
    Category,
    Device,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ParamProblem {
    /// Minimum above maximum, or not finite.
    Range,
    /// A map needs two or more points with rising inputs.
    Map,
    /// The pattern is no valid regular expression.
    Pattern,
    /// A choice without values, or with one twice.
    Choices,
    /// A number where a text belongs, or the other way round.
    WrongType,
    /// A number outside its range (or not whole for an integer).
    OutOfRange {
        min: f64,
        max: f64,
    },
    Required,
    TooLong {
        max: usize,
    },
    NoMatch,
    NotAChoice,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CueProblem {
    /// Not a valid cue once filled in.
    Invalid { error: String },
    /// Sound and playlist cues need media files a library cannot carry.
    Media,
    /// Stopwatch cues need the show's stopwatches.
    Stopwatch,
    /// Hotkeys and MIDI triggers belong to the show.
    Trigger,
    /// Targets a cue outside the preset.
    OutsideTarget,
    /// An OSC cue's device is none of the library's devices.
    UnknownDevice { device: String },
}

/// Reads and validates a library file's content.
pub fn parse(bytes: &[u8]) -> Result<Library, LibraryError> {
    if bytes.len() as u64 > MAX_FILE_SIZE {
        return Err(LibraryError::TooLarge { max: MAX_FILE_SIZE });
    }
    let invalid = |e: serde_json::Error| LibraryError::Invalid { error: e.to_string() };
    // Some editors put a byte order mark at the start, which is no JSON.
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let mut value: Value = serde_json::from_slice(bytes).map_err(invalid)?;
    let found = value.get("format").and_then(Value::as_str).unwrap_or_default();
    if found != FORMAT {
        return Err(LibraryError::WrongFormat { found: found.to_string() });
    }
    let version = value.get("version").and_then(Value::as_u64);
    if let Some(found) = version.filter(|found| *found > u64::from(VERSION)) {
        return Err(LibraryError::TooNew { found: found.min(u32::MAX as u64) as u32, current: VERSION });
    }
    let old = version.is_some_and(|version| version < u64::from(BASE_VERSION));
    if old && let Some(Value::Array(curves)) = value.get_mut("curves") {
        curves.iter_mut().filter_map(|preset| preset.get_mut("curve")).for_each(jq_show::migrate::curve);
    }
    let mut library: Library = serde_json::from_value(value).map_err(invalid)?;
    if old {
        library.presets.iter_mut().for_each(convert);
    }
    for preset in &mut library.chains {
        preset.effects = format::stored(std::mem::take(&mut preset.effects));
    }
    library.version = VERSION;
    validate(&library)?;
    Ok(library)
}

/// Brings the cue of a preset from an older file into the present form. Its texts are read with the parameters at their
/// defaults where a placeholder cannot stand for the value any more.
fn convert(preset: &mut Preset) {
    let values = values(preset, &defaults(preset), "en");
    jq_show::migrate::cue(&mut preset.cue, &|text| {
        template::fill_text(text, &values).unwrap_or_else(|_| text.to_owned())
    });
}

/// Checks ids, parameters and that every preset makes a valid cue with its
/// defaults and with each number parameter at its ends.
pub fn validate(lib: &Library) -> Result<(), LibraryError> {
    if lib.name.is_empty() {
        return Err(LibraryError::NoName);
    }
    unique(Part::Category, lib.categories.iter().map(|category| category.id.as_str()))?;
    unique(Part::Device, lib.devices.iter().map(|device| device.id.as_str()))?;
    unique(Part::Preset, lib.presets.iter().map(|preset| preset.id.as_str()))?;
    unique(Part::Curve, lib.curves.iter().map(|preset| preset.id.as_str()))?;
    unique(Part::Chain, lib.chains.iter().map(|preset| preset.id.as_str()))?;
    let curves = lib.curves.iter().map(|preset| (&preset.name, &preset.id));
    let chains = lib.chains.iter().map(|preset| (&preset.name, &preset.id));
    if let Some((_, unnamed)) = curves.chain(chains).find(|(name, _)| name.is_empty()) {
        return Err(LibraryError::NoTitle { preset: unnamed.clone() });
    }
    for preset in &lib.presets {
        if preset.title.is_empty() {
            return Err(LibraryError::NoTitle { preset: preset.id.clone() });
        }
        if let Some(category) = &preset.category
            && !lib.categories.iter().any(|known| &known.id == category)
        {
            return Err(LibraryError::UnknownCategory {
                preset: preset.id.clone(),
                category: category.clone(),
            });
        }
        unique(Part::Param, preset.params.iter().map(|param| param.id.as_str()))?;
        for param in &preset.params {
            check_param(param).map_err(|problem| LibraryError::Param {
                preset: preset.id.clone(),
                param: param.id.clone(),
                problem,
            })?;
        }
        make(lib, preset, &BTreeMap::new(), "en", true)?;
        for variant in preset.title.variants() {
            let values = values(preset, &defaults(preset), "en");
            template::fill_title(variant, &values)
                .map_err(|error| LibraryError::Template { preset: preset.id.clone(), error })?;
        }
        for param in &preset.params {
            let ends = match &param.kind {
                ParamKind::Int { min, max, .. } => [*min as f64, *max as f64],
                ParamKind::Float { min, max, .. } => [*min, *max],
                _ => continue,
            };
            for end in ends {
                let given = BTreeMap::from([(param.id.clone(), ParamValue::Number(end))]);
                make(lib, preset, &given, "en", true)?;
            }
        }
    }
    Ok(())
}

fn unique<'a>(part: Part, ids: impl Iterator<Item = &'a str>) -> Result<(), LibraryError> {
    let mut seen = HashSet::new();
    for id in ids {
        if id.trim().is_empty() || !seen.insert(id) {
            return Err(LibraryError::Duplicate { part, id: id.to_string() });
        }
    }
    Ok(())
}

fn check_param(param: &Param) -> Result<(), ParamProblem> {
    let check_map = |map: &[[f64; 2]]| {
        let ok = map.is_empty()
            || (map.len() >= 2
                && map.iter().flatten().all(|value| value.is_finite())
                && map.windows(2).all(|pair| pair[0][0] < pair[1][0]));
        if ok { Ok(()) } else { Err(ParamProblem::Map) }
    };
    match &param.kind {
        ParamKind::Int { min, max, map, .. } => {
            if min > max {
                return Err(ParamProblem::Range);
            }
            check_map(map)?;
        }
        ParamKind::Float { min, max, map, step, .. } => {
            if !(min.is_finite() && max.is_finite() && min <= max)
                || step.is_some_and(|step| step.is_nan() || step <= 0.0)
            {
                return Err(ParamProblem::Range);
            }
            check_map(map)?;
        }
        ParamKind::Text { pattern, .. } => {
            if let Some(pattern) = pattern {
                full_match(pattern).ok_or(ParamProblem::Pattern)?;
            }
        }
        ParamKind::Choice { values, .. } => {
            let mut seen = Vec::new();
            for choice in values {
                if seen.contains(&&choice.value) {
                    return Err(ParamProblem::Choices);
                }
                seen.push(&choice.value);
            }
            if values.is_empty() {
                return Err(ParamProblem::Choices);
            }
        }
    }
    check_value(&param.kind, &param.kind.default_value(), true)
}

fn full_match(pattern: &str) -> Option<Regex> {
    Regex::new(&format!("^(?:{pattern})$")).ok()
}

/// What is wrong with `value` for the parameter `kind`, as inserting checks it; `None` if it can be used (the UI's
/// check of a preset's form).
pub fn value_problem(kind: &ParamKind, value: &ParamValue) -> Option<ParamProblem> {
    check_value(kind, value, false).err()
}

/// Checks a value against its parameter; `lenient` lets an empty required
/// text pass (a default the operator has to fill in).
fn check_value(kind: &ParamKind, value: &ParamValue, lenient: bool) -> Result<(), ParamProblem> {
    match (kind, value) {
        (ParamKind::Int { min, max, .. }, ParamValue::Number(number)) => {
            if number.fract() != 0.0 || *number < *min as f64 || *number > *max as f64 {
                return Err(ParamProblem::OutOfRange { min: *min as f64, max: *max as f64 });
            }
        }
        (ParamKind::Float { min, max, .. }, ParamValue::Number(number)) => {
            if !number.is_finite() || number < min || number > max {
                return Err(ParamProblem::OutOfRange { min: *min, max: *max });
            }
        }
        (ParamKind::Text { max_len, pattern, required, .. }, ParamValue::Text(text)) => {
            if text.is_empty() {
                if *required && !lenient {
                    return Err(ParamProblem::Required);
                }
                if *required {
                    return Ok(());
                }
            }
            if let Some(max) = max_len
                && text.chars().count() > *max
            {
                return Err(ParamProblem::TooLong { max: *max });
            }
            if let Some(pattern) = pattern
                && !full_match(pattern).is_some_and(|regex| regex.is_match(text))
            {
                return Err(ParamProblem::NoMatch);
            }
        }
        (ParamKind::Choice { values, .. }, value) => {
            if !values.iter().any(|choice| &choice.value == value) {
                return Err(ParamProblem::NotAChoice);
            }
        }
        _ => return Err(ParamProblem::WrongType),
    }
    Ok(())
}

/// The preset's parameters: those given (checked), the rest at their
/// defaults; values for parameters it does not have are dropped.
pub fn resolve_params(
    preset: &Preset,
    given: &BTreeMap<String, ParamValue>,
) -> Result<BTreeMap<String, ParamValue>, LibraryError> {
    resolve(preset, given, false)
}

fn resolve(
    preset: &Preset,
    given: &BTreeMap<String, ParamValue>,
    lenient: bool,
) -> Result<BTreeMap<String, ParamValue>, LibraryError> {
    preset
        .params
        .iter()
        .map(|param| {
            let value = given.get(&param.id).cloned().unwrap_or_else(|| param.kind.default_value());
            check_value(&param.kind, &value, lenient).map_err(|problem| LibraryError::Param {
                preset: preset.id.clone(),
                param: param.id.clone(),
                problem,
            })?;
            Ok((param.id.clone(), value))
        })
        .collect()
}

/// The preset's parameters at their defaults, unchecked (the checks run on the parameters themselves).
fn defaults(preset: &Preset) -> BTreeMap<String, ParamValue> {
    preset.params.iter().map(|param| (param.id.clone(), param.kind.default_value())).collect()
}

fn values(preset: &Preset, params: &BTreeMap<String, ParamValue>, lang: &str) -> Values {
    preset
        .params
        .iter()
        .filter_map(|param| {
            let raw = params.get(&param.id)?.clone();
            let mapped = match &raw {
                ParamValue::Number(number) => ParamValue::Number(map_value(param.kind.map(), *number)),
                text => text.clone(),
            };
            let label = match &param.kind {
                ParamKind::Choice { values, .. } => values
                    .iter()
                    .find(|choice| choice.value == raw)
                    .map(|choice| choice.label.get(lang).to_string()),
                _ => None,
            };
            Some((param.id.clone(), Filled { raw, mapped, label }))
        })
        .collect()
}

/// A new cue from `preset` with `params` (missing ones at their defaults),
/// its title in `lang`. An OSC cue's `device` is still the library's device
/// template id; the caller maps it to one of the show's devices. A live cue has
/// no input: which one it plays is the show's, as are the cues of the list its triggers start. Their own cues come along.
pub fn instantiate(
    lib: &Library,
    preset: &Preset,
    params: &BTreeMap<String, ParamValue>,
    lang: &str,
) -> Result<Cue, LibraryError> {
    make(lib, preset, params, lang, false)
}

fn make(
    lib: &Library,
    preset: &Preset,
    given: &BTreeMap<String, ParamValue>,
    lang: &str,
    validating: bool,
) -> Result<Cue, LibraryError> {
    let params = resolve(preset, given, validating)?;
    let values = values(preset, &params, lang);
    let template_error = |error| LibraryError::Template { preset: preset.id.clone(), error };
    let cue_problem = |problem| LibraryError::Cue { preset: preset.id.clone(), problem };
    let mut json = template::fill(&preset.cue, &values).map_err(template_error)?;
    let Value::Object(map) = &mut json else {
        return Err(cue_problem(CueProblem::Invalid { error: "not an object".into() }));
    };
    for key in ["number", "link", "preset"] {
        map.remove(key);
    }
    // (Only for what refers to the cue: it gets another below.)
    if map.get("id").is_some_and(|id| serde_json::from_value::<CueId>(id.clone()).is_err()) {
        map.remove("id");
    }
    if map.get("title").and_then(Value::as_str).is_none_or(str::is_empty) {
        let title = template::fill_title(preset.title.get(lang), &values).map_err(template_error)?;
        map.insert("title".into(), Value::String(title));
    }
    add_ids(map);
    let mut cue: Cue = serde_json::from_value(json)
        .map_err(|e| cue_problem(CueProblem::Invalid { error: e.to_string() }))?;
    let all = cue.with_own();
    let own: HashSet<CueId> = all.iter().map(|cue| cue.id).collect();
    all.into_iter().try_for_each(|cue| check_cue(lib, cue, &own)).map_err(cue_problem)?;
    cue.settle_own_cues();
    cue.mend_busses();
    cue.detach_chains();
    cue.mend_effects();
    cue.change_live(&mut |live| live.input.clear());
    cue.mend_marks();
    cue.forget_links();
    cue.renew_ids();
    cue.preset =
        Some(PresetRef { library: lib.id, preset: preset.id.clone(), revision: preset.revision, params });
    Ok(cue)
}

/// The own cues of the triggers of a cue, in its JSON.
fn own_cues(cue: &mut Map<String, Value>) -> impl Iterator<Item = &mut Map<String, Value>> {
    let marks = cue.get_mut("marks").and_then(Value::as_array_mut).into_iter().flatten();
    marks.filter_map(|mark| mark.get_mut("trigger")?.get_mut("starts")?.get_mut("cue")?.as_object_mut())
}

/// Gives a cue, the cues of a group in it and the own cues of its triggers ids where they have none.
fn add_ids(map: &mut Map<String, Value>) {
    if !map.contains_key("id") {
        map.insert("id".into(), serde_json::to_value(CueId::new()).expect("id serializes"));
    }
    if let Some(Value::Array(cues)) = map.get_mut("cues") {
        for cue in cues {
            if let Value::Object(inner) = cue {
                add_ids(inner);
            }
        }
    }
    own_cues(map).for_each(add_ids);
}

/// Whether a preset can have `cue`, one of those in it (`own`).
fn check_cue(lib: &Library, cue: &Cue, own: &HashSet<CueId>) -> Result<(), CueProblem> {
    if cue.hotkey.is_some() || cue.midi_trigger.is_some() {
        return Err(CueProblem::Trigger);
    }
    let inside = |id: &CueId| own.contains(id);
    if let FollowWhen::LoopExit { of: Some(of) } = &cue.follow.when
        && !inside(of)
    {
        return Err(CueProblem::OutsideTarget);
    }
    if let Some(Targets::Cues(ids)) = cue.kind.targets()
        && !ids.iter().all(inside)
    {
        return Err(CueProblem::OutsideTarget);
    }
    match &cue.kind {
        CueKind::Sound(sound) if !sound.is_placeholder() => Err(CueProblem::Media),
        CueKind::Playlist(_) => Err(CueProblem::Media),
        CueKind::Stopwatch(_) => Err(CueProblem::Stopwatch),
        CueKind::GoTo(goto) if goto.target.is_some_and(|target| !inside(&target)) => {
            Err(CueProblem::OutsideTarget)
        }
        CueKind::Osc(osc) => match &osc.device {
            Some(device) if lib.device(device).is_none() => {
                Err(CueProblem::UnknownDevice { device: device.clone() })
            }
            _ => Ok(()),
        },
        _ => Ok(()),
    }
}

/// The library device template ids `cue` (and a group's cues and own ones) send to.
pub fn device_templates(cue: &Cue) -> Vec<String> {
    let device = |cue: &Cue| if let CueKind::Osc(osc) = &cue.kind { osc.device.clone() } else { None };
    let mut found: Vec<String> = cue.with_own().into_iter().filter_map(device).collect();
    found.sort();
    found.dedup();
    found
}

/// Replaces the device of each OSC cue in `cue` by `map(device)`.
pub fn map_devices(cue: &mut Cue, map: &impl Fn(&str) -> Option<String>) {
    cue.visit_mut(&mut |cue| {
        if let CueKind::Osc(osc) = &mut cue.kind
            && let Some(device) = &osc.device
        {
            osc.device = map(device);
        }
    });
}

/// Fields that belong to a cue's place in the show, not to its preset.
pub const INSTANCE_FIELDS: [&str; 10] = [
    "id",
    "number",
    "link",
    "preset",
    CHAIN_NOTES,
    "hotkey",
    "midi_trigger",
    "keep_loaded",
    "flag",
    "disarmed",
];

/// Which presets the effects of a cue are from ([`jq_show::Chain::presets`]). A preset of a cue names none: its effects
/// change with it, not with another preset.
const CHAIN_NOTES: &str = "effect_presets";

/// A cue's fields as reset and update see them: its JSON (the type's
/// fields flattened in) without [`INSTANCE_FIELDS`].
fn fields(cue: &Cue) -> Map<String, Value> {
    let Ok(Value::Object(mut map)) = serde_json::to_value(cue) else {
        return Map::new();
    };
    for key in INSTANCE_FIELDS {
        map.remove(key);
    }
    map
}

/// The preset's title in each of its languages, filled in with `params`.
pub fn title_text(preset: &Preset, params: &BTreeMap<String, ParamValue>) -> Text {
    Text(
        preset
            .title
            .0
            .keys()
            .filter_map(|lang| {
                let title =
                    template::fill_title(preset.title.get(lang), &values(preset, params, lang)).ok()?;
                Some((lang.clone(), title))
            })
            .collect(),
    )
}

/// [`title_text`] as a list, for [`diff`].
pub fn titles(preset: &Preset, params: &BTreeMap<String, ParamValue>) -> Vec<String> {
    title_text(preset, params).0.into_values().collect()
}

/// The fields of `cue` that differ from `made` (the cue its preset makes
/// now). The title counts as the preset's in any of its languages.
pub fn diff(cue: &Cue, made: &Cue, titles: &[String]) -> Vec<String> {
    // Neither are the place of a group's cues and of own ones in the show, nor their ids, the
    // preset's.
    fn strip_inner(fields: &mut Map<String, Value>) {
        fn strip(inner: &mut Map<String, Value>) {
            INSTANCE_FIELDS.iter().for_each(|key| drop(inner.remove(*key)));
            strip_inner(inner);
        }
        own_cues(fields).for_each(strip);
        let Some(Value::Array(cues)) = fields.get_mut("cues") else { return };
        cues.iter_mut().filter_map(Value::as_object_mut).for_each(strip);
    }
    let (mut own, mut preset) = (fields(cue), fields(&in_place_of(made, cue)));
    strip_inner(&mut own);
    strip_inner(&mut preset);
    one_curve(&mut own);
    one_curve(&mut preset);
    let mut keys: Vec<&String> = own.keys().chain(preset.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|key| {
            if key.as_str() == "title" && titles.contains(&cue.title) {
                return false;
            }
            own.get(*key) != preset.get(*key)
        })
        .cloned()
        .collect()
}

/// The names of curves in a cue's JSON: a sound or playlist has one for each fade, which count as one field, named as
/// other cues' only one.
const CURVE_FIELDS: [&str; 3] = ["curve", "fade_in_curve", "fade_out_curve"];

fn one_curve(fields: &mut Map<String, Value>) {
    if let (Some(fade_in), Some(fade_out)) = (fields.remove(CURVE_FIELDS[1]), fields.remove(CURVE_FIELDS[2]))
    {
        fields.insert(CURVE_FIELDS[0].into(), Value::Array(vec![fade_in, fade_out]));
    }
}

/// `made` with the ids, numbers and links of `cue` and of the cues in it, the
/// inputs its live cues play, what its triggers start ([`keep_triggers`]) and what
/// [`jq_show::Chain::keep_ids`] keeps of the effects.
fn in_place_of(made: &Cue, cue: &Cue) -> Cue {
    fn keep_own(made: &mut CueKind, own: &CueKind, ids: &mut HashMap<CueId, CueId>) {
        if let (Some(made), Some(own)) = (made.effects_mut(), own.effects()) {
            made.keep_ids(own);
        }
        match (made, own) {
            (CueKind::Effect(made), CueKind::Effect(own)) => made.keep_ids(&own.chain),
            (CueKind::Sound(made), CueKind::Sound(own)) => {
                ids.extend(keep_triggers(&mut made.marks, &own.marks));
                for trigger in made.marks.iter_mut().filter_map(Mark::as_trigger_mut) {
                    let before = own.triggers().find(|(_, own)| own.id == trigger.id);
                    if let Some(own) = before.and_then(|(_, own)| own.own_cue())
                        && let Some(made) = trigger.own_cue_mut()
                    {
                        keep_own(&mut made.kind, &own.kind, ids);
                    }
                }
            }
            (CueKind::Live(made), CueKind::Live(own)) => made.input.clone_from(&own.input),
            (CueKind::Group(made), CueKind::Group(own)) => {
                let cues = made.cues.iter_mut().zip(&own.cues);
                cues.for_each(|(made, own)| keep_own(&mut made.kind, &own.kind, ids));
            }
            _ => {}
        }
    }
    let mut made = made.clone();
    made.take_place_of(cue);
    let mut ids = HashMap::new();
    keep_own(&mut made.kind, &cue.kind, &mut ids);
    made.follow_ids(&ids);
    made
}

/// `cue` with the listed fields (all with `None`) taken from `made`, and
/// its preset note from it. Taking any of the type's fields from a cue of
/// another type takes the whole type. The cues of a group keep their ids,
/// numbers and links by their position.
pub fn apply(cue: &Cue, made: &Cue, only: Option<&[String]>) -> Result<Cue, LibraryError> {
    let Ok(Value::Object(mut current)) = serde_json::to_value(cue) else {
        return Ok(cue.clone());
    };
    let new = fields(&in_place_of(made, cue));
    let mut keys: Vec<String> = match only {
        None => current
            .keys()
            .chain(new.keys())
            .filter(|key| !INSTANCE_FIELDS.contains(&key.as_str()))
            .cloned()
            .collect(),
        Some(list) => list.iter().filter(|key| !INSTANCE_FIELDS.contains(&key.as_str())).cloned().collect(),
    };
    if keys.iter().any(|key| CURVE_FIELDS.contains(&key.as_str())) {
        keys.extend(CURVE_FIELDS.map(String::from));
    }
    let kind_keys = |of: &Cue| -> Vec<String> {
        match serde_json::to_value(&of.kind) {
            Ok(Value::Object(fields)) => fields.keys().cloned().collect(),
            _ => Vec::new(),
        }
    };
    let (old_kind, new_kind) = (kind_keys(cue), kind_keys(made));
    if current.get("type") != new.get("type")
        && keys.iter().any(|key| old_kind.contains(key) || new_kind.contains(key))
    {
        keys.extend(old_kind.into_iter().chain(new_kind));
    }
    keys.sort();
    keys.dedup();
    // Those of the preset are not from where the cue's own were.
    if keys.iter().any(|key| key == "effects") && current.get("effects") != new.get("effects") {
        current.remove(CHAIN_NOTES);
    }
    for key in keys {
        match new.get(&key) {
            Some(value) => current.insert(key, value.clone()),
            None => current.remove(&key),
        };
    }
    let mut out: Cue = serde_json::from_value(Value::Object(current)).map_err(|e| LibraryError::Cue {
        preset: made.preset.as_ref().map(|reference| reference.preset.clone()).unwrap_or_default(),
        problem: CueProblem::Invalid { error: e.to_string() },
    })?;
    out.preset.clone_from(&made.preset);
    Ok(out)
}

/// Fields whose value depends on the parameters (for changing them on a
/// cue): those whose template uses a placeholder, and the title when the
/// preset's does.
pub fn param_fields(preset: &Preset) -> Vec<String> {
    let mut found = Vec::new();
    if let Value::Object(map) = &preset.cue {
        for (key, value) in map {
            if template::names_in(value).is_ok_and(|names| !names.is_empty()) {
                found.push(key.clone());
            }
        }
    }
    if preset.title.variants().any(|title| template::names(title).is_ok_and(|names| !names.is_empty()))
        && !found.iter().any(|key| key == "title")
    {
        found.push("title".into());
    }
    found
}

#[cfg(test)]
mod tests;
