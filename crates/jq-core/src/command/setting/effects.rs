//! What commands can do to effects: a chain as a whole ([`chain`]), a part of an effect in one ([`part_of`]), and the
//! same in the state an effect cue holds ([`held`]).

use jq_show::{
    BandShape, Chain, ChainRef, EFFECT_PRESETS, Effect, EffectCue, EffectId, EffectKind, EffectRef,
    EffectType, EffectValue, GateMode, MAX_EFFECTS, Show, Slope, StereoSource,
};

use super::access::{amount, choice, named as one_named};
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

/// The modes of a gate.
const MODES: Words<GateMode> =
    &[("gate", GateMode::Gate), ("exp2", GateMode::Exp2), ("exp3", GateMode::Exp3), ("exp4", GateMode::Exp4)];

/// Which sides a stereo lets be heard.
const SOURCES: Words<StereoSource> =
    &[("both", StereoSource::Both), ("left", StereoSource::Left), ("right", StereoSource::Right)];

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
    ("microphone", "microphone"),
    ("telephone", "telephone"),
    ("old-telephone", "old_telephone"),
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

/// The range of `value` in an effect of `kind`, as it is typed.
pub(super) fn typed_range(value: EffectValue, kind: EffectType) -> (f64, f64) {
    let (scale, range) = (typed_scale(value), value.range_in(kind));
    (range.start() * scale, range.end() * scale)
}

/// How much of what is typed one of what is kept is.
fn typed_scale(value: EffectValue) -> f64 {
    (1.0 / EffectPart::Value(value).scale()).round()
}

/// A value of an effect of `kind`, read or set; one that stands for silence is told as that.
fn number(slot: &mut f64, value: EffectValue, kind: EffectType, to: Option<&Given>) -> Option<Given> {
    let given = amount(slot, typed_range(value, kind), typed_scale(value), to)?;
    Some(if value.is_silent_at(*slot) { Given::Number(f64::NEG_INFINITY) } else { given })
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
    show: &Show,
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
            let given = number(&mut now, value, effect.kind.of(), to)?;
            if to.is_some() {
                effect.kind.set_value(value, now);
            }
            Some(given)
        }
        EffectPart::PingPong => match &mut effect.kind {
            EffectKind::Delay(delay) => choice(&mut delay.ping_pong, ON_OFF, to),
            _ => None,
        },
        EffectPart::Mode => match &mut effect.kind {
            EffectKind::Gate(gate) => choice(&mut gate.mode, MODES, to),
            _ => None,
        },
        EffectPart::Source | EffectPart::Swap | EffectPart::InvertLeft | EffectPart::InvertRight => {
            let EffectKind::Stereo(stereo) = &mut effect.kind else { return None };
            match part {
                EffectPart::Source => choice(&mut stereo.source, SOURCES, to),
                EffectPart::Swap => choice(&mut stereo.swap, ON_OFF, to),
                EffectPart::InvertLeft => choice(&mut stereo.invert_left, ON_OFF, to),
                _ => choice(&mut stereo.invert_right, ON_OFF, to),
            }
        }
        EffectPart::SideChain => {
            if !effect.kind.of().has_side_chain() {
                return None;
            }
            let mut bus = effect.kind.side_chain().map(String::from);
            let given = one_named(&mut bus, show.busses.iter().map(|bus| (&bus.id, &bus.name)), to)?;
            if to.is_some() {
                effect.kind.set_side_chain(bus);
            }
            Some(given)
        }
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

/// `part` of the effect `named` in the state an effect cue holds, read or set; `none`: it leaves the effect alone. What is
/// set is included, and added if the state lacks it: as `target`, a chain the cue acts on, has it, else as a new one.
pub(super) fn held(
    cue: &mut EffectCue,
    target: Option<&Chain>,
    named: EffectRef,
    part: EffectPart,
    show: &Show,
    to: Option<&Given>,
) -> Option<Given> {
    const NONE: Given = Given::Word("none");
    let mut after = cue.clone();
    let own = match named.find(&cue.chain) {
        Some(own) => own.id,
        None => {
            let count = cue.chain.iter().filter(|effect| effect.kind.of() == named.kind).count();
            if named.number as usize != count + 1 || cue.chain.len() >= MAX_EFFECTS {
                return None;
            }
            let theirs = target.and_then(|chain| named.find(chain)).map(Effect::copy);
            let new = || Effect::new(EffectKind::new(named.kind, cue.fades_bus().is_some()));
            let effect = theirs.unwrap_or_else(new);
            let id = effect.id;
            after.chain.push(effect);
            after.set_included(id, false);
            id
        }
    };
    let included = after.includes(own);
    match to {
        Some(Given::Word("none")) if part == EffectPart::Whole => {
            cue.set_included(own, false);
            cue.settle();
            Some(NONE)
        }
        None => {
            let given = part_of(&mut after.chain, named, part, show, None)?;
            Some(if included { given } else { NONE })
        }
        to => {
            let given = part_of(&mut after.chain, named, part, show, to)?;
            after.set_included(own, true);
            *cue = after;
            Some(given)
        }
    }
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
