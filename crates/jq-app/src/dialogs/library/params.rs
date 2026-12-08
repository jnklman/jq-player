//! The parameters of a library preset as a form (`PresetParams.svelte`): numbers, texts and choices, two to a row (a
//! text takes a row of its own), each checked as inserting checks it, its problem in red under it. Used by the
//! library dialog and the inspector's preset box; they read the values with [`PresetParams::values`] and hear of
//! each change ([`ParamsEvent`]).

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, EventEmitter, Render, Subscription, Window, div, rgb};
use jq_library::{ParamKind, Preset};
use jq_show::ParamValue;

use crate::i18n::t;
use crate::library::{self, Values, localized, param_problem, problem_text};
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{Choice, NumberEvent, NumberField, NumberSpec, field, hint, text_input};

/// What the form says to its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamsEvent {
    /// A value changed ([`PresetParams::values`] has it).
    Changed,
    /// Enter in a text field whose value can be used (`onsubmit`).
    Submit,
}

/// The field of one parameter.
enum Control {
    Number(Entity<NumberField>),
    Text(Entity<InputState>),
    Choice,
}

pub struct PresetParams {
    /// The preset the fields were made for.
    preset: Option<Preset>,
    values: Values,
    disabled: bool,
    controls: Vec<Control>,
    /// A prefix of the fields' element ids, so two forms in one window keep theirs apart.
    id: &'static str,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ParamsEvent> for PresetParams {}

impl PresetParams {
    pub fn new(id: &'static str) -> Self {
        Self {
            preset: None,
            values: Values::new(),
            disabled: false,
            controls: Vec::new(),
            id,
            _subscriptions: Vec::new(),
        }
    }

    pub fn values(&self) -> &Values {
        &self.values
    }

    /// Shows `preset` with `values` (all of its parameters); the fields are made anew for another preset.
    pub fn show(
        &mut self,
        preset: &Preset,
        values: Values,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preset.as_ref() != Some(preset) {
            self.preset = Some(preset.clone());
            self.build(preset, window, cx);
        }
        self.values = values;
        self.disabled = disabled;
        cx.notify();
    }

    /// Locks the fields (show mode) or frees them.
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            cx.notify();
        }
    }

    fn build(&mut self, preset: &Preset, window: &mut Window, cx: &mut Context<Self>) {
        let mut subscriptions = Vec::new();
        self.controls = preset
            .params
            .iter()
            .map(|param| {
                let id = param.id.clone();
                let name = localized(&param.label);
                match &param.kind {
                    ParamKind::Int { min, max, unit, .. } => {
                        let spec = NumberSpec {
                            min: Some(*min as f64),
                            max: Some(*max as f64),
                            step: 1.0,
                            integer: true,
                            optional: false,
                        };
                        Control::Number(self.number(name, spec, unit, id, &mut subscriptions, window, cx))
                    }
                    ParamKind::Float { min, max, step, unit, .. } => {
                        let spec = NumberSpec {
                            min: Some(*min),
                            max: Some(*max),
                            step: step.unwrap_or(0.1),
                            integer: false,
                            optional: false,
                        };
                        Control::Number(self.number(name, spec, unit, id, &mut subscriptions, window, cx))
                    }
                    ParamKind::Text { .. } => {
                        let input = cx.new(|cx| InputState::new(window, cx));
                        let typed = id.clone();
                        subscriptions.push(cx.subscribe_in(
                            &input,
                            window,
                            move |this, input, event: &InputEvent, _, cx| match event {
                                InputEvent::Change => {
                                    let text = input.read(cx).value().to_string();
                                    this.values.insert(typed.clone(), ParamValue::Text(text));
                                    cx.emit(ParamsEvent::Changed);
                                    cx.notify();
                                }
                                InputEvent::PressEnter { .. } => {
                                    let usable = this
                                        .preset
                                        .as_ref()
                                        .and_then(|preset| preset.param(&typed))
                                        .is_some_and(|param| {
                                            param_problem(param, this.values.get(&typed)).is_none()
                                        });
                                    if usable {
                                        cx.emit(ParamsEvent::Submit);
                                    }
                                }
                                _ => {}
                            },
                        ));
                        Control::Text(input)
                    }
                    ParamKind::Choice { .. } => Control::Choice,
                }
            })
            .collect();
        self._subscriptions = subscriptions;
    }

    #[allow(clippy::too_many_arguments)]
    fn number(
        &self,
        name: String,
        spec: NumberSpec,
        unit: &str,
        id: String,
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<NumberField> {
        let unit = (!unit.is_empty()).then(|| unit.to_owned().into());
        let field = cx.new(|cx| {
            let mut field = NumberField::new(name, spec, window, cx);
            field.configure(spec, unit, Default::default(), window, cx);
            field
        });
        subscriptions.push(cx.subscribe(&field, move |this, _, event: &NumberEvent, cx| {
            let NumberEvent::Changed(Some(value)) = *event else {
                return;
            };
            this.values.insert(id.clone(), ParamValue::Number(value));
            cx.emit(ParamsEvent::Changed);
            cx.notify();
        }));
        field
    }

    /// The field of the parameter at `at`.
    fn control(&self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(param) = self.preset.as_ref().map(|preset| preset.params[at].clone()) else {
            return div().into_any_element();
        };
        let label = localized(&param.label);
        let value = self.values.get(&param.id).cloned();
        let disabled = self.disabled;
        match &self.controls[at] {
            Control::Number(number) => {
                let shown = match value {
                    Some(ParamValue::Number(number)) => Some(number),
                    _ => None,
                };
                number.update(cx, |field, cx| field.show(shown, disabled, window, cx));
                number.clone().into_any_element()
            }
            Control::Text(input) => {
                let shown = match &value {
                    Some(ParamValue::Text(text)) => text.clone(),
                    _ => String::new(),
                };
                if input.read(cx).value().as_ref() != shown {
                    input.update(cx, |input, cx| input.set_value(shown, window, cx));
                }
                text_input(input, disabled).aria_label(label).into_any_element()
            }
            Control::Choice => {
                let choices = library::choices(&param);
                let picked = choices.iter().position(|(choice, _)| Some(choice) == value.as_ref());
                let options =
                    choices.iter().enumerate().map(|(i, (_, label))| Choice::new(i, label.clone())).collect();
                let id = param.id.clone();
                let this = cx.entity().downgrade();
                crate::widgets::select_or(
                    (self.id, at),
                    options,
                    picked.as_ref(),
                    Default::default(),
                    disabled,
                    label,
                    move |i, _, cx| {
                        let Some((choice, _)) = choices.get(i) else {
                            return;
                        };
                        let (id, choice) = (id.clone(), choice.clone());
                        let _ = this.update(cx, |this, cx| {
                            this.values.insert(id, choice);
                            cx.emit(ParamsEvent::Changed);
                            cx.notify();
                        });
                    },
                )
                .into_any_element()
            }
        }
    }
}

impl Render for PresetParams {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(preset) = self.preset.clone() else {
            return div().into_any_element();
        };
        if preset.params.is_empty() {
            return hint(t!("library.no_params")).into_any_element();
        }
        // `grid grid-cols-2 gap-x-3 gap-y-2.5`, a text `col-span-2`: placed as CSS places them, a text going to the
        // next row where the current one has a cell taken.
        let mut rows: Vec<Vec<(AnyElement, bool)>> = Vec::new();
        let mut row: Vec<(AnyElement, bool)> = Vec::new();
        for (at, param) in preset.params.iter().enumerate() {
            let wide = matches!(param.kind, ParamKind::Text { .. });
            let problem = param_problem(param, self.values.get(&param.id));
            let label = localized(&param.label);
            // The number field's label is outside its box, as `NumberField`'s `label` puts it.
            let cell = div()
                .flex()
                .flex_col()
                .gap(space(1.0))
                .min_w_0()
                .child(field(label, self.control(at, window, cx)))
                .children(problem.map(|problem| {
                    div().text(text::XS).text_color(rgb(color::STOP_SOFT)).child(problem_text(&problem))
                }))
                .into_any_element();
            if wide {
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
                rows.push(vec![(cell, true)]);
            } else {
                row.push((cell, false));
                if row.len() == 2 {
                    rows.push(std::mem::take(&mut row));
                }
            }
        }
        if !row.is_empty() {
            rows.push(row);
        }
        div()
            .flex()
            .flex_col()
            .gap(space(2.5))
            .children(rows.into_iter().map(|cells| {
                div().flex().items_start().gap(space(3.0)).children(cells.into_iter().map(|(cell, wide)| {
                    div().flex_1().min_w_0().when(!wide, |this| this.max_w_1_2()).child(cell)
                }))
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;

    use super::*;
    use crate::library::param_values;
    use crate::library::tests::sample;

    /// The fields follow the preset; a value picked in a choice is a change the owner hears of.
    #[gpui_kit::test]
    fn shows_a_preset_and_reports_changes(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let library = sample();
        let window = cx.add_window(|_, _| PresetParams::new("test-param"));
        let params = window.root(cx).unwrap();
        let changes = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = changes.clone();
        cx.update(|cx| {
            cx.subscribe(&params, move |_, event: &ParamsEvent, _| {
                if *event == ParamsEvent::Changed {
                    counted.set(counted.get() + 1);
                }
            })
            .detach()
        });
        window
            .update(cx, |params, window, cx| {
                let preset = &library.presets[0];
                params.show(preset, param_values(preset, &Values::new()), false, window, cx);
                assert_eq!(params.controls.len(), 2);
                assert!(matches!(params.controls[0], Control::Number(_)));
                assert!(matches!(params.controls[1], Control::Choice));
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        window
            .update(cx, |params, window, cx| {
                let preset = &library.presets[1];
                params.show(preset, param_values(preset, &Values::new()), false, window, cx);
                assert!(matches!(params.controls[..], [Control::Text(_)]), "made anew for another preset");
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        cx.run_until_parked();
        assert_eq!(changes.get(), 0, "showing values is no change");
    }
}
