//! Positions and fade times of a sound cue checked against the length of its
//! file, e.g. after the file was replaced by a shorter one. Playback clamps
//! such values on its own; these warnings say what will sound different.
//! Positions count in cue time: the range ends with the parts' length.

use serde::Serialize;

use crate::model::{Passes, Repeat, SoundCue, Vamp};
use crate::parts::Material;

/// Seconds a position may exceed the file without a warning: header lengths
/// and decoded lengths differ by a few samples.
const TOLERANCE: f64 = 0.001;

/// A position or fade time that does not fit the file (the UI words it;
/// `index` counts from 0).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TimingIssue {
    /// Nothing plays: the start lies at or behind the end (or file end).
    StartPastEnd,
    /// Playback stops at the end of the file (of the parts) instead.
    EndPastFile,
    /// The vamp's end is not behind its start; it is skipped.
    VampEmpty { index: usize },
    /// The vamp ends before the start and is never reached.
    VampBeforeStart { index: usize },
    /// The vamp starts behind the end and is never reached.
    VampPastEnd { index: usize },
    /// The vamp overlaps an earlier one (by start) and is skipped.
    VampOverlap { index: usize, other: usize },
    /// The vamp ends behind the end and loops back from there instead.
    VampCut { index: usize },
    /// The mark (`index` among those to jump to) lies outside start–end and is never reached.
    MarkOutside { index: usize },
    /// The mark is there twice (one is enough).
    MarkDuplicate { index: usize },
    /// The trigger at `at` seconds lies outside start–end and is never reached.
    TriggerOutside { at: f64 },
    /// The trigger at `at` seconds is to fire on pass `pass` (the first such one) of a loop with only `passes`.
    TriggerPassNever { at: f64, pass: u32, passes: u32 },
    /// The fade-in is longer than the start–end range.
    FadeInTooLong,
    /// The end fade is longer than the start–end range.
    EndFadeTooLong,
    /// The loop's passes would overlap by more than half the range; they
    /// overlap by half of it.
    LoopOverlapCut,
    /// The part reaches beyond the end of the file; it plays only up to it.
    PartPastFile { index: usize },
    /// The part plays nothing: its end is not behind its start, or it plays no times.
    PartEmpty { index: usize },
}

/// Checks `s` against its file's length in seconds.
pub fn check_timing(s: &SoundCue, file_secs: f64) -> Vec<TimingIssue> {
    let mut issues = Vec::new();
    for (index, part) in s.parts.iter().enumerate() {
        match part.material {
            _ if part.is_empty() => issues.push(TimingIssue::PartEmpty { index }),
            Material::File { to, .. } if to > file_secs + TOLERANCE => {
                issues.push(TimingIssue::PartPastFile { index })
            }
            _ => {}
        }
    }
    let length = s.cue_length(file_secs);
    if s.end.is_some_and(|e| e > length + TOLERANCE) {
        issues.push(TimingIssue::EndPastFile);
    }
    let end = s.end_secs(file_secs);
    if s.start >= end {
        issues.push(TimingIssue::StartPastEnd);
        return issues;
    }
    for (index, v) in s.vamps.iter().enumerate() {
        if v.end <= v.start {
            issues.push(TimingIssue::VampEmpty { index });
        } else if v.start >= end {
            issues.push(TimingIssue::VampPastEnd { index });
        } else if v.end <= s.start {
            issues.push(TimingIssue::VampBeforeStart { index });
        } else if v.end > end + TOLERANCE {
            issues.push(TimingIssue::VampCut { index });
        }
    }
    let vamps = vamps_in_order(s, end).into_iter();
    issues.extend(vamps.filter_map(|(index, over)| Some(TimingIssue::VampOverlap { index, other: over? })));
    let marks = s.jump_marks();
    for (index, mark) in marks.iter().enumerate() {
        if *mark < s.start || *mark > end + TOLERANCE {
            issues.push(TimingIssue::MarkOutside { index });
        } else if marks[..index].contains(mark) {
            issues.push(TimingIssue::MarkDuplicate { index });
        }
    }
    for (at, trigger) in s.triggers() {
        let repeat = s.repeat_at(at, file_secs);
        // (A vamp can jump back to before the start.)
        if at >= end || at < s.start && repeat == Repeat::Off {
            issues.push(TimingIssue::TriggerOutside { at });
        } else if let (Repeat::Times(passes), Passes::Only(only)) = (repeat, &trigger.passes)
            && let Some(&pass) = only.iter().find(|pass| **pass > passes)
        {
            issues.push(TimingIssue::TriggerPassNever { at, pass, passes });
        }
    }
    // Fades last real time: at 50 % the range takes twice as long.
    let file_range = s.range_secs(file_secs);
    let range = file_range / s.speed.factors().0;
    if s.fade_in > range + TOLERANCE {
        issues.push(TimingIssue::FadeInTooLong);
    }
    if s.end_fade && s.fade_out > range + TOLERANCE {
        issues.push(TimingIssue::EndFadeTooLong);
    }
    if s.vamps.is_empty() && s.loop_mode.repeats() != Some(0) && -s.loop_gap > file_range / 2.0 + TOLERANCE {
        issues.push(TimingIssue::LoopOverlapCut);
    }
    issues
}

/// The vamps playback can reach in a cue that ends at `end` seconds, by start, each with the earlier one it overlaps
/// if it is skipped for that (see the runner's loop regions).
fn vamps_in_order(s: &SoundCue, end: f64) -> Vec<(usize, Option<usize>)> {
    let reached = |v: &Vamp| v.end > v.start && v.start < end && v.end > s.start;
    let mut order: Vec<usize> = (0..s.vamps.len()).filter(|&index| reached(&s.vamps[index])).collect();
    order.sort_by(|a, b| s.vamps[*a].start.total_cmp(&s.vamps[*b].start));
    let mut last: Option<usize> = None;
    let over = |index: usize| {
        let over = last.filter(|&other| s.vamps[other].end.min(end) > s.vamps[index].start);
        if over.is_none() {
            last = Some(index);
        }
        (index, over)
    };
    order.into_iter().map(over).collect()
}

impl SoundCue {
    /// How often the place `at` (cue seconds) is passed by what repeats around it, with a file of `file_secs` seconds:
    /// as often as the loop has passes, forever in a vamp or an endless loop, `Off` in neither. A place at the start of
    /// a loop or vamp is in it, one at its end belongs to what comes after it. Where passes overlap, it is in the one
    /// that ends. Only where this is not `Off` do the passes of a trigger count.
    pub fn repeat_at(&self, at: f64, file_secs: f64) -> Repeat {
        let end = self.end_secs(file_secs);
        if self.vamps.is_empty() {
            let repeats = self.loop_mode.repeats() != Some(0) && self.start <= at && at < end;
            return if repeats { self.loop_mode } else { Repeat::Off };
        }
        let around = |index: usize| self.vamps[index].start <= at && at < self.vamps[index].end.min(end);
        let mut vamps = vamps_in_order(self, end).into_iter();
        if vamps.any(|(index, over)| over.is_none() && around(index)) { Repeat::Forever } else { Repeat::Off }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Mark;

    fn cue(start: f64, end: Option<f64>) -> SoundCue {
        SoundCue { start, end, ..SoundCue::new("a.wav") }
    }

    #[test]
    fn fitting_cue_has_no_issues() {
        let mut s = cue(1.0, Some(9.0));
        s.vamps = vec![Vamp { start: 2.0, end: 4.0 }];
        (s.fade_in, s.fade_out, s.end_fade) = (2.0, 8.0, true);
        assert!(check_timing(&s, 10.0).is_empty());
        // Within the tolerance: header and decoded length differ slightly.
        assert!(check_timing(&cue(0.0, Some(10.0005)), 10.0).is_empty());
    }

    #[test]
    fn shorter_file_is_reported() {
        assert_eq!(check_timing(&cue(0.0, Some(12.0)), 10.0), [TimingIssue::EndPastFile]);
        assert_eq!(check_timing(&cue(11.0, None), 10.0), [TimingIssue::StartPastEnd]);
        assert_eq!(
            check_timing(&cue(11.0, Some(12.0)), 10.0),
            [TimingIssue::EndPastFile, TimingIssue::StartPastEnd]
        );
        // A start behind a stored end is reported even if the file fits.
        assert_eq!(check_timing(&cue(5.0, Some(4.0)), 10.0), [TimingIssue::StartPastEnd]);
    }

    #[test]
    fn vamps_and_fades_against_the_range() {
        let mut s = cue(1.0, None);
        s.vamps =
            vec![Vamp { start: 2.0, end: 4.0 }, Vamp { start: 5.0, end: 7.0 }, Vamp { start: 8.0, end: 9.0 }];
        (s.fade_in, s.fade_out) = (6.0, 6.0);
        assert_eq!(
            check_timing(&s, 6.0),
            [
                TimingIssue::VampCut { index: 1 },
                TimingIssue::VampPastEnd { index: 2 },
                TimingIssue::FadeInTooLong
            ]
        );
        // The fade-out time only matters for the end fade.
        s.end_fade = true;
        assert!(check_timing(&s, 6.0).contains(&TimingIssue::EndFadeTooLong));
    }

    #[test]
    fn vamps_playback_skips_are_reported() {
        let mut s = cue(2.0, None);
        s.vamps = vec![
            Vamp { start: 5.0, end: 4.0 },
            Vamp { start: 3.0, end: 3.0 },
            Vamp { start: 0.5, end: 1.5 },
            Vamp { start: 6.0, end: 8.0 },
            Vamp { start: 4.0, end: 7.0 },
        ];
        assert_eq!(
            check_timing(&s, 10.0),
            [
                TimingIssue::VampEmpty { index: 0 },
                TimingIssue::VampEmpty { index: 1 },
                TimingIssue::VampBeforeStart { index: 2 },
                TimingIssue::VampOverlap { index: 3, other: 4 },
            ]
        );
    }

    #[test]
    fn marks_outside_or_twice_are_reported() {
        let mut s = cue(0.0, None);
        s.marks = Mark::jumps([-1.0, 0.0, 2.0, 2.0, 100.0]);
        assert_eq!(
            check_timing(&s, 10.0),
            [
                TimingIssue::MarkOutside { index: 0 },
                TimingIssue::MarkDuplicate { index: 3 },
                TimingIssue::MarkOutside { index: 4 },
            ]
        );
    }

    #[test]
    fn triggers_outside_or_on_passes_that_never_come_are_reported() {
        let trigger = |at: f64, passes: &[u32]| {
            let mut mark = Mark::trigger(at, None);
            mark.as_trigger_mut().unwrap().passes = Passes::only(passes.iter().copied());
            mark
        };
        let mut s = SoundCue { loop_mode: Repeat::Times(4), ..cue(1.0, Some(8.0)) };
        s.marks = vec![
            trigger(0.5, &[]),
            trigger(1.0, &[1, 4]),
            Mark::jump(0.0),
            trigger(2.0, &[2, 5, 6]),
            Mark::jump(2.0),
            trigger(2.0, &[]),
            trigger(8.0, &[]),
        ];
        assert_eq!(
            check_timing(&s, 10.0),
            [
                TimingIssue::MarkOutside { index: 0 },
                TimingIssue::TriggerOutside { at: 0.5 },
                TimingIssue::TriggerPassNever { at: 2.0, pass: 5, passes: 4 },
                TimingIssue::TriggerOutside { at: 8.0 },
            ]
        );
        // Any pass may come in an endless loop; without one the passes do not count.
        for repeat in [Repeat::Forever, Repeat::Off] {
            s.loop_mode = repeat;
            assert!(
                !check_timing(&s, 10.0).iter().any(|i| matches!(i, TimingIssue::TriggerPassNever { .. }))
            );
        }
        // A vamp from before the start takes playback back there.
        s.vamps = vec![Vamp { start: 0.2, end: 2.0 }];
        assert!(!check_timing(&s, 10.0).contains(&TimingIssue::TriggerOutside { at: 0.5 }));
    }

    #[test]
    fn fades_are_checked_in_real_time() {
        let mut s = SoundCue { fade_in: 6.0, ..cue(0.0, Some(4.0)) };
        assert!(check_timing(&s, 10.0).contains(&TimingIssue::FadeInTooLong));
        // At 50 % the 4 s range lasts 8 s.
        s.speed.rate = 50.0;
        assert!(check_timing(&s, 10.0).is_empty());
    }

    #[test]
    fn a_loop_overlap_beyond_half_the_range_is_reported() {
        let mut s = SoundCue { loop_mode: Repeat::Times(3), loop_gap: -2.0, ..cue(0.0, Some(4.0)) };
        assert!(check_timing(&s, 10.0).is_empty());
        s.loop_gap = -2.5;
        assert_eq!(check_timing(&s, 10.0), [TimingIssue::LoopOverlapCut]);
        // Without a loop, the gap does nothing.
        s.loop_mode = Repeat::Off;
        assert!(check_timing(&s, 10.0).is_empty());
    }

    #[test]
    fn parts_past_the_file_or_empty_are_reported() {
        use crate::parts::Part;
        let mut s = cue(0.0, None);
        s.parts = vec![
            Part::file(0.0, 4.0),
            Part::file(8.0, 12.0),
            Part::file(3.0, 3.0),
            Part::file(1.0, 2.0).times(0),
            Part::silence(0.0),
            Part::silence(1.0),
            Part::file(20.0, 25.0),
        ];
        assert_eq!(
            check_timing(&s, 10.0),
            [
                TimingIssue::PartPastFile { index: 1 },
                TimingIssue::PartEmpty { index: 2 },
                TimingIssue::PartEmpty { index: 3 },
                TimingIssue::PartEmpty { index: 4 },
                TimingIssue::PartPastFile { index: 6 },
            ]
        );
        // Within the tolerance.
        s.parts = vec![Part::file(0.0, 10.0005)];
        assert!(check_timing(&s, 10.0).is_empty());
    }

    #[test]
    fn positions_count_in_cue_time() {
        use crate::parts::Part;
        // 4 s of the file twice, then a second of silence: 9 s of cue time in a 5 s file.
        let mut s = cue(0.0, Some(8.5));
        s.parts = vec![Part::file(1.0, 5.0).times(2), Part::silence(1.0)];
        s.vamps = vec![Vamp { start: 4.0, end: 8.0 }];
        s.marks = Mark::jumps([6.0, 8.25]);
        s.fade_in = 8.0;
        assert!(check_timing(&s, 5.0).is_empty());
        s.end = Some(9.5);
        s.vamps.push(Vamp { start: 8.5, end: 9.5 });
        s.marks.push(Mark::jump(9.25));
        assert_eq!(
            check_timing(&s, 5.0),
            [
                TimingIssue::EndPastFile,
                TimingIssue::VampCut { index: 1 },
                TimingIssue::MarkOutside { index: 2 }
            ]
        );
        // Parts cut by a shorter file shorten the cue.
        s.end = None;
        assert!(check_timing(&s, 3.0).contains(&TimingIssue::PartPastFile { index: 0 }));
        assert!(check_timing(&s, 3.0).contains(&TimingIssue::VampPastEnd { index: 1 }));
    }
}
