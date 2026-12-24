//! Whether a captured program is also heard past its capture. A capture is a copy, so the program keeps playing where it
//! did: if that is the hall's output, it is heard there twice, out of reach of all faders and fades. Here it is only
//! found out, from what the system tells of the program's streams and outputs; nothing of the system is ever changed.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use super::super::lock;

/// Where a captured program is heard past its capture, as last looked at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirectSound {
    /// The outputs it plays on at the moment, by name. Not those that are muted or at 0 in the system.
    pub outputs: Vec<ProgramOutput>,
    /// It is itself muted or at 0 in the system's volume mixer. So its capture is silent, and so are its outputs.
    pub muted: bool,
}

/// An output of the system that a program plays on; [`crate::OutputInfo::is_on`] tells whether it is a show's.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProgramOutput {
    pub name: String,
    /// As [`crate::DeviceInfo::id`].
    pub id: String,
    /// The system's default output. Only told where an output may be opened as "the default one" (Linux).
    pub is_default: bool,
}

/// A stream of a program, on one output; one that is on several counts for each.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stream<K> {
    /// It plays at the moment, if only silence.
    pub(super) playing: bool,
    /// Muted or at 0.
    pub(super) silent: bool,
    /// What it plays on, if that is an output of the system.
    pub(super) output: Option<K>,
}

/// What the `streams` of a program come to. `output`: what a key stands for, and whether that is muted or at 0; only
/// asked for those that count.
pub(super) fn direct_sound<K: Copy + Ord>(
    streams: &[Stream<K>],
    output: impl Fn(K) -> Option<(ProgramOutput, bool)>,
) -> DirectSound {
    // One that pauses is not forgotten to be muted.
    let any_plays = streams.iter().any(|stream| stream.playing);
    let mut that_count = streams.iter().filter(|stream| stream.playing || !any_plays).peekable();
    let muted = that_count.peek().is_some() && that_count.all(|stream| stream.silent);
    let heard = streams.iter().filter(|stream| stream.playing && !stream.silent);
    let keys: BTreeSet<K> = heard.filter_map(|stream| stream.output).collect();
    let outputs: BTreeSet<ProgramOutput> =
        keys.into_iter().filter_map(output).filter(|(_, silent)| !silent).map(|(output, _)| output).collect();
    DirectSound { outputs: outputs.into_iter().collect(), muted }
}

/// What was found last, by whoever looks and for the source of the capture.
#[derive(Clone, Debug, Default)]
pub(super) struct Found(Arc<Mutex<DirectSound>>);

impl Found {
    pub(super) fn set(&self, sound: DirectSound) {
        *lock(&self.0) = sound;
    }

    pub(super) fn get(&self) -> DirectSound {
        lock(&self.0).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(playing: bool, silent: bool, output: Option<u32>) -> Stream<u32> {
        Stream { playing, silent, output }
    }

    /// The outputs 1 and 2, a muted one (3), and none beyond.
    fn heard(streams: &[Stream<u32>]) -> (Vec<String>, bool) {
        let found = direct_sound(streams, |key| {
            let output = ProgramOutput { name: format!("out {key}"), ..ProgramOutput::default() };
            (key < 4).then_some((output, key == 3))
        });
        (found.outputs.into_iter().map(|output| output.name).collect(), found.muted)
    }

    #[test]
    fn a_program_is_heard_where_it_plays_audibly() {
        assert_eq!(heard(&[]), (vec![], false));
        let streams = [2, 1, 2, 3, 4]
            .map(|key| stream(true, false, Some(key)))
            .into_iter()
            .chain([stream(true, false, None)]);
        assert_eq!(heard(&streams.collect::<Vec<_>>()), (vec!["out 1".into(), "out 2".into()], false));
        assert_eq!(heard(&[stream(false, false, Some(1))]), (vec![], false), "it plays nothing");
    }

    #[test]
    fn a_muted_program_is_heard_nowhere() {
        let muted = stream(true, true, Some(1));
        assert_eq!(heard(&[muted]), (vec![], true));
        assert_eq!(heard(&[muted, stream(false, false, Some(1))]), (vec![], true), "what plays counts");
        assert_eq!(heard(&[stream(false, true, Some(1))]), (vec![], true), "also while it pauses");
        assert_eq!(heard(&[muted, stream(true, false, Some(2))]), (vec!["out 2".into()], false));
    }
}
