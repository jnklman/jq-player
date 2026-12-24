//! The processes that run, and which of them a program's name means.

use std::collections::BTreeMap;

use super::direct::Stream;
use super::{ProgramInfo, is_same};
use crate::AudioError;

/// Processes that only play for the program that has started them and say nothing about it: the one that shows web pages
/// inside of other programs.
const HELPERS: [&str; 1] = ["msedgewebview2.exe"];

#[derive(Clone, Debug)]
pub(super) struct Process {
    pub(super) pid: u32,
    /// The process that started it. That may have ended, and its number may be another's by now.
    pub(super) parent: u32,
    /// Its executable's name.
    pub(super) name: String,
}

/// An audio stream of a process.
#[derive(Clone, Copy, Debug)]
pub(super) struct Session {
    pub(super) pid: u32,
    pub(super) playing: bool,
    /// Muted or at 0 in the volume mixer.
    pub(super) silent: bool,
    /// The output it is on, by its place in the list of those.
    pub(super) output: usize,
}

/// All processes at one moment.
pub(super) struct Processes {
    by_pid: BTreeMap<u32, Process>,
    /// When a process started, in any unit; `None` if that is not told.
    started: Box<dyn Fn(u32) -> Option<u64>>,
    /// This program's.
    own: u32,
}

impl Processes {
    pub(super) fn new(
        processes: impl IntoIterator<Item = Process>,
        started: impl Fn(u32) -> Option<u64> + 'static,
        own: u32,
    ) -> Self {
        let by_pid = processes.into_iter().map(|process| (process.pid, process)).collect();
        Self { by_pid, started: Box::new(started), own }
    }

    /// The process that started `process`, if it still runs.
    fn parent(&self, process: &Process) -> Option<&Process> {
        let parent = self.by_pid.get(&process.parent)?;
        // One that is younger only has the number of the one that did.
        let younger =
            (self.started)(parent.pid).zip((self.started)(process.pid)).is_some_and(|(p, own)| p > own);
        (!younger).then_some(parent)
    }

    /// Those above `process`, from the nearest on.
    fn ancestors<'a>(&'a self, process: &'a Process) -> impl Iterator<Item = &'a Process> {
        // (Never in a circle, should the numbers make one.)
        std::iter::successors(self.parent(process), |process| self.parent(process)).take(self.by_pid.len())
    }

    /// The process to capture for the program `name`, `None` if it does not run.
    pub(super) fn find(&self, name: &str) -> Result<Option<u32>, AudioError> {
        let own = self.by_pid.get(&self.own);
        if own.is_some_and(|own| is_same(&own.name, name)) {
            return Err(AudioError::ProgramOwn);
        }
        let named = self.by_pid.values().filter(|process| is_same(&process.name, name));
        let topmost =
            named.filter(|process| !self.ancestors(process).any(|above| is_same(&above.name, name)));
        let found =
            topmost.min_by_key(|process| ((self.started)(process.pid).unwrap_or(u64::MAX), process.pid));
        let Some(found) = found else { return Ok(None) };
        if own.is_some_and(|own| self.ancestors(own).any(|above| above.pid == found.pid)) {
            return Err(AudioError::ProgramParent(found.name.clone()));
        }
        Ok(Some(found.pid))
    }

    /// Those of `sessions` that are captured with the process `captured`: its own, and of all it has started.
    pub(super) fn streams_of(&self, captured: u32, sessions: &[Session]) -> Vec<Stream<usize>> {
        let is_of = |pid: u32| {
            let process = self.by_pid.get(&pid);
            process.is_some_and(|of| pid == captured || self.ancestors(of).any(|above| above.pid == captured))
        };
        let captured = sessions.iter().filter(|session| is_of(session.pid));
        captured.map(|s| Stream { playing: s.playing, silent: s.silent, output: Some(s.output) }).collect()
    }

    /// The programs that `sessions` are of, each once, those that play first. `title`: what the program of a process
    /// calls itself.
    pub(super) fn programs(
        &self,
        sessions: &[Session],
        title: impl Fn(u32) -> Option<String>,
    ) -> Vec<ProgramInfo> {
        let own = self.by_pid.get(&self.own).map(|own| own.name.to_lowercase());
        let is_helper = |process: &Process| HELPERS.iter().any(|name| is_same(name, &process.name));
        let mut programs = BTreeMap::<String, ProgramInfo>::new();
        for session in sessions {
            // (Sessions outlive their processes for a while.)
            let Some(process) = self.by_pid.get(&session.pid).filter(|process| process.pid != 0) else {
                continue;
            };
            let program = if is_helper(process) {
                self.ancestors(process).find(|above| !is_helper(above)).unwrap_or(process)
            } else {
                process
            };
            let key = program.name.to_lowercase();
            if Some(&key) == own.as_ref() {
                continue;
            }
            let entry = programs.entry(key).or_insert_with(|| ProgramInfo {
                name: program.name.clone(),
                title: title(program.pid).unwrap_or_else(|| program.name.clone()),
                playing: false,
            });
            entry.playing |= session.playing;
        }
        let mut programs: Vec<_> = programs.into_values().collect();
        programs.sort_by_cached_key(|program| (!program.playing, program.title.to_lowercase()));
        programs
    }
}
