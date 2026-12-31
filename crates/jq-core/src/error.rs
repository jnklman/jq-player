//! Why a command failed, as the UI gets it and words it
//! (`crates/jq-app/src/errors.rs`). It lives here, below the backend whose
//! commands fail with it, because a [`Notice`](crate::Notice) can carry one.
//! The remote page gets it as JSON (`{ kind, …data }`) and words those that can
//! reach a device (its `remote/src/lib/errors.ts`, with `CommandError` in its
//! `lib/api.ts`); keep those in step. What comes from the layers below is a [`Detail`]: a message
//! of theirs, or a system's text as it is.

use jq_i18n::Detail;
use jq_show::{Chord, ShowError, ShowFileError};
use serde::Serialize;

use crate::keys::{ControlAction, KeyError};
use crate::{CueName, NoPreview};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Error {
    App(AppError),
    Show(ShowError),
    Keys(KeyError),
    Detail(Detail),
}

/// A setting a number is checked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    FadeAll,
    EndWarning,
    PanicFade,
    GoLockout,
    VolumeStep,
    PanStep,
    RateStep,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AppError {
    // The app and its show thread
    NoShow,
    NoReply,
    ThreadEnded,
    WriterPanicked,
    PeakCacheNotCleared {
        error: String,
    },
    MediaDirNotFound {
        path: String,
    },

    // Cue libraries
    /// A library file cannot be used.
    LibraryFile {
        path: String,
        error: jq_library::LibraryError,
    },
    /// Copying into or removing from the libraries folder failed.
    LibraryIo {
        path: String,
        error: String,
    },
    NoLibraryFolder,
    /// Neither installed nor bundled (any more).
    LibraryNotFound,
    PresetNotFound,
    /// Bundled libraries come with the program; they can be disabled, not removed.
    LibraryBuiltIn,
    /// The preset's parameters do not fit (or the preset makes no valid cue).
    Preset {
        error: jq_library::LibraryError,
    },
    /// The cue was not made from a preset.
    NotFromPreset,
    /// Only the operator's own libraries can be changed (others: a copy).
    LibraryNotOwn,

    // Editing and the show's folders
    ShowModeLocked,
    MediaDirBusyCue,
    MediaDirBusyFiles,
    DecideRecovery,
    MediaDirUnreachable {
        error: String,
    },
    NotAFolder {
        path: String,
    },
    ShowDirUnreachable {
        error: String,
    },
    MediaDirNotStorable {
        path: String,
    },
    MediaDirHasShow,
    NameEmpty,
    SaveAsBusyCue,
    SaveAsBusyFiles,
    SaveAsChanged,
    MediaNotCopied {
        error: Detail,
    },
    ConvertControlOnly,
    CountdownRange {
        name: String,
    },
    StopwatchId {
        id: String,
    },
    StopwatchName,
    DeviceId {
        id: String,
    },
    DeviceAddress {
        name: String,
    },
    PlaylistNotFound,
    ItemNotFound,
    SoundNotFound,
    FileUnused,
    LoudnessRange {
        min: f64,
        max: f64,
    },
    SearchRunning,
    InvalidFileName,
    /// Groups would nest deeper than `jq_show::MAX_GROUP_DEPTH`.
    NoGroupInGroup,
    GroupNotFound,
    BusId {
        id: String,
    },
    BusName,
    /// The bus to change was removed meanwhile.
    BusNotFound,
    /// The effect to switch was removed from its chain meanwhile.
    EffectNotFound,
    /// The main bus stays.
    MainBus,
    /// A show has at most `max` busses.
    TooManyBusses {
        max: usize,
    },
    /// The level of `bus` (its name), dB.
    BusLevel {
        bus: String,
        min: f64,
        max: f64,
    },
    /// A cue goes to `bus` (its name) or acts on the cues that do.
    BusInUse {
        bus: String,
        cue: CueName,
    },
    InputId {
        id: String,
    },
    InputName,
    /// A show has at most `max` inputs.
    TooManyInputs {
        max: usize,
    },
    /// A live cue plays `input` (its name).
    InputInUse {
        input: String,
        cue: CueName,
    },
    LevelLimits {
        min: f64,
        max: f64,
    },
    LevelGap,
    NextItemPlaylistOnly,
    SceneMainOnly,
    GotoTopLevel,
    OthersFade {
        max: f64,
    },
    OthersDuck,
    /// A value of a [`jq_show::DuckKey`] outside its range.
    OthersKey,
    HotkeyMainOnly,
    // The own cue of a trigger, edited in a dialog
    /// Only that cue can be changed there.
    OnlyOwnCue,
    /// What was edited there is gone: its music cue or trigger was deleted, or another cue is edited.
    WorkingCopyGone,
    /// It is just being written into the show.
    WorkingCopyBusy,
    /// A trigger starts one cue, not several.
    OneOwnCue,

    // The soundboard
    /// Scenes and waits do nothing on a button.
    NotOnBoard,
    BoardFull {
        free: usize,
        wanted: usize,
    },
    ButtonNotFound,
    PageNotFound,
    HotkeyFixed {
        key: Chord,
    },
    HotkeyGlobal {
        key: Chord,
        action: ControlAction,
    },
    MidiMainOnly,
    MidiGlobal {
        action: ControlAction,
    },
    NoMidiInput,
    KeyboardOnly {
        action: ControlAction,
    },

    // Settings
    SettingNegative {
        setting: Setting,
    },
    SettingPositive {
        setting: Setting,
    },
    JumpTimes,
    KeepAliveLevel {
        min: f64,
        max: f64,
    },
    /// In MB.
    PreloadMemory {
        min: u32,
        max: u32,
    },
    MscDevice,
    BufferSize {
        min: u32,
        max: u32,
    },
    OscPort,
    /// `entry` of the addresses OSC may come from is none.
    OscSender {
        entry: String,
    },
    ChannelsFromOne,
    /// A level of the matrix or of the preview is out of range, dB.
    RouteLevel {
        min: f64,
        max: f64,
    },
    MinChannels,
    /// `input` (its name) is patched to no channel or to more than two.
    InputChannels {
        input: String,
    },
    /// The gain of `input` (its name) is out of range, dB.
    InputGain {
        input: String,
        min: f64,
        max: f64,
    },
    /// `input` (its name) is patched to a program without a name.
    InputProgram {
        input: String,
    },
    SettingsShowModeLocked,
    AudioDeviceBusy,
    DeviceTooFewChannels {
        name: String,
        max: u16,
        channels: u16,
    },
    /// A bus (its name; `None`: the preview) on channels the device (`name`)
    /// lacks (`missing`, from 1): it is set to (`set`) or has `limit` channels.
    ChannelsMissing {
        bus: Option<String>,
        missing: Vec<usize>,
        name: String,
        limit: u16,
        set: bool,
    },

    RemotePort,

    // Web remote
    /// The device's role does not allow the call, or no device may make it.
    RemoteNotAllowed,
    /// A call the remote page should not send.
    RemoteBadCall {
        error: String,
    },
    RemoteCrashed,
    RemoteTooManyRequests,
    RemoteNameMissing,
    RemoteBadRole,
    RemoteUnknownClient,
    /// An action the network held up for so long that it is not carried out any more.
    RemoteTooLate,
    /// Previews only while no cue runs (`RemoteSettings::preview_idle_only`).
    RemotePreviewBusy,
    RemotePreviewSlow,
    /// A device's own keys are only for the actions of the whole show.
    RemoteKeyAction {
        action: ControlAction,
    },
    PreviewNotSound,
    PreviewPlaceholder,

    // Two computers with the same show
    /// This computer is the backup: the primary leads.
    IsBackup,
    /// This computer was the primary until the backup took over.
    StoodDown,
    /// It leads already, or has no show.
    NothingToTakeOver,
    /// No folder is asked for on this backup, or none has been tried yet.
    NoFolderWanted,
    /// The drive has only `free` bytes left of those needed for what is to be copied.
    NoSpace {
        needed: u64,
        free: u64,
    },
    /// The other computer is not connected.
    NoPeer,
    RedundancyAddress,
    RedundancyPort,
    /// The primary cannot listen on `port`.
    RedundancyListen {
        port: u16,
        error: Detail,
    },

    // Updates (the program's own updater, `jq-app/src/update`)
    UpdateCheckFailed {
        error: Detail,
    },
    UpdateInstallFailed {
        error: Detail,
    },
    UpdateBusy,
    UpdateLocked,
    UpdateUnsaved,
    UpdateNonePending,
    UpdateWritesPending,
    UpdatePortable,
    UpdateNotBundled,
}

impl From<AppError> for Error {
    fn from(e: AppError) -> Self {
        Self::App(e)
    }
}

impl From<NoPreview> for Error {
    fn from(e: NoPreview) -> Self {
        Self::App(match e {
            NoPreview::NotSound => AppError::PreviewNotSound,
            NoPreview::Placeholder => AppError::PreviewPlaceholder,
        })
    }
}

impl From<ShowError> for Error {
    fn from(e: ShowError) -> Self {
        Self::Show(e)
    }
}

impl From<ShowFileError> for Error {
    fn from(e: ShowFileError) -> Self {
        Self::Show(e.into())
    }
}

impl From<KeyError> for Error {
    fn from(e: KeyError) -> Self {
        Self::Keys(e)
    }
}

/// Text from below (a system, device or file error).
impl From<Detail> for Error {
    fn from(d: Detail) -> Self {
        Self::Detail(d)
    }
}

/// A system's text (a device, file or network error).
impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::Detail(Detail::text(message))
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

/// For logs and the native close dialog (which shows why saving failed):
/// what saving can fail with reads as text, the rest as its data.
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Detail(d) => write!(f, "{d}"),
            Self::App(AppError::WriterPanicked) => f.write_str(&jq_i18n::t!("writer.panicked")),
            Self::App(AppError::NoReply) => f.write_str(&jq_i18n::t!("app.no_reply")),
            Self::Show(ShowError::FileIo { path, error } | ShowError::FileInvalid { path, error }) => {
                write!(f, "{path}: {error}")
            }
            Self::App(e) => write!(f, "{e:?}"),
            Self::Show(e) => write!(f, "{e:?}"),
            Self::Keys(e) => write!(f, "{e:?}"),
        }
    }
}
