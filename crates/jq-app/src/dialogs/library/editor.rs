//! One of the operator's own libraries as a draft (`LibraryEditorDialog.svelte`, opened by the settings' "Edit …",
//! "New library" and "Copy to edit"): the language the texts are written in (more can be added), its name, author,
//! description and website, its categories, network devices and presets (order, title, category, description, search
//! words, parameter labels and ranges). "Apply" stores it and keeps the dialog open; the revisions of what changed go
//! up (the backend's `save`), so cues made from a changed preset offer the update. "Export …" (while nothing is
//! changed) writes the stored library to a file. The cues of the presets are changed by saving a cue over them.
//!
//! The libraries live in this process, so the library is there at once ("Reading the library …" never shows). A
//! text field is made when first drawn, keyed by what it edits ([`Target`]); a language change fills every field
//! with its text in that language, an empty one shows the text of another language as its placeholder.

use std::collections::{BTreeMap, HashMap};

use gpui_kit::base::Button as BaseButton;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, FontWeight, MouseButton,
    Render, Role, ScrollHandle, SharedString, Subscription, TestSupportExt, WeakEntity, Window, div, px,
    radians, rgb,
};
use jq_library::{Library, ParamKind, Text};
use uuid::Uuid;

use super::super::edit::{Draft, edit_footer_status, leave};
use crate::assets::Icon;
use crate::i18n::{t, translate};
use crate::library::{export_library, lang, localized, preset_title_in};
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, font, radius, space, text};
use crate::widgets::{
    Choice, DialogHost, DialogView, HoverBar, NumberEvent, NumberField, NumberSpec, Tip, TipExt, button,
    close_button, dialog_body, dialog_box, dialog_header, field, ghost, hint, icon, outline_content, select,
    select_or, text_area, text_area_state, text_input,
};

/// `max-w-200`.
const WIDTH: f32 = 800.0;
/// `h-[min(48rem,calc(100%-2rem))]`.
const HEIGHT: f32 = 768.0;

/// Languages offered for the texts of a library (`OFFERED_LANGUAGES`): any can be written in, the program shows
/// English and German.
pub const OFFERED_LANGUAGES: [&str; 15] =
    ["en", "de", "fr", "es", "it", "nl", "pl", "cs", "da", "sv", "nb", "fi", "pt", "ja", "zh"];

/// A language by its name in the program's language (`languageName`); its code in capitals if it is not offered.
pub fn language_name(code: &str) -> String {
    if OFFERED_LANGUAGES.contains(&code) {
        translate(&format!("library_edit.lang.{code}"), &[])
    } else {
        code.to_uppercase()
    }
}

/// What a text field edits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Target {
    Name,
    Author,
    Description,
    Homepage,
    Category(String),
    Device(String),
    Title(String),
    PresetDescription(String),
    /// A preset's search words in the language, as typed ("aus, stumm").
    Keywords(String),
    /// A parameter's label: the preset's id and the parameter's.
    ParamLabel(String, String),
}

impl Target {
    /// Written in one language (the others kept); the author, website and search words are not [`Text`]s.
    fn multiline(&self) -> bool {
        matches!(self, Target::Description | Target::PresetDescription(_))
    }
}

/// What a number field edits: a device's port, a parameter's minimum, maximum or default (preset, parameter).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Number {
    Port(String),
    Min(String, String),
    Max(String, String),
    Default(String, String),
}

enum Field {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
}

pub struct LibraryEditorDialog {
    store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    id: Uuid,
    /// The library as stored (`initial`), with its search words as typed.
    initial: Option<(Library, Keywords)>,
    draft: Option<Library>,
    keywords: Keywords,
    languages: Vec<String>,
    lang: String,
    /// The preset shown unfolded.
    open: Option<String>,
    fields: HashMap<Target, (Field, Subscription)>,
    numbers: HashMap<Number, Entity<NumberField>>,
    saving: bool,
    close: FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
}

/// Search words as typed, by preset and language (`keywords`).
type Keywords = BTreeMap<String, BTreeMap<String, String>>;

impl EventEmitter<DismissEvent> for LibraryEditorDialog {}

/// `keywordText`: a preset's search words by language as one text each.
fn keyword_text(library: &Library) -> Keywords {
    library
        .presets
        .iter()
        .map(|preset| {
            let texts =
                preset.keywords.iter().map(|(lang, words)| (lang.clone(), words.join(", "))).collect();
            (preset.id.clone(), texts)
        })
        .collect()
}

/// `parseKeywords`: the words of each language, split at commas, trimmed; languages without words left out.
fn parse_keywords(texts: &BTreeMap<String, String>) -> BTreeMap<String, Vec<String>> {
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

/// The languages a library's texts are in (`libraryLanguages`), in the order first met.
fn library_languages(library: &Library) -> Vec<String> {
    let mut texts: Vec<&Text> = vec![&library.name, &library.description];
    texts.extend(library.categories.iter().map(|category| &category.name));
    for preset in &library.presets {
        texts.push(&preset.title);
        texts.push(&preset.description);
    }
    let mut codes: Vec<String> = Vec::new();
    for text in texts {
        for code in text.0.keys() {
            if !codes.contains(code) {
                codes.push(code.clone());
            }
        }
    }
    codes
}

/// Why the draft cannot be stored (`problem`); `None` if it can.
fn problem(library: &Library) -> Option<String> {
    if library.name.is_empty() {
        return Some(t!("library_edit.need_name"));
    }
    if let Some(untitled) = library.presets.iter().find(|preset| preset.title.is_empty()) {
        return Some(t!("library_edit.need_title", preset = untitled.id.as_str()));
    }
    for preset in &library.presets {
        for param in &preset.params {
            if param.label.is_empty() {
                return Some(t!("save_preset.need_label", id = param.id.as_str()));
            }
            let in_range = match &param.kind {
                ParamKind::Int { min, max, default, .. } => min <= default && default <= max,
                ParamKind::Float { min, max, default, .. } => min <= default && default <= max,
                _ => true,
            };
            if !in_range {
                return Some(t!("save_preset.bad_range", id = param.id.as_str()));
            }
        }
    }
    None
}

/// The device templates some preset sends to (`usedDevices`), also from inside a group.
fn used_devices(library: &Library) -> Vec<String> {
    fn walk(cue: &serde_json::Value, used: &mut Vec<String>) {
        if cue.get("type").and_then(|kind| kind.as_str()) == Some("osc")
            && let Some(device) = cue.get("device").and_then(|device| device.as_str())
        {
            used.push(device.to_owned());
        }
        if let Some(cues) = cue.get("cues").and_then(|cues| cues.as_array()) {
            cues.iter().for_each(|inner| walk(inner, used));
        }
    }
    let mut used = Vec::new();
    library.presets.iter().for_each(|preset| walk(&preset.cue, &mut used));
    used
}

/// A localized text with `typed` in `lang`; emptied, that language is left out (`LocalizedField`'s `set`).
fn set_text(text: &mut Text, lang: &str, typed: String) {
    if typed.trim().is_empty() {
        text.0.remove(lang);
    } else {
        text.0.insert(lang.to_owned(), typed);
    }
}

/// A section's heading (`h3`: `m-0 border-b border-line pb-1.5 text-xs font-semibold text-fg-2`).
fn heading(title: String) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(rgb(color::LINE))
        .pb(space(1.5))
        .text(text::XS)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color::FG_2))
        .child(title)
}

/// A ghost `icon-sm` button (`size-7 rounded-md`) with `glyph`, named `label`.
fn icon_button(
    id: impl Into<gpui_kit::ElementId>,
    glyph: Icon,
    enabled: bool,
    label: String,
) -> crate::widgets::Button {
    ghost(id, enabled)
        .size(space(7.0))
        .flex_none()
        .rounded(radius::MD)
        .accessibility_label(label)
        .child(div().flex().child(icon(glyph, px(16.0))))
}

/// A `size="sm"` ghost button (`min-h-7 rounded-md px-2.5 text-xs`).
fn small_ghost(id: &'static str, enabled: bool, label: String) -> crate::widgets::Button {
    let label: SharedString = label.into();
    ghost(id, enabled)
        .min_h(space(7.0))
        .px(space(2.5))
        .rounded(radius::MD)
        .accessibility_label(label.clone())
        .child(outline_content().text(text::XS).child(label))
}

impl LibraryEditorDialog {
    pub fn new(store: Entity<Store>, host: WeakEntity<DialogHost>, id: Uuid, cx: &mut Context<Self>) -> Self {
        let mut dialog = Self {
            store,
            host,
            id,
            initial: None,
            draft: None,
            keywords: Keywords::new(),
            languages: vec![lang().to_owned()],
            lang: lang().to_owned(),
            open: None,
            fields: HashMap::new(),
            numbers: HashMap::new(),
            saving: false,
            close: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
        };
        dialog.load(cx);
        if dialog.draft.is_some() {
            let known = dialog.draft.as_ref().map(library_languages).unwrap_or_default();
            let current = lang().to_owned();
            dialog.lang =
                if known.contains(&current) || known.is_empty() { current.clone() } else { known[0].clone() };
            dialog.languages = std::iter::once(current.clone())
                .chain(known.into_iter().filter(|code| *code != current))
                .collect();
        } else {
            // Gone (removed meanwhile): said as a notice, and the dialog closes.
            let error = jq_backend::error::AppError::LibraryNotFound.into();
            dialog.store.update(cx, |store, cx| store.fail(&error, cx));
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |_, cx| cx.emit(DismissEvent));
            })
            .detach();
        }
        dialog
    }

    /// Takes the library as stored as the draft and its baseline.
    fn load(&mut self, cx: &mut Context<Self>) {
        let stored = self.store.read(cx).libraries().and_then(|libraries| libraries.library(self.id));
        let Some(stored) = stored else {
            return;
        };
        let library = (*stored).clone();
        let keywords = keyword_text(&library);
        self.keywords = keywords.clone();
        self.draft = Some(library.clone());
        self.initial = Some((library, keywords));
    }

    /// The draft as it will be stored, its search words parsed (`result`).
    fn result(&self) -> Option<Library> {
        let mut library = self.draft.clone()?;
        for preset in &mut library.presets {
            preset.keywords = self.keywords.get(&preset.id).map(parse_keywords).unwrap_or_default();
        }
        Some(library)
    }

    fn dirty(&self) -> bool {
        match (&self.result(), &self.initial) {
            (Some(result), Some((initial, _))) => {
                let mut initial = initial.clone();
                for preset in &mut initial.presets {
                    preset.keywords = parse_keywords(&keyword_text_of(&preset.keywords));
                }
                *result != initial
            }
            _ => false,
        }
    }

    fn draft_state(&self) -> Draft {
        Draft {
            dirty: self.dirty(),
            valid: self.draft.as_ref().is_some_and(|draft| problem(draft).is_none()),
            locked: false,
            saving: self.saving,
            stays: true,
        }
    }

    /// The text `target` has in the language written in, and the text of another language for its placeholder.
    fn text_of(&self, target: &Target) -> (String, String) {
        let Some(draft) = &self.draft else {
            return Default::default();
        };
        let lang = self.lang.as_str();
        let localized_in =
            |text: &Text| (text.0.get(lang).cloned().unwrap_or_default(), text.get(lang).to_owned());
        let preset = |id: &str| draft.presets.iter().find(|preset| preset.id == id);
        match target {
            Target::Name => localized_in(&draft.name),
            Target::Description => localized_in(&draft.description),
            Target::Author => (draft.author.clone(), String::new()),
            Target::Homepage => (draft.homepage.clone(), String::new()),
            Target::Category(id) => draft
                .categories
                .iter()
                .find(|category| category.id == *id)
                .map(|category| localized_in(&category.name))
                .unwrap_or_default(),
            Target::Device(id) => {
                draft.device(id).map(|device| localized_in(&device.name)).unwrap_or_default()
            }
            Target::Title(id) => preset(id).map(|preset| localized_in(&preset.title)).unwrap_or_default(),
            Target::PresetDescription(id) => {
                preset(id).map(|preset| localized_in(&preset.description)).unwrap_or_default()
            }
            Target::Keywords(id) => (
                self.keywords.get(id).and_then(|texts| texts.get(lang)).cloned().unwrap_or_default(),
                t!("save_preset.keywords_hint"),
            ),
            Target::ParamLabel(preset_id, param) => preset(preset_id)
                .and_then(|preset| preset.param(param))
                .map(|param| localized_in(&param.label))
                .unwrap_or_default(),
        }
    }

    /// Writes what was typed into `target` into the draft.
    fn write(&mut self, target: &Target, typed: String, cx: &mut Context<Self>) {
        let lang = self.lang.clone();
        if let Target::Keywords(id) = target {
            self.keywords.entry(id.clone()).or_default().insert(lang, typed);
            cx.notify();
            return;
        }
        let Some(draft) = &mut self.draft else {
            return;
        };
        match target {
            Target::Name => set_text(&mut draft.name, &lang, typed),
            Target::Description => set_text(&mut draft.description, &lang, typed),
            Target::Author => draft.author = typed,
            Target::Homepage => draft.homepage = typed,
            Target::Category(id) => {
                if let Some(category) = draft.categories.iter_mut().find(|category| category.id == *id) {
                    set_text(&mut category.name, &lang, typed);
                }
            }
            Target::Device(id) => {
                if let Some(device) = draft.devices.iter_mut().find(|device| device.id == *id) {
                    set_text(&mut device.name, &lang, typed);
                }
            }
            Target::Title(id) | Target::PresetDescription(id) => {
                if let Some(preset) = draft.presets.iter_mut().find(|preset| preset.id == *id) {
                    let text = if matches!(target, Target::Title(_)) {
                        &mut preset.title
                    } else {
                        &mut preset.description
                    };
                    set_text(text, &lang, typed);
                }
            }
            Target::ParamLabel(preset, param) => {
                if let Some(param) = draft
                    .presets
                    .iter_mut()
                    .find(|other| other.id == *preset)
                    .and_then(|preset| preset.params.iter_mut().find(|other| other.id == *param))
                {
                    set_text(&mut param.label, &lang, typed);
                }
            }
            Target::Keywords(_) => {}
        }
        cx.notify();
    }

    /// The field of `target`, made the first time it is drawn.
    fn field(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.fields.contains_key(&target) {
            let (value, placeholder) = self.text_of(&target);
            let made = if target.multiline() {
                let area = cx.new(|cx| {
                    let mut state = text_area_state(window, cx);
                    state.set_value(value, window, cx);
                    state.set_placeholder(placeholder, window, cx);
                    state
                });
                let key = target.clone();
                let subscription = cx.subscribe(&area, move |this, area, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let typed = area.read(cx).value().to_string();
                        this.write(&key, typed, cx);
                    }
                });
                (Field::Area(area), subscription)
            } else {
                let line =
                    cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(placeholder));
                let key = target.clone();
                let subscription = cx.subscribe(&line, move |this, line, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let typed = line.read(cx).value().to_string();
                        this.write(&key, typed, cx);
                    }
                });
                (Field::Line(line), subscription)
            };
            self.fields.insert(target.clone(), made);
        }
        let label = self.field_label(&target);
        let mono = target == Target::Homepage;
        match &self.fields[&target].0 {
            Field::Line(line) => {
                let input = text_input(line, false).aria_label(SharedString::from(label));
                if mono { input.font_family(font::MONO).into_any_element() } else { input.into_any_element() }
            }
            Field::Area(area) => text_area(area, label.into(), window, cx).into_any_element(),
        }
    }

    /// A field's accessible name: its label.
    fn field_label(&self, target: &Target) -> String {
        match target {
            Target::Name => t!("library_edit.name"),
            Target::Author => t!("library_edit.author"),
            Target::Description => t!("library_edit.description"),
            Target::Homepage => t!("library_edit.homepage"),
            Target::Category(_) => t!("library_edit.category_name"),
            Target::Device(_) => t!("library_edit.device_name"),
            Target::Title(_) => t!("save_preset.preset_title"),
            Target::PresetDescription(_) => t!("save_preset.description"),
            Target::Keywords(_) => t!("save_preset.keywords"),
            Target::ParamLabel(_, param) => t!("library_edit.param_label", id = param.as_str()),
        }
    }

    /// The field of `target` under its label (`<Label class={field}>`).
    fn labelled(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        let label = self.field_label(&target);
        field(label, self.field(target, window, cx))
    }

    /// Writes in another language: every field shows its text in it (`lang = code`).
    fn set_lang(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        if code == self.lang {
            return;
        }
        self.lang = code;
        let targets: Vec<Target> = self.fields.keys().cloned().collect();
        for target in targets {
            let (value, placeholder) = self.text_of(&target);
            match &self.fields[&target].0 {
                Field::Line(line) => line.update(cx, |line, cx| {
                    line.set_value(value, window, cx);
                    line.set_placeholder(placeholder, window, cx);
                }),
                Field::Area(area) => area.update(cx, |area, cx| {
                    area.set_value(value, window, cx);
                    area.set_placeholder(placeholder, window, cx);
                }),
            }
        }
        cx.notify();
    }

    /// Leaves out the fields of what is gone (a removed category, device or preset).
    fn forget_gone(&mut self) {
        let Some(draft) = &self.draft else {
            return;
        };
        let preset = |id: &str| draft.presets.iter().any(|preset| preset.id == id);
        self.fields.retain(|target, _| match target {
            Target::Category(id) => draft.categories.iter().any(|category| category.id == *id),
            Target::Device(id) => draft.device(id).is_some(),
            Target::Title(id)
            | Target::PresetDescription(id)
            | Target::Keywords(id)
            | Target::ParamLabel(id, _) => preset(id),
            _ => true,
        });
        self.numbers.retain(|number, _| match number {
            Number::Port(id) => draft.device(id).is_some(),
            Number::Min(id, _) | Number::Max(id, _) | Number::Default(id, _) => preset(id),
        });
    }

    /// The number field of `number`, made the first time it is drawn, showing `value`.
    #[allow(clippy::too_many_arguments)]
    fn number(
        &mut self,
        number: Number,
        name: String,
        spec: NumberSpec,
        value: f64,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field = self
            .numbers
            .entry(number.clone())
            .or_insert_with(|| {
                let field = cx.new(|cx| NumberField::new(name, spec, window, cx));
                cx.subscribe(&field, move |this, _, event: &NumberEvent, cx| {
                    let NumberEvent::Changed(Some(value)) = *event else {
                        return;
                    };
                    this.set_number(&number, value, cx);
                })
                .detach();
                field
            })
            .clone();
        field.update(cx, |field, cx| field.show(Some(value), disabled, window, cx));
        field.into_any_element()
    }

    fn set_number(&mut self, number: &Number, value: f64, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        match number {
            Number::Port(id) => {
                if let Some(device) = draft.devices.iter_mut().find(|device| device.id == *id) {
                    device.port = value.clamp(1.0, 65535.0) as u16;
                }
            }
            Number::Min(preset, param) | Number::Max(preset, param) | Number::Default(preset, param) => {
                let Some(param) = draft
                    .presets
                    .iter_mut()
                    .find(|other| other.id == *preset)
                    .and_then(|preset| preset.params.iter_mut().find(|other| other.id == *param))
                else {
                    return;
                };
                let (min, max, default) = match &mut param.kind {
                    ParamKind::Int { min, max, default, .. } => {
                        let value = value.round() as i64;
                        match number {
                            Number::Min(..) => *min = value,
                            Number::Max(..) => *max = value,
                            _ => *default = value,
                        }
                        return cx.notify();
                    }
                    ParamKind::Float { min, max, default, .. } => (min, max, default),
                    _ => return,
                };
                match number {
                    Number::Min(..) => *min = value,
                    Number::Max(..) => *max = value,
                    _ => *default = value,
                }
            }
        }
        cx.notify();
    }

    fn move_preset(&mut self, index: usize, down: bool, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        let other = if down { index + 1 } else { index.wrapping_sub(1) };
        if other < draft.presets.len() {
            draft.presets.swap(index, other);
            cx.notify();
        }
    }

    fn remove_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft
            && index < draft.presets.len()
        {
            draft.presets.remove(index);
            self.forget_gone();
            cx.notify();
        }
    }

    /// `addCategory`: "category-n", n the first free number from the count on, named "New category".
    fn add_category(&mut self, cx: &mut Context<Self>) {
        let lang = self.lang.clone();
        let Some(draft) = &mut self.draft else {
            return;
        };
        let mut number = draft.categories.len() + 1;
        while draft.categories.iter().any(|category| category.id == format!("category-{number}")) {
            number += 1;
        }
        draft.categories.push(jq_library::Category {
            id: format!("category-{number}"),
            name: Text([(lang, t!("library_edit.new_category"))].into()),
        });
        cx.notify();
    }

    /// `removeCategory`: its presets then have none.
    fn remove_category(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        if index >= draft.categories.len() {
            return;
        }
        let removed = draft.categories.remove(index);
        for preset in &mut draft.presets {
            if preset.category.as_deref() == Some(removed.id.as_str()) {
                preset.category = None;
            }
        }
        self.forget_gone();
        cx.notify();
    }

    fn remove_device(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft
            && index < draft.devices.len()
        {
            draft.devices.remove(index);
            self.forget_gone();
            cx.notify();
        }
    }

    fn cancel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Stores the draft (`saveLibrary`) and takes the library as stored (its revisions raised) as the new baseline;
    /// a refusal is an error notice.
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.draft_state().can_apply() {
            return;
        }
        let Some(library) = self.result() else {
            return;
        };
        let mut stored = false;
        self.store.update(cx, |store, cx| {
            store.change_libraries(
                |libraries| {
                    libraries.save(library)?;
                    stored = true;
                    Ok(())
                },
                cx,
            )
        });
        if stored {
            self.load(cx);
            // The fields show the stored texts (the same as typed, but a text of blanks is gone).
            let lang = std::mem::take(&mut self.lang);
            self.set_lang(lang, window, cx);
        }
        cx.notify();
    }

    fn language_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let tabs = self.languages.iter().map(|code| {
            let chosen = *code == self.lang;
            let name = language_name(code);
            let code = code.clone();
            let (foreground, hover) =
                if chosen { (color::FG, None) } else { (color::FG_2, Some(color::HOVER)) };
            button(gpui_kit::ElementId::Name(format!("library-lang-{code}").into()), foreground, hover)
                .toggled(chosen)
                .accessibility_label(name.clone())
                .rounded(radius::SM)
                .border_1()
                .border_color(rgb(if chosen { color::PRIMARY } else { color::LINE }))
                .when(chosen, |this| this.bg(alpha(color::PRIMARY, 0.15)))
                .px(space(2.0))
                .py(space(0.5))
                .on_click(cx.listener(move |this, _, window, cx| this.set_lang(code.clone(), window, cx)))
                .child(div().text(text::XS).child(name))
        });
        let more: Vec<Choice<String>> = OFFERED_LANGUAGES
            .iter()
            .filter(|code| !self.languages.iter().any(|known| known == *code))
            .map(|code| Choice::new((*code).to_owned(), language_name(code)))
            .collect();
        let add = (!more.is_empty()).then(|| {
            let label = t!("library_edit.add_language");
            div().w(space(40.0)).child(select_or(
                "library-add-language",
                more,
                None,
                label.clone().into(),
                false,
                label,
                move |code: String, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.languages.push(code.clone());
                        this.set_lang(code, window, cx);
                    });
                },
            ))
        });
        let english_hint =
            self.languages.len() > 1 && !self.languages.iter().any(|code| code == "en") && lang() != "en";
        div()
            .id("library-languages")
            .role(Role::Group)
            .aria_label(SharedString::from(t!("library_edit.languages")))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space(1.5))
            .child(
                div()
                    .mr(space(1.0))
                    .text(text::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(t!("library_edit.languages")),
            )
            .children(tabs)
            .children(add)
            .when(english_hint, |this| {
                this.child(
                    div()
                        .text(text::XS)
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(t!("library_edit.english_hint")),
                )
            })
            .into_any_element()
    }

    fn details(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let revision = self.draft.as_ref().map_or(0, |draft| draft.revision);
        let name = self.labelled(Target::Name, window, cx);
        let author = self.labelled(Target::Author, window, cx);
        let description = self.labelled(Target::Description, window, cx);
        let homepage = self.labelled(Target::Homepage, window, cx);
        div()
            .flex()
            .flex_col()
            .gap(space(3.0))
            .child(heading(t!("library_edit.details")))
            .child(
                div().flex().gap(space(3.0)).child(name.flex_1().min_w_0()).child(author.flex_1().min_w_0()),
            )
            .child(description)
            .child(homepage)
            .child(hint(t!("library.revision", revision = revision)))
            .into_any_element()
    }

    fn categories(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let categories: Vec<(String, String)> = self
            .draft
            .as_ref()
            .map(|draft| {
                draft
                    .categories
                    .iter()
                    .map(|category| (category.id.clone(), localized(&category.name)))
                    .collect()
            })
            .unwrap_or_default();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (index, (id, name)) in categories.into_iter().enumerate() {
            let field = self.labelled(Target::Category(id), window, cx);
            rows.push(
                div()
                    .flex()
                    .items_end()
                    .gap(space(2.0))
                    .child(field.flex_1().min_w_0())
                    .child(
                        icon_button(
                            ("library-remove-category", index),
                            Icon::X,
                            true,
                            t!("library_edit.remove_category", name = name),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_category(index, cx))),
                    )
                    .into_any_element(),
            );
        }
        if rows.is_empty() {
            rows.push(hint(t!("library_edit.no_categories")).into_any_element());
        }
        div()
            .flex()
            .flex_col()
            .gap(space(2.0))
            .child(
                heading(t!("library_edit.categories")).child(
                    div().ml_auto().child(
                        small_ghost("library-add-category", true, t!("library_edit.add_category"))
                            .on_click(cx.listener(|this, _, _, cx| this.add_category(cx))),
                    ),
                ),
            )
            .children(rows)
            .into_any_element()
    }

    fn devices(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (devices, used) = self
            .draft
            .as_ref()
            .map(|draft| {
                let devices: Vec<(String, String, u16)> = draft
                    .devices
                    .iter()
                    .map(|device| (device.id.clone(), localized(&device.name), device.port))
                    .collect();
                (devices, used_devices(draft))
            })
            .unwrap_or_default();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (index, (id, name, port)) in devices.into_iter().enumerate() {
            let in_use = used.contains(&id);
            let field = self.labelled(Target::Device(id.clone()), window, cx);
            let spec =
                NumberSpec { min: Some(1.0), max: Some(65535.0), step: 1.0, integer: true, optional: false };
            let port_label = t!("devices.port");
            let port =
                self.number(Number::Port(id), port_label.clone(), spec, f64::from(port), false, window, cx);
            let remove = icon_button(
                ("library-remove-device", index),
                Icon::X,
                !in_use,
                t!("library_edit.remove_device", name = name),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.remove_device(index, cx)));
            rows.push(
                div()
                    .flex()
                    .items_end()
                    .gap(space(2.0))
                    .child(field.flex_1().min_w_0())
                    .child(div().w(space(28.0)).flex_none().child(crate::widgets::field(port_label, port)))
                    .child(
                        div()
                            .id(("library-device-remove-wrap", index))
                            .flex()
                            .when(in_use, |this| this.with_tip(Tip::new(t!("library_edit.device_used"))))
                            .child(remove),
                    )
                    .into_any_element(),
            );
        }
        if rows.is_empty() {
            rows.push(hint(t!("library_edit.no_devices")).into_any_element());
        }
        div()
            .flex()
            .flex_col()
            .gap(space(2.0))
            .child(heading(t!("library_edit.devices")))
            .child(hint(t!("library_edit.devices_hint")))
            .children(rows)
            .into_any_element()
    }

    fn presets(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(draft) = self.draft.clone() else {
            return div().into_any_element();
        };
        let count = draft.presets.len();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (index, preset) in draft.presets.iter().enumerate() {
            let expanded = self.open.as_deref() == Some(preset.id.as_str());
            let title = preset_title_in(preset, &self.lang);
            let named = preset_title_in(preset, lang());
            let id = preset.id.clone();
            let caret = icon(Icon::CaretRight, px(12.0)).rotate(radians(if expanded {
                std::f32::consts::FRAC_PI_2
            } else {
                0.0
            }));
            let summary = BaseButton::new(("library-preset-toggle", index))
                .accessibility_label(title.clone())
                .aria_expanded(expanded)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open = if expanded { None } else { Some(id.clone()) };
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .flex()
                .flex_grow(1.0)
                .min_w_0()
                .items_center()
                .gap(space(2.0))
                .cursor_pointer()
                .text(text::arbitrary(13.0))
                .child(div().flex_none().text_color(rgb(color::MUTED_FOREGROUND)).child(caret))
                .child(div().min_w_0().truncate().child(title))
                .child(
                    div()
                        .flex_none()
                        .font_family(font::MONO)
                        .text_size(px(11.0))
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(preset.id.clone()),
                );
            let head = div()
                .flex()
                .items_center()
                .gap(space(1.5))
                .px(space(1.0))
                .py(space(1.0))
                .child(summary)
                .child(
                    icon_button(
                        ("library-preset-up", index),
                        Icon::ArrowUp,
                        index > 0,
                        t!("library_edit.move_up", title = named.as_str()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.move_preset(index, false, cx))),
                )
                .child(
                    icon_button(
                        ("library-preset-down", index),
                        Icon::ArrowDown,
                        index + 1 < count,
                        t!("library_edit.move_down", title = named.as_str()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.move_preset(index, true, cx))),
                )
                .child(
                    icon_button(
                        ("library-preset-remove", index),
                        Icon::X,
                        true,
                        t!("library_edit.remove_preset", title = named.as_str()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.remove_preset(index, cx))),
                );
            let body = expanded.then(|| self.preset_body(preset, &draft, window, cx));
            rows.push(
                div()
                    .id(("library-preset", index))
                    .rounded(radius::SM)
                    .when(expanded, |this| this.bg(rgb(color::PANEL_2)))
                    .child(head)
                    .children(body)
                    .test_support()
                    .into_any_element(),
            );
        }
        if rows.is_empty() {
            rows.push(hint(t!("library_edit.no_presets")).into_any_element());
        }
        div()
            .flex()
            .flex_col()
            .gap(space(1.0))
            .child(heading(t!("library_edit.presets", count = count)))
            .children(rows)
            .into_any_element()
    }

    /// An unfolded preset: title and category, description, search words, a row per parameter (its label, and for a
    /// number its minimum, maximum and default), its revision.
    fn preset_body(
        &mut self,
        preset: &jq_library::Preset,
        draft: &Library,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = preset.id.clone();
        let title = self.labelled(Target::Title(id.clone()), window, cx);
        let category = {
            let this = cx.entity().downgrade();
            let preset_id = id.clone();
            let mut choices = vec![Choice::new(String::new(), t!("save_preset.no_category"))];
            choices.extend(
                draft
                    .categories
                    .iter()
                    .map(|category| Choice::new(category.id.clone(), localized(&category.name))),
            );
            let current = preset.category.clone().unwrap_or_default();
            let label = t!("save_preset.category");
            field(
                label.clone(),
                select(
                    gpui_kit::ElementId::Name(format!("library-preset-category-{id}").into()),
                    choices,
                    &current,
                    false,
                    label,
                    move |category: String, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(preset) = this.draft.as_mut().and_then(|draft| {
                                draft.presets.iter_mut().find(|preset| preset.id == preset_id)
                            }) {
                                preset.category = (!category.is_empty()).then_some(category);
                                cx.notify();
                            }
                        });
                    },
                ),
            )
        };
        let description = self.labelled(Target::PresetDescription(id.clone()), window, cx);
        let keywords = self.labelled(Target::Keywords(id.clone()), window, cx);
        let mut params: Vec<AnyElement> = Vec::new();
        for param in &preset.params {
            let label = self.labelled(Target::ParamLabel(id.clone(), param.id.clone()), window, cx);
            let numbers = match &param.kind {
                ParamKind::Int { min, max, default, map, .. } => {
                    Some((*min as f64, *max as f64, *default as f64, true, !map.is_empty()))
                }
                ParamKind::Float { min, max, default, map, .. } => {
                    Some((*min, *max, *default, false, !map.is_empty()))
                }
                _ => None,
            };
            let mut row = div().flex().items_end().gap(space(2.0)).child(label.flex_1().min_w_0());
            if let Some((min, max, default, integer, mapped)) = numbers {
                let spec = NumberSpec { min: None, max: None, step: 1.0, integer, optional: false };
                let key = (id.clone(), param.id.clone());
                for (number, name, value, disabled) in [
                    (Number::Min(key.0.clone(), key.1.clone()), t!("save_preset.min"), min, mapped),
                    (Number::Max(key.0.clone(), key.1.clone()), t!("save_preset.max"), max, mapped),
                    (
                        Number::Default(key.0.clone(), key.1.clone()),
                        t!("library_edit.default"),
                        default,
                        false,
                    ),
                ] {
                    let input = self.number(number, name.clone(), spec, value, disabled, window, cx);
                    row = row.child(div().w(space(24.0)).flex_none().child(field(name, input)));
                }
            }
            params.push(row.into_any_element());
        }
        div()
            .flex()
            .flex_col()
            .gap(space(3.0))
            .px(space(6.0))
            .pt(space(1.0))
            .pb(space(3.0))
            .child(
                div()
                    .flex()
                    .gap(space(3.0))
                    .child(title.flex_1().min_w_0())
                    .child(category.w(space(48.0)).flex_none()),
            )
            .child(description)
            .child(keywords)
            .children(params)
            .child(hint(format!(
                "{} · {}",
                t!("library.revision", revision = preset.revision),
                t!("library_edit.preset_hint")
            )))
            .into_any_element()
    }
}

/// Search words by language as typed, from the stored ones (`keywordText` of one preset).
fn keyword_text_of(keywords: &BTreeMap<String, Vec<String>>) -> BTreeMap<String, String> {
    keywords.iter().map(|(lang, words)| (lang.clone(), words.join(", "))).collect()
}

impl DialogView for LibraryEditorDialog {
    fn label(&self, _: &App) -> SharedString {
        let name = self.draft.as_ref().map_or_else(|| "\u{2026}".to_owned(), |draft| localized(&draft.name));
        t!("library_edit.title", name = name).into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        leave(self.draft_state(), &self.host, Self::apply, window, cx);
    }
}

impl Render for LibraryEditorDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft_state();
        let problem = self.draft.as_ref().and_then(problem).unwrap_or_default();
        let content = if self.draft.is_some() {
            let languages = self.language_tabs(cx);
            let details = self.details(window, cx);
            let categories = self.categories(window, cx);
            let devices = self.devices(window, cx);
            let presets = self.presets(window, cx);
            div()
                .flex()
                .flex_col()
                .gap(space(5.0))
                .p(space(4.0))
                .child(languages)
                .child(details)
                .child(categories)
                .child(devices)
                .child(presets)
        } else {
            div().p(space(4.0)).child(hint(t!("library.reading")))
        };
        let english = self.draft.as_ref().map(|draft| draft.name.get("en").to_owned()).unwrap_or_default();
        let export = {
            let (store, id) = (self.store.clone(), self.id);
            small_ghost("library-export", self.draft.is_some() && !draft.dirty, t!("library_tab.export"))
                .on_click(move |_, window, cx| export_library(&store, id, &english, window, cx))
                .into_any_element()
        };
        let body =
            dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx).flex_1();
        let height = (window.viewport_size().height - space(8.0)).min(px(HEIGHT));
        let title = self.label(cx);
        dialog_box("library-editor-dialog", px(WIDTH), window)
            .h(height)
            .child(
                dialog_header(title).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(body)
            .child(edit_footer_status(
                draft,
                t!("common.apply"),
                problem,
                Some(export),
                Self::cancel,
                Self::apply,
                cx,
            ))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowHandle};
    use jq_backend::channel::Backend;
    use jq_backend::library::Libraries;

    use super::*;

    /// An own library made from a copy of a bundled one, in a libraries folder of its own.
    fn dialog(
        cx: &mut TestAppContext,
        name: &str,
    ) -> (WindowHandle<LibraryEditorDialog>, Entity<Store>, Uuid) {
        crate::theme::init_test(cx);
        let dir = std::env::temp_dir().join(format!("jq-app-editor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let libraries = Arc::new(Libraries::load(Some(dir), None, None));
        let bundled =
            libraries.view().libraries.iter().find_map(|summary| summary.id).expect("a bundled library");
        let id = libraries.duplicate(bundled, Text([("en".to_owned(), "Mine".to_owned())].into())).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), None).with_libraries(libraries));
        let opened = store.clone();
        let window =
            cx.add_window(move |_, cx| LibraryEditorDialog::new(opened, WeakEntity::new_invalid(), id, cx));
        (window, store, id)
    }

    fn stored(store: &Entity<Store>, id: Uuid, cx: &mut TestAppContext) -> Library {
        store.read_with(cx, |store, _| (*store.libraries().unwrap().library(id).unwrap()).clone())
    }

    /// Unchanged, nothing can be applied; a new category makes it changed, Apply stores it and stays open.
    #[gpui_kit::test]
    fn adds_a_category_and_stores_it(cx: &mut TestAppContext) {
        let (window, store, id) = dialog(cx, "category");
        let before = stored(&store, id, cx).categories.len();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("dialog-apply").disabled(), Some(true));
            window.click("library-add-category", cx);
            window.render_frame(cx);
            assert_ne!(window.find("dialog-apply").disabled(), Some(true));
            window.click("dialog-apply", cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(stored(&store, id, cx).categories.len(), before + 1);
        let dirty = window.update(cx, |dialog, _, _| dialog.dirty()).unwrap();
        assert!(!dirty, "the stored library is the new baseline");
    }

    /// A preset moved down and removed; the name emptied makes the draft invalid.
    #[gpui_kit::test]
    fn reorders_removes_and_checks(cx: &mut TestAppContext) {
        let (window, store, id) = dialog(cx, "presets");
        let presets: Vec<String> =
            stored(&store, id, cx).presets.iter().map(|preset| preset.id.clone()).collect();
        assert!(presets.len() >= 2);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find(("library-preset-up", 0usize)).disabled(), Some(true));
        })
        .unwrap();
        // The test window is too short to reach the buttons below.
        window
            .update(cx, |dialog, _, cx| {
                dialog.move_preset(0, true, cx);
                dialog.remove_preset(1, cx);
            })
            .unwrap();
        let order = window
            .update(cx, |dialog, _, _| {
                dialog.draft.as_ref().unwrap().presets.iter().map(|p| p.id.clone()).collect::<Vec<_>>()
            })
            .unwrap();
        assert_eq!(order[0], presets[1]);
        assert!(!order.contains(&presets[0]));
        window
            .update(cx, |dialog, _, cx| {
                dialog.write(&Target::Name, String::new(), cx);
                assert_eq!(problem(dialog.draft.as_ref().unwrap()), Some(t!("library_edit.need_name")));
                assert!(!dialog.draft_state().can_apply());
            })
            .unwrap();
    }

    /// A text typed in another language is kept beside the first one; back in the first, the field shows it.
    #[gpui_kit::test]
    fn writes_in_several_languages(cx: &mut TestAppContext) {
        let (window, _, _) = dialog(cx, "languages");
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        window
            .update(cx, |dialog, window, cx| {
                dialog.languages.push("fr".into());
                dialog.set_lang("fr".into(), window, cx);
                dialog.write(&Target::Name, "La mienne".into(), cx);
                dialog.set_lang("en".into(), window, cx);
                let name = &dialog.draft.as_ref().unwrap().name;
                assert_eq!(name.0.get("fr").map(String::as_str), Some("La mienne"));
                assert_eq!(name.0.get("en").map(String::as_str), Some("Mine"));
                let Field::Line(line) = &dialog.fields[&Target::Name].0 else { panic!("a line") };
                assert_eq!(line.read(cx).value().as_ref(), "Mine");
            })
            .unwrap();
    }

    #[test]
    fn keywords_are_split_at_commas() {
        let typed: BTreeMap<String, String> =
            [("de".to_owned(), " aus, stumm ,, ".to_owned()), ("en".to_owned(), " ".to_owned())].into();
        let parsed = parse_keywords(&typed);
        assert_eq!(parsed, [("de".to_owned(), vec!["aus".to_owned(), "stumm".to_owned()])].into());
    }

    #[test]
    fn languages_are_named() {
        assert_eq!(language_name("xx"), "XX");
        assert!(!language_name("fr").is_empty());
    }
}
