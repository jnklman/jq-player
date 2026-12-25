//! One of the operator's own libraries as a draft (opened by the settings' "Edit …", "New library" and "Copy to edit"):
//! the language the texts are written in (more can be added), its name, author, description and website, its
//! categories, network devices, chains of effects (name) and presets (order, title, category, description, search
//! words, parameter labels and ranges). "Apply" stores it and keeps the dialog open; the revisions of what changed go
//! up (the backend's `save`), so cues made from a changed preset offer the update. "Export …" (while nothing is
//! changed) writes the stored library to a file. The cues of the presets are changed by saving a cue over them.
//!
//! The libraries live in this process, so the library is there at once. A text field is made when first drawn, keyed by
//! what it edits ([`Target`]); a language change fills every field with its text in that language, an empty one shows
//! the text of another language as its placeholder.

use std::collections::{BTreeMap, HashMap};

use gpui_kit::base::Button as BaseButton;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, ElementId, Entity, EventEmitter, FocusHandle, MouseButton,
    Render, ScrollHandle, SharedString, Subscription, TestSupportExt, WeakEntity, Window, div, px, rgb,
};
use jq_library::{Library, ParamKind, Text};
use uuid::Uuid;

use super::super::edit::{Draft, edit_footer_status, leave};
use super::languages::{Languages, language_tabs, library_languages, set_text};
use super::text_box::TextBox;
use crate::assets::Icon;
use crate::effects::chain::chain_text;
use crate::i18n::t;
use crate::library::{export_library, lang, localized, preset_title_in};
use crate::preset_draft::{keyword_text, parse_keywords};
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{
    Choice, DialogHost, DialogView, HoverBar, NumberEvent, NumberField, NumberSpec, Tip, TipExt,
    closing_header, dialog_body, field, fold_caret, ghost, hint, section_heading, select, show_placeholder,
    tall_dialog_box, text_area, text_input,
};

/// The dialog's width.
const WIDTH: f32 = 800.0;
/// The dialog's height, at most the window less 32 px.
const HEIGHT: f32 = 768.0;

/// What a text field edits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Target {
    Name,
    Author,
    Description,
    Homepage,
    Category(String),
    Device(String),
    /// The name of a chain of effects.
    Chain(String),
    Title(String),
    PresetDescription(String),
    /// A preset's search words in the language, as typed ("aus, stumm").
    Keywords(String),
    /// A parameter's label: the preset's id and the parameter's.
    ParamLabel(String, String),
}

impl Target {
    /// Written in a text area of several lines.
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

pub struct LibraryEditorDialog {
    store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    id: Uuid,
    /// The library as stored.
    initial: Option<Library>,
    draft: Option<Library>,
    keywords: Keywords,
    languages: Vec<String>,
    lang: String,
    /// The preset shown unfolded.
    open: Option<String>,
    fields: HashMap<Target, (TextBox, Subscription)>,
    numbers: HashMap<Number, Entity<NumberField>>,
    close: FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
}

/// Search words as typed, by preset and language.
type Keywords = BTreeMap<String, BTreeMap<String, String>>;

impl EventEmitter<DismissEvent> for LibraryEditorDialog {}

/// A preset's search words by language as one text each.
fn preset_keywords(library: &Library) -> Keywords {
    library.presets.iter().map(|preset| (preset.id.clone(), keyword_text(&preset.keywords))).collect()
}

/// Why the draft cannot be stored; `None` if it can.
fn problem(library: &Library) -> Option<String> {
    if library.name.is_empty() {
        return Some(t!("library_edit.need_name"));
    }
    if let Some(untitled) = library.presets.iter().find(|preset| preset.title.is_empty()) {
        return Some(t!("library_edit.need_title", preset = untitled.id.as_str()));
    }
    if library.chains.iter().any(|chain| chain.name.is_empty()) {
        return Some(t!("library_edit.need_chain_name"));
    }
    for preset in &library.presets {
        for param in &preset.params {
            if param.label.is_empty() {
                return Some(t!("save_preset.need_label", id = param.id.as_str()));
            }
            if !param.kind.default_in_range() {
                return Some(t!("save_preset.bad_range", id = param.id.as_str()));
            }
        }
    }
    None
}

/// The device templates some preset sends to, also from inside a group.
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
            let error = jq_core::error::AppError::LibraryNotFound;
            dialog.store.update(cx, |store, cx| store.fail(error, cx));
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
        self.keywords = preset_keywords(&library);
        self.draft = Some(library.clone());
        self.initial = Some(library);
    }

    /// The draft as it will be stored, its search words parsed.
    fn result(&self) -> Option<Library> {
        let mut library = self.draft.clone()?;
        for preset in &mut library.presets {
            preset.keywords = self.keywords.get(&preset.id).map(parse_keywords).unwrap_or_default();
        }
        Some(library)
    }

    fn dirty(&self) -> bool {
        match (&self.result(), &self.initial) {
            (Some(result), Some(initial)) => {
                let mut initial = initial.clone();
                for preset in &mut initial.presets {
                    preset.keywords = parse_keywords(&keyword_text(&preset.keywords));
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
            saving: false,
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
            Target::Chain(id) => draft.chain(id).map(|chain| localized_in(&chain.name)).unwrap_or_default(),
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
            Target::Chain(id) => {
                if let Some(chain) = draft.chains.iter_mut().find(|chain| chain.id == *id) {
                    set_text(&mut chain.name, &lang, typed);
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
            let key = target.clone();
            let typed = move |this: &mut Self, typed, cx: &mut Context<Self>| this.write(&key, typed, cx);
            let made = TextBox::new(target.multiline(), value, placeholder, typed, window, cx);
            self.fields.insert(target.clone(), made);
        }
        let label = self.field_label(&target);
        let mono = target == Target::Homepage;
        match &self.fields[&target].0 {
            TextBox::Line(line) => {
                show_placeholder(line, self.text_of(&target).1, window, cx);
                let input = text_input(line, false).aria_label(SharedString::from(label));
                if mono { input.font_family(font::MONO).into_any_element() } else { input.into_any_element() }
            }
            TextBox::Area(area) => text_area(area, label.into(), window, cx).into_any_element(),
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
            Target::Chain(_) => t!("library_edit.chain_name"),
            Target::Title(_) => t!("save_preset.preset_title"),
            Target::PresetDescription(_) => t!("save_preset.description"),
            Target::Keywords(_) => t!("save_preset.keywords"),
            Target::ParamLabel(_, param) => t!("library_edit.param_label", id = param.as_str()),
        }
    }

    /// The field of `target` under its label.
    fn labelled(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        let label = self.field_label(&target);
        field(label, self.field(target, window, cx))
    }

    /// Writes in another language: every field shows its text in it.
    fn write_in(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        if code == self.lang {
            return;
        }
        self.lang = code;
        let targets: Vec<Target> = self.fields.keys().cloned().collect();
        for target in targets {
            let (value, placeholder) = self.text_of(&target);
            self.fields[&target].0.fill(value, placeholder, window, cx);
        }
        cx.notify();
    }

    /// Leaves out the fields of what is gone (a removed category, device, chain or preset).
    fn forget_gone(&mut self) {
        let Some(draft) = &self.draft else {
            return;
        };
        let preset = |id: &str| draft.presets.iter().any(|preset| preset.id == id);
        self.fields.retain(|target, _| match target {
            Target::Category(id) => draft.categories.iter().any(|category| category.id == *id),
            Target::Device(id) => draft.device(id).is_some(),
            Target::Chain(id) => draft.chain(id).is_some(),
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
                let field = cx.new(|cx| NumberField::new(name.clone(), spec, window, cx));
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
        field.update(cx, |field, cx| {
            field.set_name(name, cx);
            field.show(Some(value), disabled, window, cx);
        });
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

    /// Adds a category: "category-n", n the first free number from the count on, named "New category".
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

    /// Removes a category: its presets then have none.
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

    fn remove_chain(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft
            && index < draft.chains.len()
        {
            draft.chains.remove(index);
            self.forget_gone();
            cx.notify();
        }
    }

    fn cancel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Stores the draft and takes the library as stored (its revisions raised) as the new baseline; a refusal is an
    /// error notice.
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
            self.write_in(lang, window, cx);
        }
        cx.notify();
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
            .child(section_heading(t!("library_edit.details")))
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
                        ghost(("library-remove-category", index), true)
                            .with_icon(Icon::X, 16.0, t!("library_edit.remove_category", name = name))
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
                section_heading(t!("library_edit.categories")).child(
                    div().ml_auto().child(
                        ghost("library-add-category", true)
                            .small(t!("library_edit.add_category"))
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
            let remove = ghost(("library-remove-device", index), !in_use)
                .with_icon(Icon::X, 16.0, t!("library_edit.remove_device", name = name))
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
            .child(section_heading(t!("library_edit.devices")))
            .child(hint(t!("library_edit.devices_hint")))
            .children(rows)
            .into_any_element()
    }

    /// The chains of effects, each with its name; `None` without any.
    fn chains(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chains: Vec<(String, String, String)> = self
            .draft
            .iter()
            .flat_map(|draft| &draft.chains)
            .map(|chain| (chain.id.clone(), localized(&chain.name), chain_text(&chain.effects)))
            .collect();
        let count = chains.len();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (index, (id, name, told)) in chains.into_iter().enumerate() {
            let field = self.labelled(Target::Chain(id), window, cx);
            let remove = ghost(("library-remove-chain", index), true)
                .with_icon(Icon::X, 16.0, t!("library_edit.remove_preset", title = name))
                .on_click(cx.listener(move |this, _, _, cx| this.remove_chain(index, cx)));
            let row = div().flex().items_end().gap(space(2.0));
            let row = row.child(field.flex_1().min_w_0()).child(remove);
            rows.push(
                div().flex().flex_col().gap(space(1.0)).child(row).child(hint(told)).into_any_element(),
            );
        }
        let heading = section_heading(t!("library_edit.chains", count = count));
        let section = div().flex().flex_col().gap(space(2.0)).child(heading).children(rows);
        (count > 0).then(|| section.into_any_element())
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
            let caret = fold_caret(ElementId::Name(preset.id.clone().into()), expanded, window, cx);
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
                    ghost(("library-preset-up", index), index > 0)
                        .with_icon(Icon::ArrowUp, 16.0, t!("library_edit.move_up", title = named.as_str()))
                        .on_click(cx.listener(move |this, _, _, cx| this.move_preset(index, false, cx))),
                )
                .child(
                    ghost(("library-preset-down", index), index + 1 < count)
                        .with_icon(
                            Icon::ArrowDown,
                            16.0,
                            t!("library_edit.move_down", title = named.as_str()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.move_preset(index, true, cx))),
                )
                .child(
                    ghost(("library-preset-remove", index), true)
                        .with_icon(Icon::X, 16.0, t!("library_edit.remove_preset", title = named.as_str()))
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
            .child(section_heading(t!("library_edit.presets", count = count)))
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

impl Languages for LibraryEditorDialog {
    fn languages(&self) -> &[String] {
        &self.languages
    }

    fn lang(&self) -> &str {
        &self.lang
    }

    fn set_lang(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        self.write_in(code, window, cx);
    }

    fn add_language(&mut self, code: String) {
        self.languages.push(code);
    }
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
        leave(|this, _| this.draft_state(), &self.host, Self::apply, window, cx);
    }
}

impl Render for LibraryEditorDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft_state();
        let problem = self.draft.as_ref().and_then(problem).unwrap_or_default();
        let content = if self.draft.is_some() {
            let languages = language_tabs(self, cx);
            let details = self.details(window, cx);
            let categories = self.categories(window, cx);
            let devices = self.devices(window, cx);
            let chains = self.chains(window, cx);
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
                .children(chains)
                .child(presets)
        } else {
            div().p(space(4.0)).child(hint(t!("library.reading")))
        };
        let english = self.draft.as_ref().map(|draft| draft.name.get("en").to_owned()).unwrap_or_default();
        let export = {
            let (store, id) = (self.store.clone(), self.id);
            ghost("library-export", self.draft.is_some() && !draft.dirty)
                .small(t!("library_tab.export"))
                .on_click(move |_, window, cx| export_library(&store, id, &english, window, cx))
                .into_any_element()
        };
        let body =
            dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx).flex_1();
        let title = self.label(cx);
        tall_dialog_box("library-editor-dialog", px(WIDTH), px(HEIGHT), window)
            .child(closing_header(title, &self.close, cx))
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

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowHandle};
    use jq_show::{Effect, EffectKind, EffectType};

    use super::*;

    /// An own library made from a copy of a bundled one, in a libraries folder of its own.
    fn dialog(cx: &mut TestAppContext) -> (WindowHandle<LibraryEditorDialog>, Entity<Store>, Uuid) {
        let libraries = crate::testing::libraries(cx);
        let bundled =
            libraries.view().libraries.iter().find_map(|summary| summary.id).expect("a bundled library");
        let id = libraries.duplicate(bundled, Text([("en".to_owned(), "Mine".to_owned())].into())).unwrap();
        let (store, _rx) = crate::testing::store_with(None, |store| store.with_libraries(libraries), cx);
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
        let (window, store, id) = dialog(cx);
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
        let (window, store, id) = dialog(cx);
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

    /// Chains of effects are renamed and removed with the rest of the draft; one without a name is not stored.
    #[gpui_kit::test]
    fn names_and_removes_chains(cx: &mut TestAppContext) {
        let (window, store, id) = dialog(cx);
        let kinds = [EffectType::Eq, EffectType::Reverb];
        store.read_with(cx, |store, _| {
            for kind in kinds {
                let chain = [Effect::new(EffectKind::new(kind, false))];
                store.libraries().unwrap().save_chain(id, kind.name(), &chain).unwrap();
            }
        });
        let ids: Vec<String> = stored(&store, id, cx).chains.iter().map(|chain| chain.id.clone()).collect();
        window
            .update(cx, |dialog, window, cx| {
                dialog.load(cx);
                dialog.write(&Target::Chain(ids[0].clone()), String::new(), cx);
                assert!(!dialog.draft_state().can_apply(), "it needs a name");
                dialog.write(&Target::Chain(ids[0].clone()), "Voices".into(), cx);
                dialog.remove_chain(1, cx);
                dialog.apply(window, cx);
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        let chains = stored(&store, id, cx).chains;
        assert_eq!((chains.len(), chains[0].name.get("en"), &chains[0].id), (1, "Voices", &ids[0]));
    }

    /// A text typed in another language is kept beside the first one; back in the first, the field shows it.
    #[gpui_kit::test]
    fn writes_in_several_languages(cx: &mut TestAppContext) {
        let (window, _, _) = dialog(cx);
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        window
            .update(cx, |dialog, window, cx| {
                dialog.languages.push("fr".into());
                dialog.write_in("fr".into(), window, cx);
                dialog.write(&Target::Name, "La mienne".into(), cx);
                dialog.write_in("en".into(), window, cx);
                let name = &dialog.draft.as_ref().unwrap().name;
                assert_eq!(name.0.get("fr").map(String::as_str), Some("La mienne"));
                assert_eq!(name.0.get("en").map(String::as_str), Some("Mine"));
                let TextBox::Line(line) = &dialog.fields[&Target::Name].0 else { panic!("a line") };
                assert_eq!(line.read(cx).value().as_ref(), "Mine");
            })
            .unwrap();
    }
}
