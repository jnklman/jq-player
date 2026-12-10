//! Which files of the cues that can be started at any moment (by hotkey, MIDI, …) are held in memory, and how much of
//! each, within a limit. First every file gets its start: enough to begin at once, the rest is read from disk while it
//! plays. What is left of the limit then goes to whole files. Both in the order given, so that the last ones go short.

use std::path::PathBuf;

use jq_media::START_FRAMES;

use crate::loader::Hold;

/// Added to the rank of files loaded whole: after all starts.
pub const WHOLE_RANK: usize = 1 << 32;
/// Stereo samples, 32 bits each.
const FRAME_BYTES: usize = 8;

/// A file to be started directly, from these frames.
pub struct Standby {
    pub path: PathBuf,
    pub starts: Vec<usize>,
    pub length: Length,
}

/// What is known of a file's length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Length {
    /// Not loaded yet.
    Unknown,
    /// It did not load.
    Failed,
    Frames(usize),
}

/// What of the cues that can be started directly is loaded (or being so).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PreloadState {
    /// Memory all of them need, in MB (rounded up); files never read yet count with their start.
    pub needed_mb: u32,
    /// Files of which only the start is held for lack of memory.
    pub starts: u32,
    /// Files of which nothing is.
    pub left_out: u32,
}

/// How much of each of `files` to hold (`None`: nothing) to stay within `limit` bytes; files of `streamed_from` frames
/// or more are never held whole.
pub fn plan(files: &[Standby], limit: usize, streamed_from: usize) -> (Vec<Option<Hold>>, PreloadState) {
    // Bytes of the start and of what is held at best; `None`: the length is not known yet.
    let sizes: Vec<(usize, Option<usize>)> = files
        .iter()
        .map(|file| {
            let start = file.starts.len().max(1) * START_FRAMES * FRAME_BYTES;
            match file.length {
                Length::Frames(frames) => {
                    let whole = frames * FRAME_BYTES;
                    (start.min(whole), Some(if frames >= streamed_from { start.min(whole) } else { whole }))
                }
                // Nothing to wait for or to keep room for.
                Length::Failed => (0, Some(0)),
                Length::Unknown => (start, None),
            }
        })
        .collect();
    let needed: usize = sizes.iter().map(|(start, whole)| whole.unwrap_or(*start)).sum();
    let mut left = limit;
    let mut plan = vec![None; files.len()];
    for (hold, (start, _)) in plan.iter_mut().zip(&sizes) {
        let Some(rest) = left.checked_sub(*start) else { break };
        (left, *hold) = (rest, Some(Hold::Start));
    }
    for (hold, (start, whole)) in plan.iter_mut().zip(&sizes).filter(|(hold, _)| hold.is_some()) {
        // The room goes by the order, so one further down waits until the files before it are known.
        let Some(whole) = whole else { break };
        if let Some(rest) = left.checked_sub(whole - start) {
            (left, *hold) = (rest, Some(Hold::Whole));
        }
    }
    let count = |wanted: Option<Hold>| plan.iter().filter(|hold| **hold == wanted).count() as u32;
    let state = PreloadState {
        needed_mb: needed.div_ceil(1 << 20) as u32,
        starts: plan
            .iter()
            .zip(&sizes)
            .filter(|(hold, (_, whole))| **hold == Some(Hold::Start) && whole.is_some())
            .count() as u32,
        left_out: count(None),
    };
    (plan, state)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files started at one position, of these lengths.
    fn files(lengths: &[Length]) -> Vec<Standby> {
        lengths
            .iter()
            .enumerate()
            .map(|(i, &length)| Standby { path: format!("{i}.wav").into(), starts: vec![0], length })
            .collect()
    }

    const START: usize = START_FRAMES * FRAME_BYTES;
    const LONG: usize = 100 * START_FRAMES;

    #[test]
    fn every_file_gets_its_start_before_any_is_held_whole() {
        let double = Length::Frames(2 * START_FRAMES);
        let files = files(&[double, double, double]);
        let holds = |limit| plan(&files, limit, LONG).0;
        assert_eq!(holds(6 * START), [Some(Hold::Whole); 3]);
        // Room for one whole file only: the first.
        assert_eq!(holds(4 * START), [Some(Hold::Whole), Some(Hold::Start), Some(Hold::Start)]);
        assert_eq!(holds(2 * START), [Some(Hold::Start), Some(Hold::Start), None]);
        let state = plan(&files, 2 * START, LONG).1;
        assert_eq!((state.starts, state.left_out), (2, 1));
        assert_eq!(state.needed_mb as usize, (6 * START).div_ceil(1 << 20));
    }

    #[test]
    fn long_files_count_with_their_start_and_failed_ones_not() {
        let files = files(&[Length::Failed, Length::Frames(LONG), Length::Frames(1000)]);
        let (holds, state) = plan(&files, START + 8000, LONG);
        assert_eq!(holds, [Some(Hold::Whole); 3]);
        assert_eq!((state.starts, state.left_out), (0, 0), "a long file is held as well as it ever is");
    }

    /// Otherwise a file further down would be loaded whole and dropped again once the one before it needs the room.
    #[test]
    fn room_is_not_given_away_before_the_lengths_are_known() {
        let double = Length::Frames(2 * START_FRAMES);
        let files = files(&[double, Length::Unknown, double]);
        let holds = plan(&files, 100 * START, LONG).0;
        assert_eq!(holds, [Some(Hold::Whole), Some(Hold::Start), Some(Hold::Start)]);
    }
}
