//! Cue libraries in the UI (`lib/library.svelte.ts`): the libraries offered when adding cues, a preset's parameter
//! values, titles and checks, and the search over presets. The libraries live in this process
//! ([`jq_backend::library::Libraries`], shared with the show thread), so a library is read at once where the web UI
//! loads it first. Texts come in several languages ([`Text`]): the current one, else English, else the first.

use std::collections::BTreeMap;
use std::sync::Arc;

use jq_backend::library::{Libraries, LibrariesView, PresetKey};
use jq_library::{Library, Param, ParamKind, ParamProblem, Preset, Text};
use jq_show::ParamValue;
use uuid::Uuid;

use crate::i18n::t;

/// A preset's parameters by id.
pub type Values = BTreeMap<String, ParamValue>;

/// The language the texts are shown in.
pub fn lang() -> &'static str {
    jq_i18n::language().code()
}

/// `text` in the current language, else English, else its first language; "" if it has none (`localized`).
pub fn localized(text: &Text) -> String {
    text.get(lang()).to_owned()
}

/// The ids of the libraries offered when adding cues: readable, in use, enabled (`offeredIds`).
pub fn offered_ids(view: Option<&LibrariesView>) -> Vec<Uuid> {
    view.map_or_else(Vec::new, |view| {
        view.libraries
            .iter()
            .filter(|summary| summary.active && summary.enabled)
            .filter_map(|summary| summary.id)
            .collect()
    })
}

/// The libraries with these ids that are in use, in the order of `ids`.
pub fn loaded(libraries: &Libraries, ids: &[Uuid]) -> Vec<Arc<Library>> {
    ids.iter().filter_map(|&id| libraries.library(id)).collect()
}

/// The preset's parameters: `given` where set, defaults for the rest (`paramValues`).
pub fn param_values(preset: &Preset, given: &Values) -> Values {
    preset
        .params
        .iter()
        .map(|param| {
            let value = given.get(&param.id).cloned().unwrap_or_else(|| param.kind.default_value());
            (param.id.clone(), value)
        })
        .collect()
}

/// A preset's title with `values` filled in, in the current language (`presetTitle`); the title as written where it
/// cannot be filled in.
pub fn preset_title(preset: &Preset, values: &Values) -> String {
    let filled = jq_library::title_text(preset, values);
    if filled.0.is_empty() { localized(&preset.title) } else { filled.get(lang()).to_owned() }
}

/// Why a parameter's value cannot be used, as inserting checks it; `None` if it can (`paramProblem`).
pub fn param_problem(param: &Param, value: Option<&ParamValue>) -> Option<ParamProblem> {
    let value = value.cloned().unwrap_or_else(|| param.kind.default_value());
    jq_library::value_problem(&param.kind, &value)
}

/// How many of the preset's parameters have a value that cannot be used.
pub fn problem_count(preset: &Preset, values: &Values) -> usize {
    preset.params.iter().filter(|param| param_problem(param, values.get(&param.id)).is_some()).count()
}

/// What a parameter's problem says under its field (`problemText` of `PresetParams.svelte`).
pub fn problem_text(problem: &ParamProblem) -> String {
    use crate::format::number;
    match problem {
        ParamProblem::OutOfRange { min, max } => {
            t!("library.param.range", min = number(*min, None), max = number(*max, None))
        }
        ParamProblem::Required => t!("library.param.required"),
        ParamProblem::TooLong { max } => t!("library.param.too_long", max = max),
        ParamProblem::NoMatch => t!("library.param.pattern"),
        ParamProblem::NotAChoice => t!("library.param.choice"),
        // A value of the wrong type is a number field's (a text cannot be typed into one).
        _ => t!("library.param.number"),
    }
}

/// A preset of a library (`PresetEntry`), by its place in the library.
#[derive(Clone)]
pub struct Entry {
    pub library: Arc<Library>,
    index: usize,
}

impl Entry {
    pub fn preset(&self) -> &Preset {
        &self.library.presets[self.index]
    }

    /// `keyOf`.
    pub fn key(&self) -> PresetKey {
        PresetKey { library: self.library.id, preset: self.preset().id.clone() }
    }

    pub fn is(&self, key: &PresetKey) -> bool {
        self.library.id == key.library && self.preset().id == key.preset
    }

    /// The name of the preset's category, "" without one.
    pub fn category_name(&self) -> String {
        let category = self.preset().category.as_deref();
        self.library
            .categories
            .iter()
            .find(|other| Some(other.id.as_str()) == category)
            .map(|category| localized(&category.name))
            .unwrap_or_default()
    }

    /// The preset's cue type (`preset.cue.type`).
    pub fn cue_type(&self) -> &str {
        self.preset().cue.get("type").and_then(|kind| kind.as_str()).unwrap_or_default()
    }
}

/// Every preset of the given libraries, in library and file order (`entriesOf`).
pub fn entries_of(list: &[Arc<Library>]) -> Vec<Entry> {
    list.iter()
        .flat_map(|library| (0..library.presets.len()).map(|index| Entry { library: library.clone(), index }))
        .collect()
}

/// The entries for `keys` that are loaded, in the order of `keys` (`entriesFor`).
pub fn entries_for(keys: &[PresetKey], list: &[Arc<Library>]) -> Vec<Entry> {
    keys.iter()
        .filter_map(|key| {
            let library = list.iter().find(|library| library.id == key.library)?;
            let index = library.presets.iter().position(|preset| preset.id == key.preset)?;
            Some(Entry { library: library.clone(), index })
        })
        .collect()
}

/// A letter without its accent (the base letter of its canonical decomposition, for the Latin letters with one).
fn base_letter(c: char) -> char {
    const LETTERS: [(&str, char); 19] = [
        ("àáâãäåāăą", 'a'),
        ("çćĉċč", 'c'),
        ("ďđ", 'd'),
        ("èéêëēĕėęě", 'e'),
        ("ĝğġģ", 'g'),
        ("ĥħ", 'h'),
        ("ìíîïĩīĭįı", 'i'),
        ("ĵ", 'j'),
        ("ķ", 'k'),
        ("ĺļľŀł", 'l'),
        ("ñńņň", 'n'),
        ("òóôõöøōŏő", 'o'),
        ("ŕŗř", 'r'),
        ("śŝşš", 's'),
        ("ţťŧ", 't'),
        ("ùúûüũūŭůűų", 'u'),
        ("ŵ", 'w'),
        ("ýÿŷ", 'y'),
        ("źżž", 'z'),
    ];
    LETTERS.iter().find(|(accented, _)| accented.contains(c)).map_or(c, |&(_, base)| base)
}

/// Lower case, without accents, so "Lautstarke" finds "Lautstärke" (`normalize`). Combining marks are dropped.
pub fn normalize(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{0300}'..='\u{036f}').contains(c))
        .map(base_letter)
        .collect()
}

/// What the search looks through for a preset: titles, descriptions, keywords, category and library name, in the
/// current language and English, and the cue type (`searchText`).
fn search_text(entry: &Entry, lang: &str) -> String {
    let preset = entry.preset();
    let category = preset
        .category
        .as_deref()
        .and_then(|id| entry.library.categories.iter().find(|category| category.id == id));
    let mut parts: Vec<String> = Vec::new();
    let languages: &[&str] = if lang == "en" { &["en"] } else { &[lang, "en"] };
    for &language in languages {
        let title = jq_library::title_text(preset, &param_values(preset, &Values::new()));
        parts.push(title.get(language).to_owned());
        parts.push(preset.title.get(language).to_owned());
        parts.push(preset.description.get(language).to_owned());
        parts.extend(preset.keywords.get(language).cloned().unwrap_or_default());
        parts.push(category.map(|category| category.name.get(language).to_owned()).unwrap_or_default());
        parts.push(entry.library.name.get(language).to_owned());
    }
    parts.push(entry.cue_type().to_owned());
    normalize(&parts.join(" "))
}

/// The entries every word of `query` is found in; all with an empty query (`search`).
pub fn search(entries: Vec<Entry>, query: &str) -> Vec<Entry> {
    let query = normalize(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return entries;
    }
    let lang = lang();
    entries
        .into_iter()
        .filter(|entry| {
            let text = search_text(entry, lang);
            words.iter().all(|word| text.contains(word))
        })
        .collect()
}

/// The values of a choice parameter's choices and their labels.
pub fn choices(param: &Param) -> Vec<(ParamValue, String)> {
    match &param.kind {
        ParamKind::Choice { values, .. } => {
            values.iter().map(|choice| (choice.value.clone(), localized(&choice.label))).collect()
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A library with a volume preset (a channel number from 1 to 32, mapped, and a choice) and a text preset.
    pub fn sample() -> Library {
        jq_library::parse(
            r#"{
            "format": "jqlibrary", "version": 1, "id": "7d0c0a5e-55c5-4d6b-9e43-6b0f5a1b2c3d", "revision": 2,
            "name": {"en": "Desk", "de": "Pult"},
            "devices": [{"id": "x32", "name": {"en": "X32"}, "port": 10023}],
            "categories": [{"id": "ch", "name": {"en": "Channels", "de": "Kanäle"}}],
            "presets": [
                {"id": "mute", "revision": 1, "category": "ch",
                 "title": {"en": "Mute channel {ch}", "de": "Kanal {ch} stumm"},
                 "description": {"en": "Mutes a channel"}, "keywords": {"de": ["Lautstärke"]},
                 "params": [
                    {"id": "ch", "label": {"en": "Channel"}, "type": "int", "min": 1, "max": 32, "default": 1},
                    {"id": "on", "label": {"en": "State"}, "type": "choice", "default": 0,
                     "values": [{"value": 0, "label": {"en": "Off"}}, {"value": 1, "label": {"en": "On"}}]}
                 ],
                 "cue": {"type": "osc", "device": "x32",
                         "messages": [{"address": "/ch/{ch:02}/mix/on", "args": [{"int": "{on}"}]}]}},
                {"id": "say", "revision": 1,
                 "title": {"en": "Say {text}"},
                 "params": [{"id": "text", "label": {"en": "Text"}, "type": "text", "required": true, "max_len": 5}],
                 "cue": {"type": "osc", "device": "x32", "messages": [{"address": "/say/{text}", "args": []}]}}
            ]}"#
            .as_bytes(),
        )
        .expect("the sample library is valid")
    }

    #[test]
    fn fills_in_the_title_with_the_values() {
        let library = sample();
        let preset = &library.presets[0];
        let values = param_values(preset, &Values::new());
        assert_eq!(values.get("ch"), Some(&ParamValue::Number(1.0)), "defaults for the rest");
        assert_eq!(preset_title(preset, &values), "Mute channel 1");
        let mut given = values.clone();
        given.insert("ch".into(), ParamValue::Number(12.0));
        assert_eq!(preset_title(preset, &given), "Mute channel 12");
    }

    #[test]
    fn checks_the_values_as_inserting_does() {
        let library = sample();
        let say = &library.presets[1];
        let text = &say.params[0];
        assert_eq!(param_problem(text, None), Some(ParamProblem::Required), "an empty required text");
        assert_eq!(param_problem(text, Some(&ParamValue::Text("hello".into()))), None);
        assert_eq!(
            param_problem(text, Some(&ParamValue::Text("hello!".into()))),
            Some(ParamProblem::TooLong { max: 5 })
        );
        assert_eq!(problem_count(say, &param_values(say, &Values::new())), 1);
        let channel = &library.presets[0].params[0];
        assert!(matches!(
            param_problem(channel, Some(&ParamValue::Number(40.0))),
            Some(ParamProblem::OutOfRange { .. })
        ));
    }

    #[test]
    fn searches_titles_keywords_and_categories_without_accents() {
        let library = Arc::new(sample());
        let all = entries_of(std::slice::from_ref(&library));
        assert_eq!(all.len(), 2);
        let found = |query: &str| -> Vec<String> {
            search(all.clone(), query).iter().map(|entry| entry.preset().id.clone()).collect()
        };
        assert_eq!(found(""), ["mute", "say"], "everything for an empty query");
        assert_eq!(found("MUTE channel"), ["mute"], "every word, any case");
        assert_eq!(found("channels"), ["mute"], "the category's name");
        assert_eq!(found("osc").len(), 2, "the cue type");
        assert!(found("mute nothing").is_empty());
        assert_eq!(normalize("Lautstärke Ünïcödé"), "lautstarke unicode");
    }

    #[test]
    fn finds_entries_by_key_in_their_order() {
        let library = Arc::new(sample());
        let keys = [
            PresetKey { library: library.id, preset: "say".into() },
            PresetKey { library: library.id, preset: "gone".into() },
            PresetKey { library: library.id, preset: "mute".into() },
        ];
        let found = entries_for(&keys, std::slice::from_ref(&library));
        let ids: Vec<&str> = found.iter().map(|entry| entry.preset().id.as_str()).collect();
        assert_eq!(ids, ["say", "mute"], "a preset that is gone is left out");
        assert!(found[0].is(&keys[0]));
        assert_eq!(found[1].category_name(), "Channels");
        assert_eq!(found[1].cue_type(), "osc");
    }
}
