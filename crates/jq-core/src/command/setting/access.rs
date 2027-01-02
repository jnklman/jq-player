//! Where a cue has each property ([`access`], which both reads and writes, so that the two cannot drift apart; [`of_item`] does
//! the same for what an item of a playlist has of its own).

use std::ops::RangeInclusive;

use jq_show::{
    Address, AllKeyword, BusSend, Cue, CueId, CueKind, DuckKey, ExitLoop, FadeCurve, FadeCurves, FadeDomain,
    FadeShape, Follow, FollowKind, FollowWhen, ItemOverrides, LevelLimits, LiveCue, Material, MidiMessage,
    MidiTrigger, OscArg, OscMessage, OthersAction, Part, PlaylistCue, PlaylistItem, PositionTo,
    PreviousKeyword, RATE_STEP_MAX, Repeat, SILENCE_DB, SecondTrigger, Show, SoundCue, SoundTimecode,
    StartStopAction, TargetMode, Targets, TimecodeCue, TimecodeStart, Vamp, VolumeAction, VolumeCue,
    tidy_marks,
};
use rosc::OscType;

use super::effects::{chain, held, part_of};
use super::settle::shared;
use super::{
    DUCK_MODES, EXITS, FADES, Field, GO_TOS, Given, LEVELS, Leap, Lengths, MODES, MSC, ON_OFF, ON_PASS,
    OTHERS, PAUSES, PLAYLIST_LOOPS, SCOPES, SECOND, SHUFFLES, START_FADES, STARTS, STEPS, SendTo,
    TIME_OF_DAY, TYPES, WATCHES, Words,
};
use crate::command::MAX_SECS;
use crate::command::parse::{Token, tokens};
use crate::osc;

pub(super) fn on_off(on: bool) -> Given {
    Given::Word(if on { "on" } else { "off" })
}

/// The curve of a fade of levels as `to` says it. Without a domain, linear and the S-curve are in amplitude (what these
/// words have always meant), the others in dB.
fn curve_of(to: &Given) -> Option<FadeCurve> {
    let Given::Curve { domain, shape, preset } = to else { return None };
    let own = match shape {
        FadeShape::Linear | FadeShape::SCurve => FadeDomain::Amplitude,
        _ => FadeDomain::Decibel,
    };
    Some(FadeCurve { domain: domain.unwrap_or(own), shape: shape.clone(), preset: preset.clone() })
}

fn curve_given(curve: &FadeCurve) -> Given {
    let FadeCurve { domain, shape, preset } = curve.clone();
    Given::Curve { domain: Some(domain), shape, preset }
}

/// The curve of a fade of levels, read or set.
fn level_curve(slot: &mut FadeCurve, to: Option<&Given>) -> Option<Given> {
    if let Some(to) = to {
        *slot = curve_of(to)?;
    }
    Some(curve_given(slot))
}

/// The curve of a pan or rate cue, which has a shape only; of a library's curve it takes that.
fn plain_curve(slot: &mut FadeCurve, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(
            Given::Curve { domain: None, shape, preset }
            | Given::Curve { shape, preset: preset @ Some(_), .. },
        ) if *shape != FadeShape::SlowTop => {
            *slot = FadeCurve { domain: FadeDomain::Amplitude, shape: shape.clone(), preset: preset.clone() };
        }
        Some(_) => return None,
    }
    Some(Given::Curve { domain: None, shape: slot.shape.clone(), preset: slot.preset.clone() })
}

/// The curves of a cue's fade-in and fade-out: one of them, or both at once ([`Field::Curve`]).
fn fade_curves(curves: &mut FadeCurves, field: Field, to: Option<&Given>) -> Option<Given> {
    match field {
        Field::FadeInCurve => level_curve(&mut curves.fade_in, to),
        Field::FadeOutCurve => level_curve(&mut curves.fade_out, to),
        _ => {
            if let Some(to) = to {
                *curves = FadeCurves::both(curve_of(to)?);
            }
            let slow = FadeCurve { shape: FadeShape::SlowTop, ..curves.fade_in.clone() };
            let one = [curves.fade_in.clone(), slow]
                .into_iter()
                .find(|curve| FadeCurves::both(curve.clone()) == *curves);
            Some(one.map_or(Given::Unset, |curve| curve_given(&curve)))
        }
    }
}

pub(super) fn devices(show: &Show) -> impl Iterator<Item = (&String, &String)> {
    show.devices.iter().map(|device| (&device.id, &device.name))
}

pub(super) fn stopwatches(show: &Show) -> impl Iterator<Item = (&String, &String)> {
    show.stopwatches.iter().map(|watch| (&watch.id, &watch.name))
}

/// One of the values of `all`, read or set.
pub(super) fn choice<T: Copy + PartialEq>(slot: &mut T, all: Words<T>, to: Option<&Given>) -> Option<Given> {
    if let Some(to) = to {
        let Given::Word(to) = to else { return None };
        *slot = all.iter().find(|(word, _)| word == to)?.1;
    }
    let now = all.iter().find(|(_, value)| value == slot);
    Some(now.map_or(Given::Unset, |(word, _)| Given::Word(word)))
}

/// Adds `those` to `list` (what is in it already stays once) or takes them out; `None` if none of them is in it.
pub(super) fn among<T: Clone>(
    list: &mut Vec<T>,
    those: &[T],
    add: bool,
    same: impl Fn(&T, &T) -> bool,
) -> Option<()> {
    if add {
        for one in those {
            if !list.iter().any(|other| same(one, other)) {
                list.push(one.clone());
            }
        }
        return Some(());
    }
    let before = list.len();
    list.retain(|one| !those.iter().any(|other| same(one, other)));
    (list.len() < before).then_some(())
}

/// To the microsecond: steps of 0.1 add up to what they look like.
fn tidy(number: f64) -> f64 {
    (number * 1e6).round() / 1e6
}

/// A number, read or set; `scale`: how much of what is typed one of what is kept is.
pub(super) fn amount(
    slot: &mut f64,
    (min, max): (f64, f64),
    scale: f64,
    to: Option<&Given>,
) -> Option<Given> {
    let now = tidy(*slot * scale);
    let new = match to {
        None => return Some(Given::Number(now)),
        Some(Given::Number(value)) => *value,
        Some(Given::Step(step)) => tidy(now + step),
        Some(_) => return None,
    };
    let new = new.clamp(min, max);
    *slot = if scale == 1.0 { new } else { tidy(new / scale) };
    Some(Given::Number(new))
}

/// Seconds, not below 0.
pub(super) fn time(slot: &mut f64, to: Option<&Given>) -> Option<Given> {
    amount(slot, (0.0, MAX_SECS), 1.0, to)
}

/// A number of a field that has a [`Field::range`].
fn ranged(slot: &mut f64, field: Field, to: Option<&Given>) -> Option<Given> {
    let scale = match field {
        Field::Pan => 100.0,
        // Kept in milliseconds.
        Field::Crossfade => 0.001,
        _ => 1.0,
    };
    amount(slot, field.range()?, scale, to)
}

/// A level: at the show's minimum and below it silence, from which a step starts at the minimum.
pub(super) fn level(slot: &mut f64, limits: LevelLimits, to: Option<&Given>) -> Option<Given> {
    let new = match to {
        None => None,
        Some(Given::Number(db)) => Some(*db),
        Some(Given::Step(step)) => Some(tidy(slot.max(limits.min_db) + step)),
        Some(_) => return None,
    };
    if let Some(new) = new {
        *slot = if new <= limits.min_db { SILENCE_DB } else { new.min(limits.max_db) };
    }
    Some(Given::Number(if *slot <= limits.min_db { f64::NEG_INFINITY } else { *slot }))
}

/// A number that may be missing, then typed `none`; `read` reads or sets one that is there. A step starts from `from`
/// where it is missing, if there is something to go from.
pub(super) fn maybe(
    slot: &mut Option<f64>,
    from: Option<f64>,
    to: Option<&Given>,
    read: impl Fn(&mut f64, Option<&Given>) -> Option<Given>,
) -> Option<Given> {
    let mut value = match to {
        None => *slot,
        Some(Given::Word("none")) => None,
        Some(Given::Step(_)) => Some(slot.or(from)?),
        Some(_) => Some(slot.unwrap_or_default()),
    };
    let given = match &mut value {
        None => Given::Word("none"),
        Some(value) => read(value, to)?,
    };
    *slot = value;
    Some(given)
}

/// Seconds that may be missing.
fn maybe_time(slot: &mut Option<f64>, to: Option<&Given>) -> Option<Given> {
    maybe(slot, None, to, time)
}

/// A text, `none` where it is empty.
pub(super) fn text(slot: &mut String, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Word("none")) => slot.clear(),
        Some(Given::Text(to)) => slot.clone_from(to),
        Some(_) => return None,
    }
    Some(if slot.is_empty() { Given::Word("none") } else { Given::Text(slot.clone()) })
}

/// Whether two times in a file are the same, to the millisecond.
fn same_time(one: f64, other: f64) -> bool {
    (one - other).abs() < 0.000_6
}

/// How often, read or set: `None` is forever, `Some(0)` off.
fn times(now: Option<u32>, to: Option<&Given>) -> Option<(Option<u32>, Given)> {
    let times = match to {
        None => now,
        Some(Given::Word("off")) => Some(0),
        Some(Given::Word("forever")) => None,
        Some(Given::Number(times)) => Some(*times as u32),
        Some(_) => return None,
    };
    Some(match times {
        None => (None, Given::Word("forever")),
        Some(0 | 1) => (Some(0), Given::Word("off")),
        Some(times) => (Some(times), Given::Number(f64::from(times))),
    })
}

/// The id of one of `all` (id and name), or `none`.
pub(super) fn named<'a>(
    slot: &mut Option<String>,
    all: impl Iterator<Item = (&'a String, &'a String)>,
    to: Option<&Given>,
) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Word("none")) => *slot = None,
        Some(Given::Named { id, .. }) => *slot = Some(id.clone()),
        Some(_) => return None,
    }
    Some(slot.as_ref().map_or(Given::Word("none"), |id| known(id, all)))
}

/// `id` with its name in `all`, itself where it has none.
fn known<'a>(id: &str, mut all: impl Iterator<Item = (&'a String, &'a String)>) -> Given {
    let name = all.find(|(other, _)| *other == id).map_or(id, |(_, name)| name);
    Given::Named { id: id.to_owned(), name: name.to_owned() }
}

/// When the next cue starts, which has to be one of the points a cue of this type has ([`CueKind::follow_points`]).
pub(super) fn follow(cue: &mut Cue, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Word("off")) => cue.follow.active = false,
        // When it was last, or what that is for this cue.
        Some(Given::Word("on")) => cue.follow = Follow::new(cue.shown_follow()),
        Some(to) => {
            let at = match to {
                Given::Word("start") => FollowWhen::Start,
                Given::Word("fade-in") => FollowWhen::AfterFadeIn,
                Given::Word("fade-out") => FollowWhen::BeforeFadeOut,
                Given::Word("loop-exit") => FollowKind::LoopExit.point(cue.follow.when),
                Given::Word("end") => FollowWhen::End,
                Given::By("start", secs) if *secs > 0.0 => FollowWhen::After { secs: *secs },
                Given::By("start", _) => FollowWhen::Start,
                Given::By("end", secs) if *secs < 0.0 => FollowWhen::BeforeEnd { secs: -secs },
                Given::By("end", secs) if *secs > 0.0 => FollowWhen::AfterEnd { secs: *secs },
                Given::By("end", _) => FollowWhen::End,
                _ => return None,
            };
            if !cue.kind.follow_points().contains(&FollowKind::of(at)) {
                return None;
            }
            cue.follow = Follow::new(at);
        }
    }
    Some(if cue.follow.active { follow_at(cue.shown_follow()) } else { Given::Word("off") })
}

/// When the next cue starts, as it is typed.
fn follow_at(at: FollowWhen) -> Given {
    match at {
        FollowWhen::Start => Given::Word("start"),
        FollowWhen::After { secs } => Given::By("start", secs),
        FollowWhen::AfterFadeIn => Given::Word("fade-in"),
        FollowWhen::End => Given::Word("end"),
        FollowWhen::BeforeFadeOut => Given::Word("fade-out"),
        FollowWhen::BeforeEnd { secs } => Given::By("end", -secs),
        FollowWhen::AfterEnd { secs } => Given::By("end", secs),
        FollowWhen::LoopExit { .. } => Given::Word("loop-exit"),
    }
}

/// `note 1 60`, `cc 1 7` or `program 1 5`: the channel from 1, then the number.
pub(in crate::command) fn midi_trigger(text: &str) -> Option<MidiTrigger> {
    let words = tokens(text);
    let [kind, channel, number] = &words[..] else { return None };
    let channel = channel.text.parse::<u8>().ok().filter(|channel| (1..=16).contains(channel))? - 1;
    let number = number.text.parse::<u8>().ok().filter(|number| *number <= 127)?;
    Some(match kind.text.to_lowercase().as_str() {
        "note" => MidiTrigger::Note { channel, note: number },
        "cc" => MidiTrigger::Cc { channel, controller: number },
        "program" => MidiTrigger::Program { channel, program: number },
        _ => return None,
    })
}

pub(super) fn trigger(slot: &mut Option<MidiTrigger>, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Word("none")) => *slot = None,
        Some(Given::Text(to)) => *slot = Some(midi_trigger(to)?),
        Some(_) => return None,
    }
    let (word, channel, number) = match *slot {
        None => return Some(Given::Word("none")),
        Some(MidiTrigger::Note { channel, note }) => ("note", channel, note),
        Some(MidiTrigger::Cc { channel, controller }) => ("cc", channel, controller),
        Some(MidiTrigger::Program { channel, program }) => ("program", channel, program),
    };
    Some(Given::Text(format!("{word} {} {number}", u16::from(channel) + 1)))
}

/// What a control cue acts on. `alone`: the cue is a soundboard button's or a trigger's own, where none comes before
/// it.
fn target(cue: &mut Cue, alone: bool, show: &Show, to: Option<&Given>) -> Option<Given> {
    let itself = cue.id;
    if let CueKind::GoTo(go) = &mut cue.kind {
        match to {
            None => {}
            Some(Given::Word("none")) => go.target = None,
            Some(Given::Cues(cues)) => {
                let [one] = cues[..] else { return None };
                let listed = show.cues.iter().any(|other| other.id == one && !other.is_scene());
                go.target = (listed && one != itself).then_some(one);
                go.target?;
            }
            Some(_) => return None,
        }
        return Some(go.target.map_or(Given::Word("none"), |cue| Given::Cues(vec![cue])));
    }
    let kind = cue.kind.control_kind()?;
    let acts_on = |id: &CueId| *id != itself && show.cue(*id).is_some_and(|other| kind.can_act_on(other));
    let new = match to {
        None => None,
        Some(Given::Word("none")) => Some(Targets::Cues(Vec::new())),
        Some(Given::Word("previous")) => Some(Targets::Previous(PreviousKeyword::Previous)),
        Some(Given::Word("all")) => Some(Targets::All(AllKeyword::All)),
        Some(Given::Named { id, .. }) => Some(Targets::Bus { bus: id.clone() }),
        Some(Given::Fader { id, .. }) => Some(Targets::BusFader { bus_fader: id.clone() }),
        Some(Given::BusEffects { id, .. }) => Some(Targets::BusEffects { bus_effects: id.clone() }),
        Some(Given::Cues(cues)) if cues.iter().all(acts_on) => Some(Targets::Cues(cues.clone())),
        Some(Given::Among { add, those }) => {
            let (Some(Targets::Cues(now)), Given::Cues(cues)) = (cue.kind.targets(), &**those) else {
                return None;
            };
            if *add && !cues.iter().all(acts_on) {
                return None;
            }
            let mut now = now.clone();
            among(&mut now, cues, *add, |one, other| one == other)?;
            Some(Targets::Cues(now))
        }
        Some(_) => return None,
    };
    if let Some(new) = new {
        if !cue.kind.target_modes(alone).contains(&TargetMode::of(&new)) {
            return None;
        }
        cue.kind.set_targets(new);
        show.fill_effect_cue(cue);
    }
    Some(match cue.kind.targets()? {
        Targets::Previous(_) => Given::Word("previous"),
        // (Only of own cues of triggers, which commands leave alone.)
        Targets::Trigger(_) => Given::Word("trigger"),
        Targets::All(_) => Given::Word("all"),
        Targets::Cues(cues) if cues.is_empty() => Given::Word("none"),
        Targets::Cues(cues) => Given::Cues(cues.clone()),
        Targets::Bus { bus } => Given::Named { id: bus.clone(), name: show.bus_name(bus).to_owned() },
        Targets::BusFader { bus_fader: bus } => {
            Given::Fader { id: bus.clone(), name: show.bus_name(bus).to_owned() }
        }
        Targets::BusEffects { bus_effects: bus } => {
            Given::BusEffects { id: bus.clone(), name: show.bus_name(bus).to_owned() }
        }
    })
}

pub(super) fn action(kind: &mut CueKind, to: Option<&Given>) -> Option<Given> {
    match kind {
        CueKind::Volume(c) => {
            let mut action = c.action;
            let given = choice(&mut action, FADES, to)?;
            c.set_action(action);
            Some(given)
        }
        CueKind::Pan(c) => {
            let mut relative = c.relative;
            let given = choice(&mut relative, STEPS, to)?;
            c.set_relative(relative);
            Some(given)
        }
        CueKind::Rate(c) => {
            let mut relative = c.relative;
            let given = choice(&mut relative, STEPS, to)?;
            c.set_relative(relative);
            Some(given)
        }
        CueKind::StartStop(c) => {
            let mut action = c.action;
            let given = choice(&mut action, STARTS, to)?;
            if to.is_some() {
                c.set_action(action);
            }
            Some(given)
        }
        CueKind::Pause(c) => choice(&mut c.action, PAUSES, to),
        CueKind::Stopwatch(c) => choice(&mut c.action, WATCHES, to),
        CueKind::GoTo(c) => choice(&mut c.start, GO_TOS, to),
        _ => None,
    }
}

/// Where a position cue goes.
pub(super) fn jump(place: &mut PositionTo, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Jump(leap)) => *place = position(*leap)?,
        Some(_) => return None,
    }
    Some(Given::Jump(match *place {
        PositionTo::Absolute { secs } => Leap::To(secs),
        PositionTo::Relative { secs } => Leap::By(secs),
        PositionTo::Mark { index } => Leap::Mark(index),
        PositionTo::NextMark => Leap::NextMark,
        PositionTo::PreviousMark => Leap::PreviousMark,
    }))
}

/// `leap` as a position; `None` for what only a cue that plays can do.
pub(in crate::command) fn position(leap: Leap) -> Option<PositionTo> {
    Some(match leap {
        Leap::To(secs) => PositionTo::Absolute { secs },
        Leap::By(secs) => PositionTo::Relative { secs },
        Leap::Mark(index) => PositionTo::Mark { index },
        Leap::NextMark => PositionTo::NextMark,
        Leap::PreviousMark => PositionTo::PreviousMark,
        Leap::End | Leap::NextItem => return None,
    })
}

fn osc_message(text: &str) -> Option<OscMessage> {
    let (address, args) = osc::decode_text(text.as_bytes()).pop()?;
    let args = args.into_iter().filter_map(|arg| match arg {
        OscType::Int(int) => Some(OscArg::Int(int)),
        OscType::Float(float) => Some(OscArg::Float(float)),
        OscType::String(text) => Some(OscArg::String(text)),
        _ => None,
    });
    Some(OscMessage { address, args: args.collect() })
}

fn osc_text(message: &OscMessage) -> String {
    let arg = |arg: &OscArg| match arg {
        OscArg::Int(int) => int.to_string(),
        // Always with a point, by which it is read as a float again.
        OscArg::Float(float) => format!("{float:?}"),
        OscArg::String(text) => format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")),
    };
    std::iter::once(message.address.clone()).chain(message.args.iter().map(arg)).collect::<Vec<_>>().join(" ")
}

/// `note 1 60 127`, `noteoff 1 60`, `cc 1 7 100`, `program 1 5` (channels from 1) and `msc go 12.5`, after which a cue
/// list and the receiver's device number can follow.
fn midi_message(text: &str) -> Option<MidiMessage> {
    let words = tokens(text);
    let (kind, rest) = words.split_first()?;
    let byte = |word: &Token| word.text.parse::<u8>().ok().filter(|byte| *byte <= 127);
    let kind = kind.text.to_lowercase();
    if kind == "msc" {
        let (command, rest) = rest.split_first()?;
        let command = MSC.iter().find(|(word, _)| command.text.eq_ignore_ascii_case(word))?.1;
        let text = |at: usize| rest.get(at).map(|word| word.text.clone()).unwrap_or_default();
        let device = rest.get(2).map_or(Some(127), byte)?;
        let number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.');
        let (cue, list) = (text(0), text(1));
        let fits = rest.len() <= 3 && number(&cue) && number(&list);
        return fits.then_some(MidiMessage::Msc { device, command, cue, list });
    }
    let bytes: Vec<u8> = rest.iter().map(byte).collect::<Option<_>>()?;
    let (channel, values) = bytes.split_first()?;
    let channel = channel.checked_sub(1).filter(|channel| *channel < 16)?;
    Some(match (kind.as_str(), values) {
        ("note", &[note]) => MidiMessage::NoteOn { channel, note, velocity: 127 },
        ("note", &[note, velocity]) if velocity > 0 => MidiMessage::NoteOn { channel, note, velocity },
        ("noteoff", &[note]) => MidiMessage::NoteOff { channel, note },
        ("cc", &[controller, value]) => MidiMessage::ControlChange { channel, controller, value },
        ("program", &[program]) => MidiMessage::ProgramChange { channel, program },
        _ => return None,
    })
}

fn midi_text(message: &MidiMessage) -> String {
    match message {
        MidiMessage::NoteOn { channel, note, velocity } => format!("note {} {note} {velocity}", channel + 1),
        MidiMessage::NoteOff { channel, note } => format!("noteoff {} {note}", channel + 1),
        MidiMessage::ControlChange { channel, controller, value } => {
            format!("cc {} {controller} {value}", channel + 1)
        }
        MidiMessage::ProgramChange { channel, program } => format!("program {} {program}", channel + 1),
        MidiMessage::Msc { device, command, cue, list } => {
            let command = MSC.iter().find(|(_, other)| other == command).map_or("go", |(word, _)| word);
            format!("msc {command} \"{cue}\" \"{list}\" {device}")
        }
    }
}

/// The messages of an OSC or MIDI cue, read or set.
fn sent<T: Clone + PartialEq>(
    slot: &mut Vec<T>,
    to: Option<&Given>,
    read: impl Fn(&str) -> Option<T>,
    text: impl Fn(&T) -> String,
) -> Option<Given> {
    let all = |texts: &[String]| texts.iter().map(|text| read(text)).collect::<Option<Vec<T>>>();
    match to {
        None => {}
        Some(Given::Word("none")) => slot.clear(),
        Some(Given::Texts(to)) => *slot = all(to)?,
        Some(Given::Among { add, those }) => {
            let Given::Texts(those) = &**those else { return None };
            let those = all(those)?;
            if *add {
                // One may be sent twice.
                slot.extend(those);
            } else {
                among(slot, &those, false, |one, other| one == other)?;
            }
        }
        Some(_) => return None,
    }
    Some(if slot.is_empty() { Given::Word("none") } else { Given::Texts(slot.iter().map(text).collect()) })
}

/// How an exit-loop cue leaves a loop, or a second trigger that does.
fn exit_of(cue: &mut Cue) -> Option<&mut ExitLoop> {
    match (&mut cue.kind, &mut cue.second_trigger) {
        (CueKind::ExitLoop(c), _) => Some(&mut c.exit),
        (CueKind::Sound(_) | CueKind::Playlist(_) | CueKind::Group(_), SecondTrigger::ExitLoop { exit }) => {
            Some(exit)
        }
        _ => None,
    }
}

/// What another trigger does while the cue runs. A live or a timecode cue has no loop to leave.
fn second_trigger(cue: &mut Cue, to: Option<&Given>) -> Option<Given> {
    let exits = |trigger| matches!(trigger, SecondTrigger::ExitLoop { .. });
    match to {
        None => {}
        // Keeps how it leaves the loop.
        Some(Given::Word("exit-loop")) if matches!(cue.kind, CueKind::Live(_) | CueKind::Timecode(_)) => {
            return None;
        }
        // Timecode cannot be faded out.
        Some(Given::Word("fade")) if matches!(cue.kind, CueKind::Timecode(_)) => return None,
        Some(Given::Word("exit-loop")) if exits(cue.second_trigger) => {}
        Some(Given::Word("exit-loop")) => {
            cue.second_trigger = SecondTrigger::ExitLoop { exit: ExitLoop::default() };
        }
        Some(Given::Word("next-item")) if !matches!(cue.kind, CueKind::Playlist(_)) => return None,
        to => {
            choice(&mut cue.second_trigger, SECOND, to)?;
        }
    }
    if exits(cue.second_trigger) {
        return Some(Given::Word("exit-loop"));
    }
    choice(&mut cue.second_trigger, SECOND, None)
}

/// What the cue does to the others, read or set; as long as nothing differs from the show's it goes on following them.
pub(super) fn others(cue: &mut Cue, field: Field, show: &Show, to: Option<&Given>) -> Option<Given> {
    let shows = show.exclusive.effect();
    let mut others = cue.others.clone().unwrap_or_else(|| shows.clone());
    let given = match (field, to) {
        (Field::Others, Some(Given::Word("default"))) => {
            cue.others = None;
            return Some(Given::Word("default"));
        }
        (Field::Others, None) if cue.others.is_none() => return Some(Given::Word("default")),
        (Field::Others, to) => {
            let given = choice(&mut others.effect, OTHERS, to)?;
            // The show's curve is one of fading out; another effect keeps its own.
            if cue.others.is_none() && others.effect != OthersAction::FadeOut {
                others.curve = None;
            }
            // Said by name it is the cue's own, also where the show's is the same.
            cue.others = Some(others);
            return Some(given);
        }
        (Field::OthersFade, to) => ranged(&mut others.fade, field, to),
        (Field::OthersCurve, to) => {
            let mut curve = others.curve();
            let given = level_curve(&mut curve, to);
            if to.is_some() {
                // Left to the effect where it is that one's.
                others.curve = (curve != others.default_curve()).then_some(curve);
            }
            given
        }
        (Field::OthersReduction, to) => ranged(&mut others.duck_db, field, to),
        (Field::OthersScope, to) => choice(&mut others.scope, SCOPES, to),
        (Field::OthersMode, to) => {
            let mut level = others.key.is_some();
            let given = choice(&mut level, DUCK_MODES, to)?;
            others.key = level.then(|| others.key.unwrap_or_default());
            Some(given)
        }
        (_, to) => duck_key(&mut others.key, field, to),
    }?;
    if cue.others.is_some() || others != shows {
        cue.others = Some(others);
    }
    Some(given)
}

/// A setting of level-controlled ducking. A static duck (without a key) has none of them; setting one makes it
/// level-controlled, with the defaults for the rest. No step starts where there is none.
fn duck_key(slot: &mut Option<DuckKey>, field: Field, to: Option<&Given>) -> Option<Given> {
    let mut key = match (to, *slot) {
        (_, Some(key)) => key,
        (None, None) => return Some(Given::Unset),
        (Some(Given::Step(_)), None) => return None,
        (Some(_), None) => DuckKey::default(),
    };
    let given = match field {
        Field::OthersThreshold => ranged(&mut key.threshold_db, field, to),
        Field::OthersAttack => ranged(&mut key.attack, field, to),
        Field::OthersHold => ranged(&mut key.hold, field, to),
        Field::OthersRelease => ranged(&mut key.release, field, to),
        Field::OthersHysteresis => ranged(&mut key.hysteresis_db, field, to),
        _ => choice(&mut key.low_cut, ON_OFF, to),
    }?;
    if to.is_some() {
        *slot = Some(key);
    }
    Some(given)
}

/// Whether `cue`, one in a group, takes `field` with the group: what sounds, but a live cue has no speed and no file.
fn takes_with_group(field: Field, cue: &Cue) -> bool {
    let of_files = matches!(field, Field::Rate | Field::Transpose | Field::Normalized);
    cue.is_sounding() && !(of_files && matches!(cue.kind, CueKind::Live(_)))
}

/// Whether a group has `field` through the cues in it that sound.
fn is_of_sounds(field: Field) -> bool {
    use Field as F;
    matches!(
        field,
        F::Volume
            | F::Pan
            | F::Rate
            | F::Transpose
            | F::FadeIn
            | F::FadeOut
            | F::FadeInCurve
            | F::FadeOutCurve
            | F::Normalized
            | F::Effect(..)
    )
}

/// Reads `field` of `cue`, or sets it to `to` and reads it then. `None`: the cue has no such property, or it cannot be
/// that (the cue may be changed in part then).
pub(super) fn access(
    field: Field,
    cue: &mut Cue,
    show: &Show,
    lengths: Lengths,
    to: Option<&Given>,
) -> Option<Given> {
    use Field as F;
    let of_scenes = matches!(field, F::Title | F::Notes | F::Script | F::Color | F::Flag | F::FlagNote);
    if cue.is_scene() && !of_scenes {
        return None;
    }
    let id = cue.id;
    let listed = show.index_of(id).is_some();
    let root = listed || show.takes_keys(id);
    // Of a button or a trigger, which start no next cue.
    let alone = !listed && show.is_root(id);
    let has = match field {
        F::Follow => !alone,
        F::Repeat => listed,
        F::Hotkey | F::Midi => root,
        F::ReleaseTrigger => root && cue.has_voice(),
        F::SecondTrigger => cue.has_voice(),
        F::KeepLoaded
        | F::Others
        | F::OthersFade
        | F::OthersReduction
        | F::OthersScope
        | F::OthersCurve
        | F::OthersMode
        | F::OthersThreshold
        | F::OthersAttack
        | F::OthersHold
        | F::OthersRelease
        | F::OthersHysteresis
        | F::OthersLowCut
        | F::IgnoreOthers => cue.is_sounding(),
        _ => true,
    };
    if !has {
        return None;
    }
    match field {
        F::Title => text(&mut cue.title, to),
        F::Number => text(&mut cue.number, to),
        F::Notes => text(&mut cue.notes, to),
        F::Script => text(&mut cue.script_ref, to),
        F::Color => {
            match to {
                None => {}
                Some(Given::Word("none")) => cue.color = None,
                Some(Given::Text(to)) => cue.color = Some(to.clone()),
                Some(_) => return None,
            }
            Some(cue.color.clone().map_or(Given::Word("none"), Given::Text))
        }
        F::Flag => {
            let mut on = cue.flag.is_some();
            let given = choice(&mut on, ON_OFF, to)?;
            // Keeps the note it has.
            let note = cue.flag.take().unwrap_or_default();
            cue.flag = on.then_some(note);
            Some(given)
        }
        F::FlagNote => {
            let mut note = cue.flag.clone().unwrap_or_default();
            let given = text(&mut note, to)?;
            // Taking a note away puts no flag up.
            if !note.is_empty() || cue.flag.is_some() {
                cue.flag = Some(note);
            }
            Some(given)
        }
        F::Armed => {
            let mut armed = !cue.disarmed;
            let given = choice(&mut armed, ON_OFF, to)?;
            cue.disarmed = !armed;
            Some(given)
        }
        F::PreWait => time(&mut cue.pre_wait, to),
        F::Follow => follow(cue, to),
        F::Repeat => {
            let (passes, given) = times(cue.repeat.passes(), to)?;
            cue.repeat = Repeat::of_passes(passes);
            Some(given)
        }
        F::Hotkey => {
            if let Some(to) = to {
                let Given::Word("none") = to else { return None };
                cue.hotkey = None;
            }
            let Some(chord) = &cue.hotkey else { return Some(Given::Word("none")) };
            let name = if chord.label.is_empty() { &chord.code } else { &chord.label };
            Some(Given::Text(name.clone()))
        }
        F::Midi => trigger(&mut cue.midi_trigger, to),
        F::SecondTrigger => second_trigger(cue, to),
        F::ReleaseTrigger => choice(&mut cue.release_trigger, ON_OFF, to),
        F::KeepLoaded => choice(&mut cue.keep_loaded, ON_OFF, to),
        F::Others
        | F::OthersFade
        | F::OthersReduction
        | F::OthersScope
        | F::OthersCurve
        | F::OthersMode
        | F::OthersThreshold
        | F::OthersAttack
        | F::OthersHold
        | F::OthersRelease
        | F::OthersHysteresis
        | F::OthersLowCut => others(cue, field, show, to),
        F::IgnoreOthers => choice(&mut cue.ignore_others, ON_OFF, to),
        F::Targets => target(cue, alone, show, to),
        F::Exit => choice(&mut exit_of(cue)?.mode, EXITS, to),
        F::ExitLevel => choice(&mut exit_of(cue)?.level, LEVELS, to),
        F::ExitStop => choice(&mut exit_of(cue)?.stop, ON_OFF, to),
        F::Effects => {
            let on_bus = matches!(&cue.kind, CueKind::Effect(effect) if effect.fades_bus().is_some());
            let given = chain(cue.kind.own_chain_mut()?, on_bus, to);
            if let CueKind::Effect(effect) = &mut cue.kind {
                effect.settle();
            }
            given
        }
        F::Effect(named, part) if matches!(cue.kind, CueKind::Effect(_)) => {
            let target = show.target_chains(cue).into_iter().find(|chain| named.find(chain).is_some());
            let CueKind::Effect(effect) = &mut cue.kind else { return None };
            held(effect, target, named, part, show, to)
        }
        F::Effect(named, part) if cue.kind.can_have_effects() => {
            part_of(cue.kind.effects_mut()?, named, part, show, to)
        }
        _ => match &mut cue.kind {
            CueKind::Sound(sound) => {
                let file_secs = || lengths(id, 0).unwrap_or(f64::INFINITY);
                of_sound(field, sound, show, file_secs, to)
            }
            CueKind::Live(live) => of_live(field, live, show, to),
            CueKind::Timecode(timecode) => of_timecode(field, timecode, show, to),
            CueKind::Playlist(playlist) => of_playlist(field, playlist, show, to),
            CueKind::Group(group) if is_of_sounds(field) => {
                let inside = group.cues.iter_mut().filter(|cue| takes_with_group(field, cue));
                // Collected: each takes it, also after one that differs.
                shared(inside.map(|cue| access(field, cue, show, lengths, to)).collect::<Vec<_>>())
            }
            kind => of_control(field, kind, show, to),
        },
    }
}

/// What the sends of a cue can be.
pub(super) struct SendRule {
    pub(super) range: RangeInclusive<f64>,
    /// They are steps, not levels.
    step: bool,
    /// It can be without any.
    none: bool,
}

impl SendRule {
    /// Of a cue that sounds, which goes to at least one bus.
    fn of_sounds() -> Self {
        Self { range: BusSend::RANGE, step: false, none: false }
    }

    /// Of a volume cue, which has none where it only fades the level of its targets.
    fn of_fade(volume: &VolumeCue) -> Self {
        let step = volume.action == VolumeAction::FadeBy;
        Self { range: volume.send_range(), step, none: volume.fades_level() }
    }

    /// `None` for a cue that has no sends.
    pub(super) fn of(kind: &CueKind) -> Option<Self> {
        match kind {
            CueKind::Volume(volume) => volume.can_fade_sends().then(|| Self::of_fade(volume)),
            kind => kind.busses().map(|_| Self::of_sounds()),
        }
    }

    /// The level that is typed as `db`, if a send can have it. Below silence there is only silence, but no such step.
    fn level(&self, db: f64) -> Option<f64> {
        let db = if self.step { db } else { db.max(SILENCE_DB) };
        self.range.contains(&db).then_some(db)
    }
}

/// Adds the busses `those` to `sends`. One that is there already gets the level, if one was said.
fn add_sends(sends: &mut Vec<BusSend>, those: &[SendTo], rule: &SendRule) -> Option<()> {
    for to in those {
        let level = match to.level_db {
            Some(db) => Some(rule.level(db)?),
            None => None,
        };
        match sends.iter_mut().find(|send| send.bus == to.id) {
            Some(send) => send.level_db = level.unwrap_or(send.level_db),
            None => sends.push(BusSend { bus: to.id.clone(), level_db: level.unwrap_or(0.0) }),
        }
    }
    Some(())
}

/// The busses a cue goes to, or a volume cue fades the level to, read or set; none twice.
pub(super) fn sends(
    sends: &mut Vec<BusSend>,
    show: &Show,
    rule: &SendRule,
    to: Option<&Given>,
) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Word("none")) if rule.none => sends.clear(),
        Some(Given::Sends(to)) => {
            let mut new = Vec::new();
            add_sends(&mut new, to, rule)?;
            if new.is_empty() {
                return None;
            }
            *sends = new;
        }
        Some(Given::Among { add, those }) => {
            let Given::Sends(those) = &**those else { return None };
            if *add {
                add_sends(sends, those, rule)?;
            } else {
                let mut left = sends.clone();
                left.retain(|send| !those.iter().any(|to| to.id == send.bus));
                if left.is_empty() && !rule.none || left.len() == sends.len() {
                    return None;
                }
                *sends = left;
            }
        }
        Some(_) => return None,
    }
    let send = |send: &BusSend| SendTo {
        id: send.bus.clone(),
        name: show.bus_name(&send.bus).to_owned(),
        level_db: Some(send.level_db),
        step: rule.step,
    };
    Some(if sends.is_empty() { Given::Word("none") } else { Given::Sends(sends.iter().map(send).collect()) })
}

/// [`access`] to what only a sound cue has, `file_secs` giving the length of its file (unknown: infinite).
fn of_sound(
    field: Field,
    sound: &mut SoundCue,
    show: &Show,
    file_secs: impl Fn() -> f64,
    to: Option<&Given>,
) -> Option<Given> {
    match field {
        Field::Volume => level(&mut sound.volume_db, show.level_limits, to),
        Field::Pan => ranged(&mut sound.pan, field, to),
        Field::Rate => ranged(&mut sound.speed.rate, field, to),
        Field::Transpose => ranged(&mut sound.speed.transpose, field, to),
        Field::FadeIn => time(&mut sound.fade_in, to),
        Field::FadeOut => time(&mut sound.fade_out, to),
        Field::Bus => sends(&mut sound.busses, show, &SendRule::of_sounds(), to),
        Field::StartPoint => time(&mut sound.start, zero_for_none(to)),
        Field::EndPoint => maybe_time(&mut sound.end, to),
        Field::Loop => {
            let (passes, given) = times(sound.loop_mode.passes(), to)?;
            sound.loop_mode = Repeat::of_passes(passes);
            Some(given)
        }
        Field::LoopGap => amount(&mut sound.loop_gap, (-MAX_SECS, MAX_SECS), 1.0, to),
        Field::Vamps => {
            let vamps = |ranges: &[(f64, f64)]| -> Vec<Vamp> {
                ranges.iter().map(|&(start, end)| Vamp { start, end }).collect()
            };
            match to {
                None => {}
                Some(Given::Word("none")) => sound.vamps.clear(),
                Some(Given::Ranges(to)) => sound.vamps = vamps(to),
                Some(Given::Among { add, those }) => {
                    let Given::Ranges(those) = &**those else { return None };
                    let same = |a: &Vamp, b: &Vamp| same_time(a.start, b.start) && same_time(a.end, b.end);
                    among(&mut sound.vamps, &vamps(those), *add, same)?;
                }
                Some(_) => return None,
            }
            if to.is_some() {
                sound.vamps.sort_by(|a, b| a.start.total_cmp(&b.start));
            }
            let ranges: Vec<_> = sound.vamps.iter().map(|vamp| (vamp.start, vamp.end)).collect();
            Some(if ranges.is_empty() { Given::Word("none") } else { Given::Ranges(ranges) })
        }
        // (Those to jump to; triggers are no matter of the command line.)
        Field::Marks => {
            let mut marks = sound.jump_marks();
            match to {
                None => {}
                Some(Given::Word("none")) => marks.clear(),
                Some(Given::Times(to)) => marks = tidy_marks(to.iter().copied()),
                Some(Given::Among { add, those }) => {
                    let Given::Times(those) = &**those else { return None };
                    among(&mut marks, those, *add, |one, other| same_time(*one, *other))?;
                    marks = tidy_marks(marks);
                }
                Some(_) => return None,
            }
            if to.is_some() {
                sound.set_jump_marks(marks.iter().copied());
            }
            Some(if marks.is_empty() { Given::Word("none") } else { Given::Times(marks) })
        }
        Field::Parts => parts(sound, file_secs(), to),
        Field::Reversed => {
            let mut reversed = sound.reversed;
            let given = choice(&mut reversed, ON_OFF, to);
            sound.set_reversed(reversed, file_secs());
            given
        }
        Field::EndFade => choice(&mut sound.end_fade, ON_OFF, to),
        Field::Curve | Field::FadeInCurve | Field::FadeOutCurve => fade_curves(&mut sound.curves, field, to),
        Field::PreservePitch => choice(&mut sound.speed.preserve_pitch, ON_OFF, to),
        Field::Normalized => normalized(std::iter::once(&mut sound.normalize_db), to),
        Field::Timecode => sound_timecode(&mut sound.timecode, show, to),
        Field::TimecodePass => choice(&mut sound.timecode.as_mut()?.on_pass, ON_PASS, to),
        _ => None,
    }
}

/// Where a sound cue's timecode starts, or that it has none.
fn sound_timecode(slot: &mut Option<SoundTimecode>, show: &Show, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Word("none")) => *slot = None,
        to => slot.get_or_insert_default().start = address(show, to)?,
    }
    Some(slot.map_or(Given::Word("none"), |timecode| Given::Text(timecode.start.to_string())))
}

/// The address typed, as the show's rate counts it.
fn address(show: &Show, to: Option<&Given>) -> Option<Address> {
    let Some(Given::Text(text)) = to else { return None };
    Some(show.timecode_rate.counted(text.parse().ok()?))
}

/// [`access`] to what only a timecode cue has.
fn of_timecode(field: Field, timecode: &mut TimecodeCue, show: &Show, to: Option<&Given>) -> Option<Given> {
    match field {
        Field::Duration => open_time(&mut timecode.duration, to),
        Field::Timecode => {
            match to {
                None => {}
                Some(Given::Word(TIME_OF_DAY)) => timecode.start = TimecodeStart::TimeOfDay,
                to => timecode.start = TimecodeStart::At(address(show, to)?),
            }
            Some(match timecode.start {
                TimecodeStart::At(address) => Given::Text(address.to_string()),
                TimecodeStart::TimeOfDay => Given::Word(TIME_OF_DAY),
            })
        }
        _ => None,
    }
}

/// [`access`] to what only a live cue has.
fn of_live(field: Field, live: &mut LiveCue, show: &Show, to: Option<&Given>) -> Option<Given> {
    match field {
        Field::Input => input(&mut live.input, show, to),
        Field::Duration => open_time(&mut live.duration, to),
        Field::Volume => level(&mut live.volume_db, show.level_limits, to),
        Field::Pan => ranged(&mut live.pan, field, to),
        Field::FadeIn => time(&mut live.fade_in, to),
        Field::FadeOut => time(&mut live.fade_out, to),
        Field::EndFade => choice(&mut live.end_fade, ON_OFF, to),
        Field::Bus => sends(&mut live.busses, show, &SendRule::of_sounds(), to),
        Field::Curve | Field::FadeInCurve | Field::FadeOutCurve => fade_curves(&mut live.curves, field, to),
        _ => None,
    }
}

/// The input a live cue plays; one the show does not have reads as its id.
pub(super) fn input(slot: &mut String, show: &Show, to: Option<&Given>) -> Option<Given> {
    let mut id = (!slot.is_empty()).then(|| slot.clone());
    let given = named(&mut id, show.inputs.iter().map(|input| (&input.id, &input.name)), to)?;
    *slot = id.unwrap_or_default();
    Some(given)
}

/// How long a live or a timecode cue runs: seconds, or `forever`, until it is stopped, from which no step goes.
fn open_time(slot: &mut Option<f64>, to: Option<&Given>) -> Option<Given> {
    const FOREVER: Given = Given::Word("forever");
    /// As the inspector has it: at no time at all nothing would be heard.
    const LEAST: f64 = 0.1;
    match to {
        Some(to) if *to == FOREVER => *slot = None,
        Some(Given::Step(_)) if slot.is_none() => return None,
        Some(Given::Number(secs)) if *secs < LEAST => return None,
        None if slot.is_none() => {}
        to => return amount(slot.get_or_insert(LEAST), (LEAST, MAX_SECS), 1.0, to),
    }
    Some(FOREVER)
}

/// The parts of `sound` (a sound cue, or a playlist item as one), read or set; its file is `file_secs` long.
pub(super) fn parts(sound: &mut SoundCue, file_secs: f64, to: Option<&Given>) -> Option<Given> {
    // Marks, vamps, start and end move with their material, as the waveform's edits move them.
    match to {
        None => {}
        Some(Given::Word("none")) => {
            sound.set_parts(Vec::new(), file_secs);
        }
        // Plain parts: levels and fades are the waveform's.
        Some(Given::Parts(parts)) => {
            let parts =
                parts.iter().map(|material| Part { material: *material, fade: None, fade_before: None });
            sound.set_parts(parts.collect(), file_secs);
        }
        Some(_) => return None,
    }
    Some(match &sound.parts[..] {
        [] => Given::Word("none"),
        parts => Given::Parts(parts.iter().map(|part| plain(part.material)).collect()),
    })
}

/// A part as a command has it: without its level.
fn plain(part: Material) -> Material {
    match part {
        Material::File { from, to, times, reversed, .. } => {
            Material::File { from, to, times, gain_db: 0.0, reversed }
        }
        silence => silence,
    }
}

/// `to`, `none` being 0: the start of the file, the playlist's level.
fn zero_for_none(to: Option<&Given>) -> Option<&Given> {
    if to == Some(&Given::Word("none")) { Some(&Given::Number(0.0)) } else { to }
}

/// [`access`] to what only a playlist has.
fn of_playlist(field: Field, playlist: &mut PlaylistCue, show: &Show, to: Option<&Given>) -> Option<Given> {
    match field {
        Field::Volume => level(&mut playlist.volume_db, show.level_limits, to),
        Field::Pan => ranged(&mut playlist.pan, field, to),
        Field::Rate => ranged(&mut playlist.speed.rate, field, to),
        Field::Transpose => ranged(&mut playlist.speed.transpose, field, to),
        Field::FadeIn => time(&mut playlist.fade_in, to),
        Field::FadeOut => time(&mut playlist.fade_out, to),
        Field::Bus => sends(&mut playlist.busses, show, &SendRule::of_sounds(), to),
        Field::Loop => choice(&mut playlist.looping, PLAYLIST_LOOPS, to),
        Field::Curve | Field::FadeInCurve | Field::FadeOutCurve => {
            fade_curves(&mut playlist.curves, field, to)
        }
        Field::PreservePitch => choice(&mut playlist.speed.preserve_pitch, ON_OFF, to),
        Field::Normalized => normalized(playlist.items.iter_mut().map(|item| &mut item.normalize_db), to),
        Field::Gap => time(&mut playlist.gap, to),
        Field::Shuffle => choice(&mut playlist.shuffle, SHUFFLES, to),
        _ => None,
    }
}

/// Reads what an item of `playlist` has of its own, or sets it to `to` and reads it then; `none`: as the playlist has it.
/// Its file is `file_secs` long (unknown: infinite).
pub(super) fn of_item(
    field: Field,
    item: &mut PlaylistItem,
    playlist: &PlaylistCue,
    file_secs: f64,
    to: Option<&Given>,
) -> Option<Given> {
    let own = &mut item.overrides;
    let speed = &playlist.speed;
    let number = |slot: &mut f64, to: Option<&Given>| ranged(slot, field, to);
    match field {
        Field::Volume => {
            amount(&mut own.gain_db, ItemOverrides::GAIN_RANGE.into_inner(), 1.0, zero_for_none(to))
        }
        Field::Pan => maybe(&mut own.pan, Some(playlist.pan), to, number),
        Field::Rate => maybe(&mut own.rate, Some(speed.rate), to, number),
        Field::Transpose => maybe(&mut own.transpose, Some(speed.transpose), to, number),
        Field::PreservePitch => {
            match to {
                None => {}
                Some(Given::Word("none")) => own.preserve_pitch = None,
                to => {
                    let mut on = speed.preserve_pitch;
                    choice(&mut on, ON_OFF, to)?;
                    own.preserve_pitch = Some(on);
                }
            }
            Some(own.preserve_pitch.map_or(Given::Word("none"), on_off))
        }
        Field::FadeIn => maybe(&mut own.fade_in, Some(playlist.fade_in), to, time),
        Field::FadeOut => maybe(&mut own.fade_out, Some(playlist.fade_out), to, time),
        Field::StartPoint => time(&mut own.start, zero_for_none(to)),
        Field::EndPoint => maybe_time(&mut own.end, to),
        Field::Parts => {
            // As a sound cue's, which moves start, end and triggers along.
            let mut sound = SoundCue {
                parts: item.parts.clone(),
                marks: item.marks.clone(),
                start: own.start,
                end: own.end,
                ..SoundCue::new("")
            };
            let given = parts(&mut sound, file_secs, to)?;
            (item.parts, item.marks) = (sound.parts, sound.marks);
            (own.start, own.end) = (sound.start, sound.end);
            Some(given)
        }
        _ => None,
    }
}

/// Whether all files are normalized, or takes it away. `on` only says that it can be: the offsets come from the files'
/// measurements, so it is the session that puts them in.
pub(super) fn normalized<'a>(
    offsets: impl Iterator<Item = &'a mut Option<f64>>,
    to: Option<&Given>,
) -> Option<Given> {
    if !matches!(to, None | Some(Given::Word("on" | "off"))) {
        return None;
    }
    let each = offsets.map(|offset| {
        if to == Some(&Given::Word("off")) {
            *offset = None;
        }
        Some(on_off(offset.is_some()))
    });
    let now = shared(each.collect::<Vec<_>>()).unwrap_or(Given::Word("off"));
    Some(to.cloned().unwrap_or(now))
}

/// [`access`] to what the other types have.
fn of_control(field: Field, kind: &mut CueKind, show: &Show, to: Option<&Given>) -> Option<Given> {
    use Field as F;
    match (field, &mut *kind) {
        (F::Bus, CueKind::Volume(c)) if c.can_fade_sends() => {
            let rule = SendRule::of_fade(c);
            sends(&mut c.sends, show, &rule, to)
        }
        // It leaves the level of its targets alone, which only one that fades a send can.
        (F::Volume, CueKind::Volume(c))
            if to.map_or(c.can_fade_sends() && c.keep_level, |to| *to == Given::Word("none")) =>
        {
            if to.is_some() && c.faded_sends().is_empty() {
                return None;
            }
            c.keep_level = true;
            Some(Given::Word("none"))
        }
        // A cue that goes by a step: `by` is that step, a value makes it one that goes there.
        (F::Volume, CueKind::Volume(c)) if by_step(c.action == VolumeAction::FadeBy, to) => {
            let mut step = c.volume_db.unwrap_or(0.0);
            let given = own_step(&mut step, (-VolumeCue::STEP_DB, VolumeCue::STEP_DB), 1.0, to)?;
            c.volume_db = Some(step);
            if to.is_some() {
                c.keep_level = false;
            }
            Some(given)
        }
        (F::Pan, CueKind::Pan(c)) if by_step(c.relative, to) => {
            own_step(&mut c.pan, field.range()?, 100.0, to)
        }
        (F::Rate, CueKind::Rate(c)) if by_step(c.relative, to) => {
            own_maybe_step(&mut c.rate, (-RATE_STEP_MAX, RATE_STEP_MAX), to)
        }
        (F::Transpose, CueKind::Rate(c)) if by_step(c.relative, to) => {
            own_maybe_step(&mut c.transpose, field.range()?, to)
        }
        (F::Volume, CueKind::Volume(c)) => {
            let limits = match c.fades_bus() {
                Some(_) => show.level_limits.of_busses(),
                None => show.level_limits,
            };
            // It has a level only where it fades to one, and no step starts from nothing.
            let now = c.volume_db.filter(|_| c.action == VolumeAction::FadeTo);
            let mut db = match (to, now) {
                (_, Some(db)) => db,
                (None, None) => return Some(Given::Unset),
                (Some(Given::Step(_)), None) => return None,
                (Some(_), None) => 0.0,
            };
            let given = level(&mut db, limits, to)?;
            if to.is_some() {
                c.set_action(VolumeAction::FadeTo);
                (c.volume_db, c.keep_level) = (Some(db), false);
            }
            Some(given)
        }
        (F::Pan, CueKind::Pan(c)) => {
            c.set_relative(false);
            ranged(&mut c.pan, field, to)
        }
        (F::Rate, CueKind::Rate(c)) => {
            c.set_relative(false);
            left_alone(&mut c.rate, field, to)
        }
        (F::Transpose, CueKind::Rate(c)) => {
            c.set_relative(false);
            left_alone(&mut c.transpose, field, to)
        }
        (F::StartPoint, CueKind::StartStop(c)) if c.action == StartStopAction::Start => {
            maybe_time(&mut c.from, to)
        }
        (F::StartFade, CueKind::StartStop(c)) if c.action == StartStopAction::Start => {
            choice(&mut c.start_fade, START_FADES, to)
        }
        (F::StartFadeTime, CueKind::StartStop(c)) if c.action == StartStopAction::Start => {
            maybe_time(&mut c.fade_in, to)
        }
        (F::Curve, CueKind::Volume(c)) => level_curve(&mut c.curve, to),
        (F::Curve, CueKind::Pan(c)) => plain_curve(&mut c.curve, to),
        (F::Curve, CueKind::Rate(c)) => plain_curve(&mut c.curve, to),
        (F::Curve, CueKind::Effect(c)) => plain_curve(&mut c.curve, to),
        (F::Duration, CueKind::Effect(c)) => time(&mut c.duration, to),
        (F::Duration, CueKind::Volume(c)) => maybe_time(&mut c.duration, to),
        (F::Duration, CueKind::Pan(c)) => time(&mut c.duration, to),
        (F::Duration, CueKind::Rate(c)) => time(&mut c.duration, to),
        (F::Duration, CueKind::Reset(c)) => time(&mut c.duration, to),
        (F::Duration, CueKind::Wait(c)) => time(&mut c.duration, to),
        (F::Jump, CueKind::Position(c)) => jump(&mut c.to, to),
        (F::Crossfade, CueKind::Position(c)) => ranged(&mut c.crossfade_ms, field, to),
        (F::Stopwatch, CueKind::Stopwatch(c)) => named(&mut c.stopwatch, stopwatches(show), to),
        (F::Device, CueKind::Osc(c)) => named(&mut c.device, devices(show), to),
        (F::Messages, CueKind::Osc(c)) => sent(&mut c.messages, to, osc_message, osc_text),
        (F::Messages, CueKind::Midi(c)) => sent(&mut c.messages, to, midi_message, midi_text),
        (F::GroupMode, CueKind::Group(g)) => choice(&mut g.mode, MODES, to),
        (F::Action, kind) => action(kind, to),
        (F::Type, kind) => {
            let mut now = kind.control_kind()?;
            let before = now;
            let given = choice(&mut now, TYPES, to)?;
            // Into the type it is already it would lose its level.
            if now != before {
                *kind = kind.convert(now)?;
            }
            Some(given)
        }
        _ => None,
    }
}

/// Whether a cue that goes by a step (`relative`) keeps doing so: unless it is given a value.
fn by_step(relative: bool, to: Option<&Given>) -> bool {
    relative && !matches!(to, Some(Given::Number(_)))
}

/// The step a cue changes others by, read or set; `scale` as for [`amount`].
fn own_step(slot: &mut f64, (min, max): (f64, f64), scale: f64, to: Option<&Given>) -> Option<Given> {
    match to {
        None => {}
        Some(Given::Step(step)) => *slot = tidy(step.clamp(min, max) / scale),
        Some(_) => return None,
    }
    Some(Given::Step(tidy(*slot * scale)))
}

/// The same for a step that may be missing.
fn own_maybe_step(slot: &mut Option<f64>, range: (f64, f64), to: Option<&Given>) -> Option<Given> {
    if slot.is_none() && to.is_none() {
        return Some(Given::Unset);
    }
    let mut step = slot.unwrap_or(0.0);
    let given = own_step(&mut step, range, 1.0, to)?;
    *slot = Some(step);
    Some(given)
}

/// What a rate cue sets others to; it may leave it alone, and no step starts there.
fn left_alone(slot: &mut Option<f64>, field: Field, to: Option<&Given>) -> Option<Given> {
    let given = maybe(slot, None, to, |slot, to| ranged(slot, field, to))?;
    Some(if slot.is_none() { Given::Unset } else { given })
}
