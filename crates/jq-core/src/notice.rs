//! What the operator should see: a notice of a kind with its data, the UI
//! words it (and decides which notices replace each other). Details that
//! come as text from below (device, file and network errors) stay text.

use std::path::PathBuf;

use jq_i18n::Detail;
use jq_show::{Cue, EffectRef, Show, TimingIssue};
use serde::Serialize;

use crate::error::Error;
use crate::inputs::InputProblem;

/// How a notice names a cue; the UI builds the label from it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct CueName {
    pub number: String,
    pub title: String,
    /// The cue with the trigger that has this one of its own, or in its group.
    pub trigger_of: Option<Box<CueName>>,
}

impl CueName {
    /// The name of `cue`, which is one of `show`.
    pub fn of(show: &Show, cue: &Cue) -> Self {
        // (An own cue has no number: no search for the many that have one.)
        let place = if cue.number.is_empty() { show.own_place(cue.id) } else { None };
        let trigger_of = place.map(|place| Box::new(Self::plain(place.of)));
        Self { trigger_of, ..Self::plain(cue) }
    }

    fn plain(cue: &Cue) -> Self {
        Self { number: cue.number.clone(), title: cue.title.clone(), trigger_of: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// News, nothing went wrong (a file or device is back, a device asks to be let in).
    Info,
    /// Fades out by itself.
    Warning,
    /// Stays until dismissed.
    Error,
}

/// The audio device a device notice is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceRole {
    Main,
    Preview,
}

/// The MIDI port a notice is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortKind {
    Input,
    Output,
}

/// What a fading cue ignores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FadingIgnores {
    FadeToLevel,
    FadeByStep,
    Reset,
}

/// Why a load or start at a time was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadRefusal {
    /// The cue (or something in it) runs already, or one it would leave running (the notice names that one).
    Running,
    /// Only cues of the list can be loaded.
    NotInList,
    /// Its cues start each other without end in no time: the time is never reached.
    Endless,
}

/// Something the operator should see, worded by the UI
/// (`crates/jq-app/src/notices/text.rs`).
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    // Runner
    AlreadyFading {
        cue: CueName,
    },
    /// An oops came too late: what the last GO, on this cue, did has ended or was sent, so nothing was taken back.
    TooLateToTakeBack {
        cue: CueName,
    },
    /// `ms` of silence in `file` (a file name): the disk was too slow.
    Underrun {
        file: String,
        ms: u64,
    },
    TooManyStretchers {
        cue: CueName,
    },
    /// The cue plays without its reverb: those of the running cues already take as much of the processor as they may.
    TooManyReverbs {
        cue: CueName,
    },
    /// An effect cue would have added these effects to those `cue` goes through, but a chain has no room for more.
    EffectsNotAdded {
        cue: CueName,
        effects: Vec<EffectRef>,
    },
    /// The same for a bus (its name).
    BusEffectsNotAdded {
        bus: String,
        effects: Vec<EffectRef>,
    },
    TooManyVoices,
    AlreadyRunning {
        cue: CueName,
    },
    /// A cue started by hand (a GO on it, its hotkey, OSC, a start cue …) is disarmed: nothing happened.
    Disarmed {
        cue: CueName,
    },
    /// The cue a soundboard button starts or loads was deleted: the press did nothing.
    CueGone,
    /// The same for the page a button opens.
    PageGone,
    /// A load or start at a time (see [`crate::Control::LoadAt`]) was refused.
    LoadRefused {
        cue: CueName,
        why: LoadRefusal,
    },
    Placeholder {
        cue: CueName,
    },
    NoStopwatchChosen {
        cue: CueName,
    },
    StopwatchMissing {
        cue: CueName,
    },
    /// A cue (or a playlist `item`, counted from 1) could not do what it should.
    CueFailed {
        cue: CueName,
        item: Option<usize>,
        error: Detail,
    },
    NoTarget {
        cue: CueName,
    },
    TargetInGroup {
        cue: CueName,
        target: CueName,
    },
    TargetMissing {
        cue: CueName,
    },
    GotoLoop {
        cue: CueName,
    },
    StartLoop {
        cue: CueName,
    },
    NotPreloaded {
        cue: CueName,
    },
    /// A cue started that is heard nowhere: none of its busses is routed to a channel the device has, or all are
    /// silent. So are `others` more that started with it.
    NotHeard {
        cue: CueName,
        others: usize,
    },
    /// A live cue started that is silent for now, as are `others` more with the same `input` (its name) that started
    /// with it.
    LiveSilent {
        cue: CueName,
        others: usize,
        input: String,
        why: InputProblem,
    },
    /// An input (its name) that a running cue plays is not heard any more.
    InputLost {
        input: String,
        why: InputProblem,
    },
    /// It is heard again.
    InputBack {
        input: String,
    },
    /// A running cue plays a program that also plays directly on the output of the show.
    InputDoubled {
        /// The input's name in the show.
        input: String,
    },
    FadingNoEffect {
        cue: CueName,
        ignores: FadingIgnores,
    },
    MarkMissing {
        cue: CueName,
    },
    PreviewPlaceholder,
    NoPreviewOutput,
    PreviewNotLoadable {
        error: Detail,
    },
    PreviewFailed {
        error: Detail,
    },
    EngineFailed {
        error: Detail,
    },
    WatcherUnavailable {
        error: Detail,
    },

    // Devices and connections
    AudioUnavailable {
        error: Detail,
    },
    PreviewUnavailable {
        error: Detail,
    },
    /// An error of the running stream.
    StreamError {
        device: DeviceRole,
        error: Detail,
    },
    DeviceLost {
        device: DeviceRole,
        name: String,
        reason: Detail,
    },
    DeviceBack {
        device: DeviceRole,
        name: String,
    },
    /// Now on another device (the system default changed).
    DeviceSwitched {
        device: DeviceRole,
        name: String,
    },
    /// A bus (its name; `None`: the preview) is routed to channels the device lacks (`missing`, from 1).
    BusChannels {
        bus: Option<String>,
        missing: Vec<usize>,
        channels: usize,
    },
    KeepAwakeFailed {
        error: Detail,
    },
    OscListenFailed {
        port: u16,
        error: Detail,
    },
    OscSendUnavailable {
        error: Detail,
    },
    /// An OSC cue sends to a port of this program, which takes nothing from itself.
    OscFromSelf,
    /// The port could not be opened; it is tried again.
    MidiFailed {
        port: PortKind,
        error: Detail,
    },
    /// Its device is gone; it is connected again once it is back.
    MidiLost {
        port: PortKind,
        name: String,
    },
    MidiBack {
        port: PortKind,
        name: String,
    },
    MscFailed {
        error: Detail,
    },
    /// Learning a MIDI trigger failed.
    LearnFailed {
        error: Error,
    },

    // Show and media files
    WritesPending,
    SettingsIgnored {
        error: Detail,
    },
    /// The show was opened from a file in an older format: it counts as unsaved, and the first save keeps a copy of
    /// that file.
    ShowConverted,
    /// The show was saved into this file beside its former one and goes on there.
    ShowCopied {
        file: String,
    },
    LinkSynced {
        cue: CueName,
    },
    /// The show file's level limits were outside the range allowed; they are these now.
    LevelLimitsCorrected {
        min_db: f64,
        max_db: f64,
    },
    /// A cue from a library preset needed a network device the show did
    /// not have; it was added without an address, which the operator sets.
    LibraryDeviceAdded {
        name: String,
        port: u16,
    },
    /// Effects of so many cues and busses were brought to the present version of the library presets (by their names)
    /// they follow, as one undo step.
    EffectsUpdated {
        presets: Vec<String>,
        cues: usize,
        busses: usize,
    },
    /// `backup`: the copy kept of it.
    AutosaveUnreadable {
        error: Detail,
        backup: Option<String>,
    },
    AutosaveNotDeleted {
        error: Detail,
    },
    FileMissing {
        file: String,
    },
    CaseMismatch {
        file: String,
        actual: String,
    },
    ChangedWhilePlaying {
        cue: CueName,
    },
    FileNowMissing {
        file: String,
    },
    FileBack {
        file: String,
    },
    FileChanged {
        file: String,
    },
    /// A position that does not fit the file (of a playlist `item`, from 1).
    Timing {
        cue: CueName,
        item: Option<usize>,
        issue: TimingIssue,
    },
    LockFailed {
        count: usize,
        file: String,
        error: Detail,
    },
    NotCopied {
        file: String,
        error: Detail,
    },
    SearchAborted,
    /// A file was not taken in.
    ImportFailed {
        error: Error,
    },
    RelinkedSome {
        relinked: usize,
        missing: usize,
    },
    NormalizeWaiting {
        count: usize,
    },
    OutsideShowFolder {
        path: String,
    },
    NameTaken {
        name: String,
        stored: String,
    },
    SaveAsMissing {
        count: usize,
        file: String,
    },
    SaveAsOutside {
        count: usize,
        file: String,
    },
    StartupOpenFailed {
        path: String,
        error: Error,
    },
    SettingsNotSaved {
        error: Detail,
    },
    AutosaveFailed {
        error: Detail,
    },
    WriterPanicked,
    InternalError,

    // Web remote
    /// The server stopped while running.
    RemoteStopped {
        error: Error,
    },
    /// The server could not start on `port` (e.g. taken by another program).
    RemoteListenFailed {
        port: u16,
        error: Error,
    },
    RemoteClientsNotSaved {
        error: Detail,
    },
    /// A device asks to be let in.
    RemoteJoinRequest {
        name: String,
    },

    // Two computers with the same show
    /// The other computer has taken over; this one plays on without its controls.
    StoodDown {
        name: String,
    },
    /// The cue ran on the other computer when this one took over, and was to go on here as soon as its file was read, which
    /// it could not be, or not in time.
    NotTakenOver {
        cue: CueName,
    },
    /// Of two versions of the show the other one was chosen; this one is in `file` in `folder`.
    VersionKept {
        file: String,
        folder: PathBuf,
    },
    /// It could not be written, which is tried again until it can.
    VersionNotKept {
        error: Detail,
    },
    /// The backup finds no copy of the show it had last, called `show` (empty: not known).
    CopyGone {
        show: String,
    },
    RedundancyNotSaved {
        error: Detail,
    },
    /// The primary cannot listen on `port`.
    RedundancyListenFailed {
        port: u16,
        error: Detail,
    },
    /// The show the other computer sent cannot be read.
    ShowNotTaken {
        error: Error,
    },
}

impl Notice {
    pub fn level(&self) -> Level {
        use Notice::*;
        match self {
            TooManyVoices
            | StopwatchMissing { .. }
            | CueFailed { .. }
            | TargetInGroup { .. }
            | TargetMissing { .. }
            | GotoLoop { .. }
            | StartLoop { .. }
            | PreviewNotLoadable { .. }
            | PreviewFailed { .. }
            | EngineFailed { .. }
            | AudioUnavailable { .. }
            | DeviceLost { .. }
            | MidiLost { .. }
            | InputLost { why: InputProblem::NotFound(_) | InputProblem::Failed(_), .. }
            | NotCopied { .. }
            | SearchAborted
            | StartupOpenFailed { .. }
            | WriterPanicked
            | InternalError
            | RemoteStopped { .. }
            | StoodDown { .. }
            | NotTakenOver { .. }
            | VersionNotKept { .. }
            | CopyGone { .. }
            | RedundancyListenFailed { .. }
            | ShowNotTaken { .. } => Level::Error,
            DeviceBack { .. }
            | MidiBack { .. }
            | DeviceSwitched { .. }
            | FileBack { .. }
            | InputBack { .. }
            | FileChanged { .. }
            | EffectsUpdated { .. }
            | LinkSynced { .. }
            | ShowCopied { .. }
            | NameTaken { .. }
            | RemoteJoinRequest { .. }
            | VersionKept { .. } => Level::Info,
            _ => Level::Warning,
        }
    }
}
