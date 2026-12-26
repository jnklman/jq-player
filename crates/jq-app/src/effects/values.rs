//! The values of effects as the fields show and set them. The show has seconds, shares of 1, Hz and dB; what is shown
//! and typed is in the unit people use for it (375 ms, 30 %), and a slider spreads evenly over what is heard evenly.

use gpui_kit::SharedString;
use gpui_kit::base::ValueMapping;
use jq_show::{BandShape, EffectKind, EffectType, EffectValue, GateMode, Slope, StereoSource};

use crate::format::{db, number};
use crate::i18n::t;
use crate::widgets::{NumberSpec, SliderSpec};

/// How a value is shown and set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ValueField {
    value: EffectValue,
    /// What is shown is that many times the value.
    scale: f64,
    unit: Option<&'static str>,
    step: f64,
    /// What the value can be.
    range: (f64, f64),
}

impl ValueField {
    /// Within what it can be in an effect of `kind`.
    pub fn within(value: EffectValue, kind: EffectType) -> Self {
        Self { range: value.range_in(kind).into_inner(), ..Self::of(value) }
    }

    pub fn of(value: EffectValue) -> Self {
        use EffectValue::*;
        let (scale, unit, step) = match value {
            BandFreq { .. } | LowCut | HighCut | SampleRate => (1.0, Some("Hz"), 1.0),
            BitDepth => (1.0, Some("bit"), 1.0),
            BandGain { .. } | Threshold | Range | Knee | Gain | Ceiling => (1.0, Some("dB"), 0.1),
            BandQ { .. } => (1.0, None, 0.01),
            Ratio => (1.0, Some(": 1"), 0.1),
            Time | PreDelay | Hold | Release => (1000.0, Some("ms"), 1.0),
            Attack => (1000.0, Some("ms"), 0.1),
            Decay => (1.0, Some("s"), 0.1),
            Feedback | Size | Damping | Drive | Noise | Crackle | Width | Dry | Wet => {
                (100.0, Some("%"), 1.0)
            }
        };
        Self { value, scale, unit, step, range: value.range().into_inner() }
    }

    pub fn unit(&self) -> Option<SharedString> {
        self.unit.map(Into::into)
    }

    /// The number shown for `value`, without the noise of the conversion.
    pub fn shown(&self, value: f64) -> f64 {
        (value * self.scale * 1e6).round() / 1e6
    }

    /// The value the number `shown` stands for, within its range.
    pub fn saved(&self, shown: f64) -> f64 {
        // (No number at all as the lowest.)
        (shown / self.scale).max(self.range.0).min(self.range.1)
    }

    fn range(&self) -> (f64, f64) {
        let (min, max) = self.range;
        (self.shown(min), self.shown(max))
    }

    /// Whether the slider goes by even factors: what is heard so, and times, whose small values matter most.
    fn by_factors(&self) -> bool {
        use EffectValue::*;
        self.value.by_factors() || matches!(self.value, Time | Attack | Hold | Release | Ratio)
    }

    /// The slider; a double click goes back to `reset` (a value).
    pub fn slider(&self, reset: f64) -> SliderSpec {
        let (min, max) = self.range();
        SliderSpec { min, max, step: self.step, reset: Some(self.shown(reset)) }
    }

    /// Where a number lies on the slider, where it does not spread evenly.
    pub fn mapping(&self) -> Option<ValueMapping> {
        let (min, max) = self.range();
        self.by_factors().then(|| {
            let span = (max / min).ln();
            ValueMapping::custom(
                move |shown| ((f64::from(shown).max(min) / min).ln() / span) as f32,
                move |place| (min * (f64::from(place) * span).exp()) as f32,
            )
        })
    }

    pub fn number(&self) -> NumberSpec {
        let (min, max) = self.range();
        NumberSpec { min: Some(min), max: Some(max), step: self.step, integer: false, optional: false }
    }

    /// The number a drag that stands at `shown` means: three digits are as fine as a frequency or a time is set by hand.
    pub fn dragged(&self, shown: f64) -> f64 {
        if !self.by_factors() || shown <= 0.0 {
            return shown;
        }
        let step = 10f64.powf(shown.log10().floor() - 2.0).max(self.step);
        ((shown / step).round() * step * 1e6).round() / 1e6
    }

    /// The value with its unit, as read beside a slider or in a line: "2.5 kHz", "375 ms", "4.0 : 1".
    pub fn text(&self, value: f64) -> String {
        use EffectValue::*;
        let shown = self.shown(value);
        match self.value {
            LowCut | HighCut | BitDepth | SampleRate if self.value.is_off_at(value) => t!("effects.is_off"),
            BandFreq { .. } | LowCut | HighCut | SampleRate if shown >= 1000.0 => {
                format!("{} kHz", number((shown / 10.0).round() / 100.0, None))
            }
            BandFreq { .. } | LowCut | HighCut | SampleRate => {
                format!("{} Hz", number(shown.round(), Some(0)))
            }
            BitDepth => format!("{} bit", number((shown * 10.0).round() / 10.0, None)),
            Range if self.value.is_silent_at(value) => db(None),
            BandGain { .. } | Threshold | Range | Gain | Ceiling => db(Some(shown)),
            BandQ { .. } => number(shown, Some(2)),
            Knee => format!("{} dB", number(shown, Some(1))),
            Ratio => format!("{} : 1", number(shown, Some(1))),
            Time | PreDelay | Hold | Release | Attack if shown >= 1000.0 => {
                format!("{} s", number((shown / 10.0).round() / 100.0, None))
            }
            Attack if shown < 10.0 => format!("{} ms", number(shown, Some(1))),
            Time | PreDelay | Hold | Release | Attack => format!("{} ms", number(shown.round(), Some(0))),
            Decay => format!("{} s", number(shown, Some(1))),
            Feedback | Size | Damping | Drive | Noise | Crackle | Width | Dry | Wet => {
                format!("{} %", number(shown.round(), Some(0)))
            }
        }
    }
}

/// `value` of an effect with its unit ([`ValueField::text`]).
pub fn value_text(value: EffectValue, now: f64) -> String {
    ValueField::of(value).text(now)
}

/// What a value is called in its effect; those of a band without the band.
pub fn value_label(value: EffectValue) -> String {
    use EffectValue::*;
    match value {
        BandFreq { .. } => t!("effects.value.freq"),
        BandGain { .. } => t!("effects.value.gain"),
        BandQ { .. } => t!("effects.value.q"),
        Time => t!("effects.value.time"),
        Feedback => t!("effects.value.feedback"),
        Decay => t!("effects.value.decay"),
        PreDelay => t!("effects.value.pre_delay"),
        Size => t!("effects.value.size"),
        Damping => t!("effects.value.damping"),
        LowCut => t!("effects.shape.low_cut"),
        HighCut => t!("effects.shape.high_cut"),
        Dry => t!("effects.value.dry"),
        Wet => t!("effects.value.wet"),
        Threshold => t!("effects.value.threshold"),
        Ratio => t!("effects.value.ratio"),
        Knee => t!("effects.value.knee"),
        Range => t!("effects.value.range"),
        Attack => t!("effects.value.attack"),
        Hold => t!("effects.value.hold"),
        Release => t!("effects.value.release"),
        Gain => t!("effects.value.make_up"),
        Ceiling => t!("effects.value.ceiling"),
        Drive => t!("effects.value.drive"),
        BitDepth => t!("effects.value.bit_depth"),
        SampleRate => t!("effects.value.sample_rate"),
        Noise => t!("effects.value.noise"),
        Crackle => t!("effects.value.crackle"),
        Width => t!("effects.value.width"),
    }
}

/// What a band does.
pub fn shape_label(shape: BandShape) -> String {
    match shape {
        BandShape::LowCut => t!("effects.shape.low_cut"),
        BandShape::LowShelf => t!("effects.shape.low_shelf"),
        BandShape::Bell => t!("effects.shape.bell"),
        BandShape::Notch => t!("effects.shape.notch"),
        BandShape::HighShelf => t!("effects.shape.high_shelf"),
        BandShape::HighCut => t!("effects.shape.high_cut"),
    }
}

/// How steep a cut is.
pub fn slope_label(slope: Slope) -> String {
    t!("effects.slope_is", db = slope.db())
}

/// Whether a gate is one or an expander, with its ratio.
pub fn mode_label(mode: GateMode) -> String {
    match mode.ratio() {
        None => t!("fx.gate"),
        Some(ratio) => t!("effects.expander", ratio = ratio),
    }
}

/// Which sides a stereo lets be heard.
pub fn source_label(source: StereoSource) -> String {
    match source {
        StereoSource::Both => t!("effects.source.both"),
        StereoSource::Left => t!("effects.source.left"),
        StereoSource::Right => t!("effects.source.right"),
    }
}

/// What a double click puts `value` back to: what a new effect of its kind has.
pub fn default_value(kind: EffectType, on_bus: bool, value: EffectValue, shape: Option<BandShape>) -> f64 {
    let narrow = shape.is_none_or(|shape| matches!(shape, BandShape::Bell | BandShape::Notch));
    match value {
        EffectValue::BandGain { .. } => 0.0,
        EffectValue::BandQ { .. } => {
            if narrow {
                1.0
            } else {
                0.7
            }
        }
        // A band beyond those a new equalizer has starts in the middle.
        _ => EffectKind::new(kind, on_bus).value(value).unwrap_or(1000.0),
    }
}

#[cfg(test)]
mod tests {
    use jq_i18n::Lang;

    use super::*;

    #[test]
    fn values_are_read_in_their_units() {
        crate::i18n::testing::speak(Lang::En);
        let texts = [
            (EffectValue::BandFreq { band: 1 }, 120.4, "120 Hz"),
            (EffectValue::HighCut, 2500.0, "2.5 kHz"),
            (EffectValue::BandGain { band: 2 }, -3.0, "\u{2212}3.0 dB"),
            (EffectValue::BandQ { band: 1 }, 0.7, "0.70"),
            (EffectValue::Time, 0.375, "375 ms"),
            (EffectValue::Time, 1.25, "1.25 s"),
            (EffectValue::Attack, 0.0001, "0.1 ms"),
            (EffectValue::Hold, 0.15, "150 ms"),
            (EffectValue::Range, -30.0, "\u{2212}30.0 dB"),
            (EffectValue::Range, -80.0, "\u{2212}∞ dB"),
            (EffectValue::Ratio, 4.0, "4.0 : 1"),
            (EffectValue::Knee, 6.0, "6.0 dB"),
            (EffectValue::Wet, 0.3, "30 %"),
            (EffectValue::Width, 1.5, "150 %"),
            (EffectValue::Decay, 2.2, "2.2 s"),
            (EffectValue::Damping, 0.6, "60 %"),
            (EffectValue::LowCut, 20.0, "off"),
            (EffectValue::LowCut, 120.0, "120 Hz"),
            (EffectValue::HighCut, 9000.0, "9 kHz"),
            (EffectValue::HighCut, 20_000.0, "off"),
            (EffectValue::BitDepth, 8.0, "8 bit"),
            (EffectValue::BitDepth, 7.52, "7.5 bit"),
            (EffectValue::BitDepth, 16.0, "off"),
            (EffectValue::SampleRate, 8000.0, "8 kHz"),
            (EffectValue::SampleRate, 40_000.0, "off"),
        ];
        for (value, now, text) in texts {
            assert_eq!(value_text(value, now), text, "{value:?}");
        }
        crate::i18n::testing::speak(Lang::De);
        assert_eq!(value_text(EffectValue::HighCut, 2500.0), "2,5 kHz");
    }

    /// What is typed comes back as the same number, and nothing leaves its range.
    #[test]
    fn a_number_comes_back_as_it_was_typed() {
        for kind in EffectType::ALL {
            for (value, _) in EffectKind::new(kind, false).values() {
                let field = ValueField::within(value, kind);
                let (min, max) = field.range();
                for shown in [min, max, field.dragged((min + max) / 3.0)] {
                    assert!((field.shown(field.saved(shown)) - shown).abs() < 1e-4, "{value:?}: {shown}");
                }
                assert_eq!(field.saved(max * 2.0 + 1.0), *value.range_in(kind).end(), "{value:?}");
                assert_eq!(field.saved(min - 1000.0), *value.range_in(kind).start(), "{value:?}");
                assert_eq!(field.saved(f64::NAN), *value.range_in(kind).start(), "{value:?}");
            }
        }
    }

    #[test]
    fn a_drag_lands_on_three_digits() {
        let freq = ValueField::of(EffectValue::BandFreq { band: 1 });
        assert_eq!(freq.dragged(12_345.0), 12_300.0);
        assert_eq!(freq.dragged(23.4), 23.0);
        assert_eq!(ValueField::of(EffectValue::Decay).dragged(2.234), 2.2);
        assert_eq!(ValueField::of(EffectValue::Wet).dragged(33.0), 33.0);
    }
}
