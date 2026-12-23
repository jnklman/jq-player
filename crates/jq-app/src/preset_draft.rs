//! Saving a cue as a library preset: which of its values can become parameters (OSC address parts and arguments, MIDI
//! numbers, durations and levels), with a parameter suggested for each, and the draft sent with `save_preset`.

use std::collections::BTreeMap;

use jq_library::{Param, ParamDraft, ParamKind, ParamTarget, Text};
use jq_show::{Cue, CueKind, MidiMessage, OscArg};
use serde_json::Value;

use crate::i18n::t;
use crate::library::{lang, normalize};

/// A value of the cue that can become a parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// Unique within the cue: the pointer, with the address part.
    pub key: String,
    pub pointer: String,
    pub segment: Option<usize>,
    /// Where the value is, in words ("Message 1, address part 2").
    pub place: String,
    /// The value as the cue has it (a MIDI channel as shown, 1–16).
    pub shown: String,
    /// The parameter suggested for it; its default is the cue's value.
    pub param: Param,
}

/// Cue types a preset can be made of: none that needs media files or the show's stopwatches.
pub fn can_save_as_preset(cue: Option<&Cue>) -> bool {
    let Some(cue) = cue else {
        return false;
    };
    match &cue.kind {
        CueKind::Sound(sound) => sound.file.is_empty(),
        CueKind::Playlist(_) | CueKind::Stopwatch(_) => false,
        CueKind::Group(group) => group.cues.iter().all(|inner| can_save_as_preset(Some(inner))),
        _ => true,
    }
}

/// A label in the language in use (it is stored in the library as written).
fn label(text: String) -> Text {
    Text([(lang().to_owned(), text)].into())
}

/// A field's name in the language in use.
fn field_name(field: &str) -> String {
    match field {
        "channel" => t!("save_preset.field.channel"),
        "program" => t!("save_preset.field.program"),
        "controller" => t!("save_preset.field.controller"),
        "value" => t!("save_preset.field.value"),
        "note" => t!("save_preset.field.note"),
        "velocity" => t!("save_preset.field.velocity"),
        "device" => t!("save_preset.field.device"),
        "cue" => t!("save_preset.field.cue"),
        "list" => t!("save_preset.field.list"),
        "duration" => t!("save_preset.field.duration"),
        "volume_db" => t!("save_preset.field.level"),
        other => other.to_owned(),
    }
}

fn param(kind: ParamKind, name: String) -> Param {
    Param { id: String::new(), label: label(name), kind }
}

fn int_kind(value: i64, min: i64, max: i64) -> ParamKind {
    ParamKind::Int {
        min: min.min(value),
        max: max.max(value),
        default: value,
        unit: String::new(),
        map: Vec::new(),
    }
}

fn float_kind(value: f64, min: f64, max: f64) -> ParamKind {
    ParamKind::Float {
        min: min.min(value),
        max: max.max(value),
        default: value,
        step: None,
        unit: String::new(),
        map: Vec::new(),
    }
}

/// A number parameter's kind: whole numbers become whole-number parameters.
fn number_kind(value: f64, min: f64, max: f64) -> ParamKind {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        int_kind(value as i64, min as i64, max as i64)
    } else {
        float_kind(value, min, max)
    }
}

fn text_kind(value: &str) -> ParamKind {
    ParamKind::Text { default: value.to_owned(), max_len: None, pattern: None, required: !value.is_empty() }
}

/// A name for a parameter from the text around its value ("ch" for the "05" of "/ch/05/mix").
fn name_for(parts: &[&str], index: usize) -> String {
    match index.checked_sub(1).and_then(|before| parts.get(before)) {
        Some(before) if !before.is_empty() && !all_digits(before) => (*before).to_owned(),
        _ => String::new(),
    }
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// A number in its shortest form: "2" for 2.0.
fn number_text(value: f64) -> String {
    format!("{value}")
}

/// An `f32` as the value its decimal text reads (0.1 stays 0.1, as it is stored as JSON).
fn f32_value(value: f32) -> f64 {
    value.to_string().parse().unwrap_or(f64::from(value))
}

fn osc_candidates(messages: &[jq_show::OscMessage], prefix: &str, place_prefix: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (number, message) in messages.iter().enumerate() {
        let at = format!("{prefix}/messages/{number}");
        let message_place = t!("save_preset.message", number = number + 1);
        let parts: Vec<&str> = message.address.split('/').collect();
        for (index, part) in parts.iter().enumerate() {
            if part.is_empty() {
                continue;
            }
            let kind = if all_digits(part) {
                let min = if part.len() > 1 && part.starts_with('0') { 0 } else { 1 };
                let max = 10_i64.saturating_pow(part.len().max(2) as u32) - 1;
                int_kind(part.parse().unwrap_or(0), min, max)
            } else {
                text_kind(part)
            };
            let name = Some(name_for(&parts, index))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| t!("save_preset.part", number = index));
            candidates.push(Candidate {
                key: format!("{at}/address#{index}"),
                pointer: format!("{at}/address"),
                segment: Some(index),
                place: format!(
                    "{place_prefix}{message_place}, {}",
                    t!("save_preset.address_part", number = index)
                ),
                shown: (*part).to_owned(),
                param: param(kind, name),
            });
        }
        for (index, arg) in message.args.iter().enumerate() {
            let (kind_name, kind, shown) = match arg {
                OscArg::Int(value) => ("int", int_kind(i64::from(*value), 0, 1000), value.to_string()),
                OscArg::Float(value) => {
                    let value = f32_value(*value);
                    ("float", float_kind(value, 0.0, 1.0), number_text(value))
                }
                OscArg::String(value) => ("string", text_kind(value), value.clone()),
            };
            let argument = t!("save_preset.argument", number = index + 1);
            let pointer = format!("{at}/args/{index}/{kind_name}");
            candidates.push(Candidate {
                key: pointer.clone(),
                pointer,
                segment: None,
                place: format!("{place_prefix}{message_place}, {argument}"),
                shown,
                param: param(kind, argument),
            });
        }
    }
    candidates
}

/// A MIDI message's fields in the order the show file has them, `kind` and `command` left out.
fn midi_fields(message: &MidiMessage) -> Vec<(&'static str, Value)> {
    match message {
        MidiMessage::ProgramChange { channel, program } => {
            vec![("channel", (*channel).into()), ("program", (*program).into())]
        }
        MidiMessage::ControlChange { channel, controller, value } => vec![
            ("channel", (*channel).into()),
            ("controller", (*controller).into()),
            ("value", (*value).into()),
        ],
        MidiMessage::NoteOn { channel, note, velocity } => {
            vec![("channel", (*channel).into()), ("note", (*note).into()), ("velocity", (*velocity).into())]
        }
        MidiMessage::NoteOff { channel, note } => {
            vec![("channel", (*channel).into()), ("note", (*note).into())]
        }
        MidiMessage::Msc { device, cue, list, .. } => {
            vec![("device", (*device).into()), ("cue", cue.as_str().into()), ("list", list.as_str().into())]
        }
    }
}

fn midi_candidates(messages: &[MidiMessage], prefix: &str, place_prefix: &str) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for (number, message) in messages.iter().enumerate() {
        let at = format!("{prefix}/messages/{number}");
        let message_place = t!("save_preset.message", number = number + 1);
        for (field, value) in midi_fields(message) {
            let pointer = format!("{at}/{field}");
            let place = format!("{place_prefix}{message_place}, {}", field_name(field));
            let (kind, shown) = match value {
                // Shown 1–16, stored 0–15.
                Value::Number(channel) if field == "channel" => {
                    let shown = channel.as_i64().unwrap_or(0) + 1;
                    let ParamKind::Int { min, max, default, unit, .. } = int_kind(shown, 1, 16) else {
                        unreachable!()
                    };
                    let map = vec![[1.0, 0.0], [16.0, 15.0]];
                    (ParamKind::Int { min, max, default, unit, map }, shown.to_string())
                }
                Value::Number(value) => {
                    let value = value.as_i64().unwrap_or(0);
                    (int_kind(value, 0, 127), value.to_string())
                }
                // MSC cue numbers and lists: digits and points, or empty.
                Value::String(text) => (
                    ParamKind::Text {
                        default: text.clone(),
                        max_len: None,
                        pattern: Some("(\\d+(\\.\\d+)?)?".to_owned()),
                        required: false,
                    },
                    if text.is_empty() { "\u{2013}".to_owned() } else { text },
                ),
                _ => continue,
            };
            candidates.push(Candidate {
                key: pointer.clone(),
                pointer,
                segment: None,
                place,
                shown,
                param: param(kind, field_name(field)),
            });
        }
    }
    candidates
}

/// The values of `cue` that can become parameters, in the order they appear.
pub fn candidates(cue: &Cue) -> Vec<Candidate> {
    candidates_at(cue, "", "")
}

fn candidates_at(cue: &Cue, prefix: &str, place_prefix: &str) -> Vec<Candidate> {
    let record = serde_json::to_value(cue).unwrap_or(Value::Null);
    let timed = |field: &str, max: f64| -> Vec<Candidate> {
        let Some(value) = record.get(field).and_then(Value::as_f64) else {
            return Vec::new();
        };
        let name = field_name(field);
        vec![Candidate {
            key: format!("{prefix}/{field}"),
            pointer: format!("{prefix}/{field}"),
            segment: None,
            place: format!("{place_prefix}{name}"),
            shown: number_text(value),
            param: param(number_kind(value, 0.0, max), name),
        }]
    };
    match &cue.kind {
        CueKind::Osc(osc) => osc_candidates(&osc.messages, prefix, place_prefix),
        CueKind::Midi(midi) => midi_candidates(&midi.messages, prefix, place_prefix),
        CueKind::Group(group) => group
            .cues
            .iter()
            .enumerate()
            .flat_map(|(index, inner)| {
                let place = format!("{}: ", t!("save_preset.inner_cue", number = index + 1));
                candidates_at(inner, &format!("{prefix}/cues/{index}"), &place)
            })
            .collect(),
        CueKind::Volume(volume) => {
            let mut levels = Vec::new();
            // One that leaves the level of its targets as it is has none to set.
            let fades = volume.fades_level() || volume.fades_bus().is_some();
            if let Some(level) = record.get("volume_db").and_then(Value::as_f64).filter(|_| fades) {
                let name = field_name("volume_db");
                levels.push(Candidate {
                    key: format!("{prefix}/volume_db"),
                    pointer: format!("{prefix}/volume_db"),
                    segment: None,
                    place: format!("{place_prefix}{name}"),
                    shown: number_text(level),
                    param: param(
                        ParamKind::Float {
                            min: level.min(-60.0),
                            max: level.max(12.0),
                            default: level,
                            step: None,
                            unit: "dB".to_owned(),
                            map: Vec::new(),
                        },
                        name,
                    ),
                });
            }
            levels.extend(timed("duration", 600.0));
            levels
        }
        _ => timed("duration", 600.0),
    }
}

/// Parameter ids are letters, digits and "_" (they are the placeholders `{id}`; `PARAM_ID`).
pub fn is_param_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// An id for a parameter named `name`, not among `taken`.
pub fn param_id(name: &str, taken: &[String]) -> String {
    let mut base = String::new();
    for c in normalize(name).chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            base.push(c);
        } else if !base.ends_with('_') {
            base.push('_');
        }
    }
    let base = base.trim_matches('_');
    let base = if base.is_empty() { "value" } else { base };
    let mut id = base.to_owned();
    let mut number = 2;
    while taken.contains(&id) {
        id = format!("{base}{number}");
        number += 1;
    }
    id
}

/// The parameters of a draft from the chosen candidates.
pub fn draft_params<'a>(chosen: impl IntoIterator<Item = (&'a Candidate, &'a Param)>) -> Vec<ParamDraft> {
    chosen
        .into_iter()
        .map(|(candidate, param)| ParamDraft {
            param: param.clone(),
            targets: vec![ParamTarget { pointer: candidate.pointer.clone(), segment: candidate.segment }],
        })
        .collect()
}

/// Search words as typed ("aus, stumm") by language, as a draft has them: split at commas, trimmed, languages without
/// words left out.
pub fn parse_keywords(texts: &BTreeMap<String, String>) -> BTreeMap<String, Vec<String>> {
    texts
        .iter()
        .map(|(lang, text)| {
            let words: Vec<String> =
                text.split(',').map(str::trim).filter(|word| !word.is_empty()).map(str::to_owned).collect();
            (lang.clone(), words)
        })
        .filter(|(_, words)| !words.is_empty())
        .collect()
}

/// Search words by language as one text each, to edit.
pub fn keyword_text(keywords: &BTreeMap<String, Vec<String>>) -> BTreeMap<String, String> {
    keywords.iter().map(|(lang, words)| (lang.clone(), words.join(", "))).collect()
}

/// Whether a localized text has some text.
pub fn has_text(text: &Text) -> bool {
    text.0.values().any(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use jq_show::{CueId, GroupCue, MidiCue, OscCue, OscMessage};

    use super::*;

    fn cue(kind: CueKind) -> Cue {
        let mut cue: Cue = serde_json::from_value(
            serde_json::json!({ "id": CueId::new(), "type": "wait", "duration": 0.0 }),
        )
        .expect("a wait cue");
        cue.kind = kind;
        cue
    }

    /// A cue of `kind` with these fields, as a show file has it.
    fn json(kind: &str, fields: serde_json::Value) -> Cue {
        let mut value = serde_json::json!({ "id": CueId::new(), "type": kind });
        value.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        serde_json::from_value(value).expect("a cue")
    }

    fn osc() -> Cue {
        cue(CueKind::Osc(OscCue {
            messages: vec![OscMessage {
                address: "/ch/05/mix/on".into(),
                args: vec![OscArg::Int(0), OscArg::Float(0.75), OscArg::String("go".into())],
            }],
            ..Default::default()
        }))
    }

    /// OSC address parts and arguments, MIDI channels shown 1–16, groups by their cues.
    #[test]
    fn finds_the_values_that_can_become_parameters() {
        let found = candidates(&osc());
        let keys: Vec<&str> = found.iter().map(|candidate| candidate.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "/messages/0/address#1",
                "/messages/0/address#2",
                "/messages/0/address#3",
                "/messages/0/address#4",
                "/messages/0/args/0/int",
                "/messages/0/args/1/float",
                "/messages/0/args/2/string",
            ]
        );
        // "05": 0–99 (a leading zero allows 0), named after the part before it.
        assert!(matches!(found[1].param.kind, ParamKind::Int { min: 0, max: 99, default: 5, .. }));
        assert_eq!(found[1].param.label.get(lang()), "ch");
        assert_eq!(found[1].segment, Some(2));
        assert!(matches!(found[5].param.kind, ParamKind::Float { default, .. } if default == 0.75));

        let midi = cue(CueKind::Midi(MidiCue {
            messages: vec![
                MidiMessage::ProgramChange { channel: 2, program: 7 },
                MidiMessage::Msc {
                    device: 1,
                    command: jq_show::MscCommand::Go,
                    cue: String::new(),
                    list: "2".into(),
                },
            ],
        }));
        let found = candidates(&midi);
        let keys: Vec<&str> = found.iter().map(|candidate| candidate.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "/messages/0/channel",
                "/messages/0/program",
                "/messages/1/device",
                "/messages/1/cue",
                "/messages/1/list"
            ]
        );
        assert_eq!(found[0].shown, "3");
        assert!(matches!(&found[0].param.kind, ParamKind::Int { default: 3, map, .. } if map.len() == 2));
        assert_eq!(found[3].shown, "\u{2013}");

        let group = cue(CueKind::Group(GroupCue { cues: vec![osc()], ..Default::default() }));
        assert_eq!(candidates(&group)[0].pointer, "/cues/0/messages/0/address");
        let wait = json("wait", serde_json::json!({ "duration": 2.0 }));
        let found = candidates(&wait);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].shown, "2");
        assert!(matches!(found[0].param.kind, ParamKind::Int { min: 0, max: 600, default: 2, .. }));
        // A level outside the usual range (a fade to silence) is still within its parameter's.
        let volume =
            json("volume", serde_json::json!({ "targets": [], "action": "fade_to", "volume_db": -120.0 }));
        let found = candidates(&volume);
        assert_eq!(found[0].pointer, "/volume_db");
        assert!(matches!(found[0].param.kind, ParamKind::Float { min: -120.0, max: 12.0, .. }));
    }

    #[test]
    fn says_which_cues_can_become_presets() {
        assert!(can_save_as_preset(Some(&osc())));
        let file = json("sound", serde_json::json!({ "file": "a.wav" }));
        assert!(!can_save_as_preset(Some(&file)));
        assert!(can_save_as_preset(Some(&json("sound", serde_json::json!({ "file": "" })))));
        let group = cue(CueKind::Group(GroupCue { cues: vec![osc(), file], ..Default::default() }));
        assert!(!can_save_as_preset(Some(&group)));
        assert!(!can_save_as_preset(None));
    }

    #[test]
    fn makes_ids_keywords_and_the_drafts_parameters() {
        assert_eq!(param_id("Kanal Nr.", &[]), "kanal_nr");
        assert_eq!(param_id("ch", &["ch".into(), "ch2".into()]), "ch3");
        assert_eq!(param_id("ÄÖ", &[]), "ao");
        assert_eq!(param_id("\u{2014}", &[]), "value");
        assert!(is_param_id("ch_2") && !is_param_id("ch 2") && !is_param_id(""));
        let typed: BTreeMap<String, String> =
            [("en".into(), "mute, off ,".into()), ("de".into(), " ".into())].into();
        assert_eq!(parse_keywords(&typed), [("en".into(), vec!["mute".into(), "off".into()])].into());
        let found = candidates(&osc());
        let mut param = found[1].param.clone();
        param.id = "ch".into();
        let drafted = draft_params([(&found[1], &param)]);
        assert_eq!(drafted[0].param.id, "ch");
        assert_eq!(
            drafted[0].targets,
            [ParamTarget { pointer: "/messages/0/address".into(), segment: Some(2) }]
        );
    }
}
