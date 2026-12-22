//! The parts of a sound cue as the waveform dialog edits them: the edits on its draft (each through the show's own
//! edit of a [`SoundCue`], which carries start, end, marks and vamps along), where a part lies in cue time, where a
//! dragged part or edge lands, and how a part is coloured and named.

use gpui_kit::{Hsla, Rgba, rgb};
use jq_show::parts::{Join, PART_GAIN_MAX, PART_GAIN_MIN, Span, spans};
use jq_show::{Material, Part, Pass, Remap, SoundCue, Vamp};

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
/// length, automatic placement).
pub fn with_fade(times: &Times, part: usize, fade: Option<f64>, before: Option<f64>) -> Times {
    edit(times, |sound| {
        sound.set_part_fade(part, fade, before);
        Remap::identity()
    })
    .0
}

/// `times` with a vamp over exactly the first pass of part `part` (vamps it overlaps give way to it).
pub fn vamp_part(times: &Times, part: usize, file_secs: f64) -> Times {
    let Some(pass) =
        passes(&times.parts, file_secs).into_iter().find(|span| span.part == part && span.len > 0.0)
    else {
        return times.clone();
    };
    let vamp = Vamp { start: pass.at, end: pass.end() };
    let mut next = times.clone();
    next.vamps.retain(|other| other.end <= vamp.start || other.start >= vamp.end);
    next.vamps.push(vamp);
    next.vamps.sort_by(|a, b| a.start.total_cmp(&b.start));
    next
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
}

impl FadeWindow {
    pub fn len(&self) -> f64 {
        self.before + self.after
    }
}

/// The fade into part `part` of `times`, if one joins it (not the first part, not one that only goes on at the same
/// level).
pub fn fade_window(times: &Times, part: usize, file_secs: f64) -> Option<FadeWindow> {
    let (join, pass) = sound_of(times).join_into(part, file_secs)?;
    (join != Join::Same).then_some(FadeWindow { join, at: pass.at, before: pass.before, after: pass.after })
}

/// How much of a fade `len` seconds long lies before the split once its bar, from `was` seconds before it, is dragged
/// `delta` seconds later: never off the split; within `near` seconds of all before, centred or all after it snaps
/// there (`near` 0: not at all). To the millisecond.
pub fn shifted_before(was: f64, len: f64, delta: f64, near: f64) -> f64 {
    let before = (was - delta).clamp(0.0, len);
    let snapped = [0.0, len / 2.0, len]
        .into_iter()
        .filter(|target| (target - before).abs() <= near)
        .min_by(|a, b| (a - before).abs().total_cmp(&(b - before).abs()))
        .unwrap_or(before);
    round_ms(snapped)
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
    let marks = times.marks.iter().filter_map(|&mark| sound.file_time(mark, file_secs));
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

/// The edges (`from`, `to`) part `part` gets with `edge` moved by `delta` seconds and snapped to `targets` within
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
    match part.material {
        Material::Silence { silence } => {
            let length = match edge {
                Edge::Start => silence - delta,
                Edge::End => silence + delta,
            };
            (0.0, round_ms(length.max(MIN_PART)))
        }
        Material::File { from, to, .. } => match edge {
            Edge::Start => {
                let at = snap(from + delta, targets, near);
                (round_ms(at.clamp(0.0, to - MIN_PART)), to)
            }
            Edge::End => {
                let at = snap(to + delta, targets, near);
                (from, round_ms(at.clamp(from + MIN_PART, file_secs.max(from + MIN_PART))))
            }
        },
    }
}

fn round_ms(secs: f64) -> f64 {
    (secs * 1000.0).round() / 1000.0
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

/// A pass's header: "3", or "3 · 1 of 2" for a repeated part.
pub fn header(index: usize, pass: u32, part: &Part) -> String {
    if part.passes() > 1 {
        t!("wave.part_pass", number = index + 1, pass = pass + 1, times = part.passes())
    } else {
        (index + 1).to_string()
    }
}

/// What the list of parts names part `index`: its number and place in the file (or its silence), and how often.
pub fn label(index: usize, part: &Part) -> String {
    let number = index + 1;
    match part.material {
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
    }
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
    use jq_show::Vamp;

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
        t.marks = vec![4.0];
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
    }

    #[test]
    fn edits_carry_the_positions_along() {
        let mut t = times(vec![Part::file(0.0, 8.0), Part::file(24.0, 32.0)]);
        t.marks = vec![10.0];
        t.vamps = vec![Vamp { start: 9.0, end: 10.0 }];
        let (moved, _) = edit(&t, |sound| sound.move_part(1, 0, FILE));
        assert_eq!(moved.parts, [Part::file(24.0, 32.0), Part::file(0.0, 8.0)]);
        assert_eq!(moved.marks, [2.0]);
        assert_eq!(moved.vamps, [Vamp { start: 1.0, end: 2.0 }]);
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
        assert_eq!(shifted_before(0.3, 0.3, 0.1, 0.0), 0.2);
        assert_eq!(shifted_before(0.3, 0.3, 0.14, 0.02), 0.15, "centred");
        assert_eq!(shifted_before(0.3, 0.3, 0.29, 0.02), 0.0, "all after it");
        assert_eq!(shifted_before(0.0, 0.3, -0.29, 0.02), 0.3, "all before it");
        assert_eq!(shifted_before(0.1, 0.3, 5.0, 0.0), 0.0, "never off the split");
        assert_eq!(shifted_before(0.1, 0.3, -5.0, 0.0), 0.3);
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
        let moved = with_fade(&t, 3, Some(0.5), Some(0.5));
        assert_eq!(fade_window(&moved, 3, FILE).unwrap().after, 0.0);
        let louder = with_gain(&t, 2, 30.0);
        assert_eq!(louder.parts[2].gain_db(), 12.0, "within the part range");
        assert_eq!(level_range(&t.parts), Some((-6.0, 0.0)));
        assert_eq!(level_range(&[Part::silence(1.0)]), None);
    }

    #[test]
    fn a_part_gets_a_vamp_over_its_first_pass() {
        let mut t = times(vec![Part::file(0.0, 8.0), Part::file(24.0, 32.0).times(2)]);
        t.vamps = vec![Vamp { start: 2.0, end: 10.0 }, Vamp { start: 30.0, end: 31.0 }];
        let vamped = vamp_part(&t, 1, FILE);
        assert_eq!(vamped.vamps, [Vamp { start: 8.0, end: 16.0 }, Vamp { start: 30.0, end: 31.0 }]);
        assert_eq!(vamp_part(&t, 5, FILE), t, "no such part");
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
