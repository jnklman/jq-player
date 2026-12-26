//! What commands can do to effects: a chain as a whole ([`chain`]), a part of an effect in one ([`part_of`]), and what an
//! effect cue makes of such a part ([`faded`]).

use jq_show::{
    BandShape, Chain, ChainRef, EFFECT_PRESETS, Effect, EffectCue, EffectFade, EffectId, EffectKind,
    EffectRef, EffectValue, MAX_EFFECTS, Slope, ValueFade,
};

use super::access::{amount, choice, maybe, on_off};
use super::{Given, ON_OFF, Words};
use crate::effects::typed::EffectPart;
use crate::runner::EffectTo;

/// The shapes of a band.
const SHAPES: Words<BandShape> = &[
    ("low-cut", BandShape::LowCut),
    ("low-shelf", BandShape::LowShelf),
    ("bell", BandShape::Bell),
    ("notch", BandShape::Notch),
    ("high-shelf", BandShape::HighShelf),
    ("high-cut", BandShape::HighCut),
];

/// How steep a cut is, in dB per octave.
const SLOPES: Words<Slope> = &[
    ("6", Slope::Db6),
    ("12", Slope::Db12),
    ("18", Slope::Db18),
    ("24", Slope::Db24),
    ("36", Slope::Db36),
    ("48", Slope::Db48),
];

/// The ready-made chains, by their keys ([`EFFECT_PRESETS`]).
pub const READY: Words<&str> = &[
    ("telephone", "telephone"),
    ("old-radio", "old_radio"),
    ("next-room", "next_room"),
    ("large-church", "large_church"),
    ("echo", "echo"),
];

/// What is put into a chain, or taken out of it.
#[derive(Clone, Debug, PartialEq)]
pub enum ChainPart {
    /// A new effect of this kind; taken out, the one so named.
    Effect(EffectRef),
    /// One of [`READY`], by its key.
    Ready(&'static str),
    /// One of a cue library. As typed only its name.
    Own { name: String, chain: Option<Box<ChainRef>> },
}

impl ChainPart {
    /// The effects it stands for, new ones.
    fn made(&self, on_bus: bool) -> Chain {
        match self {
            Self::Effect(effect) => vec![Effect::new(EffectKind::new(effect.kind, on_bus))].into(),
            Self::Ready(key) => {
                let ready = EFFECT_PRESETS.iter().find(|preset| preset.key == *key);
                ready.map(|preset| preset.effects(on_bus)).unwrap_or_default().into()
            }
            Self::Own { chain, .. } => {
                chain.as_ref().map(|chain| Chain::from((**chain).clone()).copy()).unwrap_or_default()
            }
        }
    }
}

/// The range of `value` as it is typed.
pub(super) fn typed_range(value: EffectValue) -> (f64, f64) {
    let scale = typed_scale(value);
    (value.range().start() * scale, value.range().end() * scale)
}

/// How much of what is typed one of what is kept is.
fn typed_scale(value: EffectValue) -> f64 {
    (1.0 / EffectPart::Value(value).scale()).round()
}

/// A value of an effect, read or set.
fn number(slot: &mut f64, value: EffectValue, to: Option<&Given>) -> Option<Given> {
    amount(slot, typed_range(value), typed_scale(value), to)
}

/// All the effects of a cue or of a bus, read or set. Those that stay the same in kind and order go on sounding.
pub(super) fn chain(effects: &mut Chain, on_bus: bool, to: Option<&Given>) -> Option<Given> {
    let with = |mut chain: Chain, parts: &[ChainPart]| {
        parts.iter().for_each(|part| chain.append(part.made(on_bus)));
        chain
    };
    let new = match to {
        None => None,
        Some(Given::Word("none")) => Some(Chain::default()),
        Some(Given::Chain(parts)) => {
            let mut new = with(Chain::default(), parts);
            new.keep_ids(effects);
            Some(new)
        }
        Some(Given::Among { add, those }) => {
            let Given::Chain(parts) = &**those else { return None };
            if *add {
                Some(with(effects.clone(), parts))
            } else {
                let named = |part: &ChainPart| match part {
                    ChainPart::Effect(effect) => effect.find(effects).map(|effect| effect.id),
                    _ => None,
                };
                let gone: Vec<EffectId> = parts.iter().filter_map(named).collect();
                if gone.is_empty() {
                    return None;
                }
                let mut left = effects.clone();
                left.retain(|effect| !gone.contains(&effect.id));
                Some(left)
            }
        }
        Some(_) => return None,
    };
    if let Some(new) = new {
        if new.len() > MAX_EFFECTS {
            return None;
        }
        *effects = new;
    }
    if effects.is_empty() {
        return Some(Given::Word("none"));
    }
    // Without their ids, by which no two chains would be alike.
    let same = |effect: &Effect| Effect { id: EffectId::NONE, ..effect.clone() };
    Some(Given::Effects(effects.iter().map(same).collect()))
}

/// `part` of the effect `named` in a chain, read or set.
pub(super) fn part_of(
    effects: &mut [Effect],
    named: EffectRef,
    part: EffectPart,
    to: Option<&Given>,
) -> Option<Given> {
    let effect = &mut effects[named.place(effects)?];
    match part {
        EffectPart::Whole => {
            let mut on = !effect.off;
            let given = choice(&mut on, ON_OFF, to)?;
            effect.off = !on;
            Some(given)
        }
        EffectPart::Value(value) => {
            let mut now = effect.kind.value(value)?;
            let given = number(&mut now, value, to)?;
            if to.is_some() {
                effect.kind.set_value(value, now);
            }
            Some(given)
        }
        EffectPart::PingPong => match &mut effect.kind {
            EffectKind::Delay(delay) => choice(&mut delay.ping_pong, ON_OFF, to),
            _ => None,
        },
        EffectPart::BandOn(band) | EffectPart::Shape(band) | EffectPart::Slope(band) => {
            let EffectKind::Eq(eq) = &mut effect.kind else { return None };
            let own = eq.bands.get_mut(band.checked_sub(1)?)?;
            if part == EffectPart::Shape(band) {
                return choice(&mut own.shape, SHAPES, to);
            }
            if part == EffectPart::Slope(band) {
                return choice(&mut own.slope, SLOPES, to);
            }
            let mut on = !own.off;
            let given = choice(&mut on, ON_OFF, to)?;
            own.off = !on;
            Some(given)
        }
    }
}

/// What an effect cue does to `part` of the effect `named`, read or set; `none`: it leaves it alone.
pub(super) fn faded(
    cue: &mut EffectCue,
    named: EffectRef,
    part: EffectPart,
    to: Option<&Given>,
) -> Option<Given> {
    let at = cue.fades.iter().position(|fade| fade.effect == named);
    let mut fade = at.map_or_else(|| EffectFade::new(named), |at| cue.fades[at].clone());
    let given = match part {
        EffectPart::Whole => {
            match to {
                None => {}
                Some(Given::Word("none")) => fade.on = None,
                to => {
                    let mut on = fade.on.unwrap_or_default();
                    choice(&mut on, ON_OFF, to)?;
                    fade.on = Some(on);
                }
            }
            fade.on.map_or(Given::Word("none"), on_off)
        }
        EffectPart::Value(value) => {
            let own = fade.values.iter().position(|step| step.value == value);
            let mut now = own.map(|own| fade.values[own].to);
            let given = maybe(&mut now, None, to, |slot, to| number(slot, value, to))?;
            match (own, now) {
                (Some(own), Some(to)) => fade.values[own].to = to,
                (Some(own), None) => drop(fade.values.remove(own)),
                (None, Some(to)) => fade.values.push(ValueFade { value, to }),
                (None, None) => {}
            }
            given
        }
        // What is chosen cannot be faded.
        EffectPart::BandOn(_) | EffectPart::Shape(_) | EffectPart::Slope(_) | EffectPart::PingPong => {
            return None;
        }
    };
    if to.is_some() {
        match at {
            Some(at) if fade.changes_nothing() => drop(cue.fades.remove(at)),
            Some(at) => cue.fades[at] = fade,
            None if fade.changes_nothing() => {}
            None => cue.fades.push(fade),
        }
    }
    Some(given)
}

/// What `to` makes of `part` where it plays; `None` for what cannot be changed there.
pub(in crate::command) fn played(part: EffectPart, to: &Given) -> Option<EffectTo> {
    Some(match (part, to) {
        (EffectPart::Whole, Given::Word(word)) => EffectTo::On(Some(*word == "on")),
        (EffectPart::Whole, Given::Toggle) => EffectTo::On(None),
        (EffectPart::Value(value), Given::Number(to)) => {
            EffectTo::Value { value, to: to * part.scale(), relative: false }
        }
        (EffectPart::Value(value), Given::Step(step)) => {
            EffectTo::Value { value, to: step * part.scale(), relative: true }
        }
        _ => return None,
    })
}
