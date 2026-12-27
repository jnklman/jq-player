//! What other programs play as an input: what a program's name means, its capture as a [`Source`], and the programs to
//! choose from. On systems other than Windows and Linux it cannot be done.
//!
//! A program goes by the name of its executable, as it is another process each time it runs. While it does not run, the
//! supervisor's attempts look for it each second. This program is never captured: its output would come back in.
//!
//! **Windows** (`windows.rs`) captures a process with all it has started. A name may stand for many processes (a browser
//! has one for each page and one that plays): the topmost of that name is taken (`ProgramSource`, `processes.rs`), and
//! of several the one that has run the longest, until that ends. The process itself is watched then, nothing is listed.
//! The program that has started this one is not captured either, as this one would be with it.
//!
//! **Linux** captures through PipeWire, or not at all where that does not run. There the streams of all processes of the
//! program are taken together, as a copy or taken over. `graph.rs` reads what PipeWire shows, `tap.rs` decides what to do
//! to it, both without any call of the system; `linux.rs` makes the calls.
//!
//! While a program is captured, where else it is heard is looked up now and then, beside the capture ([`DirectSound`],
//! `direct.rs`).

#[cfg_attr(
    not(any(windows, target_os = "linux", test)),
    allow(dead_code, reason = "nothing is captured there")
)]
mod direct;
#[cfg(any(target_os = "linux", test))]
mod graph;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(windows, test))]
mod processes;
#[cfg(any(target_os = "linux", test))]
mod tap;
#[cfg(windows)]
mod windows;

#[cfg(any(windows, test))]
use self::direct::Found;
pub use self::direct::{DirectSound, ProgramOutput};
use super::Source;
#[cfg(any(windows, test))]
use super::{CaptureInfo, Feed};
#[cfg(any(windows, not(target_os = "linux"), test))]
use super::{Opened, Wiring};
use crate::AudioError;

/// How the names of the nodes begin that capture programs through PipeWire. While one takes a program over it is an
/// output of the system, but none to play a show on.
pub(crate) const OWN_NODES: &str = "jq-player-input-";

/// Whether two names are of the same executable.
pub fn is_same_program(name: &str, other: &str) -> bool {
    name.trim().to_lowercase() == other.trim().to_lowercase()
}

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

/// As they are listed: those that play first, then by title.
#[cfg(any(windows, target_os = "linux", test))]
fn in_order(mut programs: Vec<ProgramInfo>) -> Vec<ProgramInfo> {
    programs.sort_by_cached_key(|program| (!program.playing, program.title.to_lowercase()));
    programs
}

/// The programs that have an audio stream open, those that play first; `None` if programs cannot be captured on this
/// system. Slow, so not for the show thread.
pub fn list_programs() -> Result<Option<Vec<ProgramInfo>>, AudioError> {
    #[cfg(windows)]
    return windows::list();
    #[cfg(target_os = "linux")]
    return linux::list();
    #[cfg(not(any(windows, target_os = "linux")))]
    Ok(None)
}

/// Follows PipeWire's graph on this thread: `tell` is given the devices and programs there are, at once and then
/// several times a second whether or not they have changed, until it returns false or the server is gone. Without a
/// server it is not called.
#[cfg(target_os = "linux")]
pub(crate) fn follow_graph(tell: impl FnMut(graph::Devices, Vec<ProgramInfo>) -> bool) {
    linux::follow(tell);
}

/// Ends the captures of programs when this one ends, so that those taken over play where they did before. It waits for
/// that, but not for long. None can be opened after it.
pub fn release_programs() {
    #[cfg(target_os = "linux")]
    linux::release();
}

/// The program `name` as a source of a capture, see [`super::CaptureSource::Program`].
#[cfg(windows)]
pub(super) fn source(name: String, _take_over: bool, engine_rate: u32) -> impl Source {
    ProgramSource::new(windows::Windows, name, engine_rate)
}

#[cfg(target_os = "linux")]
pub(super) fn source(name: String, take_over: bool, engine_rate: u32) -> impl Source {
    linux::PipeWireSource::new(name, take_over, engine_rate)
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(super) fn source(_name: String, _take_over: bool, _engine_rate: u32) -> impl Source {
    Unsupported
}

/// Where there is no way to do it.
#[cfg(not(any(windows, target_os = "linux")))]
struct Unsupported;

#[cfg(not(any(windows, target_os = "linux")))]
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
    /// Who looks where else the program is heard; dropping it ends that, without waiting.
    type Lookout;

    fn processes(&self) -> Result<processes::Processes, AudioError>;
    /// The process `pid`, if that is (still) one of the program `name`.
    fn hold(&self, pid: u32, name: &str) -> Option<Self::Process>;
    fn has_ended(&self, process: &Self::Process) -> bool;
    /// What its program calls itself.
    fn title(&self, process: &Self::Process) -> Option<String>;
    /// Captures what the process and those it has started play, in stereo.
    fn capture(&self, pid: u32, sample_rate: u32, feed: Feed) -> Result<Self::Stream, AudioError>;
    /// Has somebody look where else what [`System::capture`] captures is heard, at once and now and then, and write it
    /// to `found`. It does not wait for that.
    fn look_out(&self, pid: u32, found: Found) -> Self::Lookout;
}

/// A program as a source of a capture.
#[cfg(any(windows, test))]
struct ProgramSource<S: System> {
    system: S,
    name: String,
    sample_rate: u32,
    /// The process being captured.
    process: Option<S::Process>,
    /// Where else that is heard, and who looks.
    found: Found,
    lookout: Option<S::Lookout>,
}

#[cfg(any(windows, test))]
impl<S: System> ProgramSource<S> {
    fn new(system: S, name: String, sample_rate: u32) -> Self {
        Self { system, name, sample_rate, process: None, found: Found::default(), lookout: None }
    }
}

#[cfg(any(windows, test))]
impl<S: System> Source for ProgramSource<S> {
    type Stream = S::Stream;

    fn open(&mut self, _channels: u16, wiring: &mut Wiring) -> Result<Opened<S::Stream>, AudioError> {
        const CHANNELS: u16 = 2;
        (self.process, self.lookout) = (None, None);
        // (Another one, as the last to look may still be at it.)
        self.found = Found::default();
        let missing = || AudioError::ProgramNotRunning(self.name.clone());
        let pid = self.system.processes()?.find(&self.name)?.ok_or_else(missing)?;
        // (It may just have ended.)
        let process = self.system.hold(pid, &self.name).ok_or_else(missing)?;
        let stream = self.system.capture(pid, self.sample_rate, wiring.feed())?;
        let device = self.system.title(&process).unwrap_or_else(|| self.name.clone());
        self.process = Some(process);
        self.lookout = Some(self.system.look_out(pid, self.found.clone()));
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

    fn direct_sound(&self) -> DirectSound {
        self.found.get()
    }
}

#[cfg(test)]
mod tests;
