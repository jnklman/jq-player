//! The markers of a sound cue: places to jump to, and triggers, which start a cue when playback passes them.

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::cue::{Cue, CueKind};
use super::sound::{SoundCue, round_ms};
use super::written::omit_in_file;
use super::{CueId, Show, new_id};

/// A place in a cue and what it is for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "Written", into = "Written")]
pub struct Mark {
    /// Seconds in cue time.
    pub at: f64,
    pub does: MarkFunction,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MarkFunction {
    /// Somewhere to jump to or to leave a vamp at. Those are addressed by number ([`jump_marks`]), triggers do not
    /// count among them.
    Jump,
    /// Starts a cue.
    Trigger(MarkTrigger),
}

/// A [`Mark`] in JSON: a jump mark is a plain number, as every mark was before there were others.
#[derive(Serialize, Deserialize)]
#[serde(untagged, expecting = "a mark: a time, or a time with a trigger")]
enum Written {
    Jump(f64),
    Trigger { at: f64, trigger: MarkTrigger },
}

impl From<Written> for Mark {
    fn from(written: Written) -> Self {
        match written {
            Written::Jump(at) => Self::jump(at),
            Written::Trigger { at, trigger } => Self { at, does: MarkFunction::Trigger(trigger) },
        }
    }
}

impl From<Mark> for Written {
    fn from(mark: Mark) -> Self {
        match mark.does {
            MarkFunction::Jump => Self::Jump(mark.at),
            MarkFunction::Trigger(trigger) => Self::Trigger { at: mark.at, trigger },
        }
    }
}

new_id! {
    /// Tells the triggers of one cue apart. Linked cues and copies of a cue have the same ones.
    TriggerId
}

/// What a trigger starts, and when.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MarkTrigger {
    #[serde(default)]
    pub id: TriggerId,
    /// `None`: nothing chosen yet.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub starts: Option<CueStart>,
    /// Counts only where the cue repeats ([`SoundCue::repeat_at`]); elsewhere the trigger fires whenever it is passed.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub passes: Passes,
}

/// The cue a trigger starts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CueStart {
    /// One of the list. It stays here when that one is deleted, and counts as missing.
    Link(CueId),
}

/// The passes of a loop or vamp on which a trigger fires, counted from 1. In JSON a list, or null for every one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Option<Vec<u32>>", into = "Option<Vec<u32>>")]
pub enum Passes {
    #[default]
    Every,
    /// Sorted, each once, none of them 0, and at least one: made by [`Passes::only`].
    Only(Vec<u32>),
}

impl From<Option<Vec<u32>>> for Passes {
    fn from(passes: Option<Vec<u32>>) -> Self {
        passes.map_or(Self::Every, Self::only)
    }
}

impl From<Passes> for Option<Vec<u32>> {
    fn from(passes: Passes) -> Self {
        match passes {
            Passes::Every => None,
            Passes::Only(passes) => Some(passes),
        }
    }
}

impl Passes {
    /// The highest pass that can be typed.
    pub const MAX: u32 = 9_999;

    /// These passes; every one if there are none among them.
    pub fn only(passes: impl IntoIterator<Item = u32>) -> Self {
        let mut passes: Vec<u32> = passes.into_iter().filter(|&pass| pass > 0).collect();
        passes.sort_unstable();
        passes.dedup();
        if passes.is_empty() { Self::Every } else { Self::Only(passes) }
    }

    /// Reads a list such as `2, 5, 8-10`; an empty text is every pass. `None` if it is no such list.
    pub fn parse(text: &str) -> Option<Self> {
        let number = |text: &str| -> Option<u32> {
            let text = text.trim();
            // `parse` would take a sign.
            let digits = text.bytes().all(|digit| digit.is_ascii_digit());
            text.parse().ok().filter(|number| digits && (1..=Self::MAX).contains(number))
        };
        if text.trim().is_empty() {
            return Some(Self::Every);
        }
        let mut passes = Vec::new();
        for item in text.split(',') {
            // Also with an en dash, as ranges are printed.
            let (first, last) = match item.split_once(['-', '–']) {
                Some((first, last)) => (number(first)?, number(last)?),
                None => (number(item)?, number(item)?),
            };
            if first > last {
                return None;
            }
            passes.extend(first..=last);
        }
        Some(Self::only(passes))
    }

    /// Whether `pass` (from 1) is one of them.
    pub fn includes(&self, pass: u32) -> bool {
        match self {
            Self::Every => true,
            Self::Only(passes) => passes.binary_search(&pass).is_ok(),
        }
    }
}

/// As [`Passes::parse`] reads it: three and more in a row as a range, nothing for every pass.
impl fmt::Display for Passes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::Only(passes) = self else { return Ok(()) };
        for (i, row) in passes.chunk_by(|pass, next| pass.checked_add(1) == Some(*next)).enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            match row {
                [first, _, .., last] => write!(f, "{first}-{last}")?,
                [first, second] => write!(f, "{first}, {second}")?,
                _ => write!(f, "{}", row[0])?,
            }
        }
        Ok(())
    }
}

impl Mark {
    pub fn jump(at: f64) -> Self {
        Self { at, does: MarkFunction::Jump }
    }

    /// Jump marks at these times.
    pub fn jumps(times: impl IntoIterator<Item = f64>) -> Vec<Self> {
        times.into_iter().map(Self::jump).collect()
    }

    /// A new trigger, on every pass.
    pub fn trigger(at: f64, starts: Option<CueStart>) -> Self {
        Self { at, does: MarkFunction::Trigger(MarkTrigger { starts, ..MarkTrigger::default() }) }
    }

    pub fn is_jump(&self) -> bool {
        self.does == MarkFunction::Jump
    }

    pub fn as_trigger(&self) -> Option<&MarkTrigger> {
        match &self.does {
            MarkFunction::Trigger(trigger) => Some(trigger),
            MarkFunction::Jump => None,
        }
    }

    pub fn as_trigger_mut(&mut self) -> Option<&mut MarkTrigger> {
        match &mut self.does {
            MarkFunction::Trigger(trigger) => Some(trigger),
            MarkFunction::Jump => None,
        }
    }

    /// The same at `at`, a trigger as one of its own.
    pub(crate) fn copy_to(&self, at: f64) -> Self {
        let mut copy = Self { at, ..self.clone() };
        if let Some(trigger) = copy.as_trigger_mut() {
            trigger.id = TriggerId::new();
        }
        copy
    }

    /// Whether it does the same as `other`, whatever the ids of triggers.
    pub(crate) fn does_same(&self, other: &Self) -> bool {
        match (&self.does, &other.does) {
            (MarkFunction::Jump, MarkFunction::Jump) => true,
            (MarkFunction::Trigger(one), MarkFunction::Trigger(other)) => {
                (&one.starts, &one.passes) == (&other.starts, &other.passes)
            }
            _ => false,
        }
    }
}

/// Times as the jump marks of a cue keep them: sorted, each (to the millisecond) once.
pub fn tidy_marks(times: impl IntoIterator<Item = f64>) -> Vec<f64> {
    let mut times: Vec<f64> = times.into_iter().map(round_ms).collect();
    times.sort_by(f64::total_cmp);
    times.dedup();
    times
}

/// Marks in order; those at the same time as they are.
pub fn sort_marks(marks: &mut [Mark]) {
    marks.sort_by(|one, other| one.at.total_cmp(&other.at));
}

/// The times of the marks to jump to, in the order of `marks`: what a mark number counts in.
pub fn jump_marks(marks: &[Mark]) -> Vec<f64> {
    marks.iter().filter(|mark| mark.is_jump()).map(|mark| mark.at).collect()
}

/// `marks` with its jump marks at `times` instead; the triggers stay as they are.
pub fn with_jump_marks(marks: &[Mark], times: impl IntoIterator<Item = f64>) -> Vec<Mark> {
    let mut next = Mark::jumps(times);
    next.extend(marks.iter().filter(|mark| !mark.is_jump()).cloned());
    sort_marks(&mut next);
    next
}

/// Gives the triggers of `new`, which take the place of the marks `old`, the ids of their counterparts there, and those
/// that start nothing what the counterparts start. The counterpart is the one with the same id, or else the next
/// without one.
pub fn keep_triggers(new: &mut [Mark], old: &[Mark]) {
    let mut left: Vec<&MarkTrigger> = old.iter().filter_map(Mark::as_trigger).collect();
    let mut unknown = Vec::new();
    let keep = |trigger: &mut MarkTrigger, own: &MarkTrigger| {
        trigger.id = own.id;
        if trigger.starts.is_none() {
            trigger.starts.clone_from(&own.starts);
        }
    };
    for trigger in new.iter_mut().filter_map(Mark::as_trigger_mut) {
        match left.iter().position(|own| own.id == trigger.id) {
            Some(at) => keep(trigger, left.remove(at)),
            None => unknown.push(trigger),
        }
    }
    unknown.into_iter().zip(left).for_each(|(trigger, own)| keep(trigger, own));
}

impl SoundCue {
    /// The times of the marks to jump to ([`jump_marks`]).
    pub fn jump_marks(&self) -> Vec<f64> {
        jump_marks(&self.marks)
    }

    /// Puts the marks to jump to at `times`; the triggers stay as they are.
    pub fn set_jump_marks(&mut self, times: impl IntoIterator<Item = f64>) {
        self.marks = with_jump_marks(&self.marks, times);
    }

    /// Its triggers with their times.
    pub fn triggers(&self) -> impl Iterator<Item = (f64, &MarkTrigger)> {
        self.marks.iter().filter_map(|mark| Some((mark.at, mark.as_trigger()?)))
    }
}

impl Cue {
    /// The triggers of its own marks, with their times (not those of a group's cues).
    pub fn triggers(&self) -> impl Iterator<Item = (f64, &MarkTrigger)> {
        let sound = if let CueKind::Sound(sound) = &self.kind { Some(sound) } else { None };
        sound.into_iter().flat_map(SoundCue::triggers)
    }

    /// Does `change` to its triggers, and to those of the cues inside it.
    pub fn change_triggers(&mut self, change: &mut impl FnMut(&mut MarkTrigger)) {
        match &mut self.kind {
            CueKind::Sound(sound) => sound.marks.iter_mut().filter_map(Mark::as_trigger_mut).for_each(change),
            CueKind::Group(group) => group.cues.iter_mut().for_each(|cue| cue.change_triggers(change)),
            _ => {}
        }
    }

    /// Lets its triggers, and those of the cues inside it, start none of the list's cues.
    pub fn forget_links(&mut self) {
        self.change_triggers(&mut |trigger| {
            if let Some(CueStart::Link(_)) = trigger.starts {
                trigger.starts = None;
            }
        });
    }

    /// Gives a trigger with the id of an earlier one of the same cue (copied by hand in the show file) one of its own.
    pub fn mend_marks(&mut self) {
        match &mut self.kind {
            CueKind::Sound(sound) => {
                let mut seen = HashSet::new();
                for trigger in sound.marks.iter_mut().filter_map(Mark::as_trigger_mut) {
                    if !seen.insert(trigger.id) {
                        trigger.id = TriggerId::new();
                    }
                }
            }
            CueKind::Group(group) => group.cues.iter_mut().for_each(Cue::mend_marks),
            _ => {}
        }
    }
}

impl Show {
    /// The cue a trigger starts; `None` if none is chosen or it is not in the list (any more).
    pub fn started_by(&self, trigger: &MarkTrigger) -> Option<&Cue> {
        match trigger.starts.as_ref()? {
            CueStart::Link(id) => self.cue(*id).filter(|cue| !cue.is_scene() && self.is_in_list(cue.id)),
        }
    }

    /// Whether the triggers of cue `id` lead back to it: they start it, or a cue that does so in turn by its own
    /// triggers, as a start cue or as a group with such a cue in it.
    pub fn triggers_itself(&self, id: CueId) -> bool {
        self.cue(id).is_some_and(|cue| self.lead_back(id, cue.triggers().map(|(_, trigger)| trigger)))
    }

    /// Whether `triggers`, as triggers of cue `id`, lead back to it (see [`Show::triggers_itself`]). They need not be in the
    /// show, as those of a draft.
    pub fn lead_back<'a>(&self, id: CueId, triggers: impl Iterator<Item = &'a MarkTrigger>) -> bool {
        let started = |trigger: &MarkTrigger| self.started_by(trigger).map(|cue| cue.id);
        let mut next: Vec<CueId> = triggers.filter_map(started).collect();
        let mut seen = HashSet::new();
        while let Some(at) = next.pop() {
            let Some(cue) = self.cue(at).filter(|_| seen.insert(at)) else { continue };
            if cue.holds(id) {
                return true;
            }
            next.extend(cue.triggers().filter_map(|(_, trigger)| started(trigger)));
            match &cue.kind {
                CueKind::Group(group) => next.extend(group.cues.iter().map(|cue| cue.id)),
                kind if kind.starts() => {
                    next.extend(
                        kind.targets().into_iter().flat_map(|targets| self.chosen_targets(at, targets)),
                    );
                }
                _ => {}
            }
        }
        false
    }
}

#[cfg(test)]
mod tests;
