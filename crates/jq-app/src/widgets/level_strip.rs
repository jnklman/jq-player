//! The controls of a level that is heard as it is moved, of a bus or of an output: a fader, its level as a number, and
//! the meter beside the fader. Where they go is their owner's; it hears of the fader by [`FaderEvent`] and of the
//! number by the handler it gives to [`LevelStrip::show`].

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Div, Entity, SharedString, Subscription, Window, div, px};
use jq_core::MeterOf;
use jq_show::{LevelLimits, SILENCE_DB};

use super::{Fader, FaderEvent, NumberField, NumberSpec};
use crate::meters::{METER_WIDTH, MeterView};
use crate::theme::space;

/// How a [`LevelStrip`] looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripLook {
    /// The fader has its scale, the number its unit and arrows.
    Full,
    /// Neither, for one of many side by side.
    Narrow,
}

/// What a [`LevelStrip`] shows as of now; levels in dB.
pub struct StripLevel {
    /// The accessible name of the fader and the number.
    pub name: SharedString,
    pub limits: LevelLimits,
    /// Where a double click puts the fader.
    pub home: f64,
    pub level: f64,
    /// It only shows the level.
    pub disabled: bool,
}

pub struct LevelStrip {
    pub fader: Entity<Fader>,
    pub number: Entity<NumberField>,
    pub meter: Option<Entity<MeterView>>,
    look: StripLook,
    _moved: Subscription,
}

/// The bounds of the number.
fn spec(limits: LevelLimits) -> NumberSpec {
    NumberSpec { min: Some(SILENCE_DB), max: Some(limits.max_db), step: 0.5, integer: false, optional: false }
}

impl LevelStrip {
    /// `meter`: what the meter shows, with its name for the clip mark.
    pub fn new<T: 'static>(
        look: StripLook,
        level: &StripLevel,
        meter: Option<(MeterOf, SharedString)>,
        moved: impl Fn(&mut T, FaderEvent, &mut Context<T>) + 'static,
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> Self {
        let (name, limits) = (level.name.clone(), level.limits);
        let fader = cx.new(|cx| {
            let fader = Fader::new(name.clone(), limits, cx);
            if look == StripLook::Narrow { fader.plain() } else { fader }
        });
        let moved = cx.subscribe(&fader, move |this, _, event: &FaderEvent, cx| moved(this, *event, cx));
        let number = cx.new(|cx| {
            let mut field = NumberField::new(name, spec(limits), window, cx);
            field.set_height(space(7.0));
            if look == StripLook::Narrow {
                field.set_narrow(cx);
                field.set_mono(true, cx);
            }
            field
        });
        let meter = meter.map(|(of, name)| cx.new(|cx| MeterView::new(of, name, cx)));
        Self { fader, number, meter, look, _moved: moved }
    }

    /// Shows `level`; `typed` hears of a level typed in.
    pub fn show(
        &self,
        level: StripLevel,
        typed: impl Fn(f64, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        let StripLevel { name, limits, home, level, disabled } = level;
        self.fader.update(cx, |fader, cx| {
            fader.show(name.clone(), limits, home, level, window, cx);
            fader.set_disabled(disabled, cx);
        });
        let unit = (self.look == StripLook::Full).then(|| "dB".into());
        self.number.update(cx, |field, cx| {
            field.set_name(name, cx);
            // Silence is no number: the empty field says it, and a step starts at the bottom of the fader.
            field.configure(spec(limits), unit, "\u{2212}∞".into(), window, cx);
            field.step_from(Some(limits.min_db));
            field.on_change(move |level, _, cx| {
                let Some(level) = level else { return };
                typed(if level <= limits.min_db { SILENCE_DB } else { level }, cx);
            });
            field.show((level > SILENCE_DB).then_some(level), disabled, window, cx);
        });
    }

    /// Whether it has to stay drawn wherever it is scrolled, or it would lose the focus or a drag.
    pub fn is_held(&self, window: &Window, cx: &App) -> bool {
        let fader = self.fader.read(cx);
        fader.is_dragged() || fader.focus.is_focused(window) || self.number.read(cx).has_focus(window, cx)
    }

    /// The fader with the meter beside it, as high as they are told to be.
    pub fn controls(&self, cx: &App) -> Div {
        let gap = space(1.5);
        let meter = if self.meter.is_some() { f32::from(gap) + METER_WIDTH } else { 0.0 };
        div()
            .flex()
            .flex_none()
            .w(px(self.fader.read(cx).width() + meter))
            .gap(gap)
            .child(self.fader.clone())
            .children(self.meter.clone())
    }
}
