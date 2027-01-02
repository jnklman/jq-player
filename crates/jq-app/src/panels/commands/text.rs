//! The command line's texts: what a line would do or did, what is wrong with it and what can be typed. The commands'
//! own words are the same in every language, as the OSC addresses they stand for are.

use jq_core::command::{
    About, ChainPart, Change, DOMAINS, Done, Edit, EffectPart, Expect, Field, Given, Kind, Leap, Meaning,
    ModeStep, Piece, Plan, Present, Problem, READY, SHAPES, SendTo, Ui, help,
};
use jq_core::keys::ControlAction;
use jq_core::{BusState, EffectState};
use jq_show::{
    Bus, BusSend, Cue, CueId, Effect, EffectRef, EffectType, FadeCurve, FadeDomain, GateMode, LevelLimits,
    Material, RATE_MAX, RATE_MIN, SILENCE_DB, StereoSource, TRANSPOSE_MAX,
};

use crate::control::{effect_label, effect_name, pan_label};
use crate::cue::{others_label, rate_label, transpose_label};
use crate::curve::{curve_text, domain_text, shape_text};
use crate::effects::chain::preset_label;
use crate::effects::values;
use crate::errors::error_text;
use crate::format::{db, number, position};
use crate::i18n::{t, translate};
use crate::model::{RunState, ShowModel};
use crate::panels::PanelId;

/// Cues named one by one at most.
const NAMED: usize = 6;

/// Why nothing was done.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    Problem(Problem),
    /// The show thread refused it.
    Refused(jq_core::error::Error),
}

/// A line that was done.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub line: String,
    pub done: Done,
    pub before: Before,
}

/// What a command is about, as it was before: the log still names it once it is another or gone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Before {
    /// The cues in it by number and title.
    names: Vec<(CueId, String, String)>,
    /// What each property was while it played, for a command that changes only that; `None` where the cues differ.
    live: Vec<Option<Given>>,
    /// The command's bus was muted.
    muted: bool,
}

impl Before {
    /// What `plan` is about.
    pub fn of(plan: &Plan, show: &ShowModel, state: &RunState) -> Self {
        let beside = match &plan.edit {
            Some(Edit::Move { beside, .. } | Edit::Link { source: beside }) => Some(*beside),
            Some(edit) => edit.spot().map(|spot| spot.beside),
            None => None,
        };
        let mut ids: Vec<CueId> =
            [&plan.cues, &plan.skipped, &plan.silent, &plan.unfit].into_iter().flatten().copied().collect();
        ids.extend(beside);
        for change in &plan.changes {
            ids.extend(&change.skipped);
            for given in [&change.from, &change.to].into_iter().flatten() {
                if let Given::Cues(cues) = given {
                    ids.extend(cues);
                }
            }
        }
        let name = |id| show.cue(id).map(|cue: &Cue| (id, cue.number.clone(), cue.title.clone()));
        let live = match plan.edit {
            None => {
                let live = |change: &Change| {
                    playing(change.setting.field, &plan.cues, plan.bus.as_ref(), show, state)
                };
                plan.changes.iter().map(live).collect()
            }
            Some(_) => Vec::new(),
        };
        let muted = plan.bus.as_ref().and_then(|bus| bus_state(bus, state)).is_some_and(|bus| bus.muted);
        Self { names: ids.into_iter().filter_map(name).collect(), live, muted }
    }

    /// A cue's number and title, `show` having those that were not there before.
    fn name<'a>(&'a self, id: CueId, show: &'a ShowModel) -> Option<(&'a str, &'a str)> {
        let known = self.names.iter().find(|(cue, ..)| *cue == id);
        known.map(|(_, number, title)| (number.as_str(), title.as_str())).or_else(|| {
            let cue = show.cue(id)?;
            Some((cue.number.as_str(), cue.title.as_str()))
        })
    }
}

fn bus_state<'a>(bus: &Bus, state: &'a RunState) -> Option<&'a BusState> {
    state.busses.iter().find(|other| other.id == bus.id)
}

/// What `field` is now where `cues` play, or on `bus`; `None` where the cues differ, or one of them does not sound by
/// itself.
fn playing(
    field: Field,
    cues: &[CueId],
    bus: Option<&Bus>,
    show: &ShowModel,
    state: &RunState,
) -> Option<Given> {
    if let Some(bus) = bus {
        let state = bus_state(bus, state)?;
        return match field {
            Field::Effect(effect, part) => effect_now(effect, part, &bus.effects, &state.effects),
            _ => Some(Given::Number(state.level_db)),
        };
    }
    let value = |id: &CueId| {
        let active = state.active.iter().find(|active| active.cue == *id)?;
        Some(Given::Number(match field {
            Field::Effect(effect, part) => {
                return effect_now(effect, part, show.cue(*id)?.kind.effects()?, &active.effects);
            }
            Field::Volume => f64::from(active.level_db),
            Field::Pan => f64::from(active.pan) * 100.0,
            Field::Rate => f64::from(active.rate),
            Field::Transpose => f64::from(active.transpose),
            _ => return None,
        }))
    };
    let first = value(cues.first()?)?;
    cues.iter().all(|cue| value(cue).as_ref() == Some(&first)).then_some(first)
}

/// What `part` of the effect `named` is now: as in `states`, where it is not as `saved`.
fn effect_now(named: EffectRef, part: EffectPart, saved: &[Effect], states: &[EffectState]) -> Option<Given> {
    let effect = named.find(saved)?;
    let state = states.iter().find(|state| state.id == effect.id);
    match part {
        EffectPart::Whole => {
            let off = state.map_or(effect.off, |state| state.off);
            Some(Given::Word(if off { "off" } else { "on" }))
        }
        EffectPart::Value(value) => {
            let moved = state.and_then(|state| state.values.iter().find(|own| own.value == value));
            let now = moved.map(|own| own.now).or_else(|| {
                let kind = state.and_then(|state| state.kind.as_ref()).unwrap_or(&effect.kind);
                kind.value(value)
            })?;
            Some(Given::Number(now / part.scale()))
        }
        // Those only change in the show.
        EffectPart::BandOn(_)
        | EffectPart::Shape(_)
        | EffectPart::Slope(_)
        | EffectPart::PingPong
        | EffectPart::SideChain
        | EffectPart::Mode
        | EffectPart::Source
        | EffectPart::Swap
        | EffectPart::InvertLeft
        | EffectPart::InvertRight => None,
    }
}

/// What a command does, by its key ([`jq_core::command::keys`]).
pub fn about(key: &str) -> String {
    translate(&format!("command.about.{key}"), &[])
}

/// A property, in the words of the inspector.
pub fn field_text(field: Field) -> String {
    if let Field::Effect(effect, part) = field {
        let band = part.band().map(|band| t!("command.band", number = band));
        let own = match part {
            EffectPart::Value(value) => Some(values::value_label(value)),
            EffectPart::Shape(_) => Some(t!("effects.shape")),
            EffectPart::Slope(_) => Some(t!("effects.slope")),
            EffectPart::PingPong => Some(t!("effects.ping_pong")),
            EffectPart::SideChain => Some(t!("effects.group.side_chain")),
            EffectPart::Mode => Some(t!("effects.mode")),
            EffectPart::Source => Some(t!("effects.source")),
            EffectPart::Swap => Some(t!("effects.swap")),
            EffectPart::InvertLeft => Some(t!("effects.invert_left")),
            EffectPart::InvertRight => Some(t!("effects.invert_right")),
            EffectPart::Whole | EffectPart::BandOn(_) => None,
        };
        let names = [Some(effect_name(effect)), band, own];
        return names.into_iter().flatten().collect::<Vec<_>>().join(" ");
    }
    translate(&format!("command.field.{}", field.name().replace('-', "_")), &[])
}

/// The cues by number, one by its title too; of many only the first.
fn cues_text(ids: &[CueId], before: &Before, show: &ShowModel) -> String {
    let count = ids.len();
    let quoted = |title: &str| t!("cue.quoted", title = title);
    let untitled = || t!("cue.untitled");
    if let [id] = ids {
        return match before.name(*id, show) {
            None => t!("command.cues", count = 1),
            Some(("", "")) => untitled(),
            Some(("", title)) => quoted(title),
            Some((number, "")) => t!("command.cue_number", number = number),
            Some((number, title)) => t!("command.cue", number = number, title = title),
        };
    }
    let name = |id: &CueId| {
        Some(match before.name(*id, show)? {
            ("", "") => untitled(),
            ("", title) => quoted(title),
            (number, _) => number.to_owned(),
        })
    };
    // Rather one too many than "and 1 more".
    let named = if count <= NAMED + 1 { count } else { NAMED };
    match ids.iter().take(named).map(name).collect::<Option<Vec<_>>>() {
        None => t!("command.cues", count = count),
        Some(names) if names.is_empty() => t!("command.cues", count = count),
        Some(names) if named == count => t!("command.cue_numbers", numbers = names.join(", ")),
        Some(names) => {
            t!("command.cue_numbers_more", numbers = names.join(", "), count = count - named)
        }
    }
}

fn bus_text(bus: &Bus) -> String {
    t!("mixer.name", bus = bus.name)
}

/// The items of a playlist by number; `None` without any.
fn items_text(items: &[usize]) -> Option<String> {
    let numbers = items.iter().map(|item| (item + 1).to_string()).collect::<Vec<_>>().join(", ");
    match items {
        [] => None,
        [_] => Some(t!("command.item", number = numbers)),
        _ => Some(t!("command.items", numbers = numbers)),
    }
}

/// `value` with its unit never on the next line.
fn unbroken(value: String) -> String {
    value.replace(' ', "\u{a0}")
}

/// Seconds, below a minute with the unit: "2.5 s", "1:30.000".
fn secs_text(secs: f64) -> String {
    if secs.abs() < 60.0 {
        let secs = (secs * 1000.0).round() / 1000.0;
        return format!("{}\u{a0}s", number(secs, None).replace('-', "\u{2212}"));
    }
    let sign = if secs < 0.0 { "\u{2212}" } else { "" };
    format!("{sign}{}", position(secs.abs()))
}

/// Seconds with their sign.
fn step_secs(secs: f64) -> String {
    if secs < 0.0 { secs_text(secs) } else { format!("+{}", secs_text(secs)) }
}

/// A number `field` is, with its unit.
fn value_text(field: Field, value: f64) -> String {
    unbroken(match field.kind() {
        _ if let Field::Effect(_, part @ EffectPart::Value(of)) = field => {
            values::value_text(of, value * part.scale())
        }
        // A distance, not a level: without a sign.
        _ if field == Field::OthersHysteresis => format!("{} dB", number(value, Some(1))),
        Kind::Decibels | Kind::Sends => db(Some(value).filter(|value| *value > SILENCE_DB)),
        Kind::Pan => pan_label(value / 100.0),
        Kind::Percent => rate_label(value),
        Kind::Semitones => transpose_label(value),
        Kind::Time | Kind::SignedTime => secs_text(value),
        _ => number(value, None),
    })
}

/// A step of `field`, with its sign.
fn step_text(field: Field, step: f64) -> String {
    let sign = if step < 0.0 { "\u{2212}" } else { "+" };
    match field.kind() {
        _ if field == Field::OthersHysteresis => format!("{sign}{}", value_text(field, step.abs())),
        _ if matches!(field, Field::Effect(..)) => {
            // The sign of a level is the step's.
            format!("{sign}{}", value_text(field, step.abs()).trim_start_matches('+'))
        }
        // However far down: no step is silence.
        Kind::Decibels | Kind::Sends if step < 0.0 => value_text(field, -step).replacen('+', sign, 1),
        Kind::Decibels | Kind::Sends | Kind::Semitones => value_text(field, step),
        Kind::Pan => format!("{sign}{}\u{a0}%", number(step.abs(), None)),
        Kind::Time | Kind::SignedTime => step_secs(step),
        _ => format!("{sign}{}", value_text(field, step.abs())),
    }
}

/// What a word of `field` means, in the words of the inspector; the word itself where it says it.
fn choice_text(field: Field, word: &'static str) -> String {
    use Field as F;
    if field.kind() == Kind::Curve {
        let domain = DOMAINS.iter().find(|(name, _)| *name == word).map(|(_, domain)| domain_text(*domain));
        let shape = || SHAPES.iter().find(|(name, _)| *name == word).map(|(_, shape)| shape_text(shape));
        return domain.or_else(shape).unwrap_or_else(|| word.to_owned());
    }
    if let F::Effects = field {
        let kind = EffectType::ALL.into_iter().find(|kind| kind.name() == word).map(effect_label);
        let ready = || READY.iter().find(|(name, _)| *name == word).map(|(_, key)| preset_label(key));
        if let Some(text) = kind.or_else(ready) {
            return text;
        }
    }
    match (field, word) {
        (F::Effect(_, EffectPart::Shape(_)), word) => shape_label(word),
        (F::Effect(_, EffectPart::Source), word) => values::source_label(match word {
            "left" => StereoSource::Left,
            "right" => StereoSource::Right,
            _ => StereoSource::Both,
        }),
        (F::Effect(_, EffectPart::Mode), word) => values::mode_label(match word {
            "exp2" => GateMode::Exp2,
            "exp3" => GateMode::Exp3,
            "exp4" => GateMode::Exp4,
            _ => GateMode::Gate,
        }),
        (F::Effect(_, EffectPart::Slope(_)), word) => t!("effects.slope_is", db = word),
        (F::Effect(_, EffectPart::SideChain), "none") => t!("effects.side_chain_own"),
        (F::Effect(..), "none") => t!("command.choice.not_moved"),
        (F::Effects, "none") => t!("command.choice.none"),
        (F::Follow, "start") => t!("follow.start"),
        (F::Follow, "end") => t!("follow.end"),
        (F::Follow, "fade-in") => t!("follow.after_fade_in"),
        (F::Follow, "fade-out") => t!("follow.before_fade_out"),
        (F::Follow, "loop-exit") => t!("follow.loop_exit"),
        (F::Follow, "on") => t!("command.choice.follow_on"),
        (F::SecondTrigger, "ignore") => t!("second_trigger.ignore"),
        (F::SecondTrigger, "pause") => t!("second_trigger.pause"),
        (F::SecondTrigger, "stop") => t!("second_trigger.stop"),
        (F::SecondTrigger, "fade") => t!("second_trigger.fade_out"),
        (F::SecondTrigger, "restart") => t!("second_trigger.restart"),
        (F::SecondTrigger, "exit-loop") => t!("second_trigger.exit_loop"),
        (F::SecondTrigger, "next-item") => t!("second_trigger.next_item"),
        (F::Others, "default") => t!("command.choice.default"),
        (F::Others, "none") => others_label(jq_show::OthersAction::None),
        (F::Others, "fade") => others_label(jq_show::OthersAction::FadeOut),
        (F::Others, "duck") => others_label(jq_show::OthersAction::Duck),
        (F::OthersMode, "static") => t!("others_group.mode_static"),
        (F::OthersMode, "level") => t!("others_group.mode_level"),
        (F::OthersScope, "all") => t!("options.others_scope.all"),
        (F::OthersScope, "bus") => t!("options.others_scope.bus"),
        (F::OthersScope, "board") => t!("options.others_scope.board"),
        (F::StartFade, "here") => t!("effect.start_fade.here"),
        (F::StartFade, "file") => t!("effect.start_fade.file"),
        (F::Shuffle, "start") => t!("options.shuffle.per_start"),
        (F::Shuffle, "pass") => t!("options.shuffle.per_pass"),
        (F::Targets, "previous") => t!("target_mode.previous"),
        (F::Targets, "all") => t!("target_mode.all"),
        (F::Targets, "bus") => t!("target_mode.bus"),
        (F::Targets, "bus-fader") => t!("target_mode.bus_fader"),
        (F::Targets, "bus-effects") => t!("target_mode.bus_effects"),
        (F::Action, "fade-out") => t!("options.volume_action.fade_out"),
        (F::Action, "fade-to") => t!("options.volume_action.fade_to"),
        (F::Action, "fade-by") => t!("options.volume_action.fade_by"),
        (F::Action, "set") => t!("options.change.to_value"),
        (F::Action, "step") => t!("options.change.by_step"),
        (F::Action, "move") => t!("goto_fields.select_only"),
        (F::Action, "go") => t!("goto_fields.select_start"),
        (F::Action, "start") => t!("effect.start"),
        (F::Action, "stop") => t!("effect.stop"),
        (F::Action, "pause") => t!("options.pause_action.pause"),
        (F::Action, "resume") => t!("options.pause_action.resume"),
        (F::Action, "toggle") => t!("options.pause_action.toggle"),
        (F::Action, "reset") => t!("stopwatch_action.reset"),
        (F::Action, "restart") => t!("stopwatch_action.restart"),
        (F::Exit, "loop-end") => t!("options.exit_mode.loop_end"),
        (F::Exit, "mark") => t!("options.exit_mode.next_mark"),
        (F::Exit, "now") => t!("options.exit_mode.immediate"),
        (F::ExitLevel, "innermost") => t!("options.exit_level.innermost"),
        (F::ExitLevel, "all") => t!("options.exit_level.all"),
        (F::Timecode, "time-of-day") => t!("timecode.time_of_day"),
        (F::TimecodePass, "jump-back") => t!("timecode.jump_back"),
        (F::TimecodePass, "run-on") => t!("timecode.run_on"),
        (F::GroupMode, "all") => t!("options.group_mode.all"),
        (F::GroupMode, "sequence") => t!("options.group_mode.sequence"),
        (F::Type, "start") => t!("control.start_stop"),
        (F::Type, "pause") => t!("control.pause"),
        (F::Type, "volume") => t!("control.volume"),
        (F::Type, "pan") => t!("control.pan"),
        (F::Type, "rate") => t!("control.rate"),
        (F::Type, "position") => t!("control.position"),
        (F::Type, "exit-loop") => t!("control.exit_loop"),
        (F::Type, "reset") => t!("control.reset"),
        (F::Type, "stopwatch") => t!("control.stopwatch"),
        (F::Type, "effects") => t!("control.effect"),
        (F::Volume | F::Bus | F::Effect(..), "-inf") | (F::Parts, "silence") => t!("command.choice.silence"),
        (F::Parts, "reversed") => t!("command.choice.reversed"),
        (F::Parts, "x") => t!("command.choice.times"),
        // Of an item, or of a volume cue.
        (F::Volume, "none") => t!("command.choice.no_level"),
        (F::Pan, "left") => t!("command.choice.left"),
        (F::Pan, "center") => t!("command.choice.center"),
        (F::Pan, "right") => t!("command.choice.right"),
        (_, "on") => t!("command.choice.on"),
        (_, "off") => t!("options.off"),
        (_, "toggle") => t!("command.choice.toggle"),
        (_, "none") => t!("command.choice.none"),
        (_, "forever") => t!("command.choice.forever"),
        (_, word) => word.to_owned(),
    }
}

/// The shape of a band by its word.
fn shape_label(word: &str) -> String {
    use jq_show::BandShape as Shape;
    values::shape_label(match word {
        "low-cut" => Shape::LowCut,
        "low-shelf" => Shape::LowShelf,
        "notch" => Shape::Notch,
        "high-shelf" => Shape::HighShelf,
        "high-cut" => Shape::HighCut,
        _ => Shape::Bell,
    })
}

/// What is put into a chain of effects, or taken out of it.
fn chain_part_text(part: &ChainPart) -> String {
    match part {
        ChainPart::Effect(effect) => effect_name(*effect),
        ChainPart::Ready(key) => preset_label(key),
        ChainPart::Own { name, .. } => t!("cue.quoted", title = name),
    }
}

/// A part a sound cue plays: a range of the file, how often it plays, or silence.
fn part_text(part: &Material) -> String {
    match *part {
        Material::Silence { silence } => t!("command.part.silence", time = secs_text(silence)),
        Material::File { from, to, times, reversed, .. } => {
            let range = format!("{}–{}", secs_text(from), secs_text(to));
            let range = if reversed { t!("command.part.reversed", range = range) } else { range };
            if times > 1 { format!("{range} \u{d7}{times}") } else { range }
        }
    }
}

/// Where a jump goes.
fn leap_text(leap: Leap) -> String {
    match leap {
        Leap::To(secs) => t!("command.jump.to", time = secs_text(secs)),
        Leap::By(secs) => t!("command.jump.by", step = step_secs(secs)),
        Leap::Mark(mark) => t!("command.jump.mark", mark = mark),
        Leap::NextMark => t!("command.jump.next_mark"),
        Leap::PreviousMark => t!("command.jump.previous_mark"),
        Leap::End => t!("command.jump.end"),
        Leap::NextItem => t!("command.jump.next_item"),
    }
}

/// A bus a cue goes to, and its level there unless that is 0 dB or not said; a step always.
fn send_text(send: &SendTo) -> String {
    let name = t!("cue.quoted", title = send.name);
    if send.step {
        let step = step_text(Field::Bus, send.level_db.unwrap_or_default());
        return t!("command.send_by", bus = name, step = step);
    }
    match send.level_db.filter(|level| *level != 0.0) {
        Some(level) => t!("command.send", bus = name, level = value_text(Field::Bus, level)),
        None => name,
    }
}

/// What `field` is or is set to; `None` where there is nothing to say ([`Given::Unset`]).
fn given_text(field: Field, given: &Given, before: &Before, show: &ShowModel) -> Option<String> {
    let quoted = |text: &str| t!("cue.quoted", title = text);
    let list = |texts: Vec<String>| texts.join(", ");
    Some(match given {
        Given::Word("none") if field == Field::Volume => t!("command.not_faded"),
        Given::Word(word) => choice_text(field, word),
        Given::By("start", secs) => t!("command.follow.after_start", time = secs_text(*secs)),
        Given::By(_, secs) if *secs < 0.0 => t!("command.follow.before_end", time = secs_text(-secs)),
        Given::By(_, secs) => t!("command.follow.after_end", time = secs_text(*secs)),
        Given::Number(value) => value_text(field, *value),
        Given::Step(step) => step_text(field, *step),
        Given::Toggle => t!("command.choice.toggle"),
        Given::Times(times) => list(times.iter().copied().map(secs_text).collect()),
        Given::Ranges(ranges) => {
            list(ranges.iter().map(|(from, to)| format!("{}–{}", secs_text(*from), secs_text(*to))).collect())
        }
        Given::Parts(parts) => list(parts.iter().map(part_text).collect()),
        Given::Text(text)
            if matches!(field, Field::Title | Field::Notes | Field::Script | Field::FlagNote) =>
        {
            quoted(text)
        }
        Given::Text(text) => text.clone(),
        Given::Texts(texts) => texts.join(" + "),
        Given::Jump(leap) => leap_text(*leap),
        Given::Curve { domain, shape, preset } => {
            let level = domain.is_some();
            let domain = domain.unwrap_or(FadeDomain::Amplitude);
            curve_text(&FadeCurve { domain, shape: shape.clone(), preset: preset.clone() }, level)
        }
        Given::Name(name) | Given::Named { name, .. } if field == Field::Targets => {
            t!("command.targets.bus", bus = name)
        }
        Given::Name(name) | Given::Named { name, .. } => quoted(name),
        Given::FaderName(name) | Given::Fader { name, .. } => t!("command.targets.bus_fader", bus = name),
        Given::BusEffectsName(name) | Given::BusEffects { name, .. } => {
            t!("command.targets.bus_effects", bus = name)
        }
        Given::Chain(parts) => list(parts.iter().map(chain_part_text).collect()),
        // The dot would be taken for the one before what else is said of the line.
        Given::Effects(effects) => list(effects.iter().map(|own| effect_label(own.kind.of())).collect()),
        Given::Sends(sends) => list(sends.iter().map(send_text).collect()),
        Given::Cues(cues) => cues_text(cues, before, show),
        Given::Among { add, those } => {
            let sign = if *add { "+" } else { "\u{2212}" };
            format!("{sign} {}", given_text(field, those, before, show)?)
        }
        Given::Picked(_) | Given::Unset => return None,
    })
}

/// What a step or a value of what plays comes to from `from`, within what it can be: levels within `limits`.
fn reached(field: Field, from: f64, to: &Given, limits: LevelLimits) -> Option<f64> {
    let to = match to {
        Given::Number(to) => *to,
        Given::Step(step) if field == Field::Volume => from.max(limits.min_db) + step,
        // (From silence, which is the lowest a range can be.)
        Given::Step(step) if matches!(field, Field::Effect(..)) => {
            field.range().map_or(from, |(min, _)| from.max(min)) + step
        }
        Given::Step(step) => from + step,
        _ => return None,
    };
    Some(match field {
        Field::Volume if to <= limits.min_db => f64::NEG_INFINITY,
        Field::Volume => to.min(limits.max_db),
        Field::Pan => to.clamp(-100.0, 100.0),
        Field::Rate => to.clamp(RATE_MIN, RATE_MAX),
        Field::Transpose => to.clamp(-TRANSPOSE_MAX, TRANSPOSE_MAX),
        Field::Effect(..) => field.range().map_or(to, |(min, max)| to.clamp(min, max)),
        _ => to,
    })
}

/// "Level −8.0 dB → +5.0 dB", or where the cues differ "Level to +5.0 dB" and "Level by +3.0 dB". `live`: what it is
/// while it plays, if that is changed, which goes within `limits`.
fn change_text(
    change: &Change,
    live: Option<&Given>,
    limits: LevelLimits,
    before: &Before,
    show: &ShowModel,
) -> String {
    let field = change.setting.field;
    let name = field_text(field);
    let text = |given: &Given| given_text(field, given, before, show);
    let (from, to) = match live {
        Some(Given::Number(from)) => {
            (live.and_then(text), reached(field, *from, &change.setting.to, limits).map(Given::Number))
        }
        Some(Given::Word(now)) if change.setting.to == Given::Toggle => {
            (live.and_then(text), Some(Given::Word(if *now == "on" { "off" } else { "on" })))
        }
        Some(_) => (live.and_then(text), Some(change.setting.to.clone())),
        None => (change.from.as_ref().and_then(text), change.to.clone()),
    };
    match (from, to.as_ref().and_then(text), &change.setting.to) {
        (Some(from), Some(to), _) if from == to => t!("command.already", name = name, to = to),
        (Some(from), Some(to), _) => t!("command.from_to", name = name, from = from, to = to),
        (None, _, Given::Step(step)) => t!("command.by", name = name, step = step_text(field, *step)),
        (None, Some(to), _) => t!("command.to", name = name, to = to),
        (_, None, to) => t!("command.to", name = name, to = text(to).unwrap_or_default()),
    }
}

/// What `edit` (of the command `key`) does; `None`: its command's text says it.
fn edit_text(edit: &Edit, key: &str, before: &Before, show: &ShowModel) -> Option<String> {
    let cue = |id: CueId| cues_text(&[id], before, show);
    Some(match edit {
        Edit::Link { source } => t!("command.linked", cue = cue(*source)),
        Edit::Undo(count) if *count != 1 => t!("command.undo", count = *count),
        Edit::Redo(count) if *count != 1 => t!("command.redo", count = *count),
        Edit::Move { beside, after: true, .. } => t!("command.after", cue = cue(*beside)),
        Edit::Move { beside, .. } => t!("command.before", cue = cue(*beside)),
        Edit::Modes(steps) => {
            let step = |step: &ModeStep| {
                about(match step {
                    ModeStep::Show(true) => "mode.show",
                    ModeStep::Show(false) => "mode.edit",
                    ModeStep::Locked(true) => "locked.on",
                    ModeStep::Locked(false) => "locked.off",
                })
            };
            steps.iter().map(step).collect::<Vec<_>>().join(", ")
        }
        Edit::Ui(Ui::Panel(panel, _)) => format!("{}: {}", about(key), panel_text(*panel)),
        edit => {
            let spot = edit.spot()?;
            let (what, cue) = (about(key), cue(spot.beside));
            if spot.after {
                t!("command.new_after", what = what, cue = cue)
            } else {
                t!("command.new_before", what = what, cue = cue)
            }
        }
    })
}

fn panel_text(panel: ControlAction) -> String {
    PanelId::ALL.into_iter().find(|id| id.toggle() == panel).map(PanelId::title).unwrap_or_default()
}

/// What `plan` does, in one sentence, with what it leaves out.
pub fn plan_text(plan: &Plan, before: &Before, show: &ShowModel) -> String {
    let cues = |ids: &[CueId]| cues_text(ids, before, show);
    let edit =
        plan.edit.as_ref().and_then(|edit| edit_text(edit, plan.key.unwrap_or_default(), before, show));
    let limits = show.view.show.level_limits;
    let limits = if plan.bus.is_some() { limits.of_busses() } else { limits };
    let changes = plan.changes.iter().enumerate().map(|(i, change)| {
        change_text(change, before.live.get(i).and_then(Option::as_ref), limits, before, show)
    });
    let what = match (plan.key, plan.jump) {
        _ if !plan.changes.is_empty() => changes.collect::<Vec<_>>().join(", "),
        (_, Some(leap)) => t!("command.jump", to = leap_text(leap)),
        // What it comes to.
        (Some("mute.toggle"), None) => about(if before.muted { "mute.off" } else { "mute.on" }),
        (Some(key), None) => edit.unwrap_or_else(|| about(key)),
        (None, None) => t!("command.osc"),
    };
    let bus = plan.bus.as_ref().map(bus_text);
    let whom = [(!plan.cues.is_empty()).then(|| cues(&plan.cues)), bus, items_text(&plan.items)];
    let whom: Vec<String> = whom.into_iter().flatten().collect();
    let mut parts = vec![if whom.is_empty() {
        what
    } else {
        t!("command.with_cues", cues = whom.join(", "), what = what)
    }];
    if let Some(at) = plan.at {
        parts.push(t!("command.at", time = secs_text(at)));
    }
    if let Some(secs) = plan.over {
        parts.push(t!("command.over", time = secs_text(secs)));
    }
    if let Some(max) = plan.limited {
        parts.push(t!("command.limited", max = unbroken(db(Some(max)))));
    }
    if plan.edits {
        parts.push(t!("command.edits"));
    } else if !plan.changes.is_empty() {
        parts.push(t!("command.only_plays"));
    }
    if !plan.skipped.is_empty() {
        let cues = cues(&plan.skipped);
        // What plays needs them to run, what edits a cue of the right kind.
        parts.push(if plan.edit.is_some() {
            t!("command.left_out", cues = cues)
        } else {
            t!("command.skipped_not_running", cues = cues)
        });
    }
    if !plan.silent.is_empty() {
        parts.push(t!("command.skipped_silent", cues = cues(&plan.silent)));
    }
    if !plan.unfit.is_empty() {
        parts.push(t!("command.left_out", cues = cues(&plan.unfit)));
    }
    for change in plan.changes.iter().filter(|change| !change.skipped.is_empty()) {
        let (name, cues) = (field_text(change.setting.field), cues(&change.skipped));
        parts.push(t!("command.left_out_of", name = name, cues = cues));
    }
    parts.join(" · ")
}

/// What was done.
pub fn entry_text(entry: &Entry, show: &ShowModel) -> String {
    if entry.done.locked_out {
        return t!("command.locked_out");
    }
    plan_text(&entry.done.plan, &entry.before, show)
}

/// What the property whose value is being typed is now.
pub fn present_text(present: &Present, show: &ShowModel, state: &RunState) -> String {
    let before = Before::default();
    let field = present.field;
    let live =
        present.live.then(|| playing(field, &present.cues, present.bus.as_ref(), show, state)).flatten();
    let now = if present.live { live.as_ref() } else { present.now.as_ref() };
    let now = now.and_then(|now| given_text(field, now, &before, show));
    let whom = present.bus.as_ref().map_or_else(|| cues_text(&present.cues, &before, show), bus_text);
    let whom = [Some(whom), items_text(&present.items)];
    let cues = whom.into_iter().flatten().collect::<Vec<_>>().join(", ");
    let what = match now {
        Some(now) => t!("command.now", name = field_text(field), now = now),
        None => t!("command.now_differs", name = field_text(field)),
    };
    t!("command.with_cues", cues = cues, what = what)
}

/// The commands `help` lists: how each is typed, and what it does.
pub fn help_rows(word: Option<&str>) -> Vec<(String, String)> {
    fn typed(pieces: &[Piece]) -> String {
        let piece = |piece: &Piece| match piece {
            Piece::Word(word) => (*word).to_owned(),
            Piece::Value(expects) => slot_text(*expects),
            Piece::Maybe(pieces) => format!("[{}]", typed(pieces)),
        };
        pieces.iter().map(piece).collect::<Vec<_>>().join(" ")
    }
    let does = |of| match of {
        About::Key(key) => about(key),
        About::Field(field) => field_text(field),
    };
    help(word).into_iter().map(|(pieces, of)| (typed(&pieces), does(of))).collect()
}

/// What stands in a command's place for `expects` when it is shown how it is typed: words of the commands as they are,
/// the rest in angle brackets.
fn slot_text(expects: Expect) -> String {
    let secs = || format!("<{}>", t!("command.slot.secs"));
    let number = || format!("<{}>", t!("command.slot.number"));
    let name = || format!("\"{}\"", t!("command.slot.name"));
    let text = || format!("\"{}\"", t!("command.slot.text"));
    let cue = || format!("<{}>", t!("command.slot.cue"));
    match expects {
        Expect::Action | Expect::Topic => format!("<{}>", t!("command.slot.word")),
        Expect::Cue => cue(),
        Expect::Item | Expect::Mark | Expect::Count | Expect::Band | Expect::Step(_) => number(),
        Expect::Place => format!("after|before [cue {}]", cue()),
        Expect::ItemPlace => format!("after|before item {}", number()),
        Expect::Property => format!("<{}>", t!("command.slot.property")),
        Expect::AnyValue => format!("<{}>", t!("command.slot.value")),
        Expect::Time => secs(),
        Expect::Jump => format!("to|by {}", secs()),
        Expect::Flag => format!("on|off|toggle|{}", text()),
        Expect::Mode => "mode show|edit|toggle, locked on|off|toggle".to_owned(),
        Expect::Bus | Expect::Watch => name(),
        Expect::SendLevel => "<dB>".to_owned(),
        Expect::Mute => "on|off|toggle".to_owned(),
        Expect::Page => format!("{}|next|previous", number()),
        Expect::Panel => format!("<{}>", t!("command.slot.panel")),
        Expect::Type => format!("<{}>", t!("command.slot.type")),
        Expect::Value(field) => match field.kind() {
            Kind::Switch => "on|off|toggle".to_owned(),
            Kind::Count => format!("{}|off|forever", number()),
            Kind::Words(words) => words.join("|"),
            Kind::Number => number(),
            Kind::Text | Kind::Texts => text(),
            Kind::Name => name(),
            Kind::Sends => format!("{} [at <dB>]|none", name()),
            Kind::Time if field == Field::Duration => format!("{}|forever", secs()),
            Kind::Pan => "-100…100".to_owned(),
            Kind::Decibels => "<dB>".to_owned(),
            Kind::Percent => "<%>".to_owned(),
            Kind::Frequency => "<Hz>".to_owned(),
            Kind::Bits => "<bit>".to_owned(),
            Kind::Factor => number(),
            Kind::Chain => {
                let kinds = EffectType::ALL.iter().map(|kind| kind.name());
                let words: Vec<_> = kinds.chain(READY.iter().map(|(word, _)| *word)).collect();
                format!("{}|{}", words.join("|"), name())
            }
            Kind::Semitones => format!("<{}>", t!("command.slot.semitones")),
            Kind::Time | Kind::SignedTime | Kind::Times => secs(),
            Kind::Color => "#rrggbb".to_owned(),
            Kind::Timecode => "<hh:mm:ss:ff>|time-of-day|none".to_owned(),
            Kind::Ranges => format!("{0} thru {0}", secs()),
            Kind::Parts => format!("{0} thru {0} [x<{1}>]|silence {0}", secs(), t!("command.slot.number")),
            Kind::Targets => {
                format!("previous|all|bus {0}|bus-fader {0}|bus-effects {0}|cue {1}", name(), cue())
            }
            Kind::Jump => format!("to|by {}", secs()),
            Kind::Follow => "start|end|fade-in|fade-out|loop-exit|on|off".to_owned(),
            Kind::Curve => format!("[fader|db|amplitude] linear|s-curve|ease-in|ease-out|{}", name()),
            Kind::Nothing => "none".to_owned(),
        },
    }
}

/// What has to be typed.
pub fn expect_text(expects: Expect) -> String {
    match expects {
        Expect::Action => t!("command.expect.action"),
        Expect::Cue => t!("command.expect.cue"),
        Expect::Item => t!("command.expect.item"),
        Expect::Place => t!("command.expect.place"),
        Expect::ItemPlace => t!("command.expect.item_place"),
        Expect::Property => t!("command.expect.property"),
        Expect::AnyValue => t!("command.expect.value"),
        Expect::Value(field) => value_expects(field),
        Expect::Step(_) => t!("command.expect.step"),
        Expect::Time => t!("command.expect.time"),
        Expect::Jump => t!("command.expect.jump"),
        Expect::Mark => t!("command.expect.mark"),
        Expect::Flag => t!("command.expect.flag"),
        Expect::Mode => t!("command.expect.mode"),
        Expect::Bus => t!("command.expect.bus"),
        Expect::SendLevel => t!("command.expect.send_level"),
        Expect::Mute => t!("command.expect.words", words = "on, off, toggle"),
        Expect::Watch => t!("command.expect.watch"),
        Expect::Page => t!("command.expect.page"),
        Expect::Panel => t!("command.expect.panel"),
        Expect::Band => t!("command.expect.band", max = jq_show::MAX_BANDS),
        Expect::Type => t!("command.expect.type"),
        Expect::Count => t!("command.expect.count"),
        Expect::Topic => t!("command.expect.topic"),
    }
}

/// What can be typed for `field`.
fn value_expects(field: Field) -> String {
    let words = |words: &[&str]| t!("command.expect.words", words = words.join(", "));
    if let Field::Effect(_, EffectPart::Value(_)) = field
        && let Some((min, max)) = field.range()
    {
        let text = |value| value_text(field, value);
        return t!("command.expect.effect_value", min = text(min), max = text(max));
    }
    if let Field::Effect(_, EffectPart::Whole) = field {
        return t!("command.expect.effect_switch");
    }
    let what = match field.kind() {
        Kind::Switch => words(&["on", "off", "toggle"]),
        Kind::Count => t!("command.expect.times_or_forever"),
        Kind::Words(all) => words(all),
        Kind::Number => t!("command.expect.number"),
        Kind::Text if field == Field::Midi => t!("command.expect.midi"),
        Kind::Text => t!("command.expect.text"),
        Kind::Texts => t!("command.expect.messages"),
        Kind::Name => match field {
            Field::Device => t!("command.expect.device"),
            Field::Input => t!("command.expect.input"),
            Field::Effect(..) => t!("command.expect.bus"),
            _ => t!("command.expect.watch"),
        },
        Kind::Sends => t!("command.expect.sends"),
        Kind::Pan => t!("command.expect.pan"),
        Kind::Decibels => t!("command.expect.decibels"),
        Kind::Percent => t!("command.expect.percent"),
        // Only values of effects are such.
        Kind::Frequency | Kind::Bits | Kind::Factor => t!("command.expect.value"),
        Kind::Chain => t!("command.expect.chain"),
        Kind::Semitones => t!("command.expect.semitones"),
        // Which of them can have no time or no end depends on the cue.
        Kind::Time if field == Field::Duration => return t!("command.expect.duration"),
        Kind::Time => t!("command.expect.secs"),
        Kind::SignedTime => t!("command.expect.signed"),
        Kind::Color => t!("command.expect.color"),
        // Whether it can be the time of day or none depends on the cue.
        Kind::Timecode => return t!("command.expect.timecode"),
        Kind::Times => t!("command.expect.times"),
        Kind::Ranges => t!("command.expect.ranges"),
        Kind::Parts => t!("command.expect.parts"),
        Kind::Targets => t!("command.expect.targets"),
        Kind::Jump => t!("command.expect.jump"),
        Kind::Follow => t!("command.expect.follow"),
        Kind::Curve => t!("command.expect.curve"),
        Kind::Nothing => return t!("command.expect.nothing"),
    };
    if field.empties() { t!("command.expect.or_none", what = what) } else { what }
}

/// Why a line does nothing.
pub fn failure_text(failure: &Failure, show: &ShowModel) -> String {
    let problem = match failure {
        Failure::Problem(problem) => problem,
        Failure::Refused(error) => return error_text(error),
    };
    match problem {
        Problem::Incomplete { expects } => t!("command.incomplete", expects = expect_text(*expects)),
        Problem::Unknown { word, similar: Some(similar) } => {
            t!("command.unknown_similar", word = word, similar = similar)
        }
        Problem::Unknown { word, similar: None } => t!("command.unknown", word = word),
        Problem::Value { word, expects } => {
            t!("command.bad_value", word = word, expects = expect_text(*expects))
        }
        Problem::Unexpected { word } => t!("command.unexpected", word = word),
        Problem::WithoutCue { verb } => t!("command.without_cue", verb = verb),
        Problem::NeedsCue { word } => t!("command.needs_cue", word = word),
        Problem::CueTwice => t!("command.cue_twice"),
        Problem::StandsAlone { word } => t!("command.stands_alone", word = word),
        Problem::Quotes { word } => t!("command.quotes", word = word),
        Problem::Twice { name } => t!("command.twice", name = name),
        Problem::VerbAgain { verb } => t!("command.verb_again", verb = verb),
        Problem::AndCommands => t!("command.and_commands"),
        Problem::OverLast => t!("command.over_last"),
        Problem::SetOver => t!("command.set_over"),
        Problem::StepSign { down } => {
            t!(
                "command.step_sign",
                sign = if *down { "-" } else { "+" },
                step = if *down { "-3" } else { "3" }
            )
        }
        Problem::BelowZero => t!("command.below_zero"),
        Problem::TooLong => t!("command.too_long"),
        Problem::BeforeStart => t!("command.before_start"),
        Problem::NoTrigger => t!("command.no_trigger", expects = t!("command.expect.midi")),
        Problem::Bounds { field, min, max } => {
            // As they are typed.
            let of_steps = *field == Field::Bus && *max > BusSend::MAX_DB;
            let typed = |value: f64| match field.kind() {
                Kind::Pan => number(value, None),
                Kind::Sends if of_steps => step_text(*field, value),
                _ => value_text(*field, value),
            };
            let name = match field {
                Field::Bus if of_steps => t!("command.send_step"),
                Field::Bus => t!("command.send_level"),
                field => field_text(*field),
            };
            t!("command.range", name = name, min = typed(*min), max = typed(*max))
        }
        Problem::NoCue { name } => t!("command.no_cue", name = name),
        Problem::Several { name, typed } => t!("command.several", name = name, typed = typed),
        Problem::NoCurve { name } => t!("command.no_curve", name = name),
        Problem::SeveralCurves { name, typed } => t!("command.several_curves", name = name, typed = typed),
        Problem::NoChain { name } => t!("command.no_chain", name = name),
        Problem::SeveralChains { name, typed } => t!("command.several_chains", name = name, typed = typed),
        Problem::TooManyEffects { max } => t!("command.too_many_effects", max = max),
        Problem::BusHasNot { field } => t!("command.bus_has_not", name = field_text(*field)),
        Problem::AnotherCue { word } => t!("command.another_cue", word = word),
        Problem::NoneSelected => t!("command.none_selected"),
        Problem::NoPlayhead => t!("command.no_playhead"),
        Problem::NoneRuns => t!("command.none_runs"),
        Problem::NotListed { name } => t!("command.not_listed", name = name),
        Problem::OneCue { count } => t!("command.one_cue", count = count),
        Problem::OneItem { count } => t!("command.one_item", count = count),
        Problem::NoItem { item, count } => t!("command.no_item", item = item, count = count),
        Problem::NotRunning { cues } => {
            t!("command.not_running", cues = cues_text(cues, &Before::default(), show))
        }
        Problem::NoLevel => t!("command.no_level"),
        Problem::NotTheirs => t!("command.not_theirs"),
        Problem::NoneHas { field } => t!("command.none_has", name = field_text(*field)),
        Problem::CannotBe { field } => t!("command.cannot_be", name = field_text(*field)),
        Problem::NotAmong { field } => t!("command.not_among", name = field_text(*field)),
        Problem::NoTarget => t!("command.no_target"),
        Problem::NoMessage => t!("command.no_message"),
        Problem::NoFader => t!("command.no_fader"),
        Problem::LastBus => t!("command.last_bus"),
        Problem::FadesNothing => t!("command.fades_nothing"),
        Problem::NoBus { name } => t!("command.no_bus", name = name),
        Problem::NoInput { name } => t!("command.no_input", name = name),
        Problem::NoDevice { name } => t!("command.no_device", name = name),
        Problem::NoStopwatch { name } => t!("command.no_stopwatch", name = name),
        Problem::NoPage { name } => t!("command.no_page", name = name),
        Problem::ClipboardEmpty => t!("command.clipboard_empty"),
        Problem::ShowMode => t!("command.show_mode"),
        Problem::ModeLocked => t!("command.mode_locked"),
        Problem::Apart { from, to } => t!("command.apart", from = from, to = to),
        Problem::InGroup { name } => t!("command.in_group", name = name),
        Problem::NoneLeft => t!("command.none_left"),
        Problem::NumberTaken { number } => t!("command.number_taken", number = number),
        Problem::MoveItself => t!("command.move_itself"),
        Problem::OwnCue => t!("command.own_cue"),
        Problem::NothingToUndo => t!("command.nothing_to_undo"),
        Problem::NothingToRedo => t!("command.nothing_to_redo"),
        Problem::Osc { address } => t!("command.osc_nothing", address = address),
    }
}

/// What a suggestion stands for.
pub fn meaning_text(meaning: &Meaning, show: &ShowModel, state: &RunState) -> String {
    match meaning {
        Meaning::Word(key) => about(key),
        Meaning::Field(field) => field_text(*field),
        Meaning::Choice(field, word) => choice_text(*field, word),
        Meaning::Current => t!("command.current"),
        Meaning::Cue(id) => {
            let Some(cue) = show.cue(*id) else { return String::new() };
            let title = if cue.title.is_empty() { t!("cue.untitled") } else { cue.title.clone() };
            if super::runs(show, state, *id) { t!("command.running", title = title) } else { title }
        }
        Meaning::Named(cues) => cues_text(cues, &Before::default(), show),
        Meaning::Item(file) => file.clone(),
        Meaning::Watch => t!("stopwatches.watch"),
        Meaning::Page => t!("command.page"),
        Meaning::Bus => t!("field.bus"),
        Meaning::Input => t!("command.field.input"),
        Meaning::Device => t!("command.field.device"),
        Meaning::Curve(library) => t!("command.curve_of", library = library),
        Meaning::Chain(library) => t!("command.chain_of", library = library),
        Meaning::Panel(panel) => panel_text(*panel),
    }
}
