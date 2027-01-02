//! The parts of a sound cue as the waveform dialog edits them: the edits on its draft (each through the show's own
//! edit of a [`SoundCue`], which carries start, end, marks and vamps along), where a part lies in cue time, where a
//! dragged part or edge lands, and how a part is coloured and named.

use std::ops::Range;

use gpui_kit::{Hsla, Rgba, rgb};
use jq_show::parts::{Join, MIN_FADE, PART_GAIN_MAX, PART_GAIN_MIN, Span, spans};
use jq_show::{Material, Part, Pass, Remap, SoundCue, Vamp, round_ms};

use super::{Edge, Times};
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::theme::color;

/// The shortest part an edge can be dragged to, seconds.
pub const MIN_PART: f64 = 0.01;
/// Opacity of the second and later passes of a repeated part.
const LATER_PASS: f32 = 0.6;
/// The levels at the top and the bottom of the waveform, where the level lines are drawn (dB); a level below the
/// bottom lies on it.
pub const TOP_DB: f64 = 12.0;
pub const BOTTOM_DB: f64 = -36.0;
/// How near 0 dB (dB) a dragged level line snaps to it.
const SNAP_DB: f64 = 1.0;

/// `times` changed by `change`, an edit of the show's on a sound cue with them, and how it moved the cue's positions.
pub fn edit(times: &Times, change: impl FnOnce(&mut SoundCue) -> Remap) -> (Times, Remap) {
    let mut sound = SoundCue::placeholder();
    times.apply_to(&mut sound);
    let remap = change(&mut sound);
    (Times::of(&sound), remap)
}

/// Splits the part at cue time `at` (without parts the first cut comes first, `at` counted before it).
pub fn split(times: &Times, at: f64, file_secs: f64) -> (Times, Remap) {
    edit(times, |sound| sound.split_part_at(at, file_secs))
}

/// The cue that `times` stand for (to ask it where its times lie and how its parts join).
pub fn sound_of(times: &Times) -> SoundCue {
    let mut sound = SoundCue::placeholder();
    times.apply_to(&mut sound);
    sound
}

/// `times` with the level of part `part` set to `db` (limited to the part range).
pub fn with_gain(times: &Times, part: usize, db: f64) -> Times {
    edit(times, |sound| {
        sound.set_part_gain(part, db);
        Remap::identity()
    })
    .0
}

/// `times` with the fade into part `part` set to `fade` seconds, `before` of it before the split (`None`: default
/// length, automatic placement), within the room the fades beside it leave.
pub fn with_fade(
    times: &Times,
    part: usize,
    fade: Option<f64>,
    before: Option<f64>,
    file_secs: f64,
) -> Times {
    edit(times, |sound| {
        sound.set_part_fade(part, fade, before, file_secs);
        Remap::identity()
    })
    .0
}

/// `times` with a vamp from `from` to `to` and its place among the vamps; those it overlaps give way to it.
pub fn with_vamp(times: &Times, from: f64, to: f64) -> (Times, usize) {
    let mut next = times.clone();
    next.vamps.retain(|other| other.end <= from || other.start >= to);
    let at = next.vamps.iter().filter(|other| other.start < from).count();
    next.vamps.insert(at, Vamp { start: from, end: to });
    (next, at)
}

/// The first pass of part `part` in cue time: what a vamp over the part covers.
pub fn first_pass(times: &Times, part: usize, file_secs: f64) -> Option<(f64, f64)> {
    let pass =
        passes(&times.parts, file_secs).into_iter().find(|span| span.part == part && span.len > 0.0)?;
    Some((pass.at, pass.end()))
}

/// Cuts `sound` at both ends of the section `from`–`to` (cue seconds as it is; without parts the first cut comes first
/// and only what lies within start–end counts). The parts that make up the section, empty if too little of it is left
/// (then nothing is cut), and how the cue's positions moved.
pub fn cut_out(sound: &mut SoundCue, from: f64, to: f64, file_secs: f64) -> (Range<usize>, Remap) {
    let (from, to, start) = if sound.has_parts() {
        (from.max(0.0), to.min(sound.cue_length(file_secs)), 0.0)
    } else {
        let start = sound.start.max(0.0);
        (from.max(start), to.min(sound.end_secs(file_secs)), start)
    };
    if to - from < MIN_PART {
        return (0..0, Remap::identity());
    }
    let first = sound.first_cut(file_secs);
    let (from, to) = (from - start, to - start);
    let remap = first.then(sound.split_part_at(from, file_secs)).then(sound.split_part_at(to, file_secs));
    // Splitting moves no time; an end at a join (or the time line's end) is one already.
    let near = 1e-6;
    let mut inside = (0..sound.parts.len()).filter(|&i| {
        bounds(&sound.parts, i, file_secs).is_some_and(|(a, b)| a >= from - near && b <= to + near)
    });
    let range = inside.next().map_or(0..0, |first| first..inside.next_back().unwrap_or(first) + 1);
    (range, remap)
}

/// `times` with the section `from`–`to` cut out into a part (or several, where it runs over joins), and where they are.
pub fn own_part(times: &Times, from: f64, to: f64, file_secs: f64) -> (Times, Remap, Range<usize>) {
    let mut cut = 0..0;
    let (next, remap) = edit(times, |sound| {
        let (parts, remap) = cut_out(sound, from, to, file_secs);
        cut = parts;
        remap
    });
    (next, remap, cut)
}

/// `times` without the section `from`–`to`; what follows closes up. As it is if nothing else would be left.
pub fn without(times: &Times, from: f64, to: f64, file_secs: f64) -> (Times, Remap) {
    let (cut, mut remap, parts) = own_part(times, from, to, file_secs);
    if parts.is_empty() || parts.len() == cut.parts.len() {
        return (times.clone(), Remap::identity());
    }
    let (next, removed) = edit(&cut, |sound| {
        parts
            .clone()
            .fold(Remap::identity(), |remap, _| remap.then(sound.remove_part(parts.start, file_secs)))
    });
    remap = remap.then(removed);
    (next, remap)
}

/// `times` with one silence as long as the section `from`–`to` in its place, and the silence's place among the parts;
/// the timing stays.
pub fn silenced(times: &Times, from: f64, to: f64, file_secs: f64) -> (Times, Remap, usize) {
    let (cut, remap, parts) = own_part(times, from, to, file_secs);
    if parts.is_empty() {
        return (times.clone(), Remap::identity(), 0);
    }
    let total: f64 = cut.parts[parts.clone()].iter().map(|part| part.len(file_secs)).sum();
    let (next, silenced) = edit(&cut, |sound| {
        let first = parts.start;
        let mut remap = sound.silence_part(first, file_secs);
        for _ in 1..parts.len() {
            remap = remap.then(sound.remove_part(first + 1, file_secs));
        }
        if parts.len() > 1 {
            remap = remap.then(sound.trim_part(first, 0.0, total, file_secs));
        }
        remap
    });
    (next, remap.then(silenced), parts.start)
}

/// Part `index` as it is heard: in a cue played backwards the other way round than it is set.
pub fn heard(times: &Times, index: usize) -> Option<Part> {
    Some(times.parts.get(index)?.heard(times.reversed))
}

/// The colours of `spans`, the passes of `times`: those of their parts, or of a waveform without any.
pub fn colours(times: &Times, spans: &[Span], file_secs: f64) -> Vec<Hsla> {
    let of = |span: &Span| {
        times.parts.get(span.part).map_or(rgb(color::FG_2).into(), |part| colour(part, span.pass, file_secs))
    };
    spans.iter().map(of).collect()
}

/// The edge of its range of the file that `edge` of `part` (as it is [`heard`]) is: of a reversed part the other one.
pub fn file_edge(part: &Part, edge: Edge) -> Edge {
    match edge {
        Edge::Start if part.is_reversed() => Edge::End,
        Edge::End if part.is_reversed() => Edge::Start,
        edge => edge,
    }
}

/// The level line's height (0 at the top of the waveform, 1 at its bottom) of `db`.
pub fn db_share(db: f64) -> f64 {
    ((TOP_DB - db) / (TOP_DB - BOTTOM_DB)).clamp(0.0, 1.0)
}

/// The level a dragged level line gives at `share` of the waveform's height (beyond its edges too): to the half dB,
/// within the part range, near 0 dB onto it unless `free` (Alt).
pub fn dragged_db(share: f64, free: bool) -> f64 {
    let db = TOP_DB - share * (TOP_DB - BOTTOM_DB);
    if !free && db.abs() < SNAP_DB {
        return 0.0;
    }
    ((db * 2.0).round() / 2.0).clamp(PART_GAIN_MIN, PART_GAIN_MAX)
}

/// The fade into a part as the waveform shows it: how its part joins the one before, and the resolved fade's window
/// around the split.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FadeWindow {
    pub join: Join,
    /// The split, cue seconds.
    pub at: f64,
    /// Seconds of the fade before and after the split.
    pub before: f64,
    pub after: f64,
    /// How far it can reach before and after the split, seconds: the parts there, as far as their other fades leave them.
    pub room: (f64, f64),
}

impl FadeWindow {
    pub fn len(&self) -> f64 {
        self.before + self.after
    }
}

/// The fade into part `part` of `times`, if one joins it (not the first part, not one that only goes on at the same
/// level).
pub fn fade_window(times: &Times, part: usize, file_secs: f64) -> Option<FadeWindow> {
    let sound = sound_of(times);
    let (join, pass) = sound.join_into(part, file_secs)?;
    let room = sound.fade_room(part, file_secs)?;
    Some(FadeWindow { join, at: pass.at, before: pass.before, after: pass.after, room })
}

/// How much of the fade `window` lies before the split once its bar is dragged `delta` seconds later: never off the
/// split nor out of its room; within `near` seconds of all before, centred or all after it snaps there (`near` 0: not
/// at all). To the millisecond.
pub fn shifted_before(window: &FadeWindow, delta: f64, near: f64) -> f64 {
    let len = window.len();
    let most = len.min(window.room.0);
    let least = (len - window.room.1).clamp(0.0, most);
    let before = (window.before - delta).clamp(least, most);
    let snapped = [0.0, len / 2.0, len]
        .into_iter()
        .filter(|target| (least..=most).contains(target) && (target - before).abs() <= near)
        .min_by(|a, b| (a - before).abs().total_cmp(&(b - before).abs()))
        .unwrap_or(before);
    round_ms(snapped)
}

/// The fade `window` (its length and how much of it lies before the split) with its `edge` dragged to cue time `at`; the
/// other edge stays. Never across the split nor out of the fade's room, and never shorter than the shortest fade; within `near` seconds of the split, of as far from it as the other edge or of one of `targets` it
/// snaps there (`near` 0: not at all). To the millisecond.
pub fn resized_fade(window: &FadeWindow, edge: Edge, at: f64, targets: &[f64], near: f64) -> (f64, f64) {
    // Both as distances from the split, to the edge's side.
    let (side, other, most) = match edge {
        Edge::Start => (-1.0, window.after, window.room.0),
        Edge::End => (1.0, window.before, window.room.1),
    };
    let dragged = (at - window.at) * side;
    let snapped = targets
        .iter()
        .map(|target| (target - window.at) * side)
        .filter(|&target| target >= 0.0)
        .chain([0.0, other])
        .filter(|target| (target - dragged).abs() <= near)
        .min_by(|a, b| (a - dragged).abs().total_cmp(&(b - dragged).abs()))
        .unwrap_or(dragged);
    let least = (MIN_FADE - other).max(0.0);
    let (own, other) = (round_ms(snapped.clamp(least, most.max(least))), round_ms(other));
    let before = if edge == Edge::Start { own } else { other };
    (round_ms(own + other), before)
}

/// The level at each of `count` evenly spaced cue times from `from` to `to` of the resolved `passes` (dB; `None`
/// outside them), for the level line.
pub fn levels(passes: &[Pass], from: f64, to: f64, count: usize) -> Vec<f64> {
    let step = if count > 1 { (to - from) / (count - 1) as f64 } else { 0.0 };
    (0..count).filter_map(|i| jq_show::parts::level_at(passes, from + step * i as f64)).collect()
}

/// The lowest and the highest level of the parts of the file (silence has none); `None` without any.
pub fn level_range(parts: &[Part]) -> Option<(f64, f64)> {
    parts.iter().filter(|part| !part.is_silence()).map(Part::gain_db).fold(None, |range, db| match range {
        None => Some((db, db)),
        Some((low, high)) => Some((f64::min(low, db), f64::max(high, db))),
    })
}

/// How long the cue's time line is: its parts end to end, or the file.
pub fn length(times: &Times, file_secs: f64) -> f64 {
    if times.parts.is_empty() { file_secs } else { times.parts.iter().map(|part| part.len(file_secs)).sum() }
}

/// The passes of the parts, laid end to end in cue time.
pub fn passes(parts: &[Part], file_secs: f64) -> Vec<Span> {
    spans(parts, file_secs)
}

/// The part playing at cue time `t` (the cue's end: its last part).
pub fn part_at(parts: &[Part], t: f64, file_secs: f64) -> Option<usize> {
    let spans = passes(parts, file_secs);
    spans
        .iter()
        .find(|span| span.at <= t && t < span.end())
        .or_else(|| spans.iter().rev().find(|span| span.len > 0.0 && (t - span.end()).abs() < 1e-9))
        .map(|span| span.part)
}

/// Where part `index` starts and ends (all its passes) in cue time.
pub fn bounds(parts: &[Part], index: usize, file_secs: f64) -> Option<(f64, f64)> {
    let spans = passes(parts, file_secs);
    let mut of = spans.iter().filter(|span| span.part == index);
    let first = of.next()?;
    let last = of.next_back().unwrap_or(first);
    Some((first.at, last.end()))
}

/// Where part `part`, dragged to cue time `t`, goes: its new index (counted after taking it out) and the cue time of
/// the join it goes to; the nearest join (or either end) wins.
pub fn move_slot(parts: &[Part], part: usize, t: f64, file_secs: f64) -> (usize, f64) {
    let mut joins: Vec<f64> =
        (0..parts.len()).filter_map(|i| bounds(parts, i, file_secs).map(|b| b.0)).collect();
    joins.push(length(&Times::with_parts(parts), file_secs));
    let slot = (0..joins.len())
        .min_by(|&a, &b| (joins[a] - t).abs().total_cmp(&(joins[b] - t).abs()))
        .unwrap_or(part);
    let to = if slot > part { slot - 1 } else { slot };
    (to.min(parts.len().saturating_sub(1)), joins[slot])
}

/// The cue times the edges of a section (or a vamp) snap to: start and end, the marks, the joins of the parts, the
/// edges of the vamps and both ends of the time line, `length` seconds long.
pub fn section_targets(times: &Times, length: f64, file_secs: f64) -> Vec<f64> {
    let joins =
        (0..times.parts.len()).filter_map(|i| bounds(&times.parts, i, file_secs)).map(|(from, _)| from);
    let vamps = times.vamps.iter().flat_map(|vamp| [vamp.start, vamp.end]);
    [0.0, length, times.start, times.end.unwrap_or(length)]
        .into_iter()
        .chain(times.marks.iter().map(|mark| mark.at))
        .chain(joins)
        .chain(vamps)
        .collect()
}

/// The places in the file an edge of part `part` snaps to: the edges of the other parts and the marks' places in the
/// file.
pub fn snap_targets(times: &Times, part: usize, file_secs: f64) -> Vec<f64> {
    let mut sound = SoundCue::placeholder();
    times.apply_to(&mut sound);
    let edges = times
        .parts
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != part)
        .filter_map(|(_, part)| part.range(file_secs))
        .flat_map(|(from, to)| [from, to]);
    let marks = times.marks.iter().filter_map(|mark| sound.file_time(mark.at, file_secs));
    edges.chain(marks).collect()
}

/// `value`, or the target within `near` of it closest to it.
pub fn snap(value: f64, targets: &[f64], near: f64) -> f64 {
    targets
        .iter()
        .copied()
        .filter(|target| (target - value).abs() <= near)
        .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()))
        .unwrap_or(value)
}

/// The edges (`from`, `to`) part `part` (as it is [`heard`]) gets with `edge` moved by `delta` seconds and snapped to `targets` within
/// `near` (none: not snapped); a silence's edges are 0 and its length. Never shorter than [`MIN_PART`], never outside
/// the file.
pub fn trimmed(
    part: &Part,
    edge: Edge,
    delta: f64,
    file_secs: f64,
    targets: &[f64],
    near: f64,
) -> (f64, f64) {
    let delta = if part.is_reversed() { -delta } else { delta };
    match part.material {
        Material::Silence { silence } => {
            let length = match edge {
                Edge::Start => silence - delta,
                Edge::End => silence + delta,
            };
            (0.0, round_ms(length.max(MIN_PART)))
        }
        Material::File { from, to, .. } => match file_edge(part, edge) {
            Edge::Start => {
                let at = snap(from + delta, targets, near);
                // A part may end before that already: a clamp to less than 0 panics.
                (round_ms(at.clamp(0.0, (to - MIN_PART).max(0.0))), to)
            }
            Edge::End => {
                let at = snap(to + delta, targets, near);
                (from, round_ms(at.clamp(from + MIN_PART, file_secs.max(from + MIN_PART))))
            }
        },
    }
}

/// Where the colours of the parts lie along the file: a part takes the colour of its middle's place.
const STOPS: [(f32, u32); 5] =
    [(0.0, color::PAUSE), (0.3, color::PRIMARY), (0.55, color::GO), (0.75, color::VAMP), (1.0, color::FADE)];

/// The colour of a stretch of the file whose middle is at `share` (0…1) of it.
pub fn colour_at(share: f32) -> Rgba {
    let share = share.clamp(0.0, 1.0);
    let upper = STOPS.iter().position(|(at, _)| *at >= share).unwrap_or(STOPS.len() - 1).max(1);
    let ((a, low), (b, high)) = (STOPS[upper - 1], STOPS[upper]);
    let (low, high) = (rgb(low), rgb(high));
    let w = if b > a { (share - a) / (b - a) } else { 0.0 };
    let mix = |x: f32, y: f32| x + (y - x) * w;
    Rgba { r: mix(low.r, high.r), g: mix(low.g, high.g), b: mix(low.b, high.b), a: 1.0 }
}

/// The colour of pass `pass` of `part` (by its place in the file, so copies match; later passes of a repeat fainter);
/// silence is dim.
pub fn colour(part: &Part, pass: u32, file_secs: f64) -> Hsla {
    let mut colour: Hsla = match part.range(file_secs) {
        Some((from, to)) if file_secs > 0.0 => colour_at(((from + to) / 2.0 / file_secs) as f32).into(),
        _ => rgb(color::DIM).into(),
    };
    if pass > 0 {
        colour.a = LATER_PASS;
    }
    colour
}

/// What a part's block is labelled: "Part 3", "Part 3 ×2" for a repeated one, "← Part 3" for one set to play backwards, "Silence".
pub fn title(index: usize, part: &Part) -> String {
    let name = if part.is_silence() { t!("wave.silence") } else { t!("wave.part", number = index + 1) };
    let name = if part.is_reversed() { format!("← {name}") } else { name };
    if part.passes() > 1 { format!("{name} ×{}", part.passes()) } else { name }
}

/// The accessible name of part `index`: its number and place in the file (or its silence), how often, and if it is
/// set to play backwards.
pub fn label(index: usize, part: &Part) -> String {
    let number = index + 1;
    let name = match part.material {
        Material::Silence { silence } => {
            t!("wave.part_silence", number = number, length = fmt_position(silence))
        }
        Material::File { from, to, times, .. } if times > 1 => t!(
            "wave.part_times",
            number = number,
            from = fmt_position(from),
            to = fmt_position(to),
            times = times
        ),
        Material::File { from, to, .. } => {
            t!("wave.part_range", number = number, from = fmt_position(from), to = fmt_position(to))
        }
    };
    if part.is_reversed() { t!("wave.part_reversed", part = name) } else { name }
}

impl Times {
    /// Times with `parts` and nothing else (for lengths).
    fn with_parts(parts: &[Part]) -> Self {
        let mut times = Times::of(&SoundCue::placeholder());
        times.parts = parts.to_vec();
        times
    }
}

#[cfg(test)]
mod tests {
    use jq_show::{Mark, Vamp};

    use super::*;

    const FILE: f64 = 40.0;

    fn times(parts: Vec<Part>) -> Times {
        Times { parts, ..Times::of(&SoundCue::placeholder()) }
    }

    #[test]
    fn parts_lie_end_to_end_in_cue_time() {
        let parts = vec![Part::file(0.0, 8.0), Part::file(24.0, 32.0).times(2), Part::silence(1.5)];
        assert_eq!(length(&times(parts.clone()), FILE), 25.5);
        assert_eq!(part_at(&parts, 7.9, FILE), Some(0));
        assert_eq!(part_at(&parts, 8.0, FILE), Some(1));
        assert_eq!(part_at(&parts, 23.9, FILE), Some(1));
        assert_eq!(part_at(&parts, 25.5, FILE), Some(2), "the end: the last part");
        assert_eq!(part_at(&parts, 30.0, FILE), None);
        assert_eq!(bounds(&parts, 1, FILE), Some((8.0, 24.0)));
        assert_eq!(bounds(&parts, 3, FILE), None);
        assert_eq!(length(&times(Vec::new()), FILE), FILE, "without parts: the file");
    }

    #[test]
    fn a_dragged_part_goes_to_the_nearest_join() {
        let parts = vec![Part::file(0.0, 4.0), Part::file(4.0, 8.0), Part::file(8.0, 12.0)];
        assert_eq!(move_slot(&parts, 0, 11.0, FILE), (2, 12.0), "after the last");
        assert_eq!(move_slot(&parts, 0, 7.0, FILE), (1, 8.0));
        assert_eq!(move_slot(&parts, 0, 1.0, FILE), (0, 0.0), "where it is");
        assert_eq!(move_slot(&parts, 0, 5.0, FILE), (0, 4.0), "its own end: where it is");
        assert_eq!(move_slot(&parts, 2, 0.5, FILE), (0, 0.0));
        assert_eq!(move_slot(&parts, 2, 5.0, FILE), (1, 4.0));
    }

    #[test]
    fn an_edge_snaps_and_stays_in_the_file() {
        let mut t = times(vec![Part::file(0.0, 8.0), Part::file(24.0, 32.0)]);
        t.marks = Mark::jumps([4.0]);
        let targets = snap_targets(&t, 1, FILE);
        assert_eq!(targets, [0.0, 8.0, 4.0]);
        let part = t.parts[1];
        // 24 − 15.9 = 8.1: snaps to the other part's end.
        assert_eq!(trimmed(&part, Edge::Start, -15.9, FILE, &targets, 0.2), (8.0, 32.0));
        assert_eq!(trimmed(&part, Edge::Start, -15.9, FILE, &[], 0.0), (8.1, 32.0), "no snapping");
        assert_eq!(
            trimmed(&part, Edge::Start, 20.0, FILE, &[], 0.0),
            (31.99, 32.0),
            "never past the other edge"
        );
        assert_eq!(trimmed(&part, Edge::End, 20.0, FILE, &[], 0.0), (24.0, 40.0), "nor past the file's end");
        assert_eq!(trimmed(&Part::silence(2.0), Edge::End, 1.0, FILE, &[], 0.0), (0.0, 3.0));
        assert_eq!(trimmed(&Part::silence(2.0), Edge::Start, 5.0, FILE, &[], 0.0), (0.0, MIN_PART));
        let short = Part::file(0.0, 0.004);
        assert_eq!(trimmed(&short, Edge::Start, 1.0, FILE, &[], 0.0), (0.0, 0.004), "shorter than allowed");
    }

    /// Dragged to the right, its start takes away from the end of its range.
    #[test]
    fn the_edges_of_a_reversed_part_are_those_of_what_is_heard() {
        let part = Part::file(10.0, 20.0).reversed(true);
        assert_eq!(trimmed(&part, Edge::Start, 2.0, FILE, &[], 0.0), (10.0, 18.0));
        assert_eq!(trimmed(&part, Edge::End, 2.0, FILE, &[], 0.0), (8.0, 20.0));
        assert_eq!(trimmed(&part, Edge::End, 2.0, FILE, &[7.9], 0.2), (7.9, 20.0), "snaps in the file");
        assert_eq!(trimmed(&part, Edge::End, 20.0, FILE, &[], 0.0), (0.0, 20.0));
        assert_eq!(title(1, &part.times(2)), format!("← {} ×2", t!("wave.part", number = 2)));
    }

    #[test]
    fn edits_carry_the_positions_along() {
        let mut t = times(vec![Part::file(0.0, 8.0), Part::file(24.0, 32.0)]);
        t.marks = Mark::jumps([10.0]);
        t.vamps = vec![Vamp { start: 9.0, end: 10.0 }];
        let (moved, _) = edit(&t, |sound| sound.move_part(1, 0, FILE));
        assert_eq!(moved.parts, [Part::file(24.0, 32.0), Part::file(0.0, 8.0)]);
        assert_eq!(moved.marks, Mark::jumps([2.0]));
        assert_eq!(moved.vamps, [Vamp { start: 1.0, end: 2.0 }]);
    }

    #[test]
    fn a_new_vamp_takes_the_place_of_those_it_overlaps() {
        let mut t = times(Vec::new());
        t.vamps = vec![
            Vamp { start: 2.0, end: 4.0 },
            Vamp { start: 6.0, end: 8.0 },
            Vamp { start: 9.0, end: 10.0 },
        ];
        let (next, at) = with_vamp(&t, 4.0, 7.0);
        assert_eq!(at, 1);
        assert_eq!(
            next.vamps,
            [Vamp { start: 2.0, end: 4.0 }, Vamp { start: 4.0, end: 7.0 }, Vamp { start: 9.0, end: 10.0 }]
        );
        let repeated = times(vec![Part::file(0.0, 4.0), Part::file(8.0, 10.0).times(3)]);
        assert_eq!(first_pass(&repeated, 1, FILE), Some((4.0, 6.0)), "only the first pass");
    }

    /// Without parts the first cut comes first: only what lies within start–end counts, and the times shift by the start.
    #[test]
    fn a_section_becomes_a_part_of_its_own() {
        let mut t = times(Vec::new());
        (t.start, t.end) = (5.0, Some(35.0));
        t.marks = Mark::jumps([12.0]);
        let (next, remap, parts) = own_part(&t, 10.0, 20.0, FILE);
        assert_eq!(next.parts, [Part::file(5.0, 10.0), Part::file(10.0, 20.0), Part::file(20.0, 35.0)]);
        assert_eq!(parts, 1..2);
        assert_eq!((next.marks[0].at, remap.place(12.0)), (7.0, Some(7.0)));
        // Reaching past start and end: to there.
        let (next, _, parts) = own_part(&t, 0.0, 20.0, FILE);
        assert_eq!((next.parts.len(), parts), (2, 0..1));
        let (next, _, parts) = own_part(&t, 20.0, 40.0, FILE);
        assert_eq!((next.parts.len(), parts), (2, 1..2));
        // Outside them: nothing happens.
        let (next, _, parts) = own_part(&t, 36.0, 39.0, FILE);
        assert_eq!((next, parts), (t, 0..0));
        // Over a join, and from the middle of a repeat.
        let t = times(vec![Part::file(0.0, 10.0).times(2), Part::file(20.0, 30.0)]);
        let (next, _, parts) = own_part(&t, 15.0, 25.0, FILE);
        assert_eq!(next.parts[parts], [Part::file(5.0, 10.0), Part::file(20.0, 25.0)]);
    }

    #[test]
    fn a_section_is_removed_or_silenced() {
        let mut t = times(vec![Part::file(0.0, 10.0), Part::file(20.0, 30.0)]);
        t.marks = Mark::jumps([2.0, 9.0, 18.0]);
        let (next, remap) = without(&t, 5.0, 15.0, FILE);
        assert_eq!(next.parts, [Part::file(0.0, 5.0), Part::file(25.0, 30.0)]);
        assert_eq!(next.marks, Mark::jumps([2.0, 8.0]));
        assert_eq!(remap.place(18.0), Some(8.0));
        let (all, _) = without(&t, 0.0, 20.0, FILE);
        assert_eq!(all, t, "something has to be left");
        let (next, _, at) = silenced(&t, 5.0, 15.0, FILE);
        assert_eq!(next.parts, [Part::file(0.0, 5.0), Part::silence(10.0), Part::file(25.0, 30.0)]);
        assert_eq!((at, next.marks), (1, Mark::jumps([2.0, 18.0])), "the timing stays");
        let whole = times(Vec::new());
        assert_eq!(without(&whole, 0.0, 10.0, FILE).0.parts, [Part::file(10.0, 40.0)]);
    }

    #[test]
    fn a_section_snaps_to_what_is_on_the_time_line() {
        let mut t = times(vec![Part::file(0.0, 10.0), Part::file(20.0, 30.0)]);
        t.start = 1.0;
        t.marks = Mark::jumps([4.0]);
        t.vamps = vec![Vamp { start: 12.0, end: 14.0 }];
        let targets = section_targets(&t, 20.0, FILE);
        for (near, at) in [(0.9, 1.0), (4.1, 4.0), (9.95, 10.0), (12.1, 12.0), (13.9, 14.0), (19.9, 20.0)] {
            assert_eq!(snap(near, &targets, 0.2), at);
        }
        assert_eq!(snap(7.0, &targets, 0.2), 7.0);
    }

    #[test]
    fn a_dragged_level_line_snaps_to_0_db() {
        assert_eq!(db_share(TOP_DB), 0.0);
        assert_eq!(db_share(BOTTOM_DB), 1.0);
        assert_eq!(db_share(-60.0), 1.0, "below the bottom: on it");
        assert_eq!(dragged_db(db_share(-8.2), false), -8.0);
        assert_eq!(dragged_db(db_share(0.6), false), 0.0);
        assert_eq!(dragged_db(db_share(0.6), true), 0.5, "Alt: freely");
        assert_eq!(dragged_db(-0.5, false), 12.0, "above the top: the highest level");
        assert_eq!(dragged_db(3.0, false), -60.0, "far below: the lowest");
    }

    #[test]
    fn a_shifted_fade_touches_the_split_and_snaps() {
        let shifted = |before: f64, room: (f64, f64), delta: f64, near: f64| {
            let window = FadeWindow { join: Join::Jump, at: 10.0, before, after: 0.3 - before, room };
            shifted_before(&window, delta, near)
        };
        let free = (4.0, 4.0);
        assert_eq!(shifted(0.3, free, 0.1, 0.0), 0.2);
        assert_eq!(shifted(0.3, free, 0.14, 0.02), 0.15, "centred");
        assert_eq!(shifted(0.3, free, 0.29, 0.02), 0.0, "all after it");
        assert_eq!(shifted(0.0, free, -0.29, 0.02), 0.3, "all before it");
        assert_eq!(shifted(0.1, free, 5.0, 0.0), 0.0, "never off the split");
        assert_eq!(shifted(0.1, free, -5.0, 0.0), 0.3);
        assert_eq!(shifted(0.2, (4.0, 0.2), 5.0, 0.0), 0.1, "not into the fade after it");
        assert_eq!(shifted(0.1, (0.2, 4.0), -5.0, 0.0), 0.2, "nor into the one before it");
    }

    #[test]
    fn the_fade_window_into_a_part() {
        let t = times(vec![
            Part::file(0.0, 8.0),
            Part::file(8.0, 16.0),
            Part::file(16.0, 24.0).gain(-6.0),
            Part::file(30.0, 32.0).fade(Some(0.5), Some(0.2)),
        ]);
        assert_eq!(fade_window(&t, 0, FILE), None, "the first part");
        assert_eq!(fade_window(&t, 1, FILE), None, "the file goes on at the same level");
        let level = fade_window(&t, 2, FILE).unwrap();
        assert_eq!((level.join, level.at, level.before, level.after), (Join::Level, 16.0, 0.3, 0.0));
        let cross = fade_window(&t, 3, FILE).unwrap();
        assert_eq!((cross.join, cross.at, cross.before), (Join::Jump, 24.0, 0.2));
        assert!((cross.len() - 0.5).abs() < 1e-9);
        let moved = with_fade(&t, 3, Some(0.5), Some(0.5), FILE);
        assert_eq!(fade_window(&moved, 3, FILE).unwrap().after, 0.0);
        let louder = with_gain(&t, 2, 30.0);
        assert_eq!(louder.parts[2].gain_db(), 12.0, "within the part range");
        assert_eq!(level_range(&t.parts), Some((-6.0, 0.0)));
        assert_eq!(level_range(&[Part::silence(1.0)]), None);
    }

    #[test]
    fn a_fades_edges_are_dragged_one_by_one() {
        let window = FadeWindow { join: Join::Jump, at: 10.0, before: 1.0, after: 0.5, room: (4.0, 4.0) };
        let drag = |edge, at| resized_fade(&window, edge, at, &[7.0], 0.1);
        assert_eq!(drag(Edge::Start, 8.0), (2.5, 2.0), "the end stays");
        assert_eq!(drag(Edge::End, 12.0), (3.0, 1.0), "the start stays");
        assert_eq!(drag(Edge::Start, 7.05), (3.5, 3.0), "onto a target");
        assert_eq!(drag(Edge::Start, 9.45), (1.0, 0.5), "as far from the split as the end");
        assert_eq!(drag(Edge::Start, 12.0), (0.5, 0.0), "not across the split");
        assert_eq!(drag(Edge::End, 30.0), (5.0, 1.0), "no further than the part");
        let shortest = FadeWindow { before: MIN_FADE, after: 0.0, ..window };
        assert_eq!(resized_fade(&shortest, Edge::Start, 11.0, &[], 0.0), (MIN_FADE, MIN_FADE));
        assert_eq!(resized_fade(&shortest, Edge::End, 11.0, &[], 0.0), (1.005, MIN_FADE));
    }

    #[test]
    fn a_part_gets_a_vamp_over_its_first_pass() {
        let mut t = times(vec![Part::file(0.0, 8.0), Part::file(24.0, 32.0).times(2)]);
        t.vamps = vec![Vamp { start: 2.0, end: 10.0 }, Vamp { start: 30.0, end: 31.0 }];
        let (from, to) = first_pass(&t, 1, FILE).unwrap();
        let (vamped, at) = with_vamp(&t, from, to);
        assert_eq!(at, 0);
        assert_eq!(vamped.vamps, [Vamp { start: 8.0, end: 16.0 }, Vamp { start: 30.0, end: 31.0 }]);
        assert_eq!(first_pass(&t, 5, FILE), None, "no such part");
    }

    #[test]
    fn the_level_line_follows_the_fades() {
        let t =
            times(vec![Part::file(0.0, 8.0), Part::file(8.0, 16.0).gain(-6.0).fade(Some(2.0), Some(1.0))]);
        let resolved = sound_of(&t).resolve(FILE);
        assert_eq!(levels(&resolved, 6.0, 10.0, 5), [0.0, 0.0, -3.0, -6.0, -6.0]);
    }

    #[test]
    fn copies_have_the_same_colour_and_later_passes_are_fainter() {
        let part = Part::file(24.0, 32.0).times(2);
        assert_eq!(colour(&part, 0, FILE), colour(&Part::file(24.0, 32.0), 0, FILE));
        assert!(colour(&part, 1, FILE).a < 1.0);
        assert_ne!(colour(&Part::file(0.0, 8.0), 0, FILE), colour(&part, 0, FILE));
        let start: Hsla = colour_at(0.0).into();
        assert_eq!(start, rgb(color::PAUSE).into());
        let end: Hsla = colour_at(1.0).into();
        assert_eq!(end, rgb(color::FADE).into());
    }
}
