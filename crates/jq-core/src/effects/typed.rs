//! How commands and OSC addresses name effects and their parts, and in which units they give their values.

use jq_show::{EffectRef, EffectType, EffectValue, MAX_EFFECTS};

/// What of an effect a command names. Live there are only its switch and its values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EffectPart {
    /// The effect itself: whether it is on.
    Whole,
    Value(EffectValue),
    /// Whether a band of an equalizer is on; bands count from 1.
    BandOn(usize),
    /// The shape of a band.
    Shape(usize),
    /// How steep a band is that is a cut.
    Slope(usize),
    /// Whether an echo goes from side to side.
    PingPong,
    /// The bus it goes by, in place of its own signal.
    SideChain,
    /// Whether a gate is one or an expander, and of which ratio.
    Mode,
    /// Which sides a stereo lets be heard.
    Source,
    /// Whether they are swapped.
    Swap,
    /// Whether the polarity of the left is inverted.
    InvertLeft,
    InvertRight,
}

impl EffectPart {
    /// What effects of `kind` have, with the bands of an equalizer that has `bands`.
    pub fn all(kind: EffectType, bands: usize) -> Vec<Self> {
        let value = |value: EffectValue| value.is_of(kind).then_some(Self::Value(value));
        let mut parts = vec![Self::Whole];
        for band in 1..=bands {
            use EffectValue::{BandFreq, BandGain, BandQ};
            parts
                .extend([BandFreq { band }, BandGain { band }, BandQ { band }].into_iter().filter_map(value));
            if kind == EffectType::Eq {
                parts.extend([Self::Shape(band), Self::Slope(band), Self::BandOn(band)]);
            }
        }
        parts.extend(VALUES.into_iter().filter_map(|(_, of)| value(of)));
        if kind == EffectType::Delay {
            parts.push(Self::PingPong);
        }
        if kind == EffectType::Gate {
            parts.push(Self::Mode);
        }
        if kind.has_side_chain() {
            parts.push(Self::SideChain);
        }
        if kind == EffectType::Stereo {
            parts.extend([Self::Source, Self::Swap, Self::InvertLeft, Self::InvertRight]);
        }
        parts
    }

    /// What it is called after the effect, and after `band 2` for one of a band; empty for the effect or the band
    /// itself.
    pub fn name(self) -> &'static str {
        match self {
            Self::Whole | Self::BandOn(_) => "",
            Self::Shape(_) => "shape",
            Self::Slope(_) => "slope",
            Self::PingPong => "ping-pong",
            Self::SideChain => "side-chain",
            Self::Mode => "mode",
            Self::Source => "source",
            Self::Swap => "swap",
            Self::InvertLeft => "invert-left",
            Self::InvertRight => "invert-right",
            Self::Value(EffectValue::BandFreq { .. }) => "freq",
            Self::Value(EffectValue::BandGain { .. }) => "gain",
            Self::Value(EffectValue::BandQ { .. }) => "q",
            Self::Value(value) => VALUES.iter().find(|(_, of)| *of == value).map_or("", |(name, _)| name),
        }
    }

    pub fn band(self) -> Option<usize> {
        match self {
            Self::BandOn(band) | Self::Shape(band) | Self::Slope(band) => Some(band),
            Self::Value(value) => value.band(),
            Self::Whole
            | Self::PingPong
            | Self::SideChain
            | Self::Mode
            | Self::Source
            | Self::Swap
            | Self::InvertLeft
            | Self::InvertRight => None,
        }
    }

    /// The part of an effect of `kind` that `word` names, in lower case; `band`: one of that band.
    pub fn named(kind: EffectType, band: Option<usize>, word: &str) -> Option<Self> {
        let word = match word {
            "frequency" => "freq",
            "width" if band.is_some() => "q",
            "predelay" => "pre-delay",
            "pingpong" => "ping-pong",
            "sidechain" => "side-chain",
            "lowcut" => "low-cut",
            "highcut" => "high-cut",
            "bitdepth" | "bits" => "bit-depth",
            "samplerate" => "sample-rate",
            "invertleft" => "invert-left",
            "invertright" => "invert-right",
            word => word,
        };
        let parts = Self::all(kind, band.unwrap_or(0));
        parts.into_iter().find(|part| part.band() == band && !part.name().is_empty() && part.name() == word)
    }

    /// What a value as it is typed is multiplied by: shares and levels are typed in percent.
    pub fn scale(self) -> f64 {
        match self {
            Self::Value(
                EffectValue::Feedback
                | EffectValue::Size
                | EffectValue::Damping
                | EffectValue::Drive
                | EffectValue::Noise
                | EffectValue::Crackle
                | EffectValue::Width
                | EffectValue::Dry
                | EffectValue::Wet,
            ) => 0.01,
            _ => 1.0,
        }
    }
}

/// The values but those of bands, by their names.
const VALUES: [(&str, EffectValue); 25] = [
    ("time", EffectValue::Time),
    ("feedback", EffectValue::Feedback),
    ("decay", EffectValue::Decay),
    ("size", EffectValue::Size),
    ("pre-delay", EffectValue::PreDelay),
    ("damping", EffectValue::Damping),
    ("low-cut", EffectValue::LowCut),
    ("high-cut", EffectValue::HighCut),
    ("threshold", EffectValue::Threshold),
    ("ratio", EffectValue::Ratio),
    ("knee", EffectValue::Knee),
    ("range", EffectValue::Range),
    ("attack", EffectValue::Attack),
    ("hold", EffectValue::Hold),
    ("release", EffectValue::Release),
    ("gain", EffectValue::Gain),
    ("ceiling", EffectValue::Ceiling),
    ("drive", EffectValue::Drive),
    ("bit-depth", EffectValue::BitDepth),
    ("sample-rate", EffectValue::SampleRate),
    ("noise", EffectValue::Noise),
    ("crackle", EffectValue::Crackle),
    ("width", EffectValue::Width),
    ("dry", EffectValue::Dry),
    ("wet", EffectValue::Wet),
];

/// The kind of effect called `word`, in lower case.
pub fn kind_named(word: &str) -> Option<EffectType> {
    EffectType::ALL.into_iter().find(|kind| kind.name() == word)
}

/// The number of an effect among those of its kind, or of a band, as `word` gives it.
pub fn number_in(word: &str) -> Option<usize> {
    word.parse().ok().filter(|number| (1..=MAX_EFFECTS).contains(number))
}

/// What the beginning of an address names (`reverb/2/wet`, `eq/band/3/gain`, `delay`), in lower case, and what follows
/// it there.
pub(crate) fn addressed<'v, 'a>(words: &'v [&'a str]) -> Option<(EffectRef, EffectPart, &'v [&'a str])> {
    let [kind, rest @ ..] = words else { return None };
    let kind = kind_named(kind)?;
    let (number, rest) = match rest {
        [number, rest @ ..] if number_in(number).is_some() => (number_in(number)?, rest),
        rest => (1, rest),
    };
    let effect = EffectRef { kind, number: number as u32 };
    let part = |band: Option<usize>, word: &str| EffectPart::named(kind, band, word);
    Some(match rest {
        [] | ["toggle"] => (effect, EffectPart::Whole, rest),
        ["band", band, word, rest @ ..] => (effect, part(Some(number_in(band)?), word)?, rest),
        [word, rest @ ..] => (effect, part(None, word)?, rest),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// So neither a command nor an OSC address reaches them.
    #[test]
    fn a_limiter_and_a_stereo_have_neither_dry_nor_wet() {
        for level in ["dry", "wet"] {
            assert_eq!(EffectPart::named(EffectType::Limiter, None, level), None);
            assert!(addressed(&["limiter", level]).is_none());
            assert!(addressed(&["stereo", level]).is_none());
            assert!(addressed(&["compressor", level]).is_some());
        }
    }

    #[test]
    fn every_value_has_a_name_of_its_own() {
        for kind in EffectType::ALL {
            let parts = EffectPart::all(kind, 2);
            for part in &parts {
                let named = !part.name().is_empty();
                assert_eq!(EffectPart::named(kind, part.band(), part.name()), named.then_some(*part));
            }
            let blank = jq_show::EffectKind::new(kind, false);
            let values = blank.values().into_iter().map(|(value, _)| value);
            let values = values.filter(|value| value.band().is_none_or(|band| band <= 2));
            for value in values {
                assert!(parts.contains(&EffectPart::Value(value)), "{kind:?} {value:?}");
            }
        }
    }
}
