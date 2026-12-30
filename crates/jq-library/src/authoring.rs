//! Making libraries: a new one, a preset from a cue of a show (with some of
//! its values turned into parameters) and the revisions an edit raises.

use std::collections::BTreeMap;

use jq_show::{Cue, Effect, EffectKind, FadeCurve, NetDevice};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::{
    Category, ChainPreset, CueProblem, CurvePreset, DeviceTemplate, FORMAT, INSTANCE_FIELDS, Library,
    LibraryError, Param, Preset, Text, VERSION, format::stored, own_cues,
};

/// What the operator chose when saving a cue as a preset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PresetDraft {
    /// The preset this one replaces (keeping its place and raising its
    /// revision); `None` adds a new one.
    #[serde(default)]
    pub replace: Option<String>,
    /// An existing category of the library.
    #[serde(default)]
    pub category: Option<String>,
    /// A category to add for it (instead of `category`).
    #[serde(default)]
    pub new_category: Option<Text>,
    pub title: Text,
    #[serde(default)]
    pub description: Text,
    #[serde(default)]
    pub keywords: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub params: Vec<ParamDraft>,
}

/// A parameter and the values of the cue it stands for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParamDraft {
    #[serde(flatten)]
    pub param: Param,
    /// Where it goes into the cue; none = only used in the title.
    #[serde(default)]
    pub targets: Vec<ParamTarget>,
}

/// A value of the cue, by its JSON pointer into the cue as the show file
/// has it (e.g. `/messages/0/args/1/int`); with `segment`, that part of a
/// slash-separated text (an OSC address: `/ch/05/mix/on` has parts 1–4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParamTarget {
    pub pointer: String,
    #[serde(default)]
    pub segment: Option<usize>,
}

/// Why a cue cannot become a preset this way.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DraftProblem {
    /// The pointer leads nowhere in the cue.
    NoValue { pointer: String },
    /// A part of a text that is no text, or a part it does not have.
    NoSegment { pointer: String, segment: usize },
    /// Two parameters for the same value.
    Taken { pointer: String },
    /// The preset to replace is not in the library.
    NoPreset { preset: String },
}

/// A preset saved from a cue.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SavedPreset {
    pub preset: String,
    /// The library device template each OSC device of the show the cue
    /// sends to stands for now, by the show device's id.
    pub devices: BTreeMap<String, String>,
}

/// A new, empty library of the operator's own.
pub fn new_library(name: Text, author: String) -> Library {
    Library {
        format: FORMAT.into(),
        version: VERSION,
        id: Uuid::new_v4(),
        revision: 1,
        name,
        description: Text::default(),
        author,
        homepage: String::new(),
        devices: Vec::new(),
        categories: Vec::new(),
        presets: Vec::new(),
        curves: Vec::new(),
        chains: Vec::new(),
    }
}

/// `library` as a copy of the operator's own: a new id, the name given.
pub fn copy_library(library: &Library, name: Text) -> Library {
    Library { id: Uuid::new_v4(), revision: 1, name, ..library.clone() }
}

/// Takes the fields that belong to a cue's place in a show out of its JSON;
/// a preset has none, nor the input a live cue plays, the bus a side-chain goes by and the cue a trigger starts, which
/// are the show's,
/// nor ids of effects, which each cue made from it has of its own, but where an effect cue leaves some alone by them.
/// A group's cues and the own cues of triggers keep their ids, which references inside
/// the preset use.
fn strip_place(fields: &mut Map<String, Value>) {
    for key in INSTANCE_FIELDS {
        if key != "id" {
            fields.remove(key);
        }
    }
    if fields.get("type").and_then(Value::as_str) == Some("live") {
        fields.remove("input");
    }
    if let Some(Value::Array(marks)) = fields.get_mut("marks") {
        for trigger in marks.iter_mut().filter_map(|mark| mark.get_mut("trigger")?.as_object_mut()) {
            if trigger.get("starts").is_some_and(|starts| starts.get("link").is_some()) {
                trigger.remove("starts");
            }
        }
    }
    own_cues(fields).for_each(strip_place);
    if !fields.contains_key("left_alone")
        && let Some(Value::Array(effects)) = fields.get_mut("effects")
    {
        effects.iter_mut().filter_map(Value::as_object_mut).for_each(|effect| drop(effect.remove("id")));
    }
    if let Some(Value::Array(effects)) = fields.get_mut("effects") {
        let side_chains = effects.iter_mut().filter_map(|effect| effect.get_mut("side_chain"));
        side_chains.for_each(|bus| *bus = EffectKind::NO_BUS.into());
    }
    if let Some(Value::Array(cues)) = fields.get_mut("cues") {
        cues.iter_mut().filter_map(Value::as_object_mut).for_each(strip_place);
    }
}

/// Adds the preset `draft` describes, made from `cue` (with the show's
/// `devices`), to `library`, or replaces the one it names; returns the
/// preset's id and the devices it sends to. Texts in `lang` name what the
/// library gets new (a device template). `library` stays as it was if the
/// result is no valid library.
pub fn add_preset_from_cue(
    library: &mut Library,
    cue: &Cue,
    devices: &[NetDevice],
    draft: PresetDraft,
    lang: &str,
) -> Result<SavedPreset, LibraryError> {
    let mut changed = library.clone();
    let draft_error = |problem: DraftProblem| LibraryError::Draft { problem };
    let mut template = serde_json::to_value(cue).map_err(|error| LibraryError::Cue {
        preset: draft.replace.clone().unwrap_or_default(),
        problem: CueProblem::Invalid { error: error.to_string() },
    })?;
    // Literal braces would read as placeholders.
    escape_braces(&mut template);
    let mut taken: Vec<(String, Option<usize>)> = Vec::new();
    for param in &draft.params {
        for target in &param.targets {
            let key = (target.pointer.clone(), target.segment);
            if taken.contains(&key) {
                return Err(draft_error(DraftProblem::Taken { pointer: target.pointer.clone() }));
            }
            taken.push(key);
            put_placeholder(&mut template, &param.param.id, target).map_err(draft_error)?;
        }
    }
    if let Value::Object(map) = &mut template {
        strip_place(map);
        // (An own cue may act on the cue it belongs to.)
        if cue.own_cues().is_empty() {
            map.remove("id");
        }
        // The preset's own title makes the cue's.
        map.remove("title");
    }
    let mut new_devices = Vec::new();
    let mut mapped = BTreeMap::new();
    let fields = template.as_object_mut().into_iter();
    fields.for_each(|fields| {
        map_devices(fields, &mut |device| {
            let shown = devices.iter().find(|candidate| candidate.id == device)?;
            if let Some(reference) = &shown.template
                && reference.library == changed.id
                && changed.device(&reference.device).is_some()
            {
                mapped.insert(device.to_string(), reference.device.clone());
                return Some(reference.device.clone());
            }
            if let Some(added) =
                new_devices.iter().find(|(from, _): &&(String, DeviceTemplate)| *from == device)
            {
                return Some(added.1.id.clone());
            }
            // The same name and port as a template the library has: that one.
            if let Some(same) = changed.devices.iter().find(|template| {
                template.port == shown.port && template.name.variants().any(|name| name == shown.name)
            }) {
                mapped.insert(device.to_string(), same.id.clone());
                return Some(same.id.clone());
            }
            let taken: Vec<&str> = changed
                .devices
                .iter()
                .chain(new_devices.iter().map(|(_, template)| template))
                .map(|template| template.id.as_str())
                .collect();
            let id = unique_id(&slug(&shown.name, "device"), &taken);
            let name = Text(BTreeMap::from([(lang.to_string(), shown.name.clone())]));
            new_devices.push((device.to_string(), DeviceTemplate { id: id.clone(), name, port: shown.port }));
            mapped.insert(device.to_string(), id.clone());
            Some(id)
        })
    });
    changed.devices.extend(new_devices.into_iter().map(|(_, template)| template));
    let category = match draft.new_category {
        Some(name) if !name.is_empty() => {
            let taken: Vec<&str> = changed.categories.iter().map(|category| category.id.as_str()).collect();
            let id = unique_id(&slug(name.get("en"), "category"), &taken);
            changed.categories.push(Category { id: id.clone(), name });
            Some(id)
        }
        _ => draft.category,
    };
    let old = match &draft.replace {
        Some(id) => Some(
            changed
                .presets
                .iter()
                .position(|preset| &preset.id == id)
                .ok_or_else(|| draft_error(DraftProblem::NoPreset { preset: id.clone() }))?,
        ),
        None => None,
    };
    let id = match old {
        Some(index) => changed.presets[index].id.clone(),
        None => {
            let taken: Vec<&str> = changed.presets.iter().map(|preset| preset.id.as_str()).collect();
            unique_id(&slug(draft.title.get("en"), "preset"), &taken)
        }
    };
    let preset = Preset {
        id: id.clone(),
        revision: old.map_or(1, |index| changed.presets[index].revision.saturating_add(1)),
        category,
        title: draft.title,
        description: draft.description,
        keywords: draft.keywords,
        params: draft.params.into_iter().map(|param| param.param).collect(),
        cue: template,
    };
    match old {
        Some(index) => changed.presets[index] = preset,
        None => changed.presets.push(preset),
    }
    changed.revision = changed.revision.saturating_add(1);
    crate::validate(&changed)?;
    *library = changed;
    Ok(SavedPreset { preset: id, devices: mapped })
}

/// Adds `curve` to `library` as `name` (in `lang`), or replaces the curve that has this name; returns its id. `library`
/// stays as it was if the name is empty.
pub fn add_curve(
    library: &mut Library,
    name: &str,
    curve: FadeCurve,
    lang: &str,
) -> Result<String, LibraryError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(LibraryError::NoTitle { preset: String::new() });
    }
    let curve = curve.unnoted();
    library.revision = library.revision.saturating_add(1);
    if let Some(same) = library.curves.iter_mut().find(|preset| preset.name.variants().any(|n| n == name)) {
        (same.curve, same.revision) = (curve, same.revision.saturating_add(1));
        return Ok(same.id.clone());
    }
    let taken: Vec<&str> = library.curves.iter().map(|preset| preset.id.as_str()).collect();
    let id = unique_id(&slug(name, "curve"), &taken);
    let name = Text(BTreeMap::from([(lang.to_string(), name.to_string())]));
    library.curves.push(CurvePreset { id: id.clone(), revision: 1, name, curve });
    Ok(id)
}

/// Removes the curve `id` from `library`; whether it had it.
pub fn remove_curve(library: &mut Library, id: &str) -> bool {
    let before = library.curves.len();
    library.curves.retain(|preset| preset.id != id);
    let removed = library.curves.len() < before;
    if removed {
        library.revision = library.revision.saturating_add(1);
    }
    removed
}

/// Adds the chain `effects` to `library` as `name` (in `lang`), or replaces the one that has this name; returns its id.
/// `library` stays as it was if the name is empty.
pub fn add_chain(
    library: &mut Library,
    name: &str,
    effects: &[Effect],
    lang: &str,
) -> Result<String, LibraryError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(LibraryError::NoTitle { preset: String::new() });
    }
    let effects = stored(effects.to_vec());
    library.revision = library.revision.saturating_add(1);
    if let Some(same) = library.chains.iter_mut().find(|preset| preset.name.variants().any(|n| n == name)) {
        (same.effects, same.revision) = (effects, same.revision.saturating_add(1));
        return Ok(same.id.clone());
    }
    let taken: Vec<&str> = library.chains.iter().map(|preset| preset.id.as_str()).collect();
    let id = unique_id(&slug(name, "effects"), &taken);
    let name = Text(BTreeMap::from([(lang.to_string(), name.to_string())]));
    // Later than that of any it had under this id and lost, so that chains taken from that one follow this.
    let revision = library.revision;
    library.chains.push(ChainPreset { id: id.clone(), revision, name, effects });
    Ok(id)
}

/// Puts `effects` in place of those of the chain `id` of `library`; whether it has it.
pub fn replace_chain(library: &mut Library, id: &str, effects: &[Effect]) -> bool {
    let found = library.chains.iter_mut().find(|preset| preset.id == id);
    let replaced = found.map(|preset| {
        (preset.effects, preset.revision) = (stored(effects.to_vec()), preset.revision.saturating_add(1));
    });
    if replaced.is_some() {
        library.revision = library.revision.saturating_add(1);
    }
    replaced.is_some()
}

/// Removes the chain `id` from `library`; whether it had it.
pub fn remove_chain(library: &mut Library, id: &str) -> bool {
    let before = library.chains.len();
    library.chains.retain(|preset| preset.id != id);
    let removed = library.chains.len() < before;
    if removed {
        library.revision = library.revision.saturating_add(1);
    }
    removed
}

/// Doubles every brace in the strings of `value`, so they stay literal.
fn escape_braces(value: &mut Value) {
    match value {
        Value::String(text) => {
            if text.contains(['{', '}']) {
                *text = text.replace('{', "{{").replace('}', "}}");
            }
        }
        Value::Array(items) => items.iter_mut().for_each(escape_braces),
        Value::Object(map) => map.values_mut().for_each(escape_braces),
        _ => {}
    }
}

/// Puts the placeholder of parameter `id` where `target` points.
fn put_placeholder(template: &mut Value, id: &str, target: &ParamTarget) -> Result<(), DraftProblem> {
    let value = template
        .pointer_mut(&target.pointer)
        .filter(|value| !value.is_object() && !value.is_array())
        .ok_or_else(|| DraftProblem::NoValue { pointer: target.pointer.clone() })?;
    let Some(segment) = target.segment else {
        *value = Value::String(format!("{{{id}}}"));
        return Ok(());
    };
    let no_segment = || DraftProblem::NoSegment { pointer: target.pointer.clone(), segment };
    let Value::String(text) = value else {
        return Err(no_segment());
    };
    let mut parts: Vec<String> = text.split('/').map(str::to_string).collect();
    let part = parts.get_mut(segment).filter(|part| !part.is_empty()).ok_or_else(no_segment)?;
    // "05" stays two digits for every value.
    let padded = part.len() > 1 && part.starts_with('0') && part.bytes().all(|byte| byte.is_ascii_digit());
    *part = if padded { format!("{{{id}:0{}}}", part.len()) } else { format!("{{{id}}}") };
    *text = parts.join("/");
    Ok(())
}

/// Replaces the device of each OSC cue in a cue's JSON (a group's cues
/// and own ones too) by `map(device)`; `None` leaves the device unset.
fn map_devices(fields: &mut Map<String, Value>, map: &mut dyn FnMut(&str) -> Option<String>) {
    if fields.get("type").and_then(Value::as_str) == Some("osc")
        && let Some(device) = fields.get("device").and_then(Value::as_str).map(str::to_string)
    {
        fields.insert("device".into(), map(&device).map_or(Value::Null, Value::String));
    }
    if let Some(Value::Array(cues)) = fields.get_mut("cues") {
        cues.iter_mut().filter_map(Value::as_object_mut).for_each(|inner| map_devices(inner, map));
    }
    own_cues(fields).for_each(|own| map_devices(own, map));
}

/// Lower-case letters and digits of `text` joined by "-"; `fallback` if
/// none are left.
fn slug(text: &str, fallback: &str) -> String {
    let words: Vec<String> = text
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if words.is_empty() { fallback.to_string() } else { words.join("-").chars().take(40).collect() }
}

/// `base`, or `base-2`, `base-3`, … whichever is not taken.
pub fn unique_id(base: &str, taken: &[&str]) -> String {
    (1..)
        .map(|number| if number == 1 { base.to_string() } else { format!("{base}-{number}") })
        .find(|id| !taken.contains(&id.as_str()))
        .expect("a free id")
}

/// Brings the revisions of `edited` (a changed `old`) up: every preset that
/// differs from its old self gets the next one, a new preset at least 1,
/// and the library the next one if anything changed at all.
pub fn raise_revisions(old: &Library, edited: &mut Library) {
    for preset in &mut edited.presets {
        raise(preset, old.preset(&preset.id), |preset| &mut preset.revision);
    }
    for preset in &mut edited.curves {
        raise(preset, old.curve(&preset.id), |preset| &mut preset.revision);
    }
    for preset in &mut edited.chains {
        raise(preset, old.chain(&preset.id), |preset| &mut preset.revision);
    }
    edited.revision = old.revision;
    if edited != old {
        edited.revision = old.revision.saturating_add(1);
    }
}

/// [`raise_revisions`] for a preset, a curve or a chain that was `before`.
fn raise<T: Clone + PartialEq>(edited: &mut T, before: Option<&T>, revision: fn(&mut T) -> &mut u32) {
    let next = match before {
        Some(before) => {
            let was = *revision(&mut before.clone());
            *revision(edited) = was;
            if edited == before { was } else { was.saturating_add(1) }
        }
        None => (*revision(edited)).max(1),
    };
    *revision(edited) = next;
}

#[cfg(test)]
mod tests {
    use jq_show::{CueKind, DeviceTemplateRef, MidiCue, MidiMessage, OscArg, OscCue, OscMessage, ParamValue};

    use super::*;
    use crate::{ParamKind, instantiate};

    fn osc_cue(address: &str, args: Vec<OscArg>) -> Cue {
        let mut cue = Cue::new(CueKind::Osc(OscCue {
            device: Some("lx".into()),
            messages: vec![OscMessage { address: address.into(), args }],
        }));
        cue.title = "Mute 5".into();
        cue.number = "12".into();
        cue
    }

    fn desk() -> NetDevice {
        NetDevice {
            id: "lx".into(),
            name: "Desk".into(),
            host: "10.0.0.2".into(),
            port: 9000,
            template: None,
        }
    }

    fn int_param(id: &str, min: i64, max: i64, default: i64, targets: Vec<ParamTarget>) -> ParamDraft {
        ParamDraft {
            param: Param {
                id: id.into(),
                label: Text(BTreeMap::from([("en".into(), id.into())])),
                kind: ParamKind::Int { min, max, default, unit: String::new(), map: Vec::new() },
            },
            targets,
        }
    }

    fn draft(title: &str, params: Vec<ParamDraft>) -> PresetDraft {
        PresetDraft {
            replace: None,
            category: None,
            new_category: None,
            title: Text(BTreeMap::from([("en".into(), title.into())])),
            description: Text::default(),
            keywords: BTreeMap::new(),
            params,
        }
    }

    fn target(pointer: &str, segment: Option<usize>) -> ParamTarget {
        ParamTarget { pointer: pointer.into(), segment }
    }

    fn mine() -> Library {
        new_library(Text(BTreeMap::from([("en".into(), "Mine".into())])), "Op".into())
    }

    #[test]
    fn a_cue_becomes_a_preset_with_parameters() {
        let mut library = mine();
        let cue = osc_cue("/ch/05/mix/on", vec![OscArg::Int(0), OscArg::String("{x}".into())]);
        let params = vec![
            int_param("ch", 1, 32, 5, vec![target("/messages/0/address", Some(2))]),
            int_param("on", 0, 1, 0, vec![target("/messages/0/args/0/int", None)]),
        ];
        let saved =
            add_preset_from_cue(&mut library, &cue, &[desk()], draft("Mute {ch}", params), "de").unwrap();
        let id = saved.preset;
        assert_eq!(id, "mute-ch");
        assert_eq!(saved.devices, BTreeMap::from([("lx".to_string(), "desk".to_string())]));
        assert_eq!(library.revision, 2);
        assert_eq!(
            library.devices,
            vec![DeviceTemplate {
                id: "desk".into(),
                name: Text(BTreeMap::from([("de".into(), "Desk".into())])),
                port: 9000,
            }]
        );
        let preset = library.preset(&id).unwrap();
        assert_eq!(preset.cue["messages"][0]["address"], "/ch/{ch:02}/mix/on");
        assert!(preset.cue.get("number").is_none() && preset.cue.get("title").is_none());
        let params = BTreeMap::from([
            ("ch".to_string(), ParamValue::Number(12.0)),
            ("on".into(), ParamValue::Number(1.0)),
        ]);
        let made = instantiate(&library, preset, &params, "en").unwrap();
        assert_eq!(made.title, "Mute 12");
        let CueKind::Osc(osc) = made.kind else { panic!() };
        assert_eq!(osc.device.as_deref(), Some("desk"));
        assert_eq!(osc.messages[0].address, "/ch/12/mix/on");
        // A literal brace in the cue stays one.
        assert_eq!(osc.messages[0].args, vec![OscArg::Int(1), OscArg::String("{x}".into())]);
    }

    #[test]
    fn a_groups_cues_leave_their_place_in_the_show_behind() {
        let mut library = mine();
        let mut first = osc_cue("/one", Vec::new());
        first.number = "7.1".into();
        first.hotkey = Some(jq_show::Chord::new("KeyA", "a"));
        let stop = CueKind::control(jq_show::ControlKind::Pause, jq_show::Targets::Cues(vec![first.id]));
        let group = jq_show::GroupCue { cues: vec![first, Cue::new(stop)], ..Default::default() };
        let cue = Cue::new(CueKind::Group(group));
        let saved = add_preset_from_cue(&mut library, &cue, &[desk()], draft("G", Vec::new()), "en").unwrap();
        let preset = library.preset(&saved.preset).unwrap();
        let made = instantiate(&library, preset, &BTreeMap::new(), "en").unwrap();
        let CueKind::Group(group) = made.kind else { panic!() };
        assert_eq!((group.cues[0].number.as_str(), group.cues[0].title.as_str()), ("", "Mute 5"));
        assert_eq!(group.cues[0].hotkey, None);
        assert_eq!(group.cues[1].kind.targets(), Some(&jq_show::Targets::Cues(vec![group.cues[0].id])));
    }

    #[test]
    fn devices_made_from_the_library_are_reused() {
        let mut library = mine();
        let cue = osc_cue("/go", Vec::new());
        add_preset_from_cue(&mut library, &cue, &[desk()], draft("Go", Vec::new()), "en").unwrap();
        // The show's device made from that template: no second template.
        let mut from_template = desk();
        from_template.template = Some(DeviceTemplateRef { library: library.id, device: "desk".into() });
        add_preset_from_cue(&mut library, &cue, &[from_template], draft("Go", Vec::new()), "en").unwrap();
        assert_eq!(library.devices.len(), 1);
        assert_eq!(
            library.presets.iter().map(|preset| preset.id.as_str()).collect::<Vec<_>>(),
            ["go", "go-2"]
        );
        // A device the show does not have stays unset.
        add_preset_from_cue(&mut library, &cue, &[], draft("Loose", Vec::new()), "en").unwrap();
        assert_eq!(library.preset("loose").unwrap().cue["device"], Value::Null);
    }

    #[test]
    fn replacing_a_preset_keeps_its_place_and_raises_its_revision() {
        let mut library = mine();
        let midi = Cue::new(CueKind::Midi(MidiCue {
            messages: vec![MidiMessage::ProgramChange { channel: 2, program: 7 }],
        }));
        add_preset_from_cue(&mut library, &midi, &[], draft("Scene", Vec::new()), "en").unwrap();
        add_preset_from_cue(&mut library, &midi, &[], draft("Other", Vec::new()), "en").unwrap();
        let mut again = draft(
            "Scene {program}",
            vec![int_param("program", 0, 127, 7, vec![target("/messages/0/program", None)])],
        );
        again.replace = Some("scene".into());
        again.new_category = Some(Text(BTreeMap::from([("en".into(), "Scenes".into())])));
        add_preset_from_cue(&mut library, &midi, &[], again, "en").unwrap();
        let preset = &library.presets[0];
        assert_eq!(
            (preset.id.as_str(), preset.revision, preset.category.as_deref()),
            ("scene", 2, Some("scenes"))
        );
        assert_eq!(library.presets.len(), 2);
    }

    #[test]
    fn refuses_drafts_that_do_not_fit_the_cue() {
        let mut library = mine();
        let cue = osc_cue("/go", Vec::new());
        let problem = |params, library: &mut Library| match add_preset_from_cue(
            library,
            &cue,
            &[],
            draft("Go", params),
            "en",
        ) {
            Err(LibraryError::Draft { problem }) => problem,
            other => panic!("{other:?}"),
        };
        let missing = vec![int_param("x", 0, 1, 0, vec![target("/messages/3/address", None)])];
        assert!(matches!(problem(missing, &mut library), DraftProblem::NoValue { .. }));
        let segment = vec![int_param("x", 0, 1, 0, vec![target("/messages/0/address", Some(4))])];
        assert!(matches!(problem(segment, &mut library), DraftProblem::NoSegment { .. }));
        let twice = vec![
            int_param("x", 0, 1, 0, vec![target("/messages/0/address", None)]),
            int_param("y", 0, 1, 0, vec![target("/messages/0/address", None)]),
        ];
        assert!(matches!(problem(twice, &mut library), DraftProblem::Taken { .. }));
        // Not valid as a library (no title): nothing changes.
        let before = library.clone();
        assert!(matches!(
            add_preset_from_cue(&mut library, &cue, &[], draft(" ", Vec::new()), "en"),
            Err(LibraryError::NoTitle { .. })
        ));
        assert_eq!(library, before);
    }

    #[test]
    fn edits_raise_the_revisions_of_what_changed() {
        let mut old = mine();
        let cue = osc_cue("/go", Vec::new());
        add_preset_from_cue(&mut old, &cue, &[desk()], draft("A", Vec::new()), "en").unwrap();
        add_preset_from_cue(&mut old, &cue, &[desk()], draft("B", Vec::new()), "en").unwrap();
        let mut same = old.clone();
        raise_revisions(&old, &mut same);
        assert_eq!(same, old);
        let mut edited = old.clone();
        edited.presets[1].title = Text(BTreeMap::from([("en".into(), "B2".into())]));
        edited.presets.swap(0, 1);
        raise_revisions(&old, &mut edited);
        assert_eq!(edited.revision, old.revision + 1);
        assert_eq!(edited.preset("a").unwrap().revision, 1);
        assert_eq!(edited.preset("b").unwrap().revision, 2);
        // Only the order changed: the library's revision still goes up.
        let mut moved = old.clone();
        moved.presets.swap(0, 1);
        raise_revisions(&old, &mut moved);
        assert_eq!(moved.revision, old.revision + 1);
    }
}
