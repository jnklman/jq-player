//! What an effect cue changes: a block for each effect that its targets have, folded open where it changes something.
//! In it the effect is switched on or off or left as it is, and each of its values has a switch that fades it and, once
//! it does, where it goes. A value starts where the first target that has it is saved, so it changes nothing until it is
//! set.
//!
//! What the cue changes and no target has (any more) stays listed with its problem, and can only be removed.

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ElementId, Role, SharedString, TestSupportExt, Window, div, rgb};
use jq_show::{
    Cue, CueKind, Effect, EffectCue, EffectFade, EffectKind, EffectRef, EffectValue, EqBand, ValueFade,
};

use super::edit::{Patch, Shared, patch};
use super::effects::fields::ValueControl;
use super::rows::{FieldGroup, FieldRow, Rows};
use crate::assets::Icon;
use crate::control::effect_name;
use crate::effects::eq_plot::band_text;
use crate::effects::values::{value_label, value_text};
use crate::i18n::t;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    Toggle, ToggleLook, commit_typing, fold_row, ghost, hint, switch, toggle_group_with, warning,
};

/// An effect to list: as the targets have it, none for one that only the cue names.
#[derive(Clone, Debug, PartialEq)]
struct Listed {
    effect: EffectRef,
    /// Of the targets, all that have it.
    found: Vec<Effect>,
}

/// The effects of the targets' `chains` in their order, then those that only the cue names.
fn listed(chains: &[&[Effect]], fades: &[EffectFade]) -> Vec<Listed> {
    let mut all: Vec<Listed> = Vec::new();
    for chain in chains {
        for effect in EffectRef::all(chain) {
            let Some(own) = effect.find(chain).cloned() else { continue };
            match all.iter_mut().find(|listed| listed.effect == effect) {
                Some(listed) => listed.found.push(own),
                None => all.push(Listed { effect, found: vec![own] }),
            }
        }
    }
    for fade in fades {
        if !all.iter().any(|listed| listed.effect == fade.effect) {
            all.push(Listed { effect: fade.effect, found: Vec::new() });
        }
    }
    all
}

impl Listed {
    /// The values a target has, each as the first one has it saved. The gain of a band that is a cut is none.
    fn values(&self) -> Vec<(EffectValue, f64)> {
        let mut values: Vec<(EffectValue, f64)> = Vec::new();
        for kind in self.found.iter().map(|effect| &effect.kind) {
            for (value, now) in kind.values() {
                if has_value(kind, value) && !values.iter().any(|(known, _)| *known == value) {
                    values.push((value, now));
                }
            }
        }
        // Those of the whole equalizer come last.
        values.sort_by_key(|(value, _)| value.band().unwrap_or(usize::MAX));
        values
    }
}

/// Whether setting `value` of an effect is heard.
fn has_value(kind: &EffectKind, value: EffectValue) -> bool {
    match (kind, value) {
        (EffectKind::Eq(eq), EffectValue::BandGain { band }) => {
            eq.bands.get(band.wrapping_sub(1)).is_some_and(|band| band.shape.has_gain())
        }
        (EffectKind::Eq(eq), EffectValue::BandQ { band }) => {
            eq.bands.get(band.wrapping_sub(1)).is_some_and(EqBand::has_q)
        }
        _ => true,
    }
}

/// Changes what the cue does with `effect`; an entry that then changes nothing goes.
fn fade_patch(effect: EffectRef, change: impl Fn(&mut EffectFade) + 'static) -> Patch {
    patch(move |cue| {
        let CueKind::Effect(control) = &mut cue.kind else { return };
        let at = control.fades.iter().position(|fade| fade.effect == effect).unwrap_or_else(|| {
            control.fades.push(EffectFade::new(effect));
            control.fades.len() - 1
        });
        change(&mut control.fades[at]);
        if control.fades[at].changes_nothing() {
            control.fades.remove(at);
        }
    })
}

/// Fades `value` to `to`, or no longer.
fn value_patch(effect: EffectRef, value: EffectValue, to: Option<f64>) -> Patch {
    fade_patch(effect, move |fade| {
        let known = fade.values.iter().position(|own| own.value == value);
        match (known, to) {
            (Some(at), Some(to)) => fade.values[at].to = value.clamp(to),
            (Some(at), None) => _ = fade.values.remove(at),
            (None, Some(to)) => fade.values.push(ValueFade { value, to: value.clamp(to) }),
            (None, None) => {}
        }
    })
}

/// What the cue does with an effect in a line: "on, Wet 60 %"; "unchanged" for nothing.
fn told(fade: Option<&EffectFade>) -> String {
    let Some(fade) = fade else { return t!("effect.unchanged") };
    let on = fade.on.map(|on| if on { t!("effects.is_on") } else { t!("effects.is_off") });
    let value = |own: &ValueFade| {
        let text_ = format!("{} {}", value_label(own.value), value_text(own.value, own.to));
        match own.value.band() {
            Some(band) => format!("{band}: {text_}"),
            None => text_,
        }
    };
    on.into_iter().chain(fade.values.iter().map(value)).collect::<Vec<_>>().join(", ")
}

/// The group of the effects of the one effect cue `cue`.
pub(super) fn fades_group(cue: &Cue, rows: &Rows, window: &mut Window, cx: &mut App) -> FieldGroup {
    let group = FieldGroup::new(t!("effect_fades.title"));
    let CueKind::Effect(control) = &cue.kind else { return group };
    let (targets, all) = {
        let Some(show) = rows.store.read(cx).show.as_ref() else { return group };
        let chains = show.view.show.target_effects(cue);
        (chains.len(), listed(&chains, &control.fades))
    };
    let blocks: Vec<AnyElement> =
        all.iter().map(|listed| block(listed, all.len(), control, rows, window, cx)).collect();
    let note = |told: String| {
        let name = SharedString::from(told.clone());
        hint(told).id("effect-fades-note").role(Role::Label).aria_label(name).test_support()
    };
    let note = if all.is_empty() {
        Some(note(if targets == 0 { t!("effect_fades.no_targets") } else { t!("effect_fades.no_effects") }))
    } else {
        (targets > 1).then(|| note(t!("effect_fades.several")))
    };
    let list = div().flex().flex_col().gap(space(2.0)).children(blocks);
    group.row(FieldRow::bare().field("effects").child(list).children(note))
}

/// The block of one effect.
fn block(
    listed: &Listed,
    count: usize,
    control: &EffectCue,
    rows: &Rows,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let effect = listed.effect;
    let fade = control.fade_of(effect);
    let name = effect_name(effect);
    let key = format!("effect-fade-{:?}-{}", effect.kind, effect.number);
    let frame = div()
        .id(ElementId::Name(key.clone().into()))
        .role(Role::Group)
        .aria_label(SharedString::from(name.clone()))
        .flex()
        .flex_col()
        .rounded(radius::LG)
        .border_1()
        .border_color(rgb(color::LINE))
        .bg(rgb(color::PANEL_2))
        .test_support();
    let title = div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_baseline()
        .gap(space(2.0))
        .text(text::arbitrary(13.0))
        .child(div().flex_none().child(name.clone()))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text(text::XS)
                .text_color(rgb(if fade.is_some() { color::PRIMARY } else { color::MUTED_FOREGROUND }))
                .child(told(fade)),
        );
    if listed.found.is_empty() {
        let remove = fade_patch(effect, |fade| *fade = EffectFade::new(fade.effect));
        let head = div()
            .flex()
            .items_center()
            .gap(space(1.0))
            .pl(space(3.0))
            .pr(space(2.0))
            .h(space(9.0))
            .child(title)
            .child(remove_button(t!("effects.remove", effect = &name), remove, rows));
        let missing = warning(t!("value.effect_missing", effect = &name));
        return frame
            .child(head)
            .child(div().px(space(3.0)).pb(space(2.5)).child(missing))
            .into_any_element();
    }
    let open = window.use_keyed_state(ElementId::Name(format!("{key}-open").into()), cx, {
        let open = fade.is_some() || count == 1;
        move |_, _| open
    });
    let is_open = *open.read(cx);
    let fold = fold_row(
        // Not the same in every block: the caret keeps how far it has turned under it.
        ElementId::Name(format!("{key}-fold").into()),
        name.clone(),
        title,
        is_open,
        move |_, window, cx| {
            commit_typing(window, cx);
            open.update(cx, |open, cx| {
                *open = !*open;
                cx.notify();
            });
        },
        window,
        cx,
    )
    .w_full()
    .min_w_0()
    .h(space(9.0))
    .px(space(2.0))
    .rounded(radius::MD);
    let frame = frame.child(fold);
    if !is_open {
        return frame.into_any_element();
    }
    let items = vec![
        Toggle { value: None, label: t!("effect.unchanged").into() },
        Toggle { value: Some(true), label: t!("effects.is_on").into() },
        Toggle { value: Some(false), label: t!("effects.is_off").into() },
    ];
    let setter = rows.setter.clone();
    let switched = toggle_group_with(
        format!("{key}-on"),
        items,
        Some(fade.and_then(|fade| fade.on)),
        ToggleLook { small: true, disabled: rows.locked },
        move |on: Option<bool>, _, cx| setter.set(fade_patch(effect, move |fade| fade.on = on), false, cx),
        window,
        cx,
    )
    .aria_label(name.clone());
    let mut lines = vec![line(t!("effect_fades.on"), None, div().flex().child(switched))];
    let mut band = None;
    let values = listed.values();
    for &(value, saved) in &values {
        if value.band() != band {
            band = value.band();
            lines.extend(match band {
                Some(band) => band_line(listed, band),
                None => Some(heading(t!("effects.all_bands"))),
            });
        }
        lines.push(value_line(&key, effect, value, saved, fade, rows, window, cx));
    }
    // Of a band no target has.
    let gone = fade.into_iter().flat_map(|fade| &fade.values);
    let gone = gone.filter(|own| !listed.found.iter().any(|effect| effect.kind.value(own.value).is_some()));
    let gone: Vec<_> = gone.filter_map(|own| own.value.band()).collect();
    let mut bands = gone.clone();
    bands.dedup();
    for band in bands {
        let remove = fade_patch(effect, move |fade| fade.values.retain(|own| own.value.band() != Some(band)));
        let told = warning(t!("value.effect_band_missing", effect = &name, band = band));
        lines.push(
            div()
                .id(ElementId::NamedInteger("effect-fade-gone".into(), band as u64))
                .flex()
                .items_center()
                .gap(space(1.0))
                .child(div().flex_1().min_w_0().child(told))
                .child(remove_button(t!("effects.band_remove", number = band), remove, rows))
                .into_any_element(),
        );
    }
    let body = div()
        .flex()
        .flex_col()
        .gap(space(1.0))
        .px(space(3.0))
        .py(space(2.0))
        .border_t_1()
        .border_color(rgb(color::LINE))
        .children(lines);
    frame.child(body).into_any_element()
}

/// The heading of the values of a band: as the first target has it.
fn band_line(listed: &Listed, band: usize) -> Option<AnyElement> {
    let found = listed.found.iter().find_map(|effect| match &effect.kind {
        EffectKind::Eq(eq) => eq.bands.get(band - 1),
        _ => None,
    })?;
    let told = t!("effects.band_is", number = band, band = band_text(found));
    Some(heading(told))
}

/// A heading between the values of an equalizer.
fn heading(told: String) -> AnyElement {
    div().pt(space(1.5)).child(hint(told)).into_any_element()
}

/// A line of a block: `lead` (the switch, or its room), the label, the control.
fn line(label: String, lead: Option<AnyElement>, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .min_h(space(8.0))
        .items_center()
        .gap(space(2.0))
        .children(lead.map(|lead| div().flex_none().child(lead)))
        .child(
            div()
                .flex_none()
                .w(space(24.0))
                .truncate()
                .text(text::arbitrary(13.0))
                .text_color(rgb(color::FG_2))
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

/// The line of a value: the switch that fades it, then where it goes, or where it is.
#[allow(clippy::too_many_arguments)]
fn value_line(
    key: &str,
    effect: EffectRef,
    value: EffectValue,
    saved: f64,
    fade: Option<&EffectFade>,
    rows: &Rows,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let to = fade.and_then(|fade| fade.values.iter().find(|own| own.value == value)).map(|own| own.to);
    let label = value_label(value);
    let named = match value.band() {
        Some(band) => format!("{} – {label}", t!("effect_fades.band", number = band)),
        None => label.clone(),
    };
    let setter = rows.setter.clone();
    let fades = switch(
        format!("{key}-{value:?}"),
        to.is_some(),
        false,
        t!("effect_fades.fade", value = &named).into(),
        move |on, window, cx| {
            commit_typing(window, cx);
            setter.set(value_patch(effect, value, on.then_some(saved)), false, cx);
        },
        window,
        cx,
    )
    .disabled(rows.locked);
    let control = match to {
        Some(to) => {
            let setter = rows.setter.clone();
            let control = ValueControl {
                key: format!("{key}-{value:?}-to"),
                name: named,
                value,
                now: Shared::Same(to),
                reset: saved,
                several: false,
                locked: rows.locked,
            };
            // Heard only at the next GO, so it is sent where a drag ends.
            let write = move |to: f64, live: bool, cx: &mut App| {
                if !live {
                    setter.set(value_patch(effect, value, Some(to)), false, cx);
                }
            };
            control.draw(std::rc::Rc::new(write), window, cx)
        }
        None => div()
            .text(text::XS)
            .mono()
            .text_color(rgb(color::DIM))
            .child(value_text(value, saved))
            .into_any_element(),
    };
    line(label, Some(fades.into_any_element()), control)
}

fn remove_button(name: String, change: Patch, rows: &Rows) -> impl IntoElement + use<> {
    let setter = rows.setter.clone();
    ghost("effect-fade-remove", !rows.locked).with_icon(Icon::X, 19.2, name).on_click(move |_, window, cx| {
        commit_typing(window, cx);
        setter.set(change.clone(), false, cx);
    })
}

#[cfg(test)]
mod tests {
    use jq_show::{BandShape, ControlKind, EffectType, Slope, Targets};

    use super::*;

    fn effect(kind: EffectType) -> Effect {
        Effect::new(EffectKind::new(kind, false))
    }

    #[test]
    fn the_effects_of_all_targets_are_listed_once() {
        use EffectType::*;
        let (one, other) = ([effect(Eq), effect(Reverb)], [effect(Reverb), effect(Reverb)]);
        let gone = EffectFade { on: Some(true), ..EffectFade::new(EffectRef::first(Limiter)) };
        let found = listed(&[&one, &other], &[gone]);
        let names: Vec<_> = found
            .iter()
            .map(|listed| (listed.effect.kind, listed.effect.number, listed.found.len()))
            .collect();
        assert_eq!(names, [(Eq, 1, 1), (Reverb, 1, 2), (Reverb, 2, 1), (Limiter, 1, 0)]);
    }

    /// A band the first target lacks is there with the second's values; a cut has no gain to fade.
    #[test]
    fn the_values_of_the_bands_are_those_a_target_has() {
        let (mut short, mut long) = (effect(EffectType::Eq), effect(EffectType::Eq));
        for (effect, bands) in [(&mut short, 1), (&mut long, 2)] {
            let EffectKind::Eq(eq) = &mut effect.kind else { panic!() };
            eq.bands.truncate(bands);
            eq.bands[0].shape = BandShape::LowCut;
        }
        let EffectKind::Eq(eq) = &mut long.kind else { panic!() };
        eq.bands[0].slope = Slope::Db6;
        let listed = Listed { effect: EffectRef::first(EffectType::Eq), found: vec![short, long] };
        let values: Vec<_> = listed.values().into_iter().map(|(value, _)| value).collect();
        use EffectValue::*;
        assert_eq!(
            values,
            [
                BandFreq { band: 1 },
                BandQ { band: 1 },
                BandFreq { band: 2 },
                BandGain { band: 2 },
                BandQ { band: 2 },
                Dry,
                Wet
            ]
        );
    }

    #[test]
    fn an_entry_that_changes_nothing_goes() {
        let targets = Targets::Cues(Vec::new());
        let mut cue = Cue::new(CueKind::control(ControlKind::Effect, targets));
        let reverb = EffectRef::first(EffectType::Reverb);
        let fades = |cue: &Cue| match &cue.kind {
            CueKind::Effect(control) => control.fades.clone(),
            _ => panic!(),
        };
        value_patch(reverb, EffectValue::Wet, Some(3.0))(&mut cue);
        fade_patch(reverb, |fade| fade.on = Some(true))(&mut cue);
        let [fade] = fades(&cue).try_into().unwrap();
        assert_eq!((fade.on, fade.values[0].to), (Some(true), 1.0), "within its range");
        fade_patch(reverb, |fade| fade.on = None)(&mut cue);
        assert_eq!(fades(&cue).len(), 1);
        value_patch(reverb, EffectValue::Wet, None)(&mut cue);
        assert!(fades(&cue).is_empty());
    }
}
