//! An equalizer in the chain: its curve ([`EqPlot`]), a button for each band, adding and removing them, and the fields
//! of the selected one. Several cues are edited together if their equalizers have bands of the same shapes; the curve
//! is there only where they are the same altogether.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, ElementId, SharedString, Window, div, px, rgb};
use jq_core::EffectState;
use jq_show::{
    BandShape, Effect, EffectId, EffectKind, EffectType, EffectValue, EqBand, Equalizer, MAX_BANDS, Slope,
};

use super::super::edit::Shared;
use super::super::rows::FieldRow;
use super::{ChainView, as_playing};
use crate::assets::Icon;
use crate::effects::chain::new_band;
use crate::effects::eq_plot::{AFTER, BEFORE, EqHooks, EqPlot, EqShown, band_text};
use crate::effects::values::{shape_label, slope_label};
use crate::i18n::t;
use crate::layout::Layout;
use crate::theme::{StyleExt, alpha, color, radius, space, text};
use crate::widgets::{Choice, Tip, TipExt, commit_typing, ghost, ghost_with, hint, outline, select_or};

/// The bands of an equalizer.
fn eq_of(kind: &EffectKind) -> Option<&Equalizer> {
    match kind {
        EffectKind::Eq(eq) => Some(eq),
        _ => None,
    }
}

impl ChainView {
    /// The band selected in the equalizer `id` of `count` bands.
    fn band(&self, id: EffectId, count: usize) -> usize {
        self.bands.get(&id).copied().unwrap_or_default().min(count.saturating_sub(1))
    }

    /// Changes the equalizer at `at`.
    fn write_eq(&self, at: usize, change: impl Fn(&mut Equalizer) + 'static, cx: &mut App) {
        let change = move |kind: &mut EffectKind| {
            if let EffectKind::Eq(eq) = kind {
                change(eq);
            }
        };
        self.writer(at, EffectType::Eq)(Rc::new(change), false, cx);
    }

    /// The fields of the selected band, and the curve with the bands' buttons.
    pub(super) fn bands(
        &mut self,
        at: usize,
        effect: &Effect,
        eq: &Equalizer,
        playing: Option<&EffectState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<FieldRow>, Option<AnyElement>) {
        let shapes = |kind: &EffectKind| {
            eq_of(kind).map(|eq| eq.bands.iter().map(|band| band.shape).collect::<Vec<_>>())
        };
        if self.shared(at, |effect| shapes(&effect.kind)).is_mixed() {
            let unlike = div().py(space(2.0)).child(hint(t!("effects.bands_unlike")));
            return (Vec::new(), Some(unlike.into_any_element()));
        }
        let id = effect.id;
        let selected = self.band(id, eq.bands.len());
        let same = !self.shared(at, |effect| effect.kind.clone()).is_mixed();
        let plot = same.then(|| self.plot(at, effect, eq, playing, cx));
        let above = div()
            .flex()
            .flex_col()
            .gap(space(2.0))
            .py(space(2.0))
            .children(plot)
            .children(self.heard_of(id).map(|_| self.spectrum_choice(cx)))
            .child(self.band_buttons(at, id, eq, selected, cx));
        let Some(band) = eq.bands.get(selected).copied() else {
            return (Vec::new(), Some(above.into_any_element()));
        };
        let mut fields = vec![self.shape_row(at, id, selected, band)];
        fields.extend(band.shape.has_slope().then(|| self.slope_row(at, id, selected)));
        let number = selected + 1;
        let mut values = vec![EffectValue::BandFreq { band: number }];
        values.extend(band.shape.has_gain().then_some(EffectValue::BandGain { band: number }));
        let has_q = self.shared(at, |effect| {
            eq_of(&effect.kind).and_then(|eq| eq.bands.get(selected)).is_some_and(EqBand::has_q)
        });
        values.extend((has_q != Shared::Same(false)).then_some(EffectValue::BandQ { band: number }));
        let rows = values.into_iter().map(|value| self.value_row(at, effect, value, playing, window, cx));
        fields.extend(rows);
        (fields, Some(above.into_any_element()))
    }

    fn plot(
        &mut self,
        at: usize,
        effect: &Effect,
        eq: &Equalizer,
        playing: Option<&EffectState>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id, several) = (effect.id, self.several());
        let write = self.writer(at, EffectType::Eq);
        let this = cx.entity().downgrade();
        let hooks = EqHooks {
            write: Rc::new(move |eq: Equalizer, live, cx: &mut App| {
                // Several cues are written only where the pull ends.
                if !(live && several) {
                    write(Rc::new(move |kind| *kind = EffectKind::Eq(eq.clone())), live, cx);
                }
            }),
            select: Rc::new(move |band, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.bands.insert(id, band);
                    cx.notify();
                });
            }),
        };
        let shown = EqShown {
            eq: eq.clone(),
            now: as_playing(&effect.kind, playing).as_ref().and_then(eq_of).cloned(),
            selected: self.band(id, eq.bands.len()),
            off: effect.off,
            locked: self.locked(),
            of: self.heard_of(id),
            spectrum: self.store.read(cx).layout.spectrum,
        };
        let made = hooks.clone();
        let plot = self.plots.entry(id).or_insert_with(|| cx.new(|cx| EqPlot::new(made, cx)));
        plot.update(cx, |plot, cx| plot.show(shown, hooks, cx));
        plot.clone().into_any_element()
    }

    /// Which spectra lie behind the curve: two switches in their colours.
    fn spectrum_choice(&self, cx: &mut Context<Self>) -> AnyElement {
        let choice = self.store.read(cx).layout.spectrum;
        let switches = [
            ("spectrum-before", t!("effects.before"), t!("effects.spectrum_before"), BEFORE, choice.before),
            ("spectrum-after", t!("effects.after"), t!("effects.spectrum_after"), AFTER, choice.after),
        ];
        let switches = switches.into_iter().enumerate().map(|(i, (id, text, name, colour, on))| {
            let store = self.store.clone();
            let mark = div().size(px(8.0)).rounded(radius::XS).border_1().border_color(rgb(colour));
            outline(id, true)
                .min_h_0()
                .h(space(5.5))
                .px(space(1.5))
                .rounded(radius::MD)
                .toggled(on)
                .accessibility_label(name)
                .child(mark.when(on, |this| this.bg(alpha(colour, 0.6))))
                .child(
                    div()
                        .text(text::XS)
                        .text_color(rgb(if on { color::FG_2 } else { color::MUTED_FOREGROUND }))
                        .child(text),
                )
                .on_click(move |_, _, cx| {
                    let change = |layout: &mut Layout| {
                        let of = &mut layout.spectrum;
                        *(if i == 0 { &mut of.before } else { &mut of.after }) = !on;
                        true
                    };
                    store.update(cx, |store, cx| store.change_layout(change, cx));
                })
        });
        div()
            .flex()
            .items_center()
            .gap(space(1.0))
            .child(hint(t!("effects.spectrum")).mr_auto())
            .children(switches)
            .into_any_element()
    }

    /// A button for each band, "+" and "−", and whether the selected one is on.
    fn band_buttons(
        &self,
        at: usize,
        id: EffectId,
        eq: &Equalizer,
        selected: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (locked, count) = (self.locked(), eq.bands.len());
        let buttons = eq.bands.iter().enumerate().map(|(i, band)| {
            let chosen = i == selected;
            let content = div()
                .text(text::XS)
                .when(band.off, |this| this.line_through().text_color(rgb(color::MUTED_FOREGROUND)))
                .child((i + 1).to_string());
            outline(("eq-band", i), true)
                .size(space(6.5))
                .min_h_0()
                .p_0()
                .rounded(radius::MD)
                .toggled(chosen)
                .accessibility_label(t!("effects.band_is", number = i + 1, band = band_text(band)))
                .when(chosen, |this| this.bg(rgb(color::MODE)).border_color(rgb(color::PRIMARY)))
                .child(content)
                .on_click(cx.listener(move |this, _, window, cx| {
                    commit_typing(window, cx);
                    this.bands.insert(id, i);
                    cx.notify();
                }))
        });
        let add = ghost("eq-band-add", !locked && count < MAX_BANDS)
            .with_icon(Icon::Plus, 14.0, t!("effects.band_add"))
            .with_tip(Tip::new(t!("effects.band_add")))
            .on_click(cx.listener(move |this, _, window, cx| {
                commit_typing(window, cx);
                let add = |eq: &mut Equalizer| {
                    if eq.bands.len() < MAX_BANDS {
                        eq.bands.push(new_band(eq));
                    }
                };
                this.write_eq(at, add, cx);
                this.bands.insert(id, count);
                cx.notify();
            }));
        let remove = ghost("eq-band-remove", !locked && count > 1)
            .with_icon(Icon::Trash, 14.0, t!("effects.band_remove", number = selected + 1))
            .with_tip(Tip::new(t!("effects.band_remove", number = selected + 1)))
            .on_click(cx.listener(move |this, _, window, cx| {
                commit_typing(window, cx);
                let remove = move |eq: &mut Equalizer| {
                    if eq.bands.len() > 1 && selected < eq.bands.len() {
                        eq.bands.remove(selected);
                    }
                };
                this.write_eq(at, remove, cx);
                cx.notify();
            }));
        let on = eq.bands.get(selected).is_some_and(|band| !band.off);
        let tip = if on { t!("effects.band_turn_off") } else { t!("effects.band_turn_on") };
        let power = ghost_with("eq-band-power", !locked, if on { color::GO } else { color::DIM })
            .with_icon(Icon::Power, 14.0, t!("effects.band_on", number = selected + 1))
            .toggled(on)
            .with_tip(Tip::new(tip))
            .on_click(cx.listener(move |this, _, window, cx| {
                commit_typing(window, cx);
                let switch = move |eq: &mut Equalizer| {
                    if let Some(band) = eq.bands.get_mut(selected) {
                        band.off = on;
                    }
                };
                this.write_eq(at, switch, cx);
            }));
        div()
            .flex()
            .items_center()
            .gap(space(1.0))
            .children(buttons)
            .child(add)
            .child(div().ml_auto().flex().gap(px(2.0)).child(power).child(remove))
            .into_any_element()
    }

    fn shape_row(&self, at: usize, id: EffectId, selected: usize, band: EqBand) -> FieldRow {
        let write = self.writer(at, EffectType::Eq);
        let choices = BandShape::ALL.map(|shape| Choice::new(shape, shape_label(shape))).into();
        let label = SharedString::from(t!("effects.shape"));
        let shape: Shared<BandShape> = Shared::Same(band.shape);
        let choose = move |shape: BandShape, _: &mut Window, cx: &mut App| {
            let change = move |kind: &mut EffectKind| {
                if let EffectKind::Eq(eq) = kind
                    && let Some(band) = eq.bands.get_mut(selected)
                {
                    band.shape = shape;
                }
            };
            write(Rc::new(change), false, cx);
        };
        let select = select_or(
            ElementId::Name(format!("eq-shape-{}", id.0).into()),
            choices,
            shape.shown().as_ref(),
            SharedString::default(),
            self.locked(),
            label.clone(),
            choose,
        );
        FieldRow::new(label).child(select)
    }

    /// How steep the selected cut is; several cues may differ in it.
    fn slope_row(&self, at: usize, id: EffectId, selected: usize) -> FieldRow {
        let slope = self.shared(at, |effect| Some(eq_of(&effect.kind)?.bands.get(selected)?.slope));
        let choices = Slope::ALL.map(|slope| Choice::new(slope, slope_label(slope))).into();
        let label = SharedString::from(t!("effects.slope"));
        let write = self.writer(at, EffectType::Eq);
        let choose = move |slope: Slope, _: &mut Window, cx: &mut App| {
            let change = move |kind: &mut EffectKind| {
                if let EffectKind::Eq(eq) = kind
                    && let Some(band) = eq.bands.get_mut(selected)
                {
                    band.slope = slope;
                }
            };
            write(Rc::new(change), false, cx);
        };
        let select = select_or(
            ElementId::Name(format!("eq-slope-{}", id.0).into()),
            choices,
            slope.shown().flatten().as_ref(),
            t!("field.mixed").into(),
            self.locked(),
            label.clone(),
            choose,
        );
        FieldRow::new(label).child(select)
    }
}
