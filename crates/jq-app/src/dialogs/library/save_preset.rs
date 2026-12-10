//! Saves a cue as a preset of one of the operator's own libraries, a new one if there is none (opened by the cue menu's
//! "Save as preset …"): its texts in any languages, a category (an existing one or a new one), whether it replaces a
//! preset of the library, and which of its values become parameters to fill in when the preset is inserted (each with
//! its placeholder, label and, for numbers, range). The cue is taken as it was when the dialog opened. Saving sends
//! `save_preset` (written at once, not undone), a new library made first; done, a notice says where it went and the
//! dialog closes.
//!
//! A text field is made when first drawn, keyed by what it edits ([`Slot`]), as in the library editor; a language
//! change, a preset to replace and a placeholder put into the title fill the fields again.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Render, Role, ScrollHandle,
    SharedString, Subscription, TestSupportExt, WeakEntity, Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_backend::session::EditOp;
use jq_library::{Library, Param, ParamKind, Preset, PresetDraft, Text};
use jq_show::Cue;
use uuid::Uuid;

use super::super::edit::{Draft, edit_footer_with, leave};
use super::languages::{Languages, language_tabs, library_languages, set_text};
use crate::cue::cue_label;
use crate::i18n::t;
use crate::layout::Mode;
use crate::library::{lang, localized, preset_title_in};
use crate::preset_draft::{
    Candidate, candidates, draft_params, has_text, is_param_id, keyword_text, param_id, parse_keywords,
};
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{
    Choice, DialogHost, DialogView, HoverBar, NumberEvent, NumberField, NumberSpec, button, checkbox,
    checkbox_with, close_button, dialog_body, dialog_box, dialog_header, field, hint, select,
    show_placeholder, text_area, text_area_state, text_input,
};

/// The dialog's width.
const WIDTH: f32 = 720.0;
/// The dialog's height, at most the window less 32 px.
const HEIGHT: f32 = 736.0;

/// The library it goes to: one of the operator's own or a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Library(Uuid),
    New,
}

/// The preset's category: none, one of the library's or a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Category {
    None,
    Existing(String),
    New,
}

/// What a text field edits; a parameter by its candidate's key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Slot {
    NewName,
    Title,
    Description,
    /// The search words in the language, as typed ("aus, stumm").
    Keywords,
    NewCategory,
    /// A parameter's placeholder (not localized).
    Id(String),
    Label(String),
}

/// What a number field edits: a parameter's minimum or maximum.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Bound {
    Min(String),
    Max(String),
}

enum Field {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
}

pub struct SavePresetDialog {
    store: Entity<Store>,
    host: WeakEntity<DialogHost>,
    /// The cue as it was when the dialog opened.
    cue: Cue,
    candidates: Vec<Candidate>,
    target: Target,
    new_name: Text,
    languages: Vec<String>,
    lang: String,
    /// The preset it replaces; "" is a new one.
    replace: String,
    category: Category,
    new_category: Text,
    title: Text,
    description: Text,
    keywords: BTreeMap<String, String>,
    link: bool,
    /// The parameters by their candidate's key.
    chosen: HashMap<String, Param>,
    fields: HashMap<Slot, (Field, Subscription)>,
    numbers: HashMap<Bound, Entity<NumberField>>,
    saving: bool,
    close: FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
}

impl EventEmitter<DismissEvent> for SavePresetDialog {}

impl SavePresetDialog {
    /// The dialog for `cue`, as it is now.
    pub fn new(store: Entity<Store>, host: WeakEntity<DialogHost>, cue: Cue, cx: &mut Context<Self>) -> Self {
        let current = lang().to_owned();
        let mut dialog = Self {
            candidates: candidates(&cue),
            title: Text([(current.clone(), cue.title.clone())].into()),
            cue,
            store,
            host,
            target: Target::New,
            new_name: Text([(current.clone(), t!("library.my_presets"))].into()),
            languages: vec![current.clone()],
            lang: current,
            replace: String::new(),
            category: Category::None,
            new_category: Text::default(),
            description: Text::default(),
            keywords: BTreeMap::new(),
            link: true,
            chosen: HashMap::new(),
            fields: HashMap::new(),
            numbers: HashMap::new(),
            saving: false,
            close: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
        };
        if let Some((first, _)) = dialog.own(cx).into_iter().next() {
            dialog.target = Target::Library(first);
            dialog.join_languages(cx);
        }
        dialog
    }

    /// The operator's own libraries in use, with their names.
    fn own(&self, cx: &App) -> Vec<(Uuid, String)> {
        let store = self.store.read(cx);
        let Some(view) = store.library_view.as_ref() else {
            return Vec::new();
        };
        view.libraries
            .iter()
            .filter(|summary| summary.own && summary.active)
            .filter_map(|summary| Some((summary.id?, localized(&summary.name))))
            .collect()
    }

    /// The library chosen, `None` for a new one.
    fn library(&self, cx: &App) -> Option<Arc<Library>> {
        let Target::Library(id) = self.target else {
            return None;
        };
        self.store.read(cx).libraries()?.library(id)
    }

    /// The chosen library's languages join those being written.
    fn join_languages(&mut self, cx: &App) {
        let Some(library) = self.library(cx) else {
            return;
        };
        for code in library_languages(&library) {
            if !self.languages.contains(&code) {
                self.languages.push(code);
            }
        }
    }

    /// The chosen candidates with their parameters, in the cue's order.
    fn params(&self) -> Vec<(&Candidate, &Param)> {
        self.candidates
            .iter()
            .filter_map(|candidate| Some((candidate, self.chosen.get(&candidate.key)?)))
            .collect()
    }

    /// Why it cannot be saved; `None` if it can.
    fn problem(&self) -> Option<String> {
        if self.target == Target::New && !has_text(&self.new_name) {
            return Some(t!("save_preset.need_library"));
        }
        if !has_text(&self.title) {
            return Some(t!("save_preset.need_title"));
        }
        if self.category == Category::New && !has_text(&self.new_category) {
            return Some(t!("save_preset.need_category"));
        }
        let params = self.params();
        for (_, param) in &params {
            let id = param.id.as_str();
            if !is_param_id(id) || params.iter().filter(|(_, other)| other.id == id).count() > 1 {
                return Some(t!("save_preset.bad_id", id = id));
            }
            if !has_text(&param.label) {
                return Some(t!("save_preset.need_label", id = id));
            }
            let in_range = match &param.kind {
                ParamKind::Int { min, max, default, .. } => min <= default && default <= max,
                ParamKind::Float { min, max, default, .. } => min <= default && default <= max,
                _ => true,
            };
            if !in_range {
                return Some(t!("save_preset.bad_range", id = id));
            }
        }
        None
    }

    fn locked(&self, cx: &App) -> bool {
        self.store.read(cx).show.as_ref().is_some_and(|show| show.mode() == Mode::Show)
    }

    /// Always changed: closing asks.
    fn draft(&self, cx: &App) -> Draft {
        Draft {
            dirty: true,
            valid: self.problem().is_none(),
            locked: self.locked(cx),
            saving: self.saving,
            stays: false,
        }
    }

    fn pick_target(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        self.target = target;
        self.replace.clear();
        self.category = Category::None;
        self.join_languages(cx);
        self.refill(window, cx);
    }

    /// Replacing a preset starts from its texts.
    fn pick_replace(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.library(cx).and_then(|library| library.presets.iter().find(|p| p.id == id).cloned());
        self.replace = id;
        if let Some(old) = old {
            self.title = old.title.clone();
            self.description = old.description.clone();
            self.keywords = keyword_text(&old.keywords);
            self.category = old.category.map_or(Category::None, Category::Existing);
        }
        self.refill(window, cx);
    }

    /// Chooses or leaves out a candidate; chosen, its parameter gets an id from its label that is not taken.
    fn toggle(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        if !on {
            self.chosen.remove(key);
            let key = key.to_owned();
            self.fields.retain(|slot, _| !matches!(slot, Slot::Id(k) | Slot::Label(k) if *k == key));
            self.numbers.retain(|bound, _| !matches!(bound, Bound::Min(k) | Bound::Max(k) if *k == key));
        } else if let Some(candidate) = self.candidates.iter().find(|candidate| candidate.key == key) {
            let mut param = candidate.param.clone();
            let taken: Vec<String> = self.chosen.values().map(|other| other.id.clone()).collect();
            param.id = param_id(&localized(&param.label), &taken);
            self.chosen.insert(key.to_owned(), param);
        }
        cx.notify();
    }

    /// Puts `{id}` at the end of the title in the language written in.
    fn insert_placeholder(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.title.0.get(&self.lang).cloned().unwrap_or_default();
        let space = if !text.is_empty() && !text.ends_with(' ') { " " } else { "" };
        self.title.0.insert(self.lang.clone(), format!("{text}{space}{{{id}}}"));
        self.refill(window, cx);
    }

    /// The text `slot` has in the language written in, and the placeholder: the text of another language.
    fn text_of(&self, slot: &Slot) -> (String, String) {
        let lang = self.lang.as_str();
        let localized_in =
            |text: &Text| (text.0.get(lang).cloned().unwrap_or_default(), text.get(lang).to_owned());
        match slot {
            Slot::NewName => localized_in(&self.new_name),
            Slot::Title => localized_in(&self.title),
            Slot::Description => localized_in(&self.description),
            Slot::NewCategory => localized_in(&self.new_category),
            Slot::Keywords => {
                (self.keywords.get(lang).cloned().unwrap_or_default(), t!("save_preset.keywords_hint"))
            }
            Slot::Id(key) => {
                (self.chosen.get(key).map(|param| param.id.clone()).unwrap_or_default(), String::new())
            }
            Slot::Label(key) => {
                self.chosen.get(key).map(|param| localized_in(&param.label)).unwrap_or_default()
            }
        }
    }

    /// Writes what was typed into `slot` into the draft.
    fn write(&mut self, slot: &Slot, typed: String, cx: &mut Context<Self>) {
        let lang = self.lang.clone();
        match slot {
            Slot::NewName => set_text(&mut self.new_name, &lang, typed),
            Slot::Title => set_text(&mut self.title, &lang, typed),
            Slot::Description => set_text(&mut self.description, &lang, typed),
            Slot::NewCategory => set_text(&mut self.new_category, &lang, typed),
            Slot::Keywords => {
                self.keywords.insert(lang, typed);
            }
            Slot::Id(key) => {
                if let Some(param) = self.chosen.get_mut(key) {
                    param.id = typed;
                }
            }
            Slot::Label(key) => {
                if let Some(param) = self.chosen.get_mut(key) {
                    set_text(&mut param.label, &lang, typed);
                }
            }
        }
        cx.notify();
    }

    /// Every field shows its text as the draft has it now (another language, a preset's texts).
    fn refill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slots: Vec<Slot> = self.fields.keys().cloned().collect();
        for slot in slots {
            let (value, placeholder) = self.text_of(&slot);
            match &self.fields[&slot].0 {
                Field::Line(line) => line.update(cx, |line, cx| {
                    if line.value().as_ref() != value {
                        line.set_value(value, window, cx);
                    }
                    line.set_placeholder(placeholder, window, cx);
                }),
                Field::Area(area) => area.update(cx, |area, cx| {
                    if area.value().as_ref() != value {
                        area.set_value(value, window, cx);
                    }
                    area.set_placeholder(placeholder, window, cx);
                }),
            }
        }
        cx.notify();
    }

    /// The field of `slot`, made the first time it is drawn.
    fn field(
        &mut self,
        slot: Slot,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.fields.contains_key(&slot) {
            let (value, placeholder) = self.text_of(&slot);
            let key = slot.clone();
            let made = if slot == Slot::Description {
                let area = cx.new(|cx| {
                    let mut state = text_area_state(window, cx);
                    state.set_value(value, window, cx);
                    state.set_placeholder(placeholder, window, cx);
                    state
                });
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
                let subscription = cx.subscribe(&line, move |this, line, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let typed = line.read(cx).value().to_string();
                        this.write(&key, typed, cx);
                    }
                });
                (Field::Line(line), subscription)
            };
            self.fields.insert(slot.clone(), made);
        }
        let invalid = matches!(&slot, Slot::Id(key) if !self.chosen.get(key).is_some_and(|param| is_param_id(&param.id)));
        match &self.fields[&slot].0 {
            Field::Line(line) => {
                show_placeholder(line, self.text_of(&slot).1, window, cx);
                let input = text_input(line, false).aria_label(SharedString::from(label));
                let input = if matches!(slot, Slot::Id(_)) { input.font_family(font::MONO) } else { input };
                // An invalid entry is bordered in `destructive`.
                input.when(invalid, |this| this.border_color(rgb(color::DESTRUCTIVE))).into_any_element()
            }
            Field::Area(area) => text_area(area, label.into(), window, cx).into_any_element(),
        }
    }

    /// The field of `slot` under its label.
    fn labelled(
        &mut self,
        slot: Slot,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        field(label.clone(), self.field(slot, label, window, cx))
    }

    /// The number field of `bound`, made the first time it is drawn, showing `value`.
    fn number(
        &mut self,
        bound: Bound,
        name: String,
        integer: bool,
        value: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let spec = NumberSpec { min: None, max: None, step: 1.0, integer, optional: false };
        let field = self
            .numbers
            .entry(bound.clone())
            .or_insert_with(|| {
                let field = cx.new(|cx| NumberField::new(name.clone(), spec, window, cx));
                cx.subscribe(&field, move |this, _, event: &NumberEvent, cx| {
                    if let NumberEvent::Changed(Some(value)) = *event {
                        this.set_bound(&bound, value, cx);
                    }
                })
                .detach();
                field
            })
            .clone();
        field.update(cx, |field, cx| {
            field.set_name(name, cx);
            field.show(Some(value), false, window, cx);
        });
        field.into_any_element()
    }

    fn set_bound(&mut self, bound: &Bound, value: f64, cx: &mut Context<Self>) {
        let (Bound::Min(key) | Bound::Max(key)) = bound;
        let Some(param) = self.chosen.get_mut(key) else {
            return;
        };
        let is_min = matches!(bound, Bound::Min(_));
        match &mut param.kind {
            ParamKind::Int { min, max, .. } => *(if is_min { min } else { max }) = value.round() as i64,
            ParamKind::Float { min, max, .. } => *(if is_min { min } else { max }) = value,
            _ => {}
        }
        cx.notify();
    }

    fn cancel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Saves the preset: a new library made first (kept as the target if the save is then refused); done, a notice says
    /// where it went and the dialog closes; refused, the refusal shows and the dialog stays.
    fn apply(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.draft(cx).can_apply() {
            return;
        }
        let library = match self.target {
            Target::Library(id) => id,
            Target::New => {
                let name = self.new_name.clone();
                let mut made = None;
                self.store.update(cx, |store, cx| {
                    store.change_libraries(
                        |libraries| {
                            made = Some(libraries.create(name, String::new())?);
                            Ok(())
                        },
                        cx,
                    )
                });
                let Some(id) = made else {
                    return;
                };
                self.target = Target::Library(id);
                id
            }
        };
        let draft = PresetDraft {
            replace: Some(self.replace.clone()).filter(|replace| !replace.is_empty()),
            category: match &self.category {
                Category::Existing(id) => Some(id.clone()),
                _ => None,
            },
            new_category: (self.category == Category::New).then(|| self.new_category.clone()),
            title: self.title.clone(),
            description: self.description.clone(),
            keywords: parse_keywords(&self.keywords),
            params: draft_params(self.params()),
        };
        let title = localized(&draft.title);
        let op = EditOp::SavePreset { id: self.cue.id, library, draft, link: self.link };
        self.saving = true;
        let answer = self.store.read(cx).request(|reply| Request::Edit(Box::new(op), reply), cx);
        cx.spawn(async move |this, cx| {
            let result = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Some(Ok(_)) => {
                        let name = this
                            .own(cx)
                            .into_iter()
                            .find(|(id, _)| *id == library)
                            .map_or_else(|| localized(&this.new_name), |(_, name)| name);
                        this.store.update(cx, |store, cx| {
                            store.warn_with(
                                "save_preset.saved",
                                vec![("title", title), ("library", name)],
                                cx,
                            )
                        });
                        cx.emit(DismissEvent);
                    }
                    Some(Err(e)) => this.store.update(cx, |store, cx| store.fail(e, cx)),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The library select and, beside it, the new library's name or which preset it replaces.
    fn target_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let mut libraries: Vec<Choice<Target>> =
            self.own(cx).into_iter().map(|(id, name)| Choice::new(Target::Library(id), name)).collect();
        libraries.push(Choice::new(Target::New, t!("save_preset.new_library")));
        let label = t!("save_preset.library");
        let library = field(
            label.clone(),
            select(
                "save-preset-library",
                libraries,
                &self.target,
                false,
                label,
                move |target, window, cx| {
                    let _ = this.update(cx, |this, cx| this.pick_target(target, window, cx));
                },
            ),
        );
        let beside = if self.target == Target::New {
            self.labelled(Slot::NewName, t!("save_preset.library_name"), window, cx)
        } else {
            let mut presets = vec![Choice::new(String::new(), t!("save_preset.new_preset"))];
            if let Some(library) = self.library(cx) {
                presets.extend(library.presets.iter().map(|preset| {
                    let title = preset_title_in(preset, lang());
                    Choice::new(preset.id.clone(), t!("save_preset.replace", title = title))
                }));
            }
            let this = cx.entity().downgrade();
            let label = t!("save_preset.save_as");
            field(
                label.clone(),
                select("save-preset-replace", presets, &self.replace, false, label, move |id, window, cx| {
                    let _ = this.update(cx, |this, cx| this.pick_replace(id, window, cx));
                }),
            )
        };
        two_columns(library, beside)
    }

    /// The title, the placeholders that can go into it and how it will read.
    fn title_block(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let title = self.labelled(Slot::Title, t!("save_preset.preset_title"), window, cx);
        let ids: Vec<String> = self.params().into_iter().map(|(_, param)| param.id.clone()).collect();
        let lead =
            if ids.is_empty() { t!("save_preset.title_hint_none") } else { t!("save_preset.title_hint") };
        let placeholders = ids.iter().enumerate().map(|(index, id)| {
            let shown = format!("{{{id}}}");
            let id = id.clone();
            // A small monospaced chip (11 px, `fg_2`) bordered in `line`, on `hover` while hovered.
            button(("save-preset-placeholder", index), color::FG_2, Some(color::HOVER))
                .accessibility_label(shown.clone())
                .mx(space(0.5))
                .rounded(radius::SM)
                .border_1()
                .border_color(rgb(color::LINE))
                .px(space(1.0))
                .on_click(cx.listener(move |this, _, window, cx| this.insert_placeholder(&id, window, cx)))
                .child(div().font_family(font::MONO).text_size(px(11.0)).child(shown))
        });
        let preset = Preset {
            id: String::new(),
            revision: 0,
            category: None,
            title: self.title.clone(),
            description: Text::default(),
            keywords: BTreeMap::new(),
            params: self.params().into_iter().map(|(_, param)| param.clone()).collect(),
            cue: serde_json::Value::Null,
        };
        let preview = preset_title_in(&preset, &self.lang);
        div()
            .flex()
            .flex_col()
            .gap(space(1.0))
            .child(title)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .text(text::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(div().mr(space(1.0)).child(lead))
                    .children(placeholders),
            )
            .child(hint(t!("save_preset.preview", title = preview)))
            .into_any_element()
    }

    fn category_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut categories = vec![Choice::new(Category::None, t!("save_preset.no_category"))];
        if let Some(library) = self.library(cx) {
            categories.extend(library.categories.iter().map(|category| {
                Choice::new(Category::Existing(category.id.clone()), localized(&category.name))
            }));
        }
        categories.push(Choice::new(Category::New, t!("save_preset.new_category")));
        let this = cx.entity().downgrade();
        let label = t!("save_preset.category");
        let select = field(
            label.clone(),
            select(
                "save-preset-category",
                categories,
                &self.category,
                false,
                label,
                move |category, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.category = category;
                        cx.notify();
                    });
                },
            ),
        );
        let name = (self.category == Category::New)
            .then(|| self.labelled(Slot::NewCategory, t!("save_preset.category_name"), window, cx));
        match name {
            Some(name) => two_columns(select, name),
            None => two_columns(select, div()),
        }
    }

    /// The candidates, each with its checkbox; a chosen one with its placeholder, label and range.
    fn params_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        for (index, candidate) in self.candidates.clone().into_iter().enumerate() {
            let param = self.chosen.get(&candidate.key).cloned();
            let this = cx.entity().downgrade();
            let key = candidate.key.clone();
            let content = div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(space(2.0))
                .child(div().flex_1().min_w_0().truncate().child(candidate.place.clone()))
                .child(
                    div()
                        .flex_none()
                        .font_family(font::MONO)
                        .text(text::XS)
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(candidate.shown.clone()),
                );
            let check = checkbox_with(
                ("save-preset-param", index),
                param.is_some(),
                false,
                candidate.place.clone(),
                content,
                move |on, _, cx| {
                    let _ = this.update(cx, |this, cx| this.toggle(&key, on, cx));
                },
            )
            .w_full();
            let details = param.map(|param| {
                let key = candidate.key.clone();
                let id = self.labelled(Slot::Id(key.clone()), t!("save_preset.param_id"), window, cx);
                let label =
                    self.labelled(Slot::Label(key.clone()), t!("save_preset.param_label"), window, cx);
                let mut row = div()
                    .mt(space(2.0))
                    .pl(space(6.0))
                    .flex()
                    .items_end()
                    .gap(space(2.0))
                    .child(id.w(space(32.0)).flex_none())
                    .child(label.flex_1().min_w_0());
                let range = match param.kind {
                    ParamKind::Int { min, max, ref map, .. } if map.is_empty() => {
                        Some((min as f64, max as f64, true))
                    }
                    ParamKind::Float { min, max, ref map, .. } if map.is_empty() => Some((min, max, false)),
                    _ => None,
                };
                if let Some((min, max, integer)) = range {
                    for (bound, name, value) in [
                        (Bound::Min(key.clone()), t!("save_preset.min"), min),
                        (Bound::Max(key.clone()), t!("save_preset.max"), max),
                    ] {
                        let input = self.number(bound, name.clone(), integer, value, window, cx);
                        row = row.child(div().w(space(24.0)).flex_none().child(field(name, input)));
                    }
                }
                row
            });
            let chosen = details.is_some();
            rows.push(
                div()
                    .id(("save-preset-candidate", index))
                    .rounded(radius::SM)
                    .px(space(2.0))
                    .py(space(1.5))
                    .when(chosen, |this| this.bg(rgb(color::PANEL_2)))
                    .child(check)
                    .children(details)
                    .into_any_element(),
            );
        }
        let body = if rows.is_empty() {
            hint(t!("save_preset.no_candidates")).into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(space(2.0))
                .child(hint(t!("save_preset.params_hint")))
                .child(
                    div()
                        .id("save-preset-params")
                        .role(Role::List)
                        .flex()
                        .flex_col()
                        .gap(space(1.0))
                        .children(rows),
                )
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(space(2.0))
            .child(
                // A section's heading: semibold `text::XS` in `fg_2`, a `line` under it.
                div()
                    .border_b_1()
                    .border_color(rgb(color::LINE))
                    .pb(space(1.5))
                    .text(text::XS)
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(rgb(color::FG_2))
                    .child(t!("save_preset.params")),
            )
            .child(body)
            .into_any_element()
    }
}

/// Two columns of equal width, `space(3)` apart.
fn two_columns(left: impl IntoElement, right: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(space(3.0))
        .child(div().flex_1().min_w_0().child(left))
        .child(div().flex_1().min_w_0().child(right))
        .into_any_element()
}

impl Languages for SavePresetDialog {
    fn languages(&self) -> &[String] {
        &self.languages
    }

    fn lang(&self) -> &str {
        &self.lang
    }

    fn set_lang(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        if code != self.lang {
            self.lang = code;
            self.refill(window, cx);
        }
    }

    fn add_language(&mut self, code: String) {
        self.languages.push(code);
    }
}

impl DialogView for SavePresetDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("save_preset.title", cue = cue_label(&self.cue)).into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        leave(Self::draft, &self.host, Self::apply, window, cx);
    }
}

impl Render for SavePresetDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft(cx);
        let problem = self.problem().unwrap_or_default();
        let first_library = self.target == Target::New && self.own(cx).is_empty();
        let target = self.target_row(window, cx);
        let languages = language_tabs(self, cx);
        let title = self.title_block(window, cx);
        let description = self.labelled(Slot::Description, t!("save_preset.description"), window, cx);
        let keywords = self.labelled(Slot::Keywords, t!("save_preset.keywords"), window, cx);
        let category = self.category_row(window, cx);
        let params = self.params_section(window, cx);
        let link = checkbox("save-preset-link", self.link, false, t!("save_preset.link"), {
            let this = cx.entity().downgrade();
            move |on, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.link = on;
                    cx.notify();
                });
            }
        });
        let content = div()
            .flex()
            .flex_col()
            .gap(space(4.0))
            .p(space(4.0))
            .child(target)
            .child(languages)
            .child(title)
            .child(description)
            .child(keywords)
            .child(category)
            .child(params)
            .child(link)
            .when(first_library, |this| this.child(hint(t!("save_preset.first_library"))));
        let body =
            dialog_body(&self.scroll, |this: &mut Self| &mut this.bar, &self.bar, content, cx).flex_1();
        let height = (window.viewport_size().height - space(8.0)).min(px(HEIGHT));
        let title = self.label(cx);
        dialog_box("save-preset-dialog", px(WIDTH), window)
            .h(height)
            .child(
                dialog_header(title).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(body)
            .child(edit_footer_with(draft, t!("save_preset.save"), problem, Self::cancel, Self::apply, cx))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowHandle};
    use jq_backend::channel::Backend;
    use jq_backend::library::Libraries;
    use jq_show::{CueId, CueKind, OscArg, OscCue, OscMessage};

    use super::*;
    use crate::model::{ShowModel, View};

    fn osc_cue() -> Cue {
        let mut cue: Cue = serde_json::from_value(serde_json::json!({
            "id": CueId::new(), "number": "4", "title": "Mute ch 5", "type": "wait", "duration": 0.0
        }))
        .unwrap();
        cue.kind = CueKind::Osc(OscCue {
            messages: vec![OscMessage { address: "/ch/05/mix/on".into(), args: vec![OscArg::Int(0)] }],
            ..Default::default()
        });
        cue
    }

    /// The dialog for an OSC cue, with libraries in a folder of their own (`own`: one of the operator's own made).
    fn dialog(
        cx: &mut TestAppContext,
        name: &str,
        own: bool,
    ) -> (WindowHandle<SavePresetDialog>, Entity<Store>, Receiver<Request>, Arc<Libraries>) {
        crate::theme::init_test(cx);
        let dir = std::env::temp_dir().join(format!("jq-app-save-preset-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let libraries = Arc::new(Libraries::load(Some(dir), None, None));
        if own {
            libraries.create(Text([("en".to_owned(), "Mine".to_owned())].into()), String::new()).unwrap();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let cue = osc_cue();
        let mut view = View::default();
        view.show.cues = vec![cue.clone()];
        let store = cx.new(|_| {
            Store::new(Backend::new(tx), Some(ShowModel::new(view))).with_libraries(libraries.clone())
        });
        let opened = store.clone();
        let window =
            cx.add_window(move |_, cx| SavePresetDialog::new(opened, WeakEntity::new_invalid(), cue, cx));
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        (window, store, rx, libraries)
    }

    fn own_count(libraries: &Libraries) -> usize {
        libraries.view().libraries.iter().filter(|summary| summary.own).count()
    }

    /// Without a library of the operator's own, one is made on saving; the chosen address part becomes the parameter
    /// "ch" pointing into the cue, the cue is linked, and the answer closes it with a notice.
    #[gpui_kit::test]
    fn makes_a_library_and_saves_the_preset_into_it(cx: &mut TestAppContext) {
        let (window, store, rx, libraries) = dialog(cx, "new", false);
        window
            .update(cx, |dialog, _, cx| {
                assert_eq!(dialog.target, Target::New);
                assert_eq!(dialog.candidates.len(), 5);
                dialog.toggle("/messages/0/address#2", true, cx);
                assert_eq!(dialog.chosen["/messages/0/address#2"].id, "ch");
            })
            .unwrap();
        let dismissed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = dismissed.clone();
        window
            .update(cx, |_, _, cx| {
                cx.subscribe_self(move |_, _: &DismissEvent, _| {
                    seen.store(true, std::sync::atomic::Ordering::SeqCst)
                })
                .detach();
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("dialog-apply", cx);
        })
        .unwrap();
        assert_eq!(own_count(&libraries), 1, "the new library is made first");
        let made =
            libraries.view().libraries.iter().find(|summary| summary.own).and_then(|summary| summary.id);
        let (op, reply) = rx
            .try_iter()
            .find_map(|request| match request {
                Request::Edit(op, reply) => Some((*op, reply)),
                _ => None,
            })
            .expect("the preset is sent");
        let EditOp::SavePreset { library, draft, link, .. } = op else {
            panic!("save_preset: {op:?}");
        };
        assert_eq!(Some(library), made);
        assert!(link);
        assert_eq!(draft.title.get("en"), "Mute ch 5");
        assert_eq!(draft.params.len(), 1);
        assert_eq!(draft.params[0].param.id, "ch");
        assert_eq!(draft.params[0].targets[0].pointer, "/messages/0/address");
        assert_eq!(draft.params[0].targets[0].segment, Some(2));
        reply.send(Ok(1)).unwrap();
        cx.executor().allow_parking();
        for _ in 0..50 {
            cx.run_until_parked();
            if dismissed.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(dismissed.load(std::sync::atomic::Ordering::SeqCst), "saved, it closes");
        assert_eq!(store.read_with(cx, |store, _| store.notices.shown().len()), 1);
    }

    /// The checks: a title, placeholders of letters, digits and "_" used once, values within the range; a placeholder
    /// button puts `{id}` at the end of the title.
    #[gpui_kit::test]
    fn checks_the_draft_and_puts_placeholders_into_the_title(cx: &mut TestAppContext) {
        let (window, _, _, _) = dialog(cx, "checks", true);
        window
            .update(cx, |dialog, window, cx| {
                assert!(matches!(dialog.target, Target::Library(_)), "the own library is chosen");
                assert_eq!(dialog.problem(), None);
                dialog.toggle("/messages/0/address#1", true, cx);
                dialog.toggle("/messages/0/address#2", true, cx);
                dialog.insert_placeholder("ch", window, cx);
                assert_eq!(dialog.title.get("en"), "Mute ch 5 {ch}");
                dialog.write(&Slot::Id("/messages/0/address#1".into()), "ch".into(), cx);
                assert_eq!(dialog.problem(), Some(t!("save_preset.bad_id", id = "ch")));
                dialog.write(&Slot::Id("/messages/0/address#1".into()), "c h".into(), cx);
                assert_eq!(dialog.problem(), Some(t!("save_preset.bad_id", id = "c h")));
                dialog.toggle("/messages/0/address#1", false, cx);
                dialog.set_bound(&Bound::Max("/messages/0/address#2".into()), 3.0, cx);
                assert_eq!(dialog.problem(), Some(t!("save_preset.bad_range", id = "ch")));
                dialog.set_bound(&Bound::Max("/messages/0/address#2".into()), 99.0, cx);
                dialog.write(&Slot::Title, String::new(), cx);
                assert_eq!(dialog.problem(), Some(t!("save_preset.need_title")));
                assert!(!dialog.draft(cx).can_apply());
            })
            .unwrap();
    }

    /// Replacing a preset takes its texts; a new category needs a name.
    #[gpui_kit::test]
    fn replacing_a_preset_starts_from_its_texts(cx: &mut TestAppContext) {
        let (window, _, _, libraries) = dialog(cx, "replace", true);
        let id = libraries.view().libraries.iter().find(|summary| summary.own).and_then(|s| s.id).unwrap();
        let mut library = (*libraries.library(id).unwrap()).clone();
        library.presets.push(Preset {
            id: "old".into(),
            revision: 1,
            category: None,
            title: Text([("en".to_owned(), "Old title".to_owned())].into()),
            description: Text::default(),
            keywords: [("en".to_owned(), vec!["mute".to_owned(), "off".to_owned()])].into(),
            params: Vec::new(),
            cue: serde_json::json!({ "type": "wait", "duration": 1.0 }),
        });
        libraries.save(library).unwrap();
        window
            .update(cx, |dialog, window, cx| {
                dialog.pick_replace("old".into(), window, cx);
                assert_eq!(dialog.title.get("en"), "Old title");
                assert_eq!(dialog.keywords.get("en").map(String::as_str), Some("mute, off"));
                dialog.category = Category::New;
                assert_eq!(dialog.problem(), Some(t!("save_preset.need_category")));
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("save-preset-replace").is_some());
        })
        .unwrap();
    }
}
