//! The cues a command names: `cue 1`, `cue 1 thru 5 + 8 - 3`, `running - cue 2`.

use std::collections::{BTreeSet, HashMap};

use jq_show::{Cue, CueId};

use super::{Problem, Scene};
use crate::osc;

/// What one word or number stands for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Who {
    Selected,
    Running,
    Playhead,
    /// A cue's number, or a pattern that several have.
    Number(String),
}

impl Who {
    /// The words that stand for cues.
    pub const WORDS: &[(&str, Self)] =
        &[("selected", Self::Selected), ("playhead", Self::Playhead), ("running", Self::Running)];

    /// As it is typed, but for a number's quotes.
    fn name(&self) -> String {
        match self {
            Self::Number(number) => number.clone(),
            who => Self::WORDS.iter().find(|(_, other)| other == who).map_or("", |(word, _)| word).to_owned(),
        }
    }
}

/// One cue, or what stands for several, or a range.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Term {
    pub from: Who,
    pub to: Option<Who>,
    /// Taken out of those before it.
    pub without: bool,
}

/// Cues as they were typed; never empty.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick(pub(super) Vec<Term>);

impl Pick {
    pub(super) fn selected() -> Self {
        Self(vec![Term { from: Who::Selected, to: None, without: false }])
    }

    /// Whether it is just `selected`.
    pub(super) fn is_selected(&self) -> bool {
        matches!(&self.0[..], [Term { from: Who::Selected, to: None, .. }])
    }

    /// Whether it is `cue *`: every cue.
    pub(super) fn is_all(&self) -> bool {
        matches!(&self.0[..], [Term { from: Who::Number(number), to: None, .. }] if number == "*")
    }

    /// The cues it means, in the order of the show. `listed`: only those of the main list.
    pub(super) fn cues(&self, scene: &Scene, listed: bool) -> Result<Vec<CueId>, Problem> {
        let mut picked: Vec<CueId> = Vec::new();
        for Term { from, to, without } in &self.0 {
            let cues = match to {
                Some(to) => range(from, to, scene, listed)?,
                None => named(from, scene, listed)?,
            };
            if !without {
                let new: Vec<CueId> = cues.into_iter().filter(|cue| !picked.contains(cue)).collect();
                picked.extend(new);
                continue;
            }
            // A group is taken whole.
            let inside = |cue: &CueId| {
                let mut groups = picked.iter().filter_map(|id| scene.show.cue(*id));
                !picked.contains(cue) && groups.any(|group| group.descendants().contains(cue))
            };
            if cues.iter().any(inside) {
                return Err(Problem::InGroup { name: from.name() });
            }
            picked.retain(|cue| !cues.contains(cue));
        }
        if picked.is_empty() {
            return Err(Problem::NoneLeft);
        }
        if picked.len() > 1 {
            let order: HashMap<CueId, usize> =
                scene.show.all().into_iter().enumerate().map(|(at, cue)| (cue.id, at)).collect();
            picked.sort_by_key(|cue| order.get(cue).copied());
        }
        Ok(picked)
    }
}

/// The cues `who` means now, none if there are none. The own ones of soundboard buttons and triggers are left alone:
/// commands are only for the cue list.
pub(super) fn meant(who: &Who, scene: &Scene, listed: bool) -> Vec<CueId> {
    let mut cues = everywhere(who, scene, listed);
    cues.retain(|cue| scene.show.is_in_list(*cue) && (!listed || scene.show.index_of(*cue).is_some()));
    cues
}

/// The same, with those of soundboard buttons and triggers.
fn everywhere(who: &Who, scene: &Scene, listed: bool) -> Vec<CueId> {
    match who {
        Who::Selected => scene.selected.to_vec(),
        Who::Running => (scene.active)(),
        Who::Playhead => scene.playhead.into_iter().collect(),
        Who::Number(number) => osc::cues_numbered(scene.show, number, listed),
    }
}

/// The cues `who` means.
fn named(who: &Who, scene: &Scene, listed: bool) -> Result<Vec<CueId>, Problem> {
    let cues = meant(who, scene, listed);
    if !cues.is_empty() {
        return Ok(cues);
    }
    if listed && !meant(who, scene, false).is_empty() {
        return Err(Problem::NotListed { name: who.name() });
    }
    if *who != Who::Running && !everywhere(who, scene, false).is_empty() {
        return Err(Problem::OwnCue);
    }
    Err(match who {
        Who::Selected => Problem::NoneSelected,
        Who::Playhead => Problem::NoPlayhead,
        Who::Running => Problem::NoneRuns,
        Who::Number(number) => Problem::NoCue { name: number.clone() },
    })
}

/// `12.5` as a number to compare with others: part by part, so that 3.10 comes after 3.9.
fn numbered(number: &str) -> Option<Vec<u64>> {
    number.split('.').map(|part| part.parse().ok()).collect()
}

/// The cues with a number from `from` to `to` in the list `there` is in (`None`: the main list), if there are any.
fn between(from: &Who, to: &Who, there: Option<CueId>, scene: &Scene) -> Option<Vec<CueId>> {
    let (Who::Number(from), Who::Number(to)) = (from, to) else { return None };
    let (from, to) = (numbered(from)?, numbered(to)?);
    let range = from.clone().min(to.clone())..=from.max(to);
    let list = there.and_then(|cue| scene.show.siblings(cue)).unwrap_or(&scene.show.cues);
    let fits = |cue: &&Cue| !cue.is_scene() && numbered(&cue.number).is_some_and(|it| range.contains(&it));
    let cues: Vec<CueId> = list.iter().filter(fits).map(|cue| cue.id).collect();
    (!cues.is_empty()).then_some(cues)
}

/// The cues from `from` to `to` in the list both are in, without the scenes; either may come first. Where no cue has
/// one of the numbers, it goes as far as there are cues between them.
fn range(from: &Who, to: &Who, scene: &Scene, listed: bool) -> Result<Vec<CueId>, Problem> {
    let ends = match (named(from, scene, listed), named(to, scene, listed)) {
        (Ok(from), Ok(to)) => [from, to].concat(),
        (Err(missing @ Problem::NoCue { .. }), other) | (other, Err(missing @ Problem::NoCue { .. })) => {
            let there = match other {
                Err(Problem::NoCue { .. }) => None,
                other => other?.first().copied(),
            };
            between(from, to, there, scene).ok_or(missing)?
        }
        (Err(problem), _) | (_, Err(problem)) => return Err(problem),
    };
    let list: &[Cue] = ends.first().and_then(|cue| scene.show.siblings(*cue)).unwrap_or_default();
    let places: Option<Vec<usize>> =
        ends.iter().map(|end| list.iter().position(|cue| cue.id == *end)).collect();
    let ends = places.and_then(|places| Some((*places.iter().min()?, *places.iter().max()?)));
    let Some(cues) = ends.and_then(|(first, last)| list.get(first..=last)) else {
        return Err(Problem::Apart { from: from.name(), to: to.name() });
    };
    Ok(cues.iter().filter(|cue| !cue.is_scene()).map(|cue| cue.id).collect())
}

/// Items of a playlist as they were typed, counted from 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ItemTerm {
    pub from: usize,
    /// The last of a range.
    pub to: Option<usize>,
    /// Taken out of those before it.
    pub without: bool,
}

/// The places, from 0, of `items` in a playlist of `count`.
pub(super) fn places(items: &[ItemTerm], count: usize) -> Result<Vec<usize>, Problem> {
    let mut picked = BTreeSet::new();
    for ItemTerm { from, to, without } in items {
        let (first, last) = to.map_or((*from, *from), |to| (*from.min(&to), *from.max(&to)));
        // A range goes as far as there are items, as one of cues does.
        if first > count {
            return Err(Problem::NoItem { item: first, count });
        }
        for place in first.saturating_sub(1)..last.min(count) {
            if *without {
                picked.remove(&place)
            } else {
                picked.insert(place)
            };
        }
    }
    if picked.is_empty() { Err(Problem::NoneLeft) } else { Ok(picked.into_iter().collect()) }
}
