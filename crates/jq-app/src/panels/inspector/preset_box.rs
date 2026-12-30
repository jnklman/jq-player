//! Where a cue made from a library preset came from, a box under the notices, closed at first: its summary
//! says from which preset and how the cue compares with it (as in the preset, n fields changed, a newer revision, the
//! preset no longer fits, the library not installed). Open, it shows the library and revision, the problem of a preset
//! that no longer fits, the parameters to change ("Apply parameters"), the fields that differ from the preset (each
//! reset on its own), "Update to revision n" or "Reset all", and "Detach". The cue works the same without the library;
//! the box only needs it for the comparison.
//!
//! The summary is a gpui-base button (role, focus, Enter) announcing whether it is expanded, as the notices' is.

use gpui_kit::base::Button as BaseButton;
use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FontWeight, MouseButton, Render, Subscription, TestSupportExt, Window, div, px, rgb,
};
use jq_backend::session::EditOp;
use jq_show::{CueId, PresetRef};

use crate::assets::Icon;
use crate::dialogs::library::{ParamsEvent, PresetParams};
use crate::i18n::{t, translate};
use crate::library::{localized, param_values, problem_count};
use crate::model::PresetState;
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{Tip, TipExt, ghost, icon, outline, primary};

pub struct PresetBox {
    store: Entity<Store>,
    /// What it shows, as the inspector last said ([`PresetBox::set`]).
    current: Option<Shown>,
    open: bool,
    params: Entity<PresetParams>,
    /// The cue, its reference and the preset's revision the form's values were last taken from.
    shown: Option<(CueId, PresetRef, Option<u32>)>,
    _subscriptions: Vec<Subscription>,
}

/// A field's name: the field's own text, else its key.
fn field_name(field: &str) -> String {
    let key = format!("preset.field.{field}");
    let name = translate(&key, &[]);
    if name == key { field.to_owned() } else { name }
}

impl PresetBox {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let params = cx.new(|_| PresetParams::new("preset-param"));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&params, |_, _, _: &ParamsEvent, cx| cx.notify()),
        ];
        Self { store, current: None, open: false, params, shown: None, _subscriptions: subscriptions }
    }

    fn edit(&self, op: EditOp, cx: &mut App) {
        self.store.update(cx, |store, cx| store.edit(op, |_, _| {}, cx));
    }
}

/// What a box shows for one cue: the cue, what it was made from, and how it compares.
#[derive(Clone, PartialEq)]
pub struct Shown {
    pub cue: CueId,
    pub reference: PresetRef,
    pub state: Option<PresetState>,
    pub locked: bool,
}

impl PresetBox {
    /// Shows `shown` from now on (the inspector's cue, in every frame of the inspector).
    pub fn set(&mut self, shown: Shown, cx: &mut Context<Self>) {
        if self.current.as_ref() != Some(&shown) {
            self.current = Some(shown);
            cx.notify();
        }
    }

    /// The box; the form takes the cue's values whenever the cue, its values or the preset change.
    fn draw(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let Shown { cue, reference, state, locked } = shown;
        let preset = self
            .store
            .read(cx)
            .libraries()
            .and_then(|libraries| libraries.library(reference.library))
            .and_then(|library| library.preset(&reference.preset).cloned());
        let key = (cue, reference.clone(), preset.as_ref().map(|preset| preset.revision));
        if self.shown.as_ref() != Some(&key) {
            self.shown = Some(key);
            if let Some(preset) = &preset {
                let values = param_values(preset, &reference.params);
                self.params.update(cx, |params, cx| params.show(preset, values, locked, window, cx));
            }
        }
        self.params.update(cx, |params, cx| params.set_disabled(locked, cx));

        let missing = matches!(state, None | Some(PresetState::Missing));
        let (title, library_name, modified, update) = match &state {
            Some(PresetState::Linked { library, title, modified, update }) => {
                (localized(title), localized(library), modified.clone(), *update)
            }
            Some(PresetState::Broken { library, title, .. }) => {
                (localized(title), localized(library), Vec::new(), None)
            }
            _ => (String::new(), String::new(), Vec::new(), None),
        };
        let summary = match &state {
            None | Some(PresetState::Missing) => t!("preset.missing"),
            Some(PresetState::Broken { .. }) => t!("preset.broken"),
            Some(PresetState::Linked { .. }) if update.is_some() => {
                t!("preset.update_available", revision = update.unwrap_or_default())
            }
            Some(PresetState::Linked { .. }) if !modified.is_empty() => {
                t!("preset.modified", count = modified.len())
            }
            Some(PresetState::Linked { .. }) => t!("preset.unchanged"),
        };
        let open = self.open;
        let muted = rgb(color::MUTED_FOREGROUND);
        // The summary that opens and closes the box.
        let head = BaseButton::new("preset-summary")
            .accessibility_label(format!("{} {title} · {summary}", t!("preset.from")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open = !this.open;
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .aria_expanded(open)
            .flex()
            .items_center()
            .gap(space(2.0))
            .px(space(3.0))
            .py(space(1.0))
            .cursor_pointer()
            .child(div().flex().flex_none().text_color(muted).child(icon(Icon::Books, px(14.0))))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space(1.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(color::FG_2))
                            .child(t!("preset.from")),
                    )
                    .when(!title.is_empty(), |this| {
                        this.child(div().flex_none().text_color(rgb(color::FG_2)).child(title.clone()))
                    })
                    .child(div().min_w_0().truncate().text_color(muted).child(format!("· {summary}"))),
            )
            .when(update.is_some(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_none()
                        .text_color(rgb(color::PRIMARY))
                        .child(icon(Icon::ArrowCircleUp, px(14.0))),
                )
            })
            .child(
                div()
                    .flex()
                    .text_color(muted)
                    .child(icon(if open { Icon::CaretUp } else { Icon::CaretDown }, px(14.4))),
            );
        let body = open.then(|| {
            let content =
                div().flex().flex_col().gap(space(3.0)).px(space(3.0)).pt(space(1.0)).pb(space(3.0));
            if missing {
                return content.child(
                    div()
                        .id("preset-missing")
                        .text_color(rgb(color::FG_2))
                        .child(t!("preset.missing_text"))
                        .test_support(),
                );
            }
            let values = self.params.read(cx).values().clone();
            let changed =
                preset.as_ref().is_some_and(|preset| values != param_values(preset, &reference.params));
            let valid = preset.as_ref().is_some_and(|preset| problem_count(preset, &values) == 0);
            let error = match &state {
                Some(PresetState::Broken { error, .. }) => Some(crate::errors::library_error_text(error)),
                _ => None,
            };
            let form = preset.as_ref().filter(|preset| !preset.params.is_empty()).map(|_| {
                let apply = outline("preset-apply", !locked && changed && valid)
                    .small(t!("preset.apply_params"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let params = this.params.read(cx).values().clone();
                        this.edit(EditOp::SetPresetParams { id: cue, params }, cx);
                    }));
                div()
                    .flex()
                    .flex_col()
                    .gap(space(2.0))
                    .child(self.params.clone())
                    .child(div().flex().child(apply))
            });
            let fields = (!modified.is_empty()).then(|| {
                let rows = modified.iter().enumerate().map(|(i, field)| {
                    let name = field_name(field);
                    let only = field.clone();
                    let reset = ghost(("preset-reset-field", i), !locked)
                        .with_icon(
                            Icon::ArrowCounterClockwise,
                            16.0,
                            t!("preset.reset_field_named", field = name.clone()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let op =
                                EditOp::ResetToPreset { ids: vec![cue], fields: Some(vec![only.clone()]) };
                            this.edit(op, cx);
                        }))
                        .with_tip(Tip::new(t!("preset.reset_field")));
                    div()
                        .flex()
                        .items_center()
                        .gap(space(2.0))
                        .child(div().flex_1().text_color(rgb(color::FG_2)).child(name))
                        .child(reset)
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(space(1.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(color::FG_2))
                            .child(t!("preset.changed_fields")),
                    )
                    .child(div().flex().flex_col().gap(space(0.5)).children(rows))
            });
            let main = if let Some(revision) = update {
                let label = t!("preset.update", revision = revision);
                Some(
                    primary("preset-update")
                        .small(label)
                        .disabled(locked)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.edit(EditOp::ResetToPreset { ids: vec![cue], fields: None }, cx)
                        }))
                        .into_any_element(),
                )
            } else {
                (!modified.is_empty()).then(|| {
                    outline("preset-reset-all", !locked)
                        .small(t!("preset.reset_all"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.edit(EditOp::ResetToPreset { ids: vec![cue], fields: None }, cx)
                        }))
                        .into_any_element()
                })
            };
            let detach_label = t!("preset.detach");
            let detach = ghost("preset-detach", !locked)
                .small(detach_label)
                .on_click(
                    cx.listener(move |this, _, _, cx| this.edit(EditOp::DetachPreset { ids: vec![cue] }, cx)),
                )
                .with_tip(Tip::new(t!("preset.detach_tip")));
            content
                .child(div().text_color(muted).child(format!(
                    "{library_name} · {}",
                    t!("library.revision", revision = reference.revision)
                )))
                .children(error.map(|error| {
                    div().id("preset-error").text_color(rgb(color::STOP_SOFT)).child(error).test_support()
                }))
                .children(form)
                .children(fields)
                .child(div().flex().flex_wrap().gap(space(2.0)).children(main).child(detach))
                .when(update.is_some(), |this| {
                    this.child(div().text_color(muted).child(t!("preset.update_text")))
                })
        });
        div()
            .id("preset-box")
            .flex_none()
            .mx(space(4.0))
            .mb(space(2.5))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::LINE))
            .bg(rgb(color::PANEL_2))
            .text(text::XS)
            .child(head)
            .children(body)
            .test_support()
            .into_any_element()
    }
}

impl Render for PresetBox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.current.clone() {
            Some(shown) => self.draw(shown, window, cx),
            None => div().into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever can differ from a preset has a name in both languages, not that of the file.
    #[test]
    fn every_field_of_a_cue_has_a_name() {
        use ControlKind::*;
        use jq_show::*;
        let targets = || Targets::Previous(PreviousKeyword::Previous);
        let mut kinds: Vec<CueKind> = [Volume, Pan, Rate, Position, ExitLoop, Pause, Reset, Stopwatch]
            .into_iter()
            .map(|kind| CueKind::control(kind, targets()))
            .collect();
        let from = StartStopCue::new(targets(), StartStopAction::Start);
        kinds.extend([
            CueKind::StartStop(StartStopCue { from: Some(1.0), fade_in: Some(1.0), ..from }),
            CueKind::Sound(SoundCue {
                end: Some(1.0),
                normalize_db: Some(1.0),
                marks: Mark::jumps([1.0]),
                vamps: vec![Vamp { start: 1.0, end: 2.0 }],
                parts: vec![Part::file(0.0, 1.0)],
                ..SoundCue::new("a.wav")
            }),
            CueKind::Live(LiveCue { duration: Some(1.0), ..LiveCue::new("mic") }),
            CueKind::Effect(EffectCue { left_alone: vec![EffectId::new()], ..EffectCue::new(targets()) }),
            CueKind::Playlist(PlaylistCue::new(vec!["a.wav".into()])),
            CueKind::Group(GroupCue::default()),
            CueKind::GoTo(GoToCue::default()),
            CueKind::Wait(WaitCue { duration: 1.0 }),
            CueKind::Osc(OscCue::default()),
            CueKind::Midi(MidiCue::default()),
            CueKind::Scene(SceneCue::default()),
        ]);
        let mut fields = std::collections::BTreeSet::new();
        for kind in kinds {
            let mut cue = Cue::new(kind);
            cue.release_trigger = true;
            // Against nothing at all, everything differs.
            let written = serde_json::to_value(&cue).unwrap();
            fields.extend(written.as_object().unwrap().keys().cloned());
        }
        // Of its place in the show, and which presets its effects are from: never what differs.
        // The curves of two fades count as one.
        for own in jq_library::INSTANCE_FIELDS.into_iter().chain(["fade_in_curve", "fade_out_curve"]) {
            fields.remove(own);
        }
        assert!(fields.len() > 50, "{fields:?}");
        for lang in [jq_i18n::Lang::En, jq_i18n::Lang::De] {
            crate::i18n::testing::speak(lang);
            let unnamed: Vec<_> = fields.iter().filter(|field| field_name(field) == **field).collect();
            assert!(unnamed.is_empty(), "{lang:?}: {unnamed:?}");
        }
    }
}
