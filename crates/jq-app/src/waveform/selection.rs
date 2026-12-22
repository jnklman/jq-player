//! What is selected on the waveform dialog's timeline, and so what its panel shows and Delete removes: the cursor, the
//! cue as a whole, a section dragged across the waveform, one part, vamp or mark, or a stretch of the source file.
//! It is no part of the draft: an edit or undo keeps it where the same thing is still there ([`Selection::after`]).

use super::{MIN_LENGTH, Times, parts};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Selection {
    /// Nothing but the place of the cursor.
    #[default]
    Cursor,
    /// The cue from its start to its end.
    Cue,
    /// A stretch of the time line (cue seconds, `from` < `to`), nothing in the cue yet.
    Section {
        from: f64,
        to: f64,
    },
    Part(usize),
    Vamp(usize),
    Mark(usize),
    /// A stretch of the source file (file seconds, `from` < `to`), to insert.
    Stretch {
        from: f64,
        to: f64,
    },
}

impl Selection {
    /// The section between two times in either order; `None` for one shorter than a vamp may be.
    pub fn section(a: f64, b: f64) -> Option<Self> {
        let (from, to) = (a.min(b), a.max(b));
        (to - from >= MIN_LENGTH - 1e-9).then_some(Self::Section { from, to })
    }

    /// What stays selected once `old` became `new`: a vamp or mark where it is now, by its place if there are as many
    /// as before (one was moved), else by its times; a part by its place; the cursor where the thing is gone.
    pub fn after(self, old: &Times, new: &Times) -> Self {
        let find = |i: usize, count: (usize, usize), same: Option<usize>| {
            if count.0 == count.1 { Some(i).filter(|&i| i < count.1) } else { same }
        };
        match self {
            Self::Part(i) => {
                new.parts.len().checked_sub(1).map_or(Self::Cursor, |last| Self::Part(i.min(last)))
            }
            Self::Vamp(i) => {
                let same = old.vamps.get(i).and_then(|vamp| new.vamps.iter().position(|v| v == vamp));
                find(i, (old.vamps.len(), new.vamps.len()), same).map_or(Self::Cursor, Self::Vamp)
            }
            Self::Mark(i) => {
                let same = old.marks.get(i).and_then(|mark| new.marks.iter().position(|m| m == mark));
                find(i, (old.marks.len(), new.marks.len()), same).map_or(Self::Cursor, Self::Mark)
            }
            other => other,
        }
    }

    /// The selection on a time line `length` seconds long: a section reaching past its end is cut there, or gone.
    pub fn within(self, length: f64) -> Self {
        match self {
            Self::Section { from, to } if length > 0.0 && to > length => {
                Self::section(from.min(length), length).unwrap_or_default()
            }
            other => other,
        }
    }

    /// The stretch of the time line it covers, for zooming to it; none for a point or a stretch of the file.
    pub fn span(self, times: &Times, length: f64, file_secs: f64) -> Option<(f64, f64)> {
        match self {
            Self::Cue => Some((times.start, times.end.unwrap_or(length).min(length))),
            Self::Section { from, to } => Some((from, to)),
            Self::Part(i) => parts::bounds(&times.parts, i, file_secs),
            Self::Vamp(i) => times.vamps.get(i).map(|vamp| (vamp.start, vamp.end)),
            Self::Cursor | Self::Mark(_) | Self::Stretch { .. } => None,
        }
        .filter(|(from, to)| to > from)
    }
}

#[cfg(test)]
mod tests {
    use jq_show::{Part, SoundCue, Vamp};

    use super::*;

    fn times() -> Times {
        let mut times = Times::of(&SoundCue::placeholder());
        times.vamps = vec![Vamp { start: 2.0, end: 4.0 }, Vamp { start: 6.0, end: 8.0 }];
        times.marks = vec![1.0, 5.0];
        times
    }

    #[test]
    fn a_section_runs_forward_and_has_a_length() {
        assert_eq!(Selection::section(5.0, 2.0), Some(Selection::Section { from: 2.0, to: 5.0 }));
        assert_eq!(Selection::section(5.0, 5.005), None);
        let section = Selection::Section { from: 8.0, to: 12.0 };
        assert_eq!(section.within(10.0), Selection::Section { from: 8.0, to: 10.0 });
        assert_eq!(section.within(7.0), Selection::Cursor, "all of it is past the end");
        assert_eq!(section.within(0.0), section, "no length known yet");
    }

    #[test]
    fn the_selection_follows_its_vamp_or_mark() {
        let old = times();
        let mut moved = old.clone();
        moved.vamps[1].end = 9.0;
        assert_eq!(Selection::Vamp(1).after(&old, &moved), Selection::Vamp(1), "one was changed");
        let mut fewer = old.clone();
        fewer.vamps.remove(0);
        fewer.marks.remove(1);
        assert_eq!(Selection::Vamp(1).after(&old, &fewer), Selection::Vamp(0));
        assert_eq!(Selection::Vamp(0).after(&old, &fewer), Selection::Cursor);
        assert_eq!(Selection::Mark(0).after(&old, &fewer), Selection::Mark(0));
        assert_eq!(Selection::Mark(1).after(&old, &fewer), Selection::Cursor);
        assert_eq!(Selection::Cue.after(&old, &fewer), Selection::Cue);
    }

    #[test]
    fn a_selected_part_keeps_its_place() {
        let mut old = times();
        old.parts = vec![Part::file(0.0, 4.0), Part::file(4.0, 8.0)];
        let mut new = old.clone();
        new.parts.pop();
        assert_eq!(Selection::Part(1).after(&old, &new), Selection::Part(0));
        new.parts.clear();
        assert_eq!(Selection::Part(0).after(&old, &new), Selection::Cursor);
        assert_eq!(Selection::Part(1).span(&old, 8.0, 40.0), Some((4.0, 8.0)));
        assert_eq!(Selection::Cue.span(&old, 8.0, 40.0), Some((0.0, 8.0)));
        assert_eq!(Selection::Mark(0).span(&old, 8.0, 40.0), None);
    }
}
