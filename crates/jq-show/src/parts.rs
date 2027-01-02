//! The parts of a sound cue: which ranges of its file play, in which
//! order, how often, how loud and which way round, without touching the file.
//!
//! The parts laid end to end are the cue's own time line, *cue time*;
//! every other position of the cue (start, end, vamps, marks, position cues)
//! counts in it. Without parts cue time is file time.
//!
//! Here are the model ([`Part`]), the mapping between cue and file time,
//! the resolution of the joins for playback ([`SoundCue::resolve`]) and the
//! edits the editor makes ([`SoundCue::split_part_at`] and the others) and
//! the command line's ([`SoundCue::set_parts`]), each of which carries marks
//! and vamps along with their material and returns a [`Remap`] of the cue's
//! old positions to its new ones. They all do that the same way: an edit
//! that knows where each new pass came from says so, a whole new list is
//! matched to the old one through the file.

use std::collections::HashMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::model::{
    CueId, CueKind, Mark, MarkTrigger, PositionTo, Show, SoundCue, Targets, Vamp, omit_in_file, omit_one,
    sort_marks,
};

/// The shortest fade at a join (the loop crossfade's length): a fade of 0
/// still takes this long, so a join never clicks.
pub const MIN_FADE: f64 = 0.005;
/// Length of a level fade between continuous parts when none is given.
pub const DEFAULT_LEVEL_FADE: f64 = 0.3;
/// Crossfades longer than this are equal power, shorter ones linear.
pub(crate) const POWER_ABOVE: f64 = 0.010;
/// The range of a part's level, dB.
pub const PART_GAIN_MIN: f64 = -60.0;
pub const PART_GAIN_MAX: f64 = 12.0;

/// The most passes of a part that play, far more than the program lets anybody set: each takes memory, and a file
/// written by hand can ask for billions.
const MAX_PASSES: u32 = 10_000;

/// Two positions this close are the same (seconds).
const EPS: f64 = 1e-9;

/// A part of the file (or silence) the cue plays, with the fade into it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    #[serde(flatten)]
    pub material: Material,
    /// Seconds the fade into this part takes; `None` is the default
    /// (a crossfade of [`MIN_FADE`], a level fade of [`DEFAULT_LEVEL_FADE`]).
    /// It plays shorter where the fade at the other end of a pass leaves it
    /// less.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade: Option<f64>,
    /// Seconds of that fade before the split (0…fade); `None` places it
    /// automatically.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub fade_before: Option<f64>,
}

/// What a part plays: a range of the file, or silence.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Material {
    /// So many seconds of silence.
    Silence { silence: f64 },
    /// From `from` to `to` (seconds in the file), `times` times in a row, at
    /// `gain_db` (−60…+12); `reversed`: backwards, from `to` down to `from`.
    File {
        from: f64,
        to: f64,
        #[serde(default = "one", skip_serializing_if = "omit_one")]
        times: u32,
        #[serde(default, skip_serializing_if = "omit_in_file")]
        gain_db: f64,
        #[serde(default, skip_serializing_if = "omit_in_file")]
        reversed: bool,
    },
}

fn one() -> u32 {
    1
}

impl Part {
    /// `from`–`to` of the file, once, at full level.
    pub fn file(from: f64, to: f64) -> Self {
        let material = Material::File { from, to, times: 1, gain_db: 0.0, reversed: false };
        Self { material, fade: None, fade_before: None }
    }

    /// `secs` of silence.
    pub fn silence(secs: f64) -> Self {
        Self { material: Material::Silence { silence: secs }, fade: None, fade_before: None }
    }

    /// The same part played `times` times (a silence has no passes).
    pub fn times(mut self, n: u32) -> Self {
        if let Material::File { times, .. } = &mut self.material {
            *times = n;
        }
        self
    }

    /// The same part at `db` (a silence has no level).
    pub fn gain(mut self, db: f64) -> Self {
        if let Material::File { gain_db, .. } = &mut self.material {
            *gain_db = db;
        }
        self
    }

    /// The same part played backwards, or forwards (a silence has no direction).
    pub fn reversed(mut self, backwards: bool) -> Self {
        if let Material::File { reversed, .. } = &mut self.material {
            *reversed = backwards;
        }
        self
    }

    /// The part as it is heard in a cue that plays as a whole backwards (`in_reversed`), or not: the other way round then.
    pub fn heard(self, in_reversed: bool) -> Self {
        self.reversed(self.is_reversed() != in_reversed)
    }

    pub fn is_reversed(&self) -> bool {
        matches!(self.material, Material::File { reversed: true, .. })
    }

    /// The same part with a fade of `fade` into it, `before` of it before the split.
    pub fn fade(self, fade: Option<f64>, before: Option<f64>) -> Self {
        Self { fade, fade_before: before, ..self }
    }

    pub fn is_silence(&self) -> bool {
        matches!(self.material, Material::Silence { .. })
    }

    /// How often it plays in a row (a silence once).
    pub fn passes(&self) -> u32 {
        match self.material {
            Material::Silence { .. } => 1,
            Material::File { times, .. } => times.min(MAX_PASSES),
        }
    }

    /// Its level, dB (a silence 0), within the part range.
    pub fn gain_db(&self) -> f64 {
        match self.material {
            Material::Silence { .. } => 0.0,
            Material::File { gain_db, .. } if gain_db.is_finite() => {
                gain_db.clamp(PART_GAIN_MIN, PART_GAIN_MAX)
            }
            Material::File { .. } => 0.0,
        }
    }

    /// Its place in a file of `file_secs` seconds (`from`, `to`), clamped to
    /// the file; `None` for silence.
    pub fn range(&self, file_secs: f64) -> Option<(f64, f64)> {
        match self.material {
            Material::Silence { .. } => None,
            Material::File { from, to, .. } => {
                let from = from.max(0.0).min(file_secs);
                Some((from, to.min(file_secs).max(from)))
            }
        }
    }

    /// Seconds one pass lasts in a file of `file_secs` seconds.
    pub(crate) fn pass_len(&self, file_secs: f64) -> f64 {
        match self.material {
            Material::Silence { silence } => silence.max(0.0),
            Material::File { .. } => self.range(file_secs).map_or(0.0, |(from, to)| to - from),
        }
    }

    /// Seconds all its passes last.
    pub fn len(&self, file_secs: f64) -> f64 {
        self.pass_len(file_secs) * f64::from(self.passes())
    }

    /// Plays nothing, whatever the file: no passes, or its end not behind its start.
    pub fn is_empty(&self) -> bool {
        match self.material {
            Material::Silence { silence } => silence.is_nan() || silence <= 0.0,
            Material::File { from, to, times, .. } => {
                times == 0 || from.is_nan() || to.is_nan() || to <= from
            }
        }
    }
}

/// One pass of a part placed in the cue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub part: usize,
    /// Which pass of the part, from 0.
    pub pass: u32,
    /// Where it starts, cue seconds.
    pub at: f64,
    pub len: f64,
    /// Where its range of the file starts (reversed, it plays from that range's end down to here); `None` is silence.
    pub from: Option<f64>,
    pub reversed: bool,
}

impl Span {
    pub fn end(&self) -> f64 {
        self.at + self.len
    }

    /// The file time it plays `offset` seconds into it; `None` in silence.
    pub fn file_at(&self, offset: f64) -> Option<f64> {
        Some(self.from? + if self.reversed { self.len - offset } else { offset })
    }
}

/// Every pass of `parts` in a file of `file_secs` seconds, laid end to end.
pub fn spans(parts: &[Part], file_secs: f64) -> Vec<Span> {
    let mut at = 0.0;
    let mut spans = Vec::new();
    for (part, s) in parts.iter().enumerate() {
        let len = s.pass_len(file_secs);
        let from = s.range(file_secs).map(|(from, _)| from);
        for pass in 0..s.passes() {
            spans.push(Span { part, pass, at, len, from, reversed: s.is_reversed() });
            at += len;
        }
    }
    spans
}

/// Where a cue time lies in the parts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub part: usize,
    pub pass: u32,
    /// Seconds into the pass.
    pub offset: f64,
    /// The file time it plays; `None` in silence.
    pub file: Option<f64>,
}

/// One pass as playback plays it: where it lies, how loud, and the fade
/// into it, all decided (the engine only clamps).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pass {
    pub part: usize,
    pub pass: u32,
    /// Cue seconds it starts at.
    pub at: f64,
    /// File seconds its range starts at (see [`Span::from`]); `None` is silence.
    pub from: Option<f64>,
    pub reversed: bool,
    /// Seconds it lasts.
    pub len: f64,
    /// Its level, dB (silence 0).
    pub gain_db: f64,
    /// Seconds of the fade into it before the split (in the previous pass).
    pub before: f64,
    /// Seconds of the fade into it after the split.
    pub after: f64,
    /// An equal-power crossfade instead of a linear one.
    pub power: bool,
}

impl Pass {
    /// Its level as a factor.
    pub fn gain(&self) -> f64 {
        10f64.powf(self.gain_db / 20.0)
    }
}

/// How a pass follows the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    /// The file goes on the same way round at the same level (or silence follows silence).
    Same,
    /// The file goes on at another level.
    Level,
    /// Anything else.
    Jump,
}

/// How pass `next` follows pass `prev`: what kind of fade joins them.
pub fn join(prev: &Pass, next: &Pass) -> Join {
    let continuous = match (prev.from, next.from) {
        (Some(_), Some(_)) if prev.reversed != next.reversed => false,
        (Some(p), Some(n)) if prev.reversed => (n + next.len - p).abs() < EPS,
        (Some(p), Some(n)) => (p + prev.len - n).abs() < EPS,
        (None, None) => true,
        _ => false,
    };
    if !continuous {
        Join::Jump
    } else if prev.from.is_none() || prev.gain_db == next.gain_db {
        Join::Same
    } else {
        Join::Level
    }
}

impl SoundCue {
    pub fn has_parts(&self) -> bool {
        !self.parts.is_empty()
    }

    /// Its parts as they are heard: in a cue played backwards ([`SoundCue::reversed`]) each the other way round than it is
    /// set, and without parts the whole file as one. Empty where the file plays as it is (or how long it is, is not known).
    pub fn heard_parts(&self, file_secs: f64) -> Vec<Part> {
        if self.reversed && !self.has_parts() && file_secs.is_finite() && file_secs > 0.0 {
            return vec![Part::file(0.0, file_secs).reversed(true)];
        }
        self.parts.iter().map(|part| part.heard(self.reversed)).collect()
    }

    /// Every pass of it as it is heard; empty where the file plays as it is.
    pub fn spans(&self, file_secs: f64) -> Vec<Span> {
        spans(&self.heard_parts(file_secs), file_secs)
    }

    /// [`SoundCue::spans`], or its file as one pass.
    fn timeline(&self, file_secs: f64) -> Vec<Span> {
        let spans = self.spans(file_secs);
        if self.has_parts() || !spans.is_empty() {
            return spans;
        }
        vec![Span { part: 0, pass: 0, at: 0.0, len: file_secs, from: Some(0.0), reversed: false }]
    }

    /// Plays it backwards as a whole, or forwards again: what was heard last comes first, and a part that is set to play
    /// backwards itself plays forwards in it. Marks, vamps, start and end go with their material (see
    /// [`SoundCue::reverse_parts`]), as they count in what is heard; without parts they stay where they are while the
    /// length of the file is not known.
    pub fn set_reversed(&mut self, reversed: bool, file_secs: f64) -> Remap {
        if self.reversed == reversed {
            return Remap::identity();
        }
        if self.has_parts() {
            let remap = self.reverse_parts(0..self.parts.len(), file_secs);
            // Only their order has changed, not how each is set.
            self.parts.iter_mut().for_each(|part| *part = part.reversed(!part.is_reversed()));
            self.reversed = reversed;
            return remap;
        }
        let old = self.timeline(file_secs);
        self.reversed = reversed;
        if !file_secs.is_finite() || file_secs <= 0.0 {
            return Remap::identity();
        }
        let link = Link { pass: 0, offset: 0.0, at: 0.0, len: file_secs, primary: true, turned: true };
        self.relink(old, Vec::new(), vec![link])
    }

    /// Seconds the cue's time line lasts with a file of `file_secs` seconds:
    /// the parts end to end, or the file.
    pub fn cue_length(&self, file_secs: f64) -> f64 {
        if self.has_parts() { self.parts.iter().map(|s| s.len(file_secs)).sum() } else { file_secs }
    }

    /// Where it ends in cue time with a file of `file_secs` seconds: at its end position, or that of its time line.
    pub fn end_secs(&self, file_secs: f64) -> f64 {
        let length = self.cue_length(file_secs);
        self.end.map_or(length, |end| end.min(length))
    }

    /// Seconds of its time line one pass plays, from its start to its end.
    pub fn range_secs(&self, file_secs: f64) -> f64 {
        (self.end_secs(file_secs) - self.start.max(0.0)).max(0.0)
    }

    /// The level of its loudest part, dB; 0 without parts (or with
    /// silence only). Playback counts it into the show's maximum level: the
    /// cue plays at its level plus this one, each part this much below
    /// its own level.
    pub fn loudest_part_db(&self) -> f64 {
        self.parts
            .iter()
            .filter(|s| !s.is_silence() && !s.is_empty())
            .map(Part::gain_db)
            .reduce(f64::max)
            .unwrap_or(0.0)
    }

    /// How part `index` follows the part before it, and the first of its
    /// passes as playback plays it (with the fade into it); `None` for the
    /// first part, one that plays nothing, or one that is not there.
    pub fn join_into(&self, index: usize, file_secs: f64) -> Option<(Join, Pass)> {
        let passes = self.resolve(file_secs);
        let i = passes.iter().position(|p| p.part == index && p.pass == 0).filter(|&i| i > 0)?;
        Some((join(&passes[i - 1], &passes[i]), passes[i]))
    }

    /// The parts whose fade was shifted by hand (`fade_before` given) into a
    /// vamp: what of it lies inside the vamp is heard on every pass of it.
    pub fn fades_in_vamps(&self, file_secs: f64) -> Vec<usize> {
        let mut parts: Vec<usize> = self
            .resolve(file_secs)
            .into_iter()
            .filter(|p| p.pass == 0 && self.parts.get(p.part).is_some_and(|part| part.fade_before.is_some()))
            .filter(|p| {
                let (from, to) = (p.at - p.before, p.at + p.after);
                self.vamps.iter().any(|v| from.max(v.start) < to.min(v.end) - EPS)
            })
            .map(|p| p.part)
            .collect();
        parts.dedup();
        parts
    }

    /// Where cue time `t` lies in the parts; `None` without parts or
    /// outside them (the cue's end belongs to its last pass).
    pub(crate) fn locate(&self, t: f64, file_secs: f64) -> Option<Place> {
        let spans = self.spans(file_secs);
        let (i, offset) = locate(&spans, t, true).or_else(|| locate(&spans, t, false))?;
        let span = spans[i];
        Some(Place { part: span.part, pass: span.pass, offset, file: span.file_at(offset) })
    }

    /// The file time cue time `t` plays: itself without parts, `None` in
    /// silence or outside the parts.
    pub fn file_time(&self, t: f64, file_secs: f64) -> Option<f64> {
        if self.heard_parts(file_secs).is_empty() { Some(t) } else { self.locate(t, file_secs)?.file }
    }

    /// Every cue time at which file time `t` plays, in order.
    pub fn cue_times(&self, t: f64, file_secs: f64) -> Vec<f64> {
        let spans = self.spans(file_secs);
        if spans.is_empty() && !self.has_parts() {
            return vec![t];
        }
        let mut times: Vec<f64> = spans
            .into_iter()
            .filter_map(|span| {
                let from = span.from?;
                if span.reversed {
                    return (from + EPS < t && t <= from + span.len + EPS).then_some(span.end() - (t - from));
                }
                (from - EPS <= t && t < from + span.len - EPS).then_some(span.at + (t - from))
            })
            .collect();
        times.dedup_by(|a, b| (*a - *b).abs() < EPS);
        times
    }

    /// The passes playback plays, with their fades decided; empty without
    /// parts (the file plays as it is). Passes of no length are left out.
    pub fn resolve(&self, file_secs: f64) -> Vec<Pass> {
        let mut passes: Vec<Pass> = Vec::new();
        let parts = self.heard_parts(file_secs);
        for span in spans(&parts, file_secs) {
            if span.len <= EPS {
                continue;
            }
            let part = &parts[span.part];
            let mut pass = Pass {
                part: span.part,
                pass: span.pass,
                at: span.at,
                from: span.from,
                reversed: span.reversed,
                len: span.len,
                gain_db: if span.from.is_some() { part.gain_db() } else { 0.0 },
                before: 0.0,
                after: 0.0,
                power: false,
            };
            if let Some(prev) = passes.last() {
                let first = span.pass == 0;
                let (fade, fade_before) = if first { (part.fade, part.fade_before) } else { (None, None) };
                let kind = join(prev, &pass);
                let len = match kind {
                    Join::Same => 0.0,
                    Join::Level if first => fade.unwrap_or(DEFAULT_LEVEL_FADE).max(MIN_FADE),
                    Join::Jump if first => fade.unwrap_or(MIN_FADE).max(MIN_FADE),
                    _ => MIN_FADE,
                };
                if len > 0.0 {
                    (pass.before, pass.after) = self.placed(prev, &pass, len, fade_before);
                }
            }
            passes.push(pass);
        }
        for i in 1..passes.len() {
            // The fade into this pass's predecessor and the one out of it.
            let len = passes[i - 1].len;
            let (after, before) = share_pass(passes[i - 1].after, passes[i].before, len);
            (passes[i - 1].after, passes[i].before) = (after, before);
        }
        for i in 1..passes.len() {
            // Nothing follows the last pass, so its fade may take all of it.
            passes[i].after = passes[i].after.min(passes[i].len);
            let len = passes[i].before + passes[i].after;
            passes[i].power = join(&passes[i - 1], &passes[i]) == Join::Jump && len > POWER_ABOVE + EPS;
        }
        passes
    }

    /// How much of a fade of `len` seconds from pass `prev` into pass `next` lies before and after the split: as
    /// `fade_before` says, or automatically (outside a vamp that begins or ends there, else in the
    /// quieter of the two at a change of level, before the split at a jump).
    fn placed(&self, prev: &Pass, next: &Pass, len: f64, fade_before: Option<f64>) -> (f64, f64) {
        if let Some(before) = fade_before {
            let before = before.max(0.0).min(len);
            return (before, len - before);
        }
        let at_end = self.vamps.iter().any(|v| (v.end - next.at).abs() < EPS);
        let at_start = self.vamps.iter().any(|v| (v.start - next.at).abs() < EPS);
        match (at_end, at_start) {
            (true, true) => (MIN_FADE / 2.0, MIN_FADE / 2.0),
            (true, false) => (0.0, len),
            (false, true) => (len, 0.0),
            _ if join(prev, next) == Join::Level && next.gain_db >= prev.gain_db => (0.0, len),
            _ => (len, 0.0),
        }
    }

    /// How far (seconds) the fade into part `index` can reach before and after its split: over the pass on that side, as
    /// far as the fade at the pass's other end leaves it. `None` where no fade joins the part.
    pub fn fade_room(&self, index: usize, file_secs: f64) -> Option<(f64, f64)> {
        let passes = self.resolve(file_secs);
        let i = passes.iter().position(|p| p.part == index && p.pass == 0).filter(|&i| i > 0)?;
        if join(&passes[i - 1], &passes[i]) == Join::Same {
            return None;
        }
        let before = passes[i - 1].len - passes[i - 1].after;
        let after = passes[i].len - passes.get(i + 1).map_or(0.0, |next| next.before);
        Some((before, after))
    }
}

/// What of a pass of `len` seconds the fade into it (`after` seconds of it) and the one out of it (`before`) get, so
/// that they never meet: a fade that needs no more than half of the pass gets that, the other what is left; two that
/// need more get half each. The engine shares its frames in the same way (`jq_engine::Arrangement`).
fn share_pass(after: f64, before: f64, len: f64) -> (f64, f64) {
    let half = len / 2.0;
    (after.min(half.max(len - before)), before.min(half.max(len - after)))
}

/// The level at cue time `t` of resolved `passes` (dB): each pass's own,
/// and where a level fade joins two of them, the way from one to the other
/// even in dB across the fade; `None` outside the passes. A crossfade
/// changes no level (both sides play at their own).
pub fn level_at(passes: &[Pass], t: f64) -> Option<f64> {
    let i = passes
        .iter()
        .position(|p| p.at - EPS <= t && t < p.at + p.len - EPS)
        .or_else(|| passes.last().filter(|p| (t - (p.at + p.len)).abs() < EPS).map(|_| passes.len() - 1))?;
    let ramp = |prev: &Pass, next: &Pass| {
        let (from, to) = (next.at - next.before, next.at + next.after);
        let share = if to > from + EPS { ((t - from) / (to - from)).clamp(0.0, 1.0) } else { 1.0 };
        prev.gain_db + (next.gain_db - prev.gain_db) * share
    };
    let pass = &passes[i];
    if i > 0 && join(&passes[i - 1], pass) == Join::Level && t < pass.at + pass.after {
        return Some(ramp(&passes[i - 1], pass));
    }
    if let Some(next) = passes.get(i + 1)
        && join(pass, next) == Join::Level
        && t > next.at - next.before
    {
        return Some(ramp(pass, next));
    }
    Some(pass.gain_db)
}

/// The pass of `spans` that cue time `t` lies in and how far into it: the
/// one it starts (`right`) or ends (else).
fn locate(spans: &[Span], t: f64, right: bool) -> Option<(usize, f64)> {
    spans
        .iter()
        .position(|s| {
            if right { s.at - EPS <= t && t < s.end() - EPS } else { s.at + EPS < t && t <= s.end() + EPS }
        })
        .map(|i| (i, (t - spans[i].at).clamp(0.0, spans[i].len)))
}

/// Where a pass of an edited cue came from, as an edit that knows it says:
/// pass `pass` of the cue before the edit, from `offset` seconds into it; a
/// copy unless `primary`; `turned`: the other way round.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Origin {
    pass: usize,
    offset: f64,
    primary: bool,
    turned: bool,
}

/// A stretch of the material before an edit and where it is after it: `len`
/// seconds from `offset` into old pass `pass` now play from cue time `at`,
/// `turned` the other way round; a
/// copy unless `primary` (each stretch has at most one original).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Link {
    pass: usize,
    offset: f64,
    at: f64,
    len: f64,
    primary: bool,
    turned: bool,
}

impl Link {
    /// Where the material `offset` seconds into the old pass plays now.
    fn at(&self, offset: f64) -> f64 {
        let along = offset - self.offset;
        self.at + if self.turned { self.len - along } else { along }
    }

    /// Where a position `offset` seconds into the old pass goes: with its material, but one on an edge of a turned
    /// stretch stays on that edge, as it is about where the stretch begins or ends.
    fn position(&self, offset: f64) -> f64 {
        let along = offset - self.offset;
        if self.turned && (along < EPS || along > self.len - EPS) { self.at + along } else { self.at(offset) }
    }
}

/// One edit: the passes before it and where their material is after it.
#[derive(Clone, Debug, PartialEq)]
struct Step {
    old: Vec<Span>,
    links: Vec<Link>,
}

/// A piece of the material in an old range and where it is now.
#[derive(Clone, Copy, Debug)]
struct Piece {
    old_from: f64,
    old_to: f64,
    new_from: f64,
    new_to: f64,
    turned: bool,
}

/// The links of passes `new` whose origins are known (one per pass, `None`
/// for new material).
fn given_links(new: &[Span], origins: &[Option<Origin>]) -> Vec<Link> {
    new.iter()
        .zip(origins)
        .filter_map(|(span, origin)| {
            let o = (*origin)?;
            let Origin { pass, offset, primary, turned } = o;
            Some(Link { pass, offset, at: span.at, len: span.len, primary, turned })
        })
        .collect()
}

/// The links from passes `old` to passes `new` through the file: each place
/// of the file that plays in both goes to every place it plays at now. Its
/// first, second, … time before is the original of its first, second, …
/// time now (those left over: of the first).
fn file_links(old: &[Span], new: &[Span]) -> Vec<Link> {
    let range = |span: &Span| span.from.map(|from| (from, from + span.len)).filter(|(a, b)| b > &(a + EPS));
    let mut cuts: Vec<f64> = old.iter().chain(new).filter_map(range).flat_map(|(a, b)| [a, b]).collect();
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < EPS);
    let mut links: Vec<Link> = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        // The passes that play it, and how far into each it begins.
        let covering = |spans: &[Span]| -> Vec<(usize, f64)> {
            (spans.iter().enumerate())
                .filter_map(|(i, span)| {
                    let (from, to) = range(span)?;
                    let offset = if span.reversed { to - b } else { a - from };
                    (from <= a + EPS && b <= to + EPS).then_some((i, offset))
                })
                .collect()
        };
        let (was, is) = (covering(old), covering(new));
        for (k, &(pass, offset)) in was.iter().enumerate() {
            for (j, &(now, into)) in is.iter().enumerate() {
                let primary = if k < is.len() { j == k } else { j == 0 };
                let (before, after) = (old[pass].reversed, new[now].reversed);
                let at = new[now].at + into;
                let link = Link { pass, offset, at, len: b - a, primary, turned: before != after };
                // One with the link before it in the file where the material goes on (backwards, before that one).
                let goes_on = |was: f64, len: f64, is: f64, reversed: bool| {
                    (if reversed { is + link.len - was } else { was + len - is }).abs() < EPS
                };
                let joined = links.iter_mut().rev().find(|l| {
                    l.pass == pass
                        && l.primary == primary
                        && l.turned == link.turned
                        && goes_on(l.offset, l.len, link.offset, before)
                        && goes_on(l.at, l.len, link.at, after)
                });
                match joined {
                    Some(l) => {
                        (l.offset, l.at) = (l.offset.min(link.offset), l.at.min(link.at));
                        l.len += link.len;
                    }
                    None => links.push(link),
                }
            }
        }
    }
    links
}

impl Step {
    /// Where old cue time `t` is now: the pass it starts or (at the cue's
    /// end, or with `right` false) ends; the original first, then copies.
    fn images(&self, t: f64, right: bool, copies: bool) -> Vec<f64> {
        let Some(((p, o), right)) = locate(&self.old, t, right)
            .map(|l| (l, right))
            .or_else(|| locate(&self.old, t, !right).map(|l| (l, !right)))
        else {
            return Vec::new();
        };
        // Inside a link, or else at its other edge (the end of what is left of a pass).
        // (a copy, the new time)
        let mut inside: Vec<(bool, f64)> = Vec::new();
        let mut edge: Vec<(bool, f64)> = Vec::new();
        for link in self.links.iter().filter(|link| link.pass == p && (copies || link.primary)) {
            let (lo, hi) = (link.offset, link.offset + link.len);
            if lo - EPS <= o && o <= hi + EPS {
                let side = if right { o < hi - EPS } else { o > lo + EPS };
                let found = (!link.primary, link.position(o));
                if side { inside.push(found) } else { edge.push(found) }
            }
        }
        let mut found = if inside.is_empty() { edge } else { inside };
        found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        found.into_iter().map(|(_, t)| t).collect()
    }

    /// The material of old range `from`–`to` that is still there (the
    /// originals, or with `copies` all of it), by old time.
    fn pieces(&self, from: f64, to: f64, copies: bool) -> Vec<Piece> {
        let mut pieces = Vec::new();
        for link in self.links.iter().filter(|link| copies || link.primary) {
            let Some(old) = self.old.get(link.pass) else { continue };
            let (o1, o2) = (from.max(old.at) - old.at, to.min(old.end()) - old.at);
            let (lo, hi) = (o1.max(link.offset), o2.min(link.offset + link.len));
            if hi > lo + EPS {
                let (a, b) = (link.at(lo), link.at(hi));
                pieces.push(Piece {
                    old_from: old.at + lo,
                    old_to: old.at + hi,
                    new_from: a.min(b),
                    new_to: a.max(b),
                    turned: link.turned,
                });
            }
        }
        pieces.sort_by(|a, b| a.old_from.total_cmp(&b.old_from));
        pieces
    }

    /// The vamp now: where all its material plays together, the original
    /// first, then the first copy; else from where its start is, as far as
    /// its material stays together; gone with its start.
    fn vamp(&self, v: Vamp) -> Option<Vamp> {
        if v.end <= v.start {
            let start = *self.images(v.start, true, false).first()?;
            let end = *self.images(v.end, false, false).first()?;
            return Some(Vamp { start, end });
        }
        let len = v.end - v.start;
        let all = self.pieces(v.start, v.end, true);
        let whole = |start: f64| {
            let shift = start - v.start;
            let mut covered = v.start;
            for piece in all.iter().filter(|p| (p.new_from - p.old_from - shift).abs() < EPS) {
                if piece.old_from > covered + EPS {
                    break;
                }
                covered = covered.max(piece.old_to);
            }
            covered >= v.end - EPS
        };
        if let Some(start) = self.images(v.start, true, true).into_iter().find(|&start| whole(start)) {
            return Some(Vamp { start, end: start + len });
        }
        let pieces = self.pieces(v.start, v.end, false);
        let first = pieces.first().filter(|first| (first.old_from - v.start).abs() < EPS)?;
        let mut end = first.new_to;
        let mut old_end = first.old_to;
        for piece in &pieces[1..] {
            if (piece.old_from - old_end).abs() >= EPS || (piece.new_from - end).abs() >= EPS {
                break;
            }
            (end, old_end) = (piece.new_to, piece.old_to);
        }
        (end > first.new_from + EPS).then_some(Vamp { start: first.new_from, end })
    }

    /// Where old range `from`–`to` is now if all of it lies in one stretch that was turned round.
    fn turned(&self, from: f64, to: f64) -> Option<(f64, f64)> {
        let pieces = self.pieces(from, to, false);
        let piece = pieces.iter().find(|p| p.turned && p.old_from <= from + EPS && to <= p.old_to + EPS)?;
        Some((piece.new_from, piece.new_to))
    }

    /// Where a start at old time `t` is now: with its material, or where the
    /// material after it that is left begins.
    fn start(&self, t: f64) -> Option<f64> {
        self.images(t, true, false).first().copied().or_else(|| {
            let total = self.old.last().map_or(t, Span::end);
            self.pieces(t, total, false).first().map(|piece| piece.new_from)
        })
    }

    /// Where an end at old time `t` is now: with its material, or where the
    /// material before it that is left ends.
    fn end(&self, t: f64) -> Option<f64> {
        self.images(t, false, false).first().copied().or_else(|| {
            self.pieces(0.0, t, false)
                .iter()
                .max_by(|a, b| a.old_to.total_cmp(&b.old_to))
                .map(|piece| piece.new_to)
        })
    }
}

/// How the positions of a cue moved by one or more edits of its parts;
/// the edits' results, in order. No steps: nothing moved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Remap {
    steps: Vec<Step>,
}

impl Remap {
    /// Nothing moved.
    pub fn identity() -> Self {
        Self::default()
    }

    /// These moves, then `next`.
    pub fn then(mut self, next: Remap) -> Self {
        self.steps.extend(next.steps);
        self
    }

    /// Where the material at old cue time `t` is now (not its copies); `None`
    /// if it is gone. A time at a join belongs to the pass it starts.
    pub fn place(&self, t: f64) -> Option<f64> {
        self.steps.iter().try_fold(t, |t, step| step.images(t, true, false).first().copied())
    }

    /// Where the material at old cue time `t` is now, and its copies.
    pub fn copies(&self, t: f64) -> Vec<f64> {
        self.steps
            .iter()
            .fold(vec![t], |times, step| times.into_iter().flat_map(|t| step.images(t, true, true)).collect())
    }

    /// Whether any of the material plays the other way round now.
    fn is_turned(&self) -> bool {
        self.steps.iter().any(|step| step.links.iter().any(|link| link.turned))
    }

    fn vamp(&self, v: Vamp) -> Option<Vamp> {
        self.steps.iter().try_fold(v, |v, step| step.vamp(v))
    }

    fn start(&self, t: f64) -> Option<f64> {
        self.steps.iter().try_fold(t, |t, step| step.start(t))
    }

    fn end(&self, t: f64) -> Option<f64> {
        self.steps.iter().try_fold(t, |t, step| step.end(t))
    }
}

impl SoundCue {
    /// Moves marks, vamps, start and end with their material: marks are
    /// copied with it (a trigger's copy with an id of its own and its own cue as
    /// a new one; those that do the same at the same place become one), vamps not; a vamp goes where all its material plays
    /// together (the original, else the first copy), or else keeps what
    /// stays together of its material from its start.
    fn carry(&mut self, remap: &Remap) {
        let mut moved: Vec<Mark> = Vec::new();
        // What is copied together: the first copies, the second ones and so on.
        let mut copied: Vec<(Vec<Mark>, HashMap<CueId, CueId>)> = Vec::new();
        for mark in &self.marks {
            for (i, at) in remap.copies(mark.at).into_iter().enumerate() {
                if i == 0 {
                    moved.push(Mark { at, ..mark.clone() });
                    continue;
                }
                if copied.len() < i {
                    copied.resize_with(i, Default::default);
                }
                let (marks, ids) = &mut copied[i - 1];
                marks.push(mark.copy_to(at, ids));
            }
        }
        let none = HashMap::new();
        for (mut marks, ids) in copied {
            let own = marks.iter_mut().filter_map(Mark::as_trigger_mut).filter_map(MarkTrigger::own_cue_mut);
            own.for_each(|cue| cue.remap_references(&ids, &none, &none));
            moved.append(&mut marks);
        }
        sort_marks(&mut moved);
        self.marks.clear();
        for mark in moved {
            let beside = self.marks.iter().rev().take_while(|other| (mark.at - other.at).abs() < EPS);
            if !beside.into_iter().any(|other| other.does_same(&mark)) {
                self.marks.push(mark);
            }
        }
        self.vamps = self.vamps.iter().filter_map(|&v| remap.vamp(v)).collect();
        // What plays of a stretch that was turned round: its end is the start now.
        let turned =
            remap.steps.iter().try_fold((self.start, self.end.unwrap_or(f64::INFINITY)), |range, step| {
                step.turned(range.0, range.1.min(step.old.last().map_or(0.0, Span::end)))
            });
        if let Some((start, end)) = turned.filter(|_| self.start != 0.0 || self.end.is_some()) {
            let length = remap.steps.last().into_iter().flat_map(|step| &step.links);
            let length = length.map(|link| link.at + link.len).fold(0.0, f64::max);
            (self.start, self.end) = (start, Some(end).filter(|end| *end < length - EPS));
            return;
        }
        if self.start != 0.0 {
            self.start = remap.start(self.start).unwrap_or(0.0);
        }
        self.end = self.end.and_then(|end| remap.end(end));
        if self.end.is_some_and(|end| end <= self.start) && remap.is_turned() {
            // They no longer enclose anything.
            (self.start, self.end) = (0.0, None);
        }
    }

    /// The passes of part `index`, as indexes into `spans`.
    fn passes_of(spans: &[Span], index: usize) -> Vec<usize> {
        (0..spans.len()).filter(|&i| spans[i].part == index).collect()
    }

    /// Puts `new` in place of the parts, each with where its passes came
    /// from (one entry per pass, `None` for new material), and moves the
    /// positions along.
    fn rebuild(&mut self, file_secs: f64, old: Vec<Span>, new: Vec<(Part, Vec<Option<Origin>>)>) -> Remap {
        let (parts, origins): (Vec<Part>, Vec<Vec<Option<Origin>>>) = new.into_iter().unzip();
        let passes = spans(&parts, file_secs);
        let origins: Vec<Option<Origin>> =
            passes.iter().map(|span| origins[span.part].get(span.pass as usize).copied().flatten()).collect();
        let links = given_links(&passes, &origins);
        self.relink(old, parts, links)
    }

    /// Puts `parts` in place of the parts, the material of passes `old` now
    /// where `links` say, and moves the positions along: the one way every
    /// change of the parts moves them.
    fn relink(&mut self, old: Vec<Span>, parts: Vec<Part>, links: Vec<Link>) -> Remap {
        self.parts = parts;
        let remap = Remap { steps: vec![Step { old, links }] };
        self.carry(&remap);
        remap
    }

    /// Puts `parts` in place of the parts (none: the file plays as it is)
    /// and moves marks, vamps, start and end with their material through the
    /// file: a mark goes to every place its stretch of the file plays at
    /// now; a vamp to the first place where all of it plays together, or
    /// else what stays together of its material from its start.
    ///
    /// Without parts before, start and end are taken in, as by the first
    /// cut: the parts play in full. Without parts after, start and end
    /// become the places in the file where the cue started and ended, so a
    /// cue of one part plays as before; an end at the file's end (or not
    /// after the start) is none.
    pub fn set_parts(&mut self, parts: Vec<Part>, file_secs: f64) -> Remap {
        if parts.is_empty() && !self.has_parts() {
            return Remap::identity();
        }
        let (had, start, end) = (self.has_parts(), self.start, self.end);
        let old = self.timeline(file_secs);
        let after = SoundCue { parts: parts.clone(), reversed: self.reversed, ..Self::placeholder() };
        let links = file_links(&old, &after.timeline(file_secs));
        let length = self.cue_length(file_secs);
        let remap = self.relink(old, parts, links);
        if !had {
            (self.start, self.end) = (0.0, None);
        } else if !self.has_parts() {
            self.start = remap.start(start.max(0.0)).unwrap_or(0.0);
            let end = remap.end(end.map_or(length, |end| end.min(length)));
            self.end = end.filter(|&end| end > self.start + EPS && end < file_secs - EPS);
        }
        remap
    }

    /// The parts as they are, each pass from itself.
    fn unchanged(&self, spans: &[Span]) -> Vec<(Part, Vec<Option<Origin>>)> {
        self.parts
            .iter()
            .enumerate()
            .map(|(index, &part)| {
                let origins = Self::passes_of(spans, index)
                    .into_iter()
                    .map(|pass| Some(Origin { pass, offset: 0.0, primary: true, turned: false }))
                    .collect();
                (part, origins)
            })
            .collect()
    }

    /// The first cut of a cue without parts: its start–end becomes its
    /// part, start and end go back to the whole, marks and vamps shift by
    /// the start (those outside start–end go). Nothing for a cue with parts
    /// (or one whose end is unknown).
    pub fn first_cut(&mut self, file_secs: f64) -> Remap {
        let end = self.end_secs(file_secs);
        if self.has_parts() || !end.is_finite() {
            return Remap::identity();
        }
        let start = self.start.max(0.0);
        let end = end.max(start);
        // Backwards they count from the file's end.
        let (from, to) = if self.reversed { (file_secs - end, file_secs - start) } else { (start, end) };
        self.set_parts(vec![Part::file(from, to)], file_secs)
    }

    /// Splits the part (or the pass of a repeated one) at cue time `t` in
    /// two; the passes before and after a pass stay parts of their own. At
    /// a join between passes it only separates them. Nothing is heard
    /// differently. Makes the first cut if there are no parts yet; `t` is a
    /// time of the cue as it is, before that cut (outside start–end: no split).
    pub fn split_part_at(&mut self, t: f64, file_secs: f64) -> Remap {
        let first = self.first_cut(file_secs);
        let Some(t) = first.place(t) else { return first };
        let old = self.spans(file_secs);
        let Some((i, o)) = locate(&old, t, true) else { return first };
        let span = old[i];
        let (k, j) = (span.part, span.pass);
        let part = self.parts[k];
        let n = part.passes();
        let ids = Self::passes_of(&old, k);
        let origin = |pass: usize, offset: f64| Some(Origin { pass, offset, primary: true, turned: false });
        let mut replacement: Vec<(Part, Vec<Option<Origin>>)> = Vec::new();
        let at_join = o <= EPS || o >= span.len - EPS;
        if at_join && j == 0 {
            return first;
        }
        if j > 0 {
            replacement.push((part.times(j), ids[..j as usize].iter().map(|&p| origin(p, 0.0)).collect()));
        }
        // The passes after the split one join it as before: with the default.
        let rest = if at_join {
            j
        } else {
            let (a, b) = match part.material {
                Material::Silence { .. } => (Part::silence(o), Part::silence(span.len - o)),
                Material::File { from, to, gain_db, reversed, .. } => {
                    let cut = span.file_at(o).unwrap_or(from);
                    let (low, high) = (Part::file(from, cut), Part::file(cut, to));
                    let (a, b) = if span.reversed { (high, low) } else { (low, high) };
                    (a.gain(gain_db).reversed(reversed), b.gain(gain_db).reversed(reversed))
                }
            };
            let a = if j == 0 { a.fade(part.fade, part.fade_before) } else { a };
            replacement.push((a, vec![origin(ids[j as usize], 0.0)]));
            replacement.push((b, vec![origin(ids[j as usize], o)]));
            j + 1
        };
        if rest < n {
            let tail = part.times(n - rest).fade(None, None);
            replacement.push((tail, ids[rest as usize..].iter().map(|&p| origin(p, 0.0)).collect()));
        }
        let mut new = self.unchanged(&old);
        new.splice(k..=k, replacement);
        first.then(self.rebuild(file_secs, old, new))
    }

    /// Splits the parts at every mark, triggers too (see [`SoundCue::split_part_at`]).
    pub fn split_at_marks(&mut self, file_secs: f64) -> Remap {
        let mut remap = self.first_cut(file_secs);
        for at in self.marks.iter().map(|mark| mark.at).collect::<Vec<f64>>() {
            remap = remap.then(self.split_part_at(at, file_secs));
        }
        remap
    }

    /// Removes part `index`; what follows closes up.
    pub fn remove_part(&mut self, index: usize, file_secs: f64) -> Remap {
        if index >= self.parts.len() {
            return Remap::identity();
        }
        let old = self.spans(file_secs);
        let mut new = self.unchanged(&old);
        new.remove(index);
        self.rebuild(file_secs, old, new)
    }

    /// Puts as much silence in place of part `index` (all its passes); its
    /// marks go, the timing stays.
    pub fn silence_part(&mut self, index: usize, file_secs: f64) -> Remap {
        let Some(&part) = self.parts.get(index).filter(|s| !s.is_silence()) else {
            return Remap::identity();
        };
        let old = self.spans(file_secs);
        let mut new = self.unchanged(&old);
        let silence = Part::silence(part.len(file_secs)).fade(part.fade, part.fade_before);
        new[index] = (silence, vec![None]);
        self.rebuild(file_secs, old, new)
    }

    /// Turns what parts `range` play together round: each plays the other way, the last of them first. All of it
    /// takes the time it took; marks and vamps in it go with their material, but what stands at the edge of a part
    /// stays at that edge. What plays between start and end is the same if both lie in there, else they stay where they
    /// are. Done twice, all is as it was.
    pub fn reverse_parts(&mut self, range: Range<usize>, file_secs: f64) -> Remap {
        let range = range.start..range.end.min(self.parts.len());
        if range.is_empty() {
            return Remap::identity();
        }
        let old = self.spans(file_secs);
        let mut new = self.unchanged(&old);
        let (first, inside) = (self.parts[range.start], self.parts[range.clone()].to_vec());
        let turned = &mut new[range.clone()];
        turned.reverse();
        for (i, (part, origins)) in turned.iter_mut().enumerate() {
            // The fade that joined two parts joins them still, mirrored with them.
            let (fade, before) = match i.checked_sub(1).map(|before| inside[inside.len() - 1 - before]) {
                None => (first.fade, first.fade_before),
                Some(joined) => {
                    let mirrored = |before: f64| joined.fade.map_or(before, |fade| (fade - before).max(0.0));
                    (joined.fade, joined.fade_before.map(mirrored))
                }
            };
            *part = part.reversed(!part.is_reversed()).fade(fade, before);
            origins.iter_mut().flatten().for_each(|origin| origin.turned = true);
        }
        let end_of = |index: usize| old.iter().rfind(|span| span.part == index).map(Span::end);
        let from = old.iter().find(|span| span.part == range.start).map_or(0.0, |span| span.at);
        let to = range.clone().rev().find_map(end_of).unwrap_or(from);
        let (start, end, length) = (self.start, self.end, self.cue_length(file_secs));
        let remap = self.rebuild(file_secs, old, new);
        (self.start, self.end) = (start, end);
        let until = end.map_or(length, |end| end.min(length));
        if (start != 0.0 || end.is_some()) && start >= from - EPS && until <= to + EPS {
            self.start = (from + to - until).max(0.0);
            self.end = Some(from + to - start).filter(|end| *end < length - EPS);
        }
        remap
    }

    /// Moves part `from` to place `to` (counted after taking it out).
    pub fn move_part(&mut self, from: usize, to: usize, file_secs: f64) -> Remap {
        let count = self.parts.len();
        if from >= count || to >= count || from == to {
            return Remap::identity();
        }
        let old = self.spans(file_secs);
        let mut new = self.unchanged(&old);
        let moved = new.remove(from);
        new.insert(to, moved);
        self.rebuild(file_secs, old, new)
    }

    /// Puts a copy of part `index` right after it (with copies of its marks).
    pub fn duplicate_part(&mut self, index: usize, file_secs: f64) -> Remap {
        if index >= self.parts.len() {
            return Remap::identity();
        }
        let old = self.spans(file_secs);
        let mut new = self.unchanged(&old);
        let (part, origins) = new[index].clone();
        let copies = origins.into_iter().map(|o| o.map(|o| Origin { primary: false, ..o })).collect();
        new.insert(index + 1, (part, copies));
        self.rebuild(file_secs, old, new)
    }

    /// Lets part `index` play `times` times (at least once; a silence
    /// stays once). New passes bring copies of the marks of its last pass;
    /// those of passes taken away go.
    pub fn set_part_times(&mut self, index: usize, times: u32, file_secs: f64) -> Remap {
        let times = times.max(1);
        let Some(&part) = self.parts.get(index).filter(|s| !s.is_silence() && s.passes() != times) else {
            return Remap::identity();
        };
        let old = self.spans(file_secs);
        let ids = Self::passes_of(&old, index);
        let mut new = self.unchanged(&old);
        let origins = (0..times as usize)
            .map(|j| match ids.get(j) {
                Some(&pass) => Some(Origin { pass, offset: 0.0, primary: true, turned: false }),
                None => ids.last().map(|&pass| Origin { pass, offset: 0.0, primary: false, turned: false }),
            })
            .collect();
        new[index] = (part.times(times), origins);
        self.rebuild(file_secs, old, new)
    }

    /// Sets the edges of part `index` in the file (`from` < `to`); for a
    /// silence, its length becomes `to` − `from`. Marks in what is cut off go.
    pub fn trim_part(&mut self, index: usize, from: f64, to: f64, file_secs: f64) -> Remap {
        let Some(&part) = self.parts.get(index) else { return Remap::identity() };
        if !(from.is_finite() && to.is_finite() && to > from) {
            return Remap::identity();
        }
        let old = self.spans(file_secs);
        let ids = Self::passes_of(&old, index);
        let mut new = self.unchanged(&old);
        let trimmed = match part.material {
            Material::Silence { .. } => Part { material: Material::Silence { silence: to - from }, ..part },
            Material::File { times, gain_db, reversed, .. } => {
                Part { material: Material::File { from, to, times, gain_db, reversed }, ..part }
            }
        };
        let shift = match (trimmed.range(file_secs), part.range(file_secs)) {
            (Some((_, new_to)), Some((_, old_to))) if part.heard(self.reversed).is_reversed() => {
                old_to - new_to
            }
            (Some((new_from, _)), Some((old_from, _))) => new_from - old_from,
            _ => 0.0,
        };
        let origin = |pass| Some(Origin { pass, offset: shift, primary: true, turned: false });
        let origins = ids.iter().map(|&pass| origin(pass)).collect();
        new[index] = (trimmed, origins);
        self.rebuild(file_secs, old, new)
    }

    /// Sets the level of part `index`, dB (limited to −60…+12).
    pub fn set_part_gain(&mut self, index: usize, db: f64) {
        if let Some(part) = self.parts.get_mut(index)
            && db.is_finite()
        {
            *part = part.gain(db.clamp(PART_GAIN_MIN, PART_GAIN_MAX));
        }
    }

    /// Sets the fade into part `index` and how much of it lies before the
    /// split (`None`: the defaults); `before` is kept within 0…`fade`, and
    /// both within the room the fades beside it leave
    /// ([`SoundCue::fade_room`]): a new length is cut on the side that has
    /// too little, a fade that is only shifted keeps its length and stops.
    pub fn set_part_fade(&mut self, index: usize, fade: Option<f64>, before: Option<f64>, file_secs: f64) {
        let valid = |secs: Option<f64>| secs.filter(|s| s.is_finite()).map(|s| s.max(0.0));
        let fade = valid(fade);
        let before = valid(before).map(|before| fade.map_or(before, |fade| before.min(fade)));
        let room = self.fade_room(index, file_secs);
        let Some(part) = self.parts.get_mut(index) else { return };
        let shifted = part.fade == fade;
        (part.fade, part.fade_before) = (fade, before);
        let Some((room_before, room_after)) = room else { return };
        // Whole milliseconds that still fit.
        let fits = |secs: f64| (secs * 1000.0 + 1e-6).floor() / 1000.0;
        let (room_before, room_after) = (fits(room_before), fits(room_after));
        let (new_fade, new_before) = match (fade, before) {
            (Some(fade), Some(before)) if shifted => {
                let len = fade.min(room_before + room_after);
                (Some(len), Some(before.clamp((len - room_after).max(0.0), room_before.min(len))))
            }
            (Some(fade), Some(before)) => {
                let after = (fade - before).min(room_after);
                let before = before.min(room_before);
                (Some(before + after), Some(before))
            }
            (Some(fade), None) => {
                // Placed by itself it lies on one side of the split, or is the shortest one.
                let passes = self.resolve(file_secs);
                let placed = passes
                    .iter()
                    .position(|p| p.part == index && p.pass == 0)
                    .filter(|&i| i > 0)
                    .map(|i| self.placed(&passes[i - 1], &passes[i], fade, None));
                match placed {
                    Some((before, 0.0)) => (Some(before.min(room_before)), None),
                    Some((0.0, after)) => (Some(after.min(room_after)), None),
                    _ => (Some(fade), None),
                }
            }
            (None, Some(before)) => (None, Some(before.min(room_before))),
            (None, None) => (None, None),
        };
        // Sums of milliseconds, without what adding them leaves behind.
        let tidy = |secs: Option<f64>| secs.map(|s| (s * 1e6).round() / 1e6);
        let part = &mut self.parts[index];
        (part.fade, part.fade_before) = (tidy(new_fade), tidy(new_before));
    }

    /// Inserts `from`–`to` of the file at cue time `t` (splitting a part
    /// there); what follows moves on. Makes the first cut if there are no
    /// parts yet; `t` is a time of the cue as it is, before that cut (before
    /// its start: at the beginning, after its end: at the end).
    pub fn insert_part(&mut self, t: f64, from: f64, to: f64, file_secs: f64) -> Remap {
        if !(from.is_finite() && to.is_finite() && to > from) {
            return Remap::identity();
        }
        let (had, start) = (self.has_parts(), self.start.max(0.0));
        let first = self.first_cut(file_secs);
        let t = if had { t } else { (t - start).clamp(0.0, self.cue_length(file_secs)) };
        let split = first.then(self.split_part_at(t, file_secs));
        let old = self.spans(file_secs);
        let index = old
            .iter()
            .find(|span| span.pass == 0 && span.at >= t - EPS)
            .map_or(self.parts.len(), |span| span.part);
        let mut new = self.unchanged(&old);
        new.insert(index, (Part::file(from, to), vec![None]));
        split.then(self.rebuild(file_secs, old, new))
    }
}

/// The position cues of `show` that jump to an absolute time in cue `id` or
/// to one of its marks by number (also through a group around it, or all
/// cues). Edits of the cue's parts do not change them.
pub fn position_cues_into(show: &Show, id: CueId) -> Vec<CueId> {
    let around = show.groups_around(id);
    show.all()
        .into_iter()
        .filter(|cue| match &cue.kind {
            CueKind::Position(position) => {
                matches!(position.to, PositionTo::Absolute { .. } | PositionTo::Mark { .. })
                    && (matches!(position.targets, Targets::All(_))
                        || show
                            .chosen_targets(cue.id, &position.targets)
                            .iter()
                            .any(|target| *target == id || around.contains(target)))
            }
            _ => false,
        })
        .map(|cue| cue.id)
        .collect()
}

/// Of [`position_cues_into`] cue `id`, those that now land elsewhere in its
/// material: `before` became `after` by `remap`; an absolute time whose
/// material moved or went, or a mark number that names another mark.
pub fn moved_position_cues(
    show: &Show,
    id: CueId,
    before: &SoundCue,
    after: &SoundCue,
    remap: &Remap,
) -> Vec<CueId> {
    let same = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() < EPS,
        (None, None) => true,
        _ => false,
    };
    position_cues_into(show, id)
        .into_iter()
        .filter(|&cue| {
            let Some(CueKind::Position(position)) = show.cue(cue).map(|cue| &cue.kind) else { return false };
            match position.to {
                PositionTo::Absolute { secs } => !same(remap.place(secs), Some(secs)),
                PositionTo::Mark { index } => {
                    let mark =
                        |s: &SoundCue| index.checked_sub(1).and_then(|i| s.jump_marks().get(i).copied());
                    !same(mark(before).and_then(|m| remap.place(m)), mark(after))
                }
                _ => false,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
