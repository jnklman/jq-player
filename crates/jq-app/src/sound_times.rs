//! Where the inspector's "+ Mark", "+ Trigger" and "+ Vamp" put a new mark, trigger or vamp of a sound cue: after the last one, but never
//! past the end it plays to (`end`: the cue's end, else the file's length; `None` while unknown).

use jq_show::Vamp;

/// 1 s after the last mark (or the start), at most `end`; `None` when there is no room left.
pub fn next_mark_at(marks: &[f64], start: f64, end: Option<f64>) -> Option<f64> {
    let after = marks.last().copied().unwrap_or(start);
    let at = end.map_or(after + 1.0, |end| (after + 1.0).min(end));
    (at > after).then_some(at)
}

/// Where the next trigger goes, as [`next_mark_at`], but before the end, where it would not be passed.
pub fn next_trigger_at(triggers: &[f64], start: f64, end: Option<f64>) -> Option<f64> {
    next_mark_at(triggers, start, end).filter(|at| end.is_none_or(|end| *at < end))
}

/// A 4 s vamp after the last one (or at the start), cut at `end`; `None` when there is no room left.
pub fn next_vamp(vamps: &[Vamp], start: f64, end: Option<f64>) -> Option<Vamp> {
    let from = vamps.last().map_or(start, |vamp| vamp.end);
    let to = end.map_or(from + 4.0, |end| (from + 4.0).min(end));
    (to > from).then_some(Vamp { start: from, end: to })
}

/// The vamps with one edge of vamp `at` moved to `value`, sorted by their start.
pub fn with_vamp_edge(vamps: &[Vamp], at: usize, start: bool, value: f64) -> Vec<Vamp> {
    let mut next = vamps.to_vec();
    if let Some(vamp) = next.get_mut(at) {
        if start {
            vamp.start = value;
        } else {
            vamp.end = value;
        }
    }
    next.sort_by(|left, right| left.start.total_cmp(&right.start));
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_mark_goes_a_second_after_the_last_within_the_end() {
        assert_eq!(next_mark_at(&[], 2.0, None), Some(3.0));
        assert_eq!(next_mark_at(&[5.0], 0.0, Some(5.5)), Some(5.5));
        assert_eq!(next_mark_at(&[5.0], 0.0, Some(5.0)), None, "no room");
    }

    #[test]
    fn a_new_vamp_follows_the_last_and_is_cut_at_the_end() {
        assert_eq!(next_vamp(&[], 1.0, None), Some(Vamp { start: 1.0, end: 5.0 }));
        let last = [Vamp { start: 1.0, end: 5.0 }];
        assert_eq!(next_vamp(&last, 0.0, Some(7.0)), Some(Vamp { start: 5.0, end: 7.0 }));
        assert_eq!(next_vamp(&last, 0.0, Some(5.0)), None);
    }

    #[test]
    fn a_moved_vamp_keeps_the_order() {
        let vamps = [Vamp { start: 1.0, end: 2.0 }, Vamp { start: 4.0, end: 5.0 }];
        let moved = with_vamp_edge(&vamps, 1, true, 0.5);
        assert_eq!(moved, [Vamp { start: 0.5, end: 5.0 }, Vamp { start: 1.0, end: 2.0 }]);
        assert_eq!(with_vamp_edge(&vamps, 9, true, 0.0), vamps, "no such vamp");
    }
}
