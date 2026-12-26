//! From what was typed to what each cue gets: steps, toggles and names are settled against the show, and what a cue cannot take
//! is refused.

use jq_show::{Bus, Cue, CueId, CueKind, FadeCurve, Input, MAX_EFFECTS, PlaylistCue, Show, sends_to};

use super::access::{SendRule, access, devices, level, of_item, on_off, stopwatches};
use super::effects::{chain, part_of};
use super::{Field, Given, Lengths, LibraryChain, LibraryCurve, Setting};
use crate::busses::bus_named;
use crate::command::{Problem, Scene};
use crate::effects::typed::EffectPart;
use crate::osc::same_name;

/// What `field` is on `cue`; `None` if it has no such property.
pub fn now(field: Field, cue: &Cue, show: &Show) -> Option<Given> {
    access(field, &mut cue.clone(), show, &|_, _| None, None)
}

/// What `field` is on item `at` of `playlist`.
pub(in crate::command) fn now_of_item(field: Field, playlist: &PlaylistCue, at: usize) -> Option<Given> {
    of_item(field, &mut playlist.items.get(at)?.clone(), playlist, f64::INFINITY, None)
}

/// What several have, [`Given::Unset`] where they differ; `None` if none has it.
pub(in crate::command) fn shared(values: impl IntoIterator<Item = Option<Given>>) -> Option<Given> {
    let mut all = values.into_iter().flatten();
    let first = all.next()?;
    Some(if all.all(|other| other == first) { first } else { Given::Unset })
}

/// A property as a line changes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// With everything that was typed found in the show.
    pub setting: Setting,
    /// What the cues have in common before and after it; `None` where the line does not change the show (`live`).
    pub from: Option<Given>,
    pub to: Option<Given>,
    /// The cues that do not have it, or cannot have this.
    pub skipped: Vec<CueId>,
    /// The show's limit, dB, where a level was to go beyond it.
    pub limited: Option<f64>,
}

/// Which of the cues a line names a property is for. Where a sound plays and what a volume cue fades are different
/// things under one name ([`Field::Bus`]): with a sound or playlist cue among them it is for these only. So are the
/// effects cues go through and those that an effect cue holds.
#[derive(Clone, Copy)]
pub(in crate::command) struct Takers {
    /// A cue that goes to busses is among them.
    sounds: bool,
    /// One that has effects, or something in it.
    chains: bool,
}

impl Takers {
    pub(in crate::command) fn among<'a>(cues: impl IntoIterator<Item = &'a Cue>) -> Self {
        let none = Self { sounds: false, chains: false };
        cues.into_iter().fold(none, |found, cue| Self {
            sounds: found.sounds || cue.kind.busses().is_some(),
            chains: found.chains || cue.is_sounding(),
        })
    }

    /// Whether `field` is for `cue`, if it has it.
    pub(in crate::command) fn has(self, field: Field, cue: &Cue) -> bool {
        match field {
            Field::Bus => !self.sounds || cue.kind.busses().is_some(),
            Field::Effect(..) | Field::Effects => !self.chains || cue.is_sounding(),
            _ => true,
        }
    }
}

/// On or off, as `toggle` makes several alike: off if all are on.
fn toggled(now: &[Option<Given>]) -> Given {
    let mut now = now.iter().flatten().peekable();
    on_off(now.peek().is_none() || !now.all(|now| *now == Given::Word("on")))
}

/// `settings` in the order in which they are done: as typed, but for a level and busses in one line. The level comes
/// first, as it can make a volume cue one that goes to levels, which the busses then are too; `none` comes after them,
/// as such a cue has to fade something.
fn in_order(settings: &[Setting]) -> Vec<Setting> {
    let mut settings = settings.to_vec();
    let place = |field| settings.iter().position(|setting| setting.field == field);
    if let (Some(volume), Some(bus)) = (place(Field::Volume), place(Field::Bus)) {
        let last = settings[volume].to == Given::Word("none");
        if (bus < volume) != last {
            let first = settings.remove(volume.min(bus));
            settings.insert(volume.max(bus), first);
        }
    }
    settings
}

/// What `settings` change on `cues`, one after the other ([`in_order`]): a later one finds what an earlier one set.
pub(in crate::command) fn settle(
    settings: &[Setting],
    cues: &[CueId],
    scene: &Scene,
) -> Result<Vec<Change>, Problem> {
    let show = scene.show;
    let mut states: Vec<Cue> = cues.iter().filter_map(|id| show.cue(*id)).cloned().collect();
    let takers = Takers::among(&states);
    let mut changes = Vec::new();
    for setting in in_order(settings) {
        let mut setting = setting.resolved(scene)?;
        let field = setting.field;
        let before: Vec<Option<Given>> = states.iter().map(|cue| now(field, cue, show)).collect();
        if before.iter().all(Option::is_none) {
            return Err(Problem::NoneHas { field });
        }
        if setting.to == Given::Toggle {
            let taken = states.iter().zip(&before).filter(|(cue, _)| takers.has(field, cue));
            setting.to = toggled(&taken.map(|(_, now)| now.clone()).collect::<Vec<_>>());
        }
        if let (Field::Number, Given::Text(number)) = (field, &setting.to) {
            let [cue] = cues else { return Err(Problem::OneCue { count: cues.len() }) };
            let mut others = show.all().into_iter().filter(|other| other.id != *cue);
            if others.any(|other| same_name(&other.number, number)) {
                return Err(Problem::NumberTaken { number: number.clone() });
            }
        }
        let (mut from, mut to, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
        let mut limited: Option<f64> = None;
        for (cue, before) in states.iter_mut().zip(before) {
            let after = takers.has(field, cue).then(|| setting.on(cue, show, scene.lengths)).flatten();
            let Some(after) = after else {
                skipped.push(cue.id);
                continue;
            };
            *cue = after;
            from.push(before);
            let after = now(field, cue, show);
            if let (Field::Volume, Given::Number(typed), Some(Given::Number(is))) =
                (field, &setting.to, &after)
                && beyond(*typed, *is)
            {
                limited = Some(limited.map_or(*is, |limit| limit.min(*is)));
            }
            to.push(after);
        }
        if from.is_empty() {
            return Err(match (field, &setting.to) {
                (Field::Bus, to) => bus_refused(to, &states),
                (Field::Effects, Given::Chain(_) | Given::Among { add: true, .. }) => {
                    Problem::TooManyEffects { max: MAX_EFFECTS }
                }
                (Field::Volume, Given::Word("none")) if states.iter().any(can_fade_sends) => {
                    Problem::FadesNothing
                }
                (_, Given::Among { add: false, .. }) => Problem::NotAmong { field },
                (Field::Targets, Given::Fader { .. }) => Problem::NoFader,
                (Field::Targets, Given::Cues(_) | Given::Among { .. }) => Problem::NoTarget,
                (Field::Messages, Given::Texts(_) | Given::Among { .. }) => Problem::NoMessage,
                _ => Problem::CannotBe { field },
            });
        }
        changes.push(Change { setting, from: shared(from), to: shared(to), skipped, limited });
    }
    Ok(changes)
}

/// Whether a level that was to be `typed` is `is` only because the show allows no more.
fn beyond(typed: f64, is: f64) -> bool {
    is.is_finite() && typed > is
}

/// Whether `cue` is a volume cue that can fade sends.
pub(super) fn can_fade_sends(cue: &Cue) -> bool {
    matches!(&cue.kind, CueKind::Volume(volume) if volume.can_fade_sends())
}

/// Why the busses of none of `cues`, some of which have busses, can be `to`; of those it is for ([`Takers`]).
fn bus_refused(to: &Given, cues: &[Cue]) -> Problem {
    let field = Field::Bus;
    let takers = Takers::among(cues);
    let for_them = cues.iter().filter(|cue| takers.has(field, cue));
    let mut having = for_them.filter_map(|cue| Some((cue, SendRule::of(&cue.kind)?)));
    let taken = match to {
        Given::Among { add: false, those } => Some(&**those),
        Given::Sends(_) | Given::Among { .. } => {
            let range = having.next().map(|(_, rule)| rule.range);
            return range.map_or(Problem::CannotBe { field }, |range| Problem::Bounds {
                field,
                min: *range.start(),
                max: *range.end(),
            });
        }
        _ => None,
    };
    // Those that would be left without any.
    let mut last = having.map(|(cue, _)| cue).filter(|cue| taken.is_none_or(|those| on_any(cue, those)));
    match last.next() {
        None => Problem::NotAmong { field },
        Some(cue) if can_fade_sends(cue) => Problem::FadesNothing,
        Some(_) => Problem::LastBus,
    }
}

/// Whether `cue` goes to any of the busses `those` names, or fades the level to one.
fn on_any(cue: &Cue, those: &Given) -> bool {
    let Given::Sends(those) = those else { return false };
    let sends = match &cue.kind {
        CueKind::Volume(volume) => volume.faded_sends(),
        kind => kind.busses().unwrap_or_default(),
    };
    those.iter().any(|send| sends_to(sends, &send.id))
}

/// Reads `field` of `bus`, or sets it to `to` and reads it then; `None`: it has no such property, or it cannot be that.
fn of_bus(field: Field, bus: &mut Bus, show: &Show, to: Option<&Given>) -> Option<Given> {
    match field {
        Field::Volume => level(&mut bus.level_db, show.level_limits.of_busses(), to),
        Field::Effects => chain(&mut bus.effects, true, to),
        Field::Effect(named, part) => part_of(&mut bus.effects, named, part, show, to),
        _ => None,
    }
}

/// What `field` of `bus` is, as it is typed.
pub(in crate::command) fn now_of_bus(field: Field, bus: &Bus, show: &Show) -> Option<Given> {
    of_bus(field, &mut bus.clone(), show, None)
}

/// What `settings` change on `bus`, and how it is then.
pub(in crate::command) fn settle_bus(
    settings: &[Setting],
    bus: &Bus,
    scene: &Scene,
) -> Result<(Vec<Change>, Bus), Problem> {
    let show = scene.show;
    let (mut after, mut changes) = (bus.clone(), Vec::new());
    for setting in settings {
        let mut setting = setting.resolved(scene)?;
        let field = setting.field;
        let from = Some(now_of_bus(field, &after, show).ok_or(Problem::BusHasNot { field })?);
        if setting.to == Given::Toggle {
            setting.to = toggled(std::slice::from_ref(&from));
        }
        let to = of_bus(field, &mut after, show, Some(&setting.to)).ok_or(match (field, &setting.to) {
            (_, Given::Among { add: false, .. }) => Problem::NotAmong { field },
            (Field::Effects, _) => Problem::TooManyEffects { max: MAX_EFFECTS },
            _ => Problem::CannotBe { field },
        })?;
        let limited = match (&setting.to, &to) {
            (Given::Number(typed), Given::Number(is)) if field == Field::Volume && beyond(*typed, *is) => {
                Some(*is)
            }
            _ => None,
        };
        changes.push(Change { setting, from, to: Some(to), skipped: Vec::new(), limited });
    }
    Ok((changes, after))
}

/// The bus called `typed`.
pub(in crate::command) fn find_bus<'a>(show: &'a Show, typed: &str) -> Result<&'a Bus, Problem> {
    bus_named(show, typed).ok_or_else(|| Problem::NoBus { name: typed.to_owned() })
}

/// The input called `typed`, found as [`bus_named`] finds a bus.
pub(super) fn input_named<'a>(show: &'a Show, typed: &str) -> Option<&'a Input> {
    show.inputs.iter().find(|input| same_name(&input.name, typed)).or_else(|| show.input(typed))
}

/// Those of `cues` that `settings` (as `settle` found them) change, as they are then.
pub fn changed(settings: &[Setting], cues: &[CueId], show: &Show, lengths: Lengths) -> Vec<Cue> {
    let takers = Takers::among(cues.iter().filter_map(|id| show.cue(*id)));
    let after = |id: &CueId| {
        let cue = show.cue(*id)?;
        let its = settings.iter().filter(|setting| takers.has(setting.field, cue));
        let after = its.fold(cue.clone(), |cue, setting| setting.on(&cue, show, lengths).unwrap_or(cue));
        (after != *cue).then_some(after)
    };
    cues.iter().filter_map(after).collect()
}

/// What `settings` change on the items of `playlist` at `places`, and the playlist with that; `length` gives the length
/// of an item's file by its place.
pub(in crate::command) fn settle_items(
    settings: &[Setting],
    playlist: &PlaylistCue,
    places: &[usize],
    length: &dyn Fn(usize) -> Option<f64>,
) -> Result<(Vec<Change>, PlaylistCue), Problem> {
    let (mut after, mut changes) = (playlist.clone(), Vec::new());
    for setting in settings {
        let mut setting = setting.clone();
        let field = setting.field;
        let before: Vec<_> = places.iter().map(|at| now_of_item(field, &after, *at)).collect();
        if setting.to == Given::Toggle {
            // What is heard, also where it is the playlist's.
            let heard = |now: &Option<Given>| match now {
                Some(Given::Word("none")) => Some(on_off(playlist.speed.preserve_pitch)),
                now => now.clone(),
            };
            setting.to = toggled(&before.iter().map(heard).collect::<Vec<_>>());
        }
        for at in places {
            let file_secs = length(*at).unwrap_or(f64::INFINITY);
            let item = after.items.get(*at).and_then(|item| setting.on_item(item, playlist, file_secs));
            after.items[*at] = item.ok_or(Problem::CannotBe { field })?;
        }
        let to = shared(places.iter().map(|at| now_of_item(field, &after, *at)));
        changes.push(Change { setting, from: shared(before), to, skipped: Vec::new(), limited: None });
    }
    Ok((changes, after))
}

/// The names `field` can be set to.
pub(in crate::command) fn names(field: Field, show: &Show) -> Vec<&String> {
    match field {
        Field::Bus | Field::Effect(_, EffectPart::SideChain) => {
            show.busses.iter().map(|bus| &bus.name).collect()
        }
        Field::Input => show.inputs.iter().map(|input| &input.name).collect(),
        Field::Device => devices(show).map(|(_, name)| name).collect(),
        Field::Stopwatch => stopwatches(show).map(|(_, name)| name).collect(),
        _ => Vec::new(),
    }
}

/// What of `all` is called `typed`, or `library/typed`; `names` gives the library's name and its own. Else none
/// (`Err(None)`), or several, of which this names one.
fn in_libraries<'a, T>(
    all: &'a [T],
    typed: &str,
    names: impl Fn(&'a T) -> (&'a str, &'a str),
) -> Result<&'a T, Option<(String, String)>> {
    let full = |one: &'a T| {
        let (library, name) = names(one);
        format!("{library}/{name}")
    };
    let mut found = all.iter().filter(|one| same_name(names(one).1, typed));
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one),
        (Some(one), Some(_)) => Err(Some((names(one).1.to_owned(), full(one)))),
        (None, _) => all.iter().find(|one| same_name(&full(one), typed)).ok_or(None),
    }
}

/// The curve called `typed`, or `library/typed`.
pub(super) fn library_curve<'a>(all: &'a [LibraryCurve], typed: &str) -> Result<&'a FadeCurve, Problem> {
    let found = in_libraries(all, typed, |curve| (&curve.library, curve.name()));
    found.map(|curve| &curve.curve).map_err(|several| match several {
        Some((name, typed)) => Problem::SeveralCurves { name, typed },
        None => Problem::NoCurve { name: typed.to_owned() },
    })
}

/// The chain of effects called `typed`, or `library/typed`.
pub(super) fn library_chain<'a>(all: &'a [LibraryChain], typed: &str) -> Result<&'a LibraryChain, Problem> {
    let found = in_libraries(all, typed, |chain| (&chain.library, chain.name()));
    found.map_err(|several| match several {
        Some((name, typed)) => Problem::SeveralChains { name, typed },
        None => Problem::NoChain { name: typed.to_owned() },
    })
}
