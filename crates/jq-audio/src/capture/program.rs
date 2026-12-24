//! What other programs play as an input: which process a program's name means, its capture as a [`Source`], and the
//! programs to choose from. What the system does for that is in `windows.rs`; elsewhere it cannot be done.
//!
//! A program goes by the name of its executable, as it is another process each time it runs. That may stand for many
//! processes (a browser has one for each page and one that plays): the topmost of that name is taken, with all it has
//! started. Where the program runs several times, it is the one that has run the longest, until that ends. While there is
//! none, the supervisor's attempts look for it each second; then the process itself is watched, nothing is listed.
//!
//! This program is never captured, neither by its name nor with the program that has started it: its output would come
//! back in.

#[cfg(any(windows, test))]
mod processes;
#[cfg(windows)]
mod windows;

#[cfg(any(windows, test))]
use super::{CaptureInfo, Feed};
use super::{Opened, Source, Wiring};
use crate::AudioError;

/// A program that can be captured, for the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramInfo {
    /// Its executable's name, which it is captured by.
    pub name: String,
    /// What it calls itself.
    pub title: String,
    /// It plays something at the moment, if only silence.
    pub playing: bool,
}

/// The programs that have an audio stream open, those that play first; `None` if programs cannot be captured on this
/// system. Slow, so not for the show thread.
pub fn list_programs() -> Result<Option<Vec<ProgramInfo>>, AudioError> {
    #[cfg(windows)]
    return windows::list();
    #[cfg(not(windows))]
    Ok(None)
}

/// The program `name` as a source of a capture, see [`super::CaptureSource::Program`].
#[cfg(windows)]
pub(super) fn source(name: String, _take_over: bool, engine_rate: u32) -> impl Source {
    ProgramSource::new(windows::Windows, name, engine_rate)
}

#[cfg(not(windows))]
pub(super) fn source(_name: String, _take_over: bool, _engine_rate: u32) -> impl Source {
    Unsupported
}

/// Where there is no way to do it.
#[cfg(not(windows))]
struct Unsupported;

#[cfg(not(windows))]
impl Source for Unsupported {
    type Stream = ();

    fn open(&mut self, _channels: u16, _wiring: &mut Wiring) -> Result<Opened<()>, AudioError> {
        Err(AudioError::NoProgramCapture)
    }
}

/// What [`ProgramSource`] needs of the system; tests have another.
#[cfg(any(windows, test))]
trait System: 'static {
    /// A running process. While this is held its number stands for no other.
    type Process;
    /// The running capture; dropping it ends it.
    type Stream;

    fn processes(&self) -> Result<processes::Processes, AudioError>;
    /// The process `pid`, if that is (still) one of the program `name`.
    fn hold(&self, pid: u32, name: &str) -> Option<Self::Process>;
    fn has_ended(&self, process: &Self::Process) -> bool;
    /// What its program calls itself.
    fn title(&self, process: &Self::Process) -> Option<String>;
    /// Captures what the process and those it has started play, in stereo.
    fn capture(&self, pid: u32, sample_rate: u32, feed: Feed) -> Result<Self::Stream, AudioError>;
}

/// A program as a source of a capture.
#[cfg(any(windows, test))]
struct ProgramSource<S: System> {
    system: S,
    name: String,
    sample_rate: u32,
    /// The process being captured.
    process: Option<S::Process>,
}

#[cfg(any(windows, test))]
impl<S: System> ProgramSource<S> {
    fn new(system: S, name: String, sample_rate: u32) -> Self {
        Self { system, name, sample_rate, process: None }
    }
}

#[cfg(any(windows, test))]
impl<S: System> Source for ProgramSource<S> {
    type Stream = S::Stream;

    fn open(&mut self, _channels: u16, wiring: &mut Wiring) -> Result<Opened<S::Stream>, AudioError> {
        const CHANNELS: u16 = 2;
        self.process = None;
        let missing = || AudioError::ProgramNotRunning(self.name.clone());
        let pid = self.system.processes()?.find(&self.name)?.ok_or_else(missing)?;
        // (It may just have ended.)
        let process = self.system.hold(pid, &self.name).ok_or_else(missing)?;
        let stream = self.system.capture(pid, self.sample_rate, wiring.feed())?;
        let device = self.system.title(&process).unwrap_or_else(|| self.name.clone());
        self.process = Some(process);
        Ok(Opened {
            stream,
            info: CaptureInfo {
                host: "WASAPI".into(),
                device,
                device_detail: self.name.clone(),
                sample_rate: self.sample_rate,
                channels: CHANNELS,
                packet: 0,
            },
            max_channels: CHANNELS,
        })
    }

    /// Once the process has ended, there may be another one of the program.
    fn moved(&mut self) -> bool {
        self.process.as_ref().is_some_and(|process| self.system.has_ended(process))
    }
}

#[cfg(test)]
mod tests;
