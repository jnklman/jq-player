//! One open show: file, editor, runner, audio output and keep-alive.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jq_audio::{AudioError, AudioOutput, DeviceProbe, OutputInfo, OutputSpec};
use jq_core::command::{self, Command, Done, Field, Scene};
use jq_core::keys::{self, ControlAction};
use jq_core::midi::{self, MidiDecoder};
use jq_core::osc::{self, OscListener, SenderRange, UdpOut};
use jq_core::{
    CueName, DeviceRole, FileLoader, InputPatch, InputPatches, InputProblem, InputSource, KeepAlive,
    KeepAliveState, LocalSettings, MediaLock, MediaWatcher, NewShowOptions, Notice, OutputMatrix, PeakCache,
    Prewarmer, Route, Runner, SaveAsOptions, SelectionMode, Snapshot,
};
use jq_engine::Controller;
use jq_i18n::{Detail, t};
use jq_media::loudness::Loudness;
use jq_midi::MidiIn;
use jq_show::paths::{self, FileStamp, FileState, MediaIssue, NameCheck, real_path};
use jq_show::{
    Bus, ButtonAction, ButtonContent, ButtonId, ButtonLink, Chord, ControlKind, Cue, CueId, CueKind,
    DeviceTemplateRef, Editor, Exclusive, Follow, FollowWhen, GoToCue, GroupCue, Input, LevelChanges,
    LevelLimits, LiveCue, MAX_BUSSES, MAX_COUNTDOWN, MAX_INPUTS, MidiCue, MidiMessage, NetDevice, Numbering,
    OscCue, OscMessage, OthersEffect, PageId, ParamValue, PlaylistCue, PositionTo, PresetRef,
    PreviousKeyword, Repeat, SILENCE_DB, SceneCue, SecondTrigger, Show, ShowError, ShowFile, ShowPreset,
    SoundCue, StartStopAction, Stopwatch, Targets, TimingIssue, ValueIssue, WaitCue, check_timing,
    check_values, new_numbers, number_inside, with_inner,
};

use crate::backend::{CloseCheck, Reply, Request};
use crate::error::{AppError, Error, Setting};
use crate::jobs::{self, Copier, Copy, Found, Prober};
use crate::library::{Libraries, PresetKey};
use crate::midi_out::{MidiOutput, Opened};
use crate::save_as::Prepared;
use crate::writer::{Key, Writer};

mod board;
mod checks;
mod inputs;
mod problems;

pub use board::BoardOp;
pub(crate) use checks::check_preset;
use checks::*;
#[cfg(test)]
pub(crate) use inputs::tests::FakeInputs;
use inputs::{Captures, needs_asio_inputs, wanted_sources};
pub use inputs::{InputDevices, InputOpener, InputState, InputStates, OpenInput, SystemInputs};
use problems::*;
pub use problems::{CueProblem, Problem};

const MAX_VOICES: usize = 64;
/// One preview at a time, plus room for one that is still stopping.
const PREVIEW_VOICES: usize = 2;
/// Quiet time after the last edit before the autosave is written.
const AUTOSAVE_DELAY: Duration = Duration::from_secs(1);
/// Longest wait on opening a show for writes still queued (the previous
/// show's settings and autosave) before the files are read anyway.
const OPEN_FLUSH_TIMEOUT: Duration = Duration::from_secs(5);
/// How often media files are checked for changes on disk when polling
/// ([`jq_core::WatchMode::Poll`]).
const WATCH_INTERVAL: Duration = Duration::from_secs(1);
/// How long the show must be quiet before peaks are built in the background.
const PREWARM_QUIET: Duration = Duration::from_secs(3);
/// Callback buffer sizes offered (frames, powers of two).
const MIN_BUFFER_FRAMES: u32 = 32;
const MAX_BUFFER_FRAMES: u32 = 4096;
/// Shortest time between two views sent for loudness measured.
const MEASURED_INTERVAL: Duration = Duration::from_secs(1);
/// True peak a normalized file stays at or below, dBTP.
const NORMALIZE_CEILING: f64 = -1.0;
/// A stored offset this far (dB) from the current suggestion is stale.
const STALE_OFFSET: f64 = 0.5;
/// How long nothing has played before the output is opened again for an ASIO driver's inputs.
const ASIO_QUIET: Duration = Duration::from_secs(2);
/// Edits sent by the UI; each one is a single undo step.
#[derive(Debug)]
pub enum EditOp {
    /// Changes the soundboard.
    Board(BoardOp),
    /// Replaces the cue with the same id.
    UpdateCue {
        cue: Box<Cue>,
    },
    /// Replaces several cues at once (inspector with a multi-selection).
    UpdateCues {
        cues: Vec<Cue>,
    },
    /// Adds sound cues for files at `index` (default: end), stored as
    /// `import` says.
    AddSounds {
        paths: Vec<PathBuf>,
        index: Option<usize>,
        import: Import,
        /// Into this group instead of the main list.
        group: Option<CueId>,
    },
    /// Adds a control cue (start/stop, pause, volume, pan, position, loop
    /// exit, reset, stopwatch); without targets it acts on the nearest sound, playlist or group with one before it.
    AddControl {
        kind: ControlKind,
        index: Option<usize>,
        targets: Option<Vec<CueId>>,
        /// Into this group instead of the main list.
        group: Option<CueId>,
    },
    /// Turns control cues into another control type; targets, duration and
    /// curve stay where both types have them.
    SetCueType {
        ids: Vec<CueId>,
        kind: ControlKind,
    },
    /// Replaces the show's stopwatches.
    SetStopwatches {
        stopwatches: Vec<Stopwatch>,
    },
    /// Adds a cue made from a library preset, `params` filled in (the rest
    /// at their defaults). Its OSC messages go to the show's device made
    /// from the library's device template; one is added (without an
    /// address) where the show has none yet.
    AddPreset {
        library: uuid::Uuid,
        preset: String,
        params: BTreeMap<String, ParamValue>,
        index: Option<usize>,
        /// Into this group instead of the main list.
        group: Option<CueId>,
    },
    /// Takes fields of cues made from presets (`None`: all of them) from
    /// their preset as installed now, which also updates them to its
    /// revision.
    ResetToPreset {
        ids: Vec<CueId>,
        fields: Option<Vec<String>>,
    },
    /// Fills a preset cue in again with other parameters: the fields that
    /// use them follow, the others stay.
    SetPresetParams {
        id: CueId,
        params: BTreeMap<String, ParamValue>,
    },
    /// Forgets which preset cues were made from.
    DetachPreset {
        ids: Vec<CueId>,
    },
    /// Saves cue `id` as a preset to the operator's own library `library`
    /// (written at once, not undone). With `link`, the cue is linked to the
    /// new preset and the show's devices it sends to are marked as made from
    /// the library's device templates, so cues from the preset reuse them.
    SavePreset {
        id: CueId,
        library: uuid::Uuid,
        draft: jq_library::PresetDraft,
        link: bool,
    },
    AddOsc {
        index: Option<usize>,
        /// Into this group instead of the main list.
        group: Option<CueId>,
    },
    AddMidi {
        index: Option<usize>,
        /// Into this group instead of the main list.
        group: Option<CueId>,
    },
    /// Adds one playlist cue with these files (copied in like `AddSounds`).
    AddPlaylist {
        paths: Vec<PathBuf>,
        index: Option<usize>,
        import: Import,
        /// Into this group instead of the main list.
        group: Option<CueId>,
    },
    /// Adds files to a playlist cue, before the item `index` or at the end.
    AddToPlaylist {
        id: CueId,
        paths: Vec<PathBuf>,
        index: Option<usize>,
        import: Import,
    },
    /// Gives one sound cue (or one item of a playlist) another file (stored
    /// like `AddSounds`); all other settings stay.
    SetFile {
        id: CueId,
        path: PathBuf,
        /// The playlist item to replace; `None` for a sound cue.
        item: Option<usize>,
        /// Title the cue after the new file, as `AddSounds` does (sound cues).
        retitle: bool,
        import: Import,
    },
    /// Replaces every use of one stored media path with the selected file.
    RelinkFile {
        old_path: String,
        path: PathBuf,
        import: Import,
    },
    /// Replaces the show's network devices (targets of OSC cues).
    SetDevices {
        devices: Vec<NetDevice>,
    },
    /// Replaces the show's busses (add, rename, set the level of, remove,
    /// reorder).
    SetBusses {
        busses: Vec<Bus>,
    },
    /// Replaces the show's live inputs (add, rename, remove, reorder).
    SetInputs {
        inputs: Vec<Input>,
    },
    /// Sets the saved level of the bus with this id, which takes the place of a live one. The moves of a dragged fader
    /// are one undo step with [`Session::edit_in_run`].
    SetBusLevel {
        bus: String,
        level_db: f64,
    },
    AddWait {
        index: Option<usize>,
        /// Into this group instead of the main list.
        group: Option<CueId>,
    },
    /// Adds a scene marker (a heading in the main list, without a number).
    AddScene {
        index: Option<usize>,
    },
    /// Adds a sound cue without a file (a placeholder, given one later with
    /// `SetFile`).
    AddPlaceholder {
        index: Option<usize>,
        /// Into this group instead of the main list.
        group: Option<CueId>,
    },
    /// Adds a live cue on the show's input if it has just one, else without an input yet.
    AddLive {
        index: Option<usize>,
        /// Into this group instead of the main list.
        group: Option<CueId>,
    },
    /// Adds a go-to cue without a target yet.
    AddGoto {
        index: Option<usize>,
        /// Into this group instead of the main list.
        group: Option<CueId>,
    },
    /// Pastes the clipboard into `group` (`None`: the main list) at `index` (default: the end): where no cue is to
    /// paste after, as in an empty group.
    PasteInto {
        group: Option<CueId>,
        index: Option<usize>,
        linked: bool,
    },
    AddGroup {
        index: Option<usize>,
        /// Into this group instead of the main list (groups nest three deep at most).
        group: Option<CueId>,
    },
    /// The show's exclusive mode: whether starting a cue fades out the
    /// others, unless it has a setting of its own.
    SetExclusive {
        exclusive: Exclusive,
    },
    /// How cue numbers read, and so which number a new cue gets. Numbers
    /// already given stay.
    SetNumbering {
        numbering: Numbering,
    },
    /// Sets the normalization offsets of these cues (and a group's cues)
    /// from their files' measurements; files not measured yet are left out.
    Normalize {
        ids: Vec<CueId>,
    },
    /// Loudness target (LUFS) and whether new cues are normalized as soon as
    /// their files are measured. Offsets already set stay.
    SetNormalization {
        target: f64,
        on_import: bool,
    },
    /// Loudest and quietest cue level; volumes and busses outside are brought in (see
    /// [`Show::clamp_levels`]) in the same undo step.
    SetLevelLimits {
        limits: LevelLimits,
    },
    /// Flags cues, each with its note, or takes their flags off (`None`), as one undo step. Allowed in show mode, also
    /// a locked one: it changes nothing that plays.
    SetFlags {
        flags: Vec<(CueId, Option<String>)>,
    },
    /// Locks the show in show mode (entering it) or unlocks it. Allowed in
    /// show mode, unlike most other edits.
    LockShowMode {
        locked: bool,
    },
    /// Brings back the show as last saved (or loaded): what was edited since is undone, as one undo step; the
    /// show-mode lock stays as it is. Allowed in show mode while it is not locked.
    RevertToSaved,
    /// Moves the level (dB), pan and rate (percentage points) of a sound or playlist cue (a group: of those inside it)
    /// by so much: the step keys on the selected cues in edit mode. The level stays within the show's limits (at the
    /// minimum it is silence, and from silence it starts at the minimum), pan within −1…1, rate within 50…150 %.
    /// What is heard changes: the pan and rate of a playlist's item that plays now and has its own go to that item;
    /// its level is the playlist's, below which each item keeps its own gain.
    Nudge {
        cues: Vec<CueId>,
        volume_db: f64,
        pan: f64,
        rate: f64,
    },
    Delete {
        ids: Vec<CueId>,
    },
    /// Moves `ids` as a block; `to` is the index among the cues that stay.
    Move {
        ids: Vec<CueId>,
        to: usize,
    },
    /// Moves `ids` (of the main list or its groups) as a block into the main list (`group` `None`) or the group
    /// `group`, at `to` among the cues that stay there (see [`jq_show::Editor::move_into`]).
    MoveInto {
        ids: Vec<CueId>,
        group: Option<CueId>,
        to: usize,
    },
    /// A `linked` copy is an instance of the original (not for groups).
    Duplicate {
        id: CueId,
        linked: bool,
    },
    /// Puts copies of `ids` into `group` (`None`: the main list) at `index`, as [`EditOp::Paste`] would; the clipboard
    /// stays as it is.
    DuplicateInto {
        ids: Vec<CueId>,
        group: Option<CueId>,
        index: usize,
        linked: bool,
    },
    /// Links `ids` with `source`: they take its settings and keep them in
    /// sync from then on (all but number, title, script reference, notes,
    /// hotkey, continue mode, second trigger and effect on others). Only
    /// cues of one type, no groups.
    LinkCues {
        source: CueId,
        ids: Vec<CueId>,
    },
    /// Takes cues out of their links; they keep their settings.
    UnlinkCues {
        ids: Vec<CueId>,
    },
    /// Puts copies of the cues on the clipboard; changes nothing in the show.
    Copy {
        ids: Vec<CueId>,
    },
    /// Copies the cues, then deletes them.
    Cut {
        ids: Vec<CueId>,
    },
    /// Inserts the clipboard after `after` (in its list, also a group's),
    /// or at the end of the main list. Copies get new ids and no hotkey;
    /// they keep their numbers if those are free (not inside a group).
    /// `linked` makes each copy an instance of its original, if that is
    /// still in the show.
    Paste {
        after: Option<CueId>,
        linked: bool,
    },
    /// Deletes `ids` and inserts the clipboard where the first of them was
    /// (in list order), as one undo step; copies as with [`EditOp::Paste`].
    /// `swap`: the deleted cues are on the clipboard afterwards (as by copy).
    PasteReplace {
        ids: Vec<CueId>,
        swap: bool,
    },
    /// Repairs missing files with same-named files found in `dir`; files
    /// outside the media folder are copied into it if `copy_outside` is set.
    Relink {
        dir: PathBuf,
        copy_outside: bool,
    },
    Renumber,
    /// Puts cues of the main list into a new group in sequence, at the place
    /// of the first (see [`jq_show::Editor::group`]).
    Group {
        ids: Vec<CueId>,
    },
    /// Dissolves the groups among `ids`: their cues take their place (see
    /// [`jq_show::Editor::ungroup`]).
    Ungroup {
        ids: Vec<CueId>,
    },
    Undo,
    Redo,
}

/// How picked files are stored.
#[derive(Debug, Default)]
pub struct Import {
    /// Copy files outside the media folder into it; otherwise they are
    /// linked by their absolute path.
    pub copy_outside: bool,
    /// For copied files whose name is taken by a different file, by picked
    /// path (see `check_import`). Without a choice the copy is renamed.
    pub on_clash: HashMap<PathBuf, OnClash>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnClash {
    /// Copy under the next free name (`donner-2.wav`).
    Rename,
    /// Link to the file that already has the name; nothing is copied.
    UseExisting,
    /// Leave the file out.
    Skip,
}

/// See [`Session::used_media`].
#[derive(Debug)]
pub struct UsedMedia {
    /// The media folder, resolved.
    pub media_dir: PathBuf,
    pub show_file: PathBuf,
    /// The stored paths the show may still need.
    pub files: Vec<String>,
}

/// Files of a pick that need a question before they are added.
#[derive(Debug, Default)]
pub struct ImportCheck {
    /// Picked paths outside the media folder.
    pub outside: Vec<PathBuf>,
    /// Of those, the ones whose name is taken when copied in.
    pub clashes: Vec<ImportClash>,
    /// Of those, the ones whose name holds the same file already (in the
    /// media folder or picked before); send them as `UseExisting`.
    pub identical: Vec<PathBuf>,
}

#[derive(Debug)]
pub struct ImportClash {
    pub path: PathBuf,
    /// Stored path of the file that has the name.
    pub existing: String,
    /// Taken by an earlier file of the same pick (`UseExisting` makes no
    /// sense then), not by one in the media folder.
    pub picked: bool,
}

/// Which of `paths` lie outside `media_dir` and which of those clash when
/// copied in. Reads whole files to compare them, so it must not run on the
/// show thread.
pub fn check_import(media_dir: &Path, paths: &[PathBuf]) -> Result<ImportCheck, Error> {
    let media_canonical = real_path(media_dir).unwrap_or(media_dir.to_path_buf());
    let mut check = ImportCheck::default();
    let mut canonical = Vec::new();
    for path in paths {
        let c = real_path(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if paths::relativize(&media_canonical, &c).is_none() {
            check.outside.push(path.clone());
            canonical.push(c);
        }
    }
    let names = paths::name_clashes(media_dir, &canonical).map_err(|e| Error::from(e.to_string()))?;
    for (path, name) in check.outside.iter().zip(names) {
        match name {
            NameCheck::Free => {}
            NameCheck::Identical => check.identical.push(path.clone()),
            NameCheck::Clash(c) => {
                check.clashes.push(ImportClash { path: path.clone(), existing: c.existing, picked: c.picked })
            }
        }
    }
    Ok(check)
}

/// Everything the UI needs to show the cue list; sent after every change.
#[derive(Clone, Debug, Default)]
pub struct ShowView {
    /// The show file.
    pub path: PathBuf,
    pub name: String,
    /// The media folder, resolved.
    pub media_dir: PathBuf,
    pub media_dir_exists: bool,
    pub show: Show,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    /// The clipboard holds cues.
    pub can_paste: bool,
    pub audio: OutputInfo,
    /// Frames per callback as the device runs it; `None` before the first.
    pub audio_frames: Option<u32>,
    pub audio_error: Option<Detail>,
    /// Why the open device stopped playing; cues run silently meanwhile and
    /// the device is opened again as soon as it can be.
    pub audio_lost: Option<Detail>,
    pub keep_alive: KeepAliveState,
    pub settings: LocalSettings,
    pub cue_info: HashMap<CueId, CueInfo>,
    /// Time (ms since 1970) of an autosave with changes lost in a crash;
    /// the UI offers to restore or discard it.
    pub recovery: Option<u64>,
    pub midi: MidiView,
    pub preview: PreviewView,
    /// Keys the app keeps for itself (see [`keys::fixed_keys`]).
    pub fixed_keys: Vec<Chord>,
    /// Global shortcuts of a new machine.
    pub default_keys: Vec<keys::KeyBinding>,
    pub osc: OscView,
}

#[derive(Clone, Debug, Default)]
pub struct OscView {
    pub packets: OscPortView,
    /// For OSC written as plain text.
    pub text: OscPortView,
}

#[derive(Clone, Debug, Default)]
pub struct OscPortView {
    /// UDP port incoming OSC is received on.
    pub listening: Option<u16>,
    /// The port that could not be opened, and why.
    pub error: Option<(u16, Detail)>,
}

#[derive(Clone, Debug, Default)]
pub struct PreviewView {
    /// Name of the separate preview device, if one is open.
    pub device: Option<String>,
    pub error: Option<Detail>,
    /// Like `ShowView::audio_lost`, for the preview device.
    pub lost: Option<Detail>,
}

#[derive(Clone, Debug, Default)]
pub struct MidiView {
    /// Name of the open input port.
    pub port: Option<String>,
    pub error: Option<Detail>,
    /// What waits for a MIDI control to be learned.
    pub learning: Option<LearnTarget>,
    /// Name of the open output port (for MIDI cues).
    pub out: Option<String>,
    pub out_error: Option<Detail>,
}

/// What the next MIDI control is learned for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LearnTarget {
    Action {
        action: ControlAction,
    },
    Cue {
        cue: CueId,
    },
    /// A soundboard button without a cue of its own.
    Button {
        button: ButtonId,
    },
    /// Opens a page of the soundboard.
    Page {
        page: PageId,
    },
}

#[derive(Clone, Debug, Default)]
pub struct CueInfo {
    /// Length of the file in seconds.
    pub file_duration: Option<f64>,
    /// Length of a sound cue's time line in seconds, once its file's is
    /// known: its parts end to end, or else the file's length. Start,
    /// end, vamps and marks count in it.
    pub cue_length: Option<f64>,
    /// Playing time including loops, in real time at the cue's rate; `None`
    /// if unknown or endless.
    pub duration: Option<f64>,
    pub missing: bool,
    /// Per playlist item, in order: its file is missing.
    pub missing_items: Vec<bool>,
    /// Actual spelling if the file only matches ignoring case.
    pub case_mismatch: Option<String>,
    /// Counts changes of the file on disk, so views of it (the waveform)
    /// know to read it again.
    pub file_version: u32,
    /// Positions and fade times that do not fit the file.
    pub timing: Vec<TimingIssue>,
    /// Per playlist item, in order: its start and end positions that do
    /// not fit its file.
    pub item_timing: Vec<Vec<TimingIssue>>,
    /// Per playlist item, in order: the length of its file in seconds, once read.
    pub item_durations: Vec<Option<f64>>,
    /// Per playlist item, in order: as `file_version`, for its file.
    pub item_versions: Vec<u32>,
    /// The file's length is still being read; `file_duration` and
    /// `duration` follow.
    pub probing: bool,
    /// The file is still being copied into the media folder (progress in
    /// the state's `imports`); it plays once that is done.
    pub importing: bool,
    /// Volume plus normalization is above the show's maximum, so the cue
    /// (or some playlist item) plays at the maximum instead.
    pub level_capped: bool,
    /// The volume is below the show's minimum (but not set to silence), so
    /// the cue is silent; e.g. after editing the show file by hand.
    pub level_silenced: bool,
    /// Further problems, as messages: values only a hand-edited show file
    /// has, a hotkey that never fires, a file that is no audio.
    pub problems: Vec<Problem>,
    /// Per file (a playlist's in order); `None` until measured.
    pub loudness: Vec<Option<FileLoudness>>,
    /// Some file is still being measured.
    pub measuring: bool,
    /// A stored normalization offset is more than `STALE_OFFSET` dB off
    /// what the file needs now (it changed, or the target did).
    pub normalize_stale: bool,
    /// A go-to cue's target was deleted or is no longer at the top level;
    /// an exit-loop cue waits for the loop exit of a cue no longer in its target.
    pub target_missing: bool,
    /// Repeat can never apply: the cue ignores a GO while running, and never
    /// ends by itself.
    pub repeat_blocked: bool,
    /// How a cue made from a library preset compares with it.
    pub preset: Option<PresetState>,
}

/// A cue made from a library preset, compared with the preset as installed
/// now. Only for resetting and updating it: the cue works the same either way.
#[derive(Clone, Debug, PartialEq)]
pub enum PresetState {
    /// The library or the preset is not installed here.
    Missing,
    /// The preset does not take the cue's parameters any more.
    Broken { library: jq_library::Text, title: jq_library::Text, error: jq_library::LibraryError },
    Linked {
        library: jq_library::Text,
        /// The preset's title with the cue's parameters, by language.
        title: jq_library::Text,
        /// Fields that differ from what the preset makes.
        modified: Vec<String>,
        /// The installed preset's revision, when newer than the cue's.
        update: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FileLoudness {
    /// Integrated loudness, LUFS; `None` for a silent file.
    pub lufs: Option<f64>,
    /// True peak, dBTP.
    pub peak_db: Option<f64>,
    /// Offset that brings it to the show's target; `None` for a silent file.
    pub suggested_db: Option<f64>,
}

/// A media file as last read from disk; reading happens in the background.
struct MediaFile {
    /// What the file looked like when last seen (`Some(None)`: it was
    /// missing), so a change is noticed; `None` until it has been looked at.
    stamp: Option<Option<FileStamp>>,
    /// The stamp is known since then: older looks say nothing about it.
    since: Option<Instant>,
    /// Back in the show after a while unwatched: what changed meanwhile is
    /// read again, but is no news.
    returned: bool,
    /// Seconds.
    duration: Option<f64>,
    /// Why the file cannot be read, though it is there.
    unreadable: Option<Detail>,
    version: u32,
    /// Version the latest read under way brings; older results are dropped.
    requested: u32,
    probing: bool,
    /// Report timing issues once the read is done.
    report: bool,
    /// As last measured; `None` until then (or if it could not be read).
    loudness: Option<Loudness>,
    /// Peaks and loudness are being built (or checked) in the background.
    measuring: bool,
}

impl MediaFile {
    /// A file seen for the first time; its length is about to be read.
    fn new(report: bool) -> Self {
        Self {
            stamp: None,
            since: None,
            returned: false,
            duration: None,
            unreadable: None,
            version: 0,
            requested: 0,
            probing: true,
            report,
            loudness: None,
            measuring: false,
        }
    }

    /// The file changed: it is read again. Returns the version to request.
    fn reread(&mut self, stamp: Option<FileStamp>) -> u32 {
        self.stamp = Some(stamp);
        self.probing = true;
        self.requested += 1;
        self.requested
    }
}

/// A save under way on the writer thread.
struct Saving {
    /// Whether the show was written.
    result: Receiver<Result<(), Error>>,
    /// The show as given to the writer, and the editor revision it has.
    file: ShowFile,
    revision: u64,
    /// `Session::autosaved` before.
    autosaved: u64,
    reply: Reply,
    /// The show goes on in `file`, made as the options say.
    save_as: Option<(Prepared, SaveAsOptions)>,
}

/// An edit made in a run: the run, what it changed and the editor's revision
/// after it.
#[derive(PartialEq)]
struct LastRun {
    run: u64,
    op: std::mem::Discriminant<EditOp>,
    cues: Vec<CueId>,
    bus: Option<String>,
    revision: u64,
}

/// What is held down and may have started cues that sound only meanwhile ([`jq_show::Cue::release_trigger`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Held {
    Midi(midi::MidiTrigger),
    /// A soundboard button, as its address names it ([`osc::Incoming::Press`]).
    Osc(String),
}

pub struct Session {
    /// What the live inputs come from. Before the outputs, as captures leave an ASIO driver before its last output.
    captures: Captures,
    file: ShowFile,
    editor: Editor,
    /// The last edit made in a run (see [`Session::edit_in_run`]).
    last_run: Option<LastRun>,
    pub runner: Runner,
    pub output: AudioOutput,
    audio_error: Option<AudioError>,
    /// The output was opened with its ASIO driver's inputs wanted, whether or not that worked.
    asio_inputs: bool,
    /// Since when it could be opened again to have them.
    asio_due: Option<Instant>,
    /// Separate preview device; `None` = off or a pair of the main device.
    pub preview_output: Option<AudioOutput>,
    preview_error: Option<Detail>,
    /// `lost` of the main and preview output as last reported.
    lost_seen: (Option<Detail>, Option<Detail>),
    /// `callback_frames` of the output as last published; the first callback
    /// comes after the view of a (re)opened device went out.
    frames_seen: Option<u32>,
    keep_alive: KeepAlive,
    settings: LocalSettings,
    /// The machine's settings file.
    settings_path: PathBuf,
    /// Writes the settings file and the autosave off the show thread.
    writer: Writer,
    /// Media files by stored path.
    media: HashMap<String, MediaFile>,
    /// Cues added with `normalize_on_import`, normalized as soon as their
    /// files are measured.
    auto_normalize: HashSet<CueId>,
    /// Loudness measured since the view was last sent for it, and when that
    /// was: while a show's files are measured one by one, the view goes out
    /// at most every [`MEASURED_INTERVAL`].
    measured: (bool, Instant),
    issues: Vec<MediaIssue>,
    /// Looks at the media folder and the files in the background.
    watcher: MediaWatcher,
    /// How the files are found, by stored path, as last looked at; a new one
    /// is not in it until then.
    states: HashMap<String, FileState>,
    /// The media folder was there when last looked at.
    media_dir_exists: bool,
    /// The media folder and the files the watcher was given last.
    watched_dir: PathBuf,
    watched: Vec<PathBuf>,
    /// Held in show mode; see [`MediaLock`].
    locks: Vec<MediaLock>,
    /// Autosave found on opening, until the operator decides; meanwhile
    /// nothing is autosaved, so it cannot be overwritten.
    recovery: Option<(Show, SystemTime)>,
    /// Editor revision the autosave file matches.
    autosaved: u64,
    /// Saves under way, in their order.
    saving: VecDeque<Saving>,
    /// Last editor revision seen and when, for the quiet time.
    seen: (u64, Instant),
    midi: Option<MidiIn>,
    midi_error: Option<Detail>,
    /// Where the MIDI callback sends messages, and the writer that a save is
    /// done (the show thread).
    midi_tx: Sender<Request>,
    midi_decoder: MidiDecoder,
    /// The cues a MIDI control or an OSC button held down at the moment started: letting go of it releases them.
    held: HashMap<Held, Vec<CueId>>,
    learning: Option<LearnTarget>,
    osc_in: OscPort,
    /// For OSC written as plain text.
    osc_text_in: OscPort,
    /// The runner sends to it.
    midi_out: Option<MidiOutput>,
    /// Until the port is open, and the failure told before.
    midi_out_opening: Option<(Opened, Option<Detail>)>,
    /// MIDI cues that failed after they were sent off.
    midi_out_failed: (Sender<Notice>, Receiver<Notice>),
    midi_out_name: Option<String>,
    midi_out_error: Option<Detail>,
    /// The `midi_out` setting the current port was opened for.
    midi_out_setting: Option<String>,
    /// Cues copied or cut, as they were then; kept until the show is closed.
    clipboard: Vec<Cue>,
    /// Cue libraries, to insert, reset and update cues from their presets.
    libraries: Arc<Libraries>,
    /// Reads media file lengths in the background.
    prober: Prober,
    /// Copies files into the media folder in the background.
    copier: Copier,
    /// Copies queued or under way; their cues exist already.
    copies: Vec<Copy>,
    /// Copies an edit plans (source, target, stored path); queued once the
    /// edit succeeds.
    planned: Vec<(PathBuf, PathBuf, String)>,
    /// New cues go on the soundboard, not into the list (while [`BoardOp::Fill`] runs).
    board_place: Option<board::Place>,
    /// A search for missing files under way, and whether to copy what is
    /// found outside the media folder.
    search: Option<(Receiver<Found>, bool)>,
    /// What a search brought during show mode, which changes no cue; taken
    /// once it ends.
    found: Option<(Found, bool)>,
    /// Builds the waveform peaks of the show's files while it is quiet.
    prewarmer: Prewarmer,
}

impl Session {
    /// Opens a loaded show, in show mode if `show_mode` is set. Audio
    /// problems never prevent opening: the show then runs on a silent output
    /// and the error is shown.
    // What a session shares with the rest of the program comes in one by one.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        mut file: ShowFile,
        show_mode: bool,
        settings_path: PathBuf,
        peaks: Arc<PeakCache>,
        writer: Writer,
        midi_tx: Sender<Request>,
        libraries: Arc<Libraries>,
        inputs: Arc<dyn InputOpener>,
        notices: &mut Vec<Notice>,
    ) -> Self {
        // The settings file and the autosave are read back below: what is
        // still queued for them (the previous show's) goes first.
        if !writer.flush(OPEN_FLUSH_TIMEOUT) {
            notices.push(Notice::WritesPending);
        }
        let mut settings =
            LocalSettings::load(&settings_path, &file.show.id.to_string()).unwrap_or_else(|e| {
                notices.push(Notice::SettingsIgnored { error: e.to_string().into() });
                LocalSettings::default()
            });
        settings.show_mode = show_mode || file.show.show_mode_locked;
        if file.converted.is_some() {
            notices.push(Notice::ShowConverted);
        }
        limits_in_range(&mut file.show, notices);
        for id in file.show.sync_links(None) {
            if let Some(cue) = file.show.cue(id) {
                notices.push(Notice::LinkSynced { cue: CueName::of(cue) });
            }
        }
        let asio_inputs =
            needs_asio_inputs(&main_spec(&settings), wanted_sources(&file.show, &settings, None));
        let (output, controller, audio_error) = open_output(&settings, asio_inputs, None, notices);
        let mut keep_alive = KeepAlive::new();
        if let jq_core::KeepAliveState::Failed(e) = keep_alive.set_enabled(settings.keep_awake) {
            notices.push(Notice::KeepAwakeFailed { error: e.to_string().into() });
        }
        let mut runner = Runner::new(
            file.show.clone(),
            file.media_dir(),
            settings.clone(),
            controller,
            Arc::new(FileLoader),
        );
        attach_osc_out(&mut runner, notices);
        let watcher = MediaWatcher::new(settings.media_watch, WATCH_INTERVAL);
        let mut editor = Editor::new(file.show.clone());
        if file.converted.is_some() {
            editor.mark_converted();
        }
        let mut session = Self {
            captures: Captures::new(inputs, settings.input_names.clone()),
            libraries,
            editor,
            last_run: None,
            file,
            runner,
            output,
            audio_error,
            asio_inputs,
            asio_due: None,
            keep_alive,
            settings,
            settings_path,
            writer,
            media: HashMap::new(),
            auto_normalize: HashSet::new(),
            measured: (false, Instant::now()),
            issues: Vec::new(),
            watcher,
            states: HashMap::new(),
            media_dir_exists: false,
            watched_dir: PathBuf::new(),
            watched: Vec::new(),
            locks: Vec::new(),
            recovery: None,
            autosaved: 0,
            saving: VecDeque::new(),
            seen: (0, Instant::now()),
            preview_output: None,
            preview_error: None,
            lost_seen: (None, None),
            frames_seen: None,
            midi: None,
            midi_error: None,
            midi_tx,
            midi_decoder: MidiDecoder::default(),
            held: HashMap::new(),
            learning: None,
            osc_in: OscPort::default(),
            osc_text_in: OscPort::default(),
            midi_out: None,
            midi_out_opening: None,
            midi_out_failed: mpsc::channel(),
            midi_out_name: None,
            midi_out_error: None,
            midi_out_setting: None,
            clipboard: Vec::new(),
            prober: Prober::new(),
            copier: Copier::new(),
            copies: Vec::new(),
            planned: Vec::new(),
            board_place: None,
            search: None,
            found: None,
            prewarmer: Prewarmer::new(peaks, PREWARM_QUIET),
        };
        session.listen_osc(notices);
        session.connect_midi_out();
        session.connect_midi(notices);
        session.open_preview(notices);
        session.recovery = session.file.load_autosave().unwrap_or_else(|e| {
            // The next autosave or save takes its place.
            let backup = jq_show::keep_backup(&session.file.autosave_path());
            let backup = backup.map(|path| path.display().to_string());
            notices.push(Notice::AutosaveUnreadable { error: e.to_string().into(), backup });
            None
        });
        // Looked at here, so what is missing is told with the show.
        let media_dir = session.file.media_dir();
        session.media_dir_exists = media_dir.is_dir();
        let files = session.editor.show().roots().flat_map(Cue::media_files);
        session.states = paths::check_files(&media_dir, files.map(String::as_str));
        session.refresh_media(true);
        for issue in &session.issues {
            notices.push(match issue {
                MediaIssue::Missing { stored, .. } => Notice::FileMissing { file: stored.clone() },
                MediaIssue::CaseMismatch { stored, actual, .. } => {
                    Notice::CaseMismatch { file: stored.clone(), actual: actual.clone() }
                }
            });
        }
        session.update_lock(notices);
        session
    }

    /// Reports stream errors, a device lost or back again and a changed
    /// callback size. Returns true if the show view changed.
    pub fn audio_tick(&mut self, notices: &mut Vec<Notice>) -> bool {
        notices.extend(
            self.output
                .take_errors()
                .into_iter()
                .map(|e| Notice::StreamError { device: DeviceRole::Main, error: e }),
        );
        if let Some(preview) = &self.preview_output {
            notices.extend(
                preview
                    .take_errors()
                    .into_iter()
                    .map(|e| Notice::StreamError { device: DeviceRole::Preview, error: e }),
            );
        }
        // A device opened again may be another one: the default device follows the system's.
        let switched =
            (self.output.refresh(), self.preview_output.as_mut().is_some_and(AudioOutput::refresh));
        let frames = self.output.callback_frames();
        let frames_changed = frames != self.frames_seen;
        self.frames_seen = frames;
        let lost = (self.output.lost(), self.preview_output.as_ref().and_then(AudioOutput::lost));
        if lost == self.lost_seen && switched == (false, false) {
            return frames_changed;
        }
        let preview = self.preview_output.as_ref().map_or("", |o| o.info().device.as_str());
        for (device, name, before, now, switched) in [
            (DeviceRole::Main, self.output.info().device.as_str(), &self.lost_seen.0, &lost.0, switched.0),
            (DeviceRole::Preview, preview, &self.lost_seen.1, &lost.1, switched.1),
        ] {
            let name = name.to_string();
            match (before, now) {
                (None, Some(reason)) => {
                    notices.push(Notice::DeviceLost { device, name, reason: reason.clone() })
                }
                (Some(_), None) => notices.push(Notice::DeviceBack { device, name }),
                (None, None) if switched => notices.push(Notice::DeviceSwitched { device, name }),
                _ => {}
            }
        }
        self.lost_seen = lost;
        true
    }

    /// Has the devices follow what the runner needs of the live inputs. For every tick, after the runner's. Returns true
    /// if the show view changed.
    pub fn input_tick(&mut self, now: Instant, notices: &mut Vec<Notice>) -> bool {
        let synced = self.captures.sync(&mut self.runner, self.output.info().sample_rate, now);
        if synced.names {
            self.remember_input_names();
        }
        synced.problems | self.open_asio_inputs(now, notices)
    }

    /// Opens the output again if a live input needs its ASIO driver's inputs, once nothing has played for a while. Only
    /// once, should it fail, and never in show mode, where a GO might have to wait for the driver: applying the
    /// settings does it there.
    fn open_asio_inputs(&mut self, now: Instant, notices: &mut Vec<Notice>) -> bool {
        let due = !self.asio_inputs
            && !self.settings.show_mode
            && self.runner.is_quiet()
            // (Not a device that has gone: it is looked for already.)
            && self.audio_error.is_none()
            && self.output.lost().is_none()
            && needs_asio_inputs(&main_spec(&self.settings), self.captures.sources());
        self.asio_due = if due { self.asio_due.or(Some(now)) } else { None };
        if self.asio_due.is_none_or(|since| now.saturating_duration_since(since) < ASIO_QUIET) {
            return false;
        }
        self.reopen_audio(notices);
        self.open_preview(notices);
        true
    }

    /// How the live inputs in use, and those tried, are doing.
    pub fn input_states(&self) -> &Arc<InputStates> {
        self.captures.states()
    }

    /// Whether a live input is being opened.
    pub fn is_opening_inputs(&self) -> bool {
        self.captures.is_opening()
    }

    /// Notes the names of the inputs' devices, as [`Session::remember_device_names`] does for the outputs.
    fn remember_input_names(&mut self) {
        let set: HashSet<&String> = (self.settings.inputs.values())
            .filter_map(|patch| match &patch.source {
                InputSource::Device { device, .. } => device.as_ref(),
                InputSource::Program { .. } => None,
            })
            .collect();
        let mut names = self.captures.names().clone();
        names.retain(|device, _| set.contains(device));
        if names != self.settings.input_names {
            self.settings.input_names = names;
            self.save_settings();
        }
    }

    /// Collects the background work on media files (lengths read, copies
    /// done, missing files found) and takes changes of files on disk: the
    /// runner reads them again, durations and waveforms follow, and what now
    /// fails or no longer fits is reported. Returns true if the show view
    /// changed.
    pub fn media_tick(&mut self, notices: &mut Vec<Notice>) -> bool {
        let mut changed = self.collect_probes(notices);
        changed |= self.collect_measured();
        changed |= self.collect_copies(notices);
        changed |= self.collect_search(notices);
        // A file read as something the watcher did not see: it may have
        // missed a change, so it looks again.
        if !self.runner.take_suspect_files().is_empty() {
            self.watcher.rescan();
        }
        notices.extend(self.watcher.take_warnings());
        if let Some(snapshot) = self.watcher.poll() {
            changed |= self.files_changed(snapshot, notices);
        }
        changed
    }

    /// Looks at the media files again (for changes the watcher may have
    /// missed, e.g. on a network share): missing files are searched anew,
    /// changed ones read again. The result comes in with [`Self::media_tick`].
    pub fn rescan_media(&mut self) {
        self.refresh_media(false);
    }

    /// Makes an existing folder the show's media folder, one undo step.
    /// Refused in show mode, and while anything still uses the old one.
    pub fn set_media_dir(&mut self, dir: PathBuf) -> Result<(), Error> {
        self.check_media_at_rest(AppError::MediaDirBusyCue, AppError::MediaDirBusyFiles)?;
        let show_dir = real_path(self.file.dir())
            .map_err(|e| Error::from(AppError::ShowDirUnreachable { error: e.to_string() }))?;
        let media_root = stored_media_root(&show_dir, &dir)?;
        if self.editor.show().media_root == media_root {
            return Ok(());
        }

        self.editor.change(|show| show.media_root = media_root);
        self.show_changed();
        self.media_dir_exists = true;
        Ok(())
    }

    /// Hands the show as edited now to the runner and looks at its files,
    /// in its media folder if that changed too (also by an undo or a
    /// recovery).
    fn show_changed(&mut self) {
        self.runner.set_show(self.editor.show().clone());
        if self.file.show.media_root != self.editor.show().media_root {
            self.file.show.media_root = self.editor.show().media_root.clone();
            self.media_dir_changed();
        }
        self.refresh_media(false);
    }

    /// The files are in another folder: nothing is known of them yet.
    fn media_dir_changed(&mut self) {
        self.runner.set_media_dir(self.file.media_dir());
        self.media.clear();
        self.states.clear();
    }

    /// Lets background reading (peaks) know whether it must wait. Cheap;
    /// meant for every tick, so a GO stops the reading at once.
    pub fn update_busy(&self) {
        self.prewarmer.set_busy(self.busy());
    }

    /// Whether background reading (peaks) must wait: something plays or
    /// waits, or the next GO's files are still being loaded. Show mode
    /// alone does not count: a GO then cancels the reading at once.
    fn busy(&self) -> bool {
        !self.runner.is_quiet() || self.runner.playhead_cue().is_some_and(|id| !self.runner.is_armed(id))
    }

    /// Takes what the watcher saw. Returns true if the show view changed.
    fn files_changed(&mut self, snapshot: Snapshot, notices: &mut Vec<Notice>) -> bool {
        // Of the media folder before; one of the new folder follows.
        if snapshot.media_dir != self.file.media_dir() {
            return false;
        }
        let playing = self.runner.media_changed(snapshot.stamps.clone());
        let changed = self.reread_changed(&snapshot);
        let mut states = snapshot.states;
        // What was found out after this look stays.
        for (stored, _) in self.media.iter().filter(|(_, f)| f.since.is_some_and(|since| since > snapshot.at))
        {
            if let Some(state) = self.states.remove(stored) {
                states.insert(stored.clone(), state);
            }
        }
        self.states = states;
        let issues = paths::media_issues(self.editor.show(), &self.states);
        let before = std::mem::replace(&mut self.issues, issues);
        let dir_changed = self.media_dir_exists != snapshot.dir_exists;
        self.media_dir_exists = snapshot.dir_exists;
        if changed.is_empty() {
            return dir_changed || before != self.issues;
        }
        let show = self.editor.show();
        for id in playing {
            if let Some(cue) = show.cue(id) {
                notices.push(Notice::ChangedWhilePlaying { cue: CueName::of(cue) });
            }
        }
        for file in &changed {
            let missing = |issues: &[MediaIssue]| {
                issues.iter().any(|i| matches!(i, MediaIssue::Missing { stored, .. } if stored == file))
            };
            let file = file.clone();
            notices.push(match (missing(&before), missing(&self.issues)) {
                (false, true) => Notice::FileNowMissing { file },
                (true, false) => Notice::FileBack { file },
                _ => Notice::FileChanged { file },
            });
        }
        true
    }

    /// Has the files read again whose stamp in `snapshot` differs from the one
    /// last seen; returns their stored paths, except of those back in the
    /// show. Timing issues are reported once they are read.
    fn reread_changed(&mut self, snapshot: &Snapshot) -> Vec<String> {
        let media_dir = self.file.media_dir();
        let mut changed = Vec::new();
        for (stored, file) in &mut self.media {
            let path = paths::resolve(&media_dir, stored);
            let Some(&now) = snapshot.stamps.get(&path) else { continue };
            if file.since.is_some_and(|since| since > snapshot.at) {
                continue;
            }
            let returned = std::mem::take(&mut file.returned);
            match file.stamp {
                // Seen for the first time; it is being read already.
                None => file.stamp = Some(now),
                Some(before) if before == now => {}
                Some(_) => {
                    let version = file.reread(now);
                    self.prober.request(stored, path, version);
                    if !returned {
                        file.report = true;
                        changed.push(stored.clone());
                    }
                }
            }
        }
        changed.sort();
        changed
    }

    /// Takes the file lengths read meanwhile. Returns true if any arrived.
    fn collect_probes(&mut self, notices: &mut Vec<Notice>) -> bool {
        let mut report = Vec::new();
        let mut any = false;
        let media_dir = self.file.media_dir();
        for p in self.prober.poll() {
            let Some(file) = self.media.get_mut(&p.stored).filter(|f| f.requested == p.version) else {
                continue;
            };
            // New, changed or copied in: its peaks and loudness are built (or
            // checked) next.
            if p.stamp.is_some() {
                self.prewarmer.request(paths::resolve(&media_dir, &p.stored));
                file.measuring = true;
            }
            // Changed between the look and the reading: another look says
            // what it is now.
            if file.stamp.is_some_and(|stamp| stamp != p.stamp) {
                self.watcher.rescan();
            }
            (file.stamp, file.duration, file.unreadable, file.version, file.probing) =
                (Some(p.stamp), p.duration, p.unreadable, p.version, false);
            if std::mem::take(&mut file.report) {
                report.push(p.stored);
            }
            any = true;
        }
        self.timing_notices(|f| report.contains(f), notices);
        any
    }

    /// Takes the loudness measured meanwhile; cues added with automatic
    /// normalization get their offsets. Returns true if the view is to be
    /// sent: something arrived, at most every [`MEASURED_INTERVAL`].
    fn collect_measured(&mut self) -> bool {
        let measured = self.prewarmer.poll();
        if measured.is_empty() {
            let (pending, sent) = self.measured;
            if pending && sent.elapsed() >= MEASURED_INTERVAL {
                self.measured = (false, Instant::now());
                return true;
            }
            return false;
        }
        let media_dir = self.file.media_dir();
        for (path, loudness) in measured {
            for (stored, file) in &mut self.media {
                if paths::resolve(&media_dir, stored) == path {
                    (file.loudness, file.measuring) = (loudness, false);
                }
            }
        }
        if self.run_auto_normalize() {
            self.runner.set_show(self.editor.show().clone());
        }
        if self.measured.1.elapsed() < MEASURED_INTERVAL {
            self.measured.0 = true;
            return false;
        }
        self.measured = (false, Instant::now());
        true
    }

    /// Normalizes the cues waiting for automatic normalization as far as
    /// their files are measured. The offsets come as if the cues had been
    /// added with them: in the undo and redo history too, never as a step of
    /// their own (that would clear redo, or an undo would bring the cue back
    /// without them). Not in show mode: levels stay as they are during a
    /// performance, the cues wait until it ends. Returns true if the show
    /// changed.
    fn run_auto_normalize(&mut self) -> bool {
        if self.auto_normalize.is_empty() || self.settings.show_mode {
            return false;
        }
        let ids: Vec<CueId> = self.auto_normalize.iter().copied().collect();
        let revision = self.editor.revision();
        let (changes, _) = normalization(self.editor.show(), &ids, true, |f| self.file_offset(f));
        if !changes.is_empty() {
            self.editor.amend(|show| set_offsets(show, &changes, true));
        }
        // Done once none of its files is still to be read or measured.
        let (media, show) = (&self.media, self.editor.show());
        self.auto_normalize.retain(|&id| {
            show.cue(id).is_some_and(|c| {
                c.media_files().iter().any(|f| media.get(*f).is_none_or(|m| m.probing || m.measuring))
            })
        });
        self.editor.revision() != revision
    }

    /// Marks cues for automatic normalization if the show asks for it.
    fn normalize_when_measured(&mut self, ids: impl IntoIterator<Item = CueId>) {
        if self.editor.show().normalize_on_import {
            self.auto_normalize.extend(ids);
        }
    }

    /// Takes the copies done meanwhile: their files are read and armed like
    /// any other. Returns true if any finished.
    fn collect_copies(&mut self, notices: &mut Vec<Notice>) -> bool {
        let done = self.copier.poll();
        if done.is_empty() {
            return false;
        }
        for (target, result) in done {
            let Some(i) = self.copies.iter().position(|c| c.target == target) else { continue };
            let copy = self.copies.remove(i);
            let stamp = match result {
                Ok(stamp) => stamp,
                Err(e) => {
                    notices.push(Notice::NotCopied { file: copy.stored, error: e });
                    continue;
                }
            };
            // Known as it is now, so the watcher reports no change, also not
            // with a look from before.
            if let Some(file) = self.media.get_mut(&copy.stored) {
                let version = file.reread(stamp);
                file.since = Some(Instant::now());
                self.prober.request(&copy.stored, target.clone(), version);
            }
            self.states.insert(copy.stored, FileState::Found);
            // It was not there yet when show mode began.
            if self.settings.show_mode {
                self.lock_files([target], notices);
            }
        }
        self.issues = paths::media_issues(self.editor.show(), &self.states);
        self.watcher.rescan();
        self.runner.set_importing(self.importing_paths());
        true
    }

    /// Takes the result of a search for missing files. Returns true if the
    /// show view changed.
    fn collect_search(&mut self, notices: &mut Vec<Notice>) -> bool {
        let Some((results, copy_outside)) = &self.search else { return false };
        match results.try_recv() {
            Ok(found) => self.found = Some((found, *copy_outside)),
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                self.search = None;
                notices.push(Notice::SearchAborted);
                return true;
            }
        }
        self.search = None;
        self.take_found(notices)
    }

    /// Repairs the missing files a search found, all in one undo step, and
    /// reports what is still missing. Not in show mode: the result waits
    /// until it ends. Returns true if the show view changed.
    fn take_found(&mut self, notices: &mut Vec<Notice>) -> bool {
        if self.settings.show_mode {
            return false;
        }
        let Some((found, copy_outside)) = self.found.take() else { return false };
        self.planned.clear();
        let mut changes = found.inside;
        let on_clash = found
            .outside
            .iter()
            .filter(|(_, identical)| *identical)
            .map(|((_, _, path), _)| (path.clone(), OnClash::UseExisting))
            .collect();
        let import = Import { copy_outside, on_clash };
        for ((id, old, path), _) in found.outside {
            match self.store_media(&path, &import, notices) {
                Ok(Some(stored)) => changes.push((id, old, stored)),
                Ok(None) => {}
                Err(error) => notices.push(Notice::ImportFailed { error }),
            }
        }
        let mut relinked = 0;
        if !changes.is_empty() {
            // Applied to the show as it is now, which may have changed meanwhile.
            self.editor.change(|show| {
                for (id, old, new) in &changes {
                    let Some(cue) = show.cue_mut(*id) else { continue };
                    for file in cue.media_files_mut().into_iter().filter(|f| *f == old) {
                        *file = new.clone();
                        relinked += 1;
                    }
                }
            });
        }
        self.start_copies();
        self.show_changed();
        let importing = self.importing_paths();
        let media = self.file.media_dir();
        let missing = self
            .issues
            .iter()
            .filter(|i| {
                matches!(i, MediaIssue::Missing { stored, .. } if !importing.contains(&paths::resolve(&media, stored)))
            })
            .count();
        if missing > 0 {
            notices.push(Notice::RelinkedSome { relinked, missing });
        }
        true
    }

    /// Queues the copies the last edit planned.
    fn start_copies(&mut self) {
        for (from, to, stored) in self.planned.drain(..) {
            self.copies.push(self.copier.copy(from, to, stored));
        }
        self.runner.set_importing(self.importing_paths());
    }

    fn importing_paths(&self) -> HashSet<PathBuf> {
        self.copies.iter().map(|c| c.target.clone()).collect()
    }

    /// Files being copied into the media folder, for the state event.
    pub fn imports(&self) -> Vec<ImportState> {
        self.copies.iter().map(|c| ImportState { file: c.stored.clone(), progress: c.progress() }).collect()
    }

    /// The media folder and the stored paths the show may still need: as
    /// edited and as saved (leaving without saving brings that back), in
    /// its undo and redo history (undo brings a deleted cue back), on the
    /// clipboard and in an undecided recovery. Copies under way are hidden
    /// files and their cues exist already. Refused in show mode.
    pub fn used_media(&self) -> Result<UsedMedia, Error> {
        if self.settings.show_mode {
            return Err(AppError::ShowModeLocked.into());
        }
        let shows = self
            .editor
            .history()
            .chain(std::iter::once(&self.file.show))
            .chain(self.recovery.as_ref().map(|(s, _)| s));
        Ok(UsedMedia {
            files: media_in(shows, &self.clipboard),
            media_dir: self.file.media_dir(),
            show_file: self.file.path.clone(),
        })
    }

    /// A search for missing files is under way.
    pub fn searching(&self) -> bool {
        self.search.is_some()
    }

    /// Reports the timing issues of sound cues and playlist items whose
    /// file passes `files`.
    fn timing_notices(&self, files: impl Fn(&String) -> bool, notices: &mut Vec<Notice>) {
        for cue in self.editor.show().all() {
            match &cue.kind {
                CueKind::Sound(s) if files(&s.file) => {
                    for issue in self.timing(s) {
                        notices.push(Notice::Timing { cue: CueName::of(cue), item: None, issue });
                    }
                }
                CueKind::Playlist(p) => {
                    for (i, item) in (0..p.items.len()).filter_map(|i| Some((i, p.item(i)?))) {
                        if !files(&item.file) {
                            continue;
                        }
                        for issue in self.timing(&item) {
                            notices.push(Notice::Timing { cue: CueName::of(cue), item: Some(i + 1), issue });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Timing issues of `s` against its file; none while its length is unknown.
    fn timing(&self, s: &SoundCue) -> Vec<TimingIssue> {
        let duration = self.media.get(&s.file).and_then(|f| f.duration);
        duration.map(|d| check_timing(s, d)).unwrap_or_default()
    }

    /// In show mode, locks the media files against changes (where the
    /// platform can); outside of it releases them.
    fn update_lock(&mut self, notices: &mut Vec<Notice>) {
        let before = std::mem::take(&mut self.locks);
        if self.settings.show_mode {
            self.lock_files(self.watched.clone(), notices);
        }
        // Released only now: no file is open to changes in between.
        drop(before);
    }

    /// Locks `files` until show mode ends.
    fn lock_files(&mut self, files: impl IntoIterator<Item = PathBuf>, notices: &mut Vec<Notice>) {
        if !MediaLock::SUPPORTED {
            return;
        }
        let (lock, failed) = MediaLock::new(files);
        self.locks.push(lock);
        if let Some((path, e)) = failed.first() {
            notices.push(Notice::LockFailed {
                count: failed.len(),
                file: path.display().to_string(),
                error: e.to_string().into(),
            });
        }
    }

    /// Saves the show as it is now, in the background: nothing here waits for
    /// the disk. It runs on the writer thread, after an autosave still
    /// queued, so that one cannot land after the autosave is removed here.
    /// `reply` gets a failure as soon as it happens and "saved" once
    /// [`Self::collect_saves`] has taken the result.
    pub fn save(&mut self, reply: Reply) {
        let file = ShowFile { show: self.editor.show().clone(), ..self.file.clone() };
        self.write_show(file, reply, None);
        // The save takes care of the autosave.
        self.autosaved = self.editor.revision();
    }

    /// Queues writing `file` (the show as it is now).
    fn write_show(&mut self, file: ShowFile, reply: Reply, save_as: Option<(Prepared, SaveAsOptions)>) {
        let (tx, result) = mpsc::channel();
        let remove_autosave = self.recovery.is_none() && save_as.is_none();
        let prepared = save_as.as_ref().map(|(prepared, _)| prepared.clone());
        let (written, answer, done) = (file.clone(), reply.clone(), self.midi_tx.clone());
        self.writer.submit(None, move || {
            let saved = written.save().map_err(Error::from);
            let removed = match (&saved, remove_autosave) {
                (Ok(()), true) => written.remove_autosave().map_err(Error::from),
                _ => Ok(()),
            };
            if let (Err(_), Some(prepared)) = (&saved, &prepared) {
                prepared.undo();
            }
            // Told from here, so a failure arrives even if the session has ended.
            let failure = saved.as_ref().err().or(removed.as_ref().err()).cloned();
            let failed = failure.is_some();
            if let Some(error) = failure {
                let _ = answer.send(Err(error));
            }
            if tx.send(saved).is_err() && !failed {
                let _ = answer.send(Ok(0));
            }
            let _ = done.send(Request::SaveDone);
            Ok(())
        });
        self.saving.push_back(Saving {
            result,
            file,
            revision: self.editor.revision(),
            autosaved: self.autosaved,
            reply,
            save_as,
        });
    }

    /// A save is under way.
    pub fn is_saving(&self) -> bool {
        !self.saving.is_empty()
    }

    /// "Save as" is under way: where the next save goes is not settled yet.
    pub fn is_saving_as(&self) -> bool {
        self.saving.iter().any(|saving| saving.save_as.is_some())
    }

    /// Takes the saves done meanwhile: what was written is the saved show
    /// now, whatever was edited since stays unsaved. Returns whom to tell
    /// that it worked, or why going on in the new place did not; a failed
    /// write has been told already.
    pub fn collect_saves(&mut self, notices: &mut Vec<Notice>) -> Vec<(Reply, Result<(), Error>)> {
        let mut done = Vec::new();
        while let Some(first) = self.saving.front() {
            let result = match first.result.try_recv() {
                Ok(result) => result.map_err(|_| None),
                Err(TryRecvError::Empty) => break,
                // Its job panicked, so it told nobody.
                Err(TryRecvError::Disconnected) => Err(Some(AppError::WriterPanicked.into())),
            };
            let Some(Saving { file, revision, autosaved, reply, save_as, .. }) = self.saving.pop_front()
            else {
                break;
            };
            let result = match (result, save_as) {
                (Ok(()), None) => {
                    self.editor.mark_saved(file.show.clone());
                    self.file = file;
                    // Where the files are now, also if that has changed since.
                    self.file.show.media_root = self.editor.show().media_root.clone();
                    self.file.converted = None;
                    Ok(())
                }
                (Ok(()), Some((prepared, options))) => {
                    self.go_on_as(file, revision, prepared, options, notices)
                }
                (Err(error), save_as) => {
                    // The autosave is as it was before, and due again.
                    if save_as.is_none() && self.autosaved == revision {
                        self.autosaved = autosaved;
                    }
                    let Some(error) = error else { continue };
                    Err(error)
                }
            };
            done.push((reply, result));
        }
        done
    }

    /// The show file without its show, for removing its autosave.
    fn autosave_target(&self) -> (Option<Key>, ShowFile) {
        let key = Key::new(self.file.autosave_path(), "autosave");
        (Some(key), ShowFile::new(self.file.path.clone(), Show::default()))
    }

    /// Removes the autosave on the writer thread, after a write of it still
    /// queued; a failure goes to `reply`, or is a notice without one.
    fn remove_autosave(&self, reply: Option<Reply<()>>) {
        let (_, file) = self.autosave_target();
        self.writer.submit(None, move || {
            let removed = file.remove_autosave();
            match reply {
                Some(reply) => {
                    let _ = reply.send(removed.map_err(Error::from));
                    Ok(())
                }
                None => removed.map_err(|e| Notice::AutosaveNotDeleted { error: e.to_string().into() }),
            }
        });
    }

    /// Writes the autosave once edits have been quiet for a moment. Edits are
    /// locked in show mode, so this never writes during a performance.
    pub fn autosave_tick(&mut self, now: Instant) {
        let revision = self.editor.revision();
        if revision == self.autosaved || self.recovery.is_some() {
            return;
        }
        if revision != self.seen.0 {
            self.seen = (revision, now);
            return;
        }
        if now.duration_since(self.seen.1) < AUTOSAVE_DELAY {
            return;
        }
        self.autosaved = revision;
        // Queued: the show thread never waits for the disk here. A failure
        // comes back as a notice from the writer.
        let (key, mut file) = self.autosave_target();
        let write = self.editor.is_dirty();
        if write {
            file.show = self.editor.show().clone();
        }
        self.writer.submit(key, move || {
            let result = if write { file.write_autosave(&file.show) } else { file.remove_autosave() };
            result.map_err(|e| Notice::AutosaveFailed { error: e.to_string().into() })
        });
    }

    /// Restores (one undo step) or discards the autosave found on opening.
    /// Allowed in show mode too: it is a deliberate decision after a crash.
    pub fn recover(&mut self, apply: bool, notices: &mut Vec<Notice>) {
        let Some((mut show, _)) = self.recovery.take() else { return };
        if apply {
            limits_in_range(&mut show, notices);
            self.editor.change(|s| *s = show);
            self.show_changed();
            self.update_lock(notices);
            self.enforce_show_mode_lock(notices);
        } else {
            self.remove_autosave(None);
        }
    }

    /// The operator left without saving: the autosave is no longer wanted.
    /// An undecided recovery is kept for the next opening. `reply` is
    /// answered once it is gone.
    pub fn discard_autosave(&self, reply: Option<Reply<()>>) {
        if self.recovery.is_none() {
            self.remove_autosave(reply);
        } else if let Some(reply) = reply {
            let _ = reply.send(Ok(()));
        }
    }

    /// Applies and saves machine settings. A changed audio device is opened
    /// again, which is refused while cues run; a failed or lost one is tried
    /// again only while none run (see `audio_reopen`). The layout is left
    /// as it is: only `set_layout` changes it.
    pub fn set_settings(
        &mut self,
        mut settings: LocalSettings,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Error> {
        settings.layout = self.settings.layout.clone();
        if !settings.fade_all.is_finite() || settings.fade_all < 0.0 {
            return Err(AppError::SettingNegative { setting: Setting::FadeAll }.into());
        }
        if [settings.jump_back, settings.jump_forward, settings.jump_end]
            .iter()
            .any(|j| !j.is_finite() || *j <= 0.0)
        {
            return Err(AppError::JumpTimes.into());
        }
        for (secs, what) in [
            (settings.end_warning, Setting::EndWarning),
            (settings.panic_fade, Setting::PanicFade),
            (settings.go_lockout, Setting::GoLockout),
        ] {
            if !secs.is_finite() || secs < 0.0 {
                return Err(AppError::SettingNegative { setting: what }.into());
            }
        }
        keys::check_keys(&settings.keys)?;
        for (step, what) in [
            (settings.volume_step, Setting::VolumeStep),
            (settings.pan_step, Setting::PanStep),
            (settings.rate_step, Setting::RateStep),
        ] {
            if !step.is_finite() || step <= 0.0 {
                return Err(AppError::SettingPositive { setting: what }.into());
            }
        }
        if !jq_core::KEEP_ALIVE_RANGE.contains(&settings.keep_alive_level) {
            let (min, max) = jq_core::KEEP_ALIVE_RANGE.into_inner();
            return Err(AppError::KeepAliveLevel { min, max }.into());
        }
        if !jq_core::PRELOAD_RANGE.contains(&settings.preload_memory_mb) {
            let (min, max) = jq_core::PRELOAD_RANGE.into_inner();
            return Err(AppError::PreloadMemory { min, max }.into());
        }
        if settings.msc_device.is_some_and(|d| d > 126) {
            return Err(AppError::MscDevice.into());
        }
        if let Some(frames) = settings.buffer_frames
            && !(frames.is_power_of_two() && (MIN_BUFFER_FRAMES..=MAX_BUFFER_FRAMES).contains(&frames))
        {
            return Err(AppError::BufferSize { min: MIN_BUFFER_FRAMES, max: MAX_BUFFER_FRAMES }.into());
        }
        // Set by the backend on opening a show.
        settings.last_show = self.settings.last_show.clone();
        settings.device_names = self.settings.device_names.clone();
        settings.input_names = self.settings.input_names.clone();
        // Set as shows are created.
        settings.new_show = self.settings.new_show.clone();
        settings.save_as = self.settings.save_as;
        if settings.osc_listen == Some(0) || settings.osc_text_listen == Some(0) {
            return Err(AppError::OscPort.into());
        }
        if let Err(entry) = settings.osc_senders() {
            return Err(AppError::OscSender { entry: entry.into() }.into());
        }
        if settings.remote.port == 0 {
            return Err(AppError::RemotePort.into());
        }
        let mut routes = settings.routing.values().flatten();
        let levels = &settings.output_levels;
        if routes.clone().any(|route| route.channel == 0)
            || levels.channels.contains_key(&0)
            || settings.preview_channel == Some(0)
        {
            return Err(AppError::ChannelsFromOne.into());
        }
        let settable = |db: f64| (SILENCE_DB..=Route::MAX_DB).contains(&db);
        let mut over = levels.channels.values().copied().chain([levels.overall, settings.preview_level]);
        if routes.any(|route| !settable(route.db)) || over.any(|db| !settable(db)) {
            return Err(AppError::RouteLevel { min: SILENCE_DB, max: Route::MAX_DB }.into());
        }
        check_patches(self.editor.show(), &settings.inputs)?;
        if settings.channels.is_some_and(|c| c < 2) {
            return Err(AppError::MinChannels.into());
        }
        if !settings.show_mode && self.editor.show().show_mode_locked {
            return Err(AppError::SettingsShowModeLocked.into());
        }
        self.check_channels(&settings)?;
        let show_mode_changed = settings.show_mode != self.settings.show_mode;
        let reopen = audio_reopen(
            settings.audio_differs(&self.settings) || self.output.needs_channels(settings.needed_channels()),
            self.audio_error.is_some()
                || self.output.lost().is_some()
                || (!self.asio_inputs && self.needs_asio_inputs(&settings)),
            self.runner.is_idle(),
        )?;
        if settings.media_watch != self.settings.media_watch {
            self.watcher.set_mode(settings.media_watch);
        }
        let reconnect = self.midi_error.is_some() || settings.midi_port != self.settings.midi_port;
        let preview_changed = self.preview_error.is_some()
            || self.preview_output.as_ref().is_some_and(|o| o.lost().is_some())
            || (&settings.preview_device, settings.preview_channel)
                != (&self.settings.preview_device, self.settings.preview_channel);
        if settings.keep_awake != self.settings.keep_awake
            && let KeepAliveState::Failed(e) = self.keep_alive.set_enabled(settings.keep_awake)
        {
            notices.push(Notice::KeepAwakeFailed { error: e.to_string().into() });
        }
        self.settings = settings;
        self.save_settings();
        self.remember_input_names();
        // Takes effect at once, without opening the devices again.
        self.output.set_keep_alive(self.settings.keep_alive());
        if let Some(preview) = &self.preview_output {
            preview.set_keep_alive(self.settings.keep_alive());
        }
        if reopen {
            self.reopen_audio(notices);
        } else {
            self.runner.set_settings(self.settings.clone());
        }
        if reconnect {
            self.connect_midi(notices);
        }
        // After reopening, the new runner was connected already.
        if !reopen && (self.midi_out_error.is_some() || self.settings.midi_out != self.midi_out_setting) {
            self.connect_midi_out();
        }
        self.listen_osc(notices);
        // A new runner (after reopening) needs its preview engine again.
        if reopen || preview_changed {
            self.open_preview(notices);
        }
        if show_mode_changed {
            self.end_cue_learning();
            self.update_lock(notices);
            // Cues measured during the performance get their offsets now.
            if self.run_auto_normalize() {
                self.runner.set_show(self.editor.show().clone());
            }
            self.take_found(notices);
        }
        if self.audio_error.is_none() {
            self.warn_missing_channels(notices);
        }
        Ok(())
    }

    /// Warns of channels the open main device lacks and a bus or the
    /// preview is routed to; what plays there stays silent.
    fn warn_missing_channels(&self, notices: &mut Vec<Notice>) {
        let channels = self.output.info().channels as usize;
        for (bus, used) in used_channels(self.editor.show(), &self.settings) {
            let missing = beyond(used, channels);
            if !missing.is_empty() {
                notices.push(Notice::BusChannels { bus, missing, channels });
            }
        }
    }

    /// Remembers where the audio file picker was last used. Unlike
    /// `set_settings` it touches nothing else, so it works while cues run
    /// or the audio device has failed.
    pub fn set_audio_dir(&mut self, dir: Option<PathBuf>) {
        if self.settings.audio_dir != dir {
            self.settings.audio_dir = dir;
            self.save_settings();
        }
    }

    /// Stores the UI's panel layout; like `set_audio_dir` it touches nothing
    /// else.
    pub fn set_layout(&mut self, layout: Option<serde_json::Value>) {
        if self.settings.layout != layout {
            self.settings.layout = layout;
            self.save_settings();
        }
    }

    /// See [`Runner::hear_matrix`]; the settings stay as they are.
    pub fn hear_matrix(&mut self, matrix: Option<OutputMatrix>) {
        self.runner.hear_matrix(matrix);
    }

    /// See [`Runner::hear_preview_level`]; the settings stay as they are.
    pub fn hear_preview_level(&mut self, db: Option<f64>) {
        self.runner.hear_preview_level(db);
    }

    /// See [`Runner::hear_inputs`]; the settings stay as they are.
    pub fn hear_inputs(&mut self, inputs: Option<InputPatches>) {
        self.captures.tried.clone_from(&inputs);
        self.runner.hear_inputs(inputs);
    }

    /// Stores the cue list's selection mode; like `set_audio_dir` it
    /// touches nothing else.
    pub fn set_selection_mode(&mut self, mode: SelectionMode) {
        if self.settings.selection_mode != mode {
            self.settings.selection_mode = mode;
            self.save_settings();
        }
    }

    /// Which cues and busses new level limits would change (see
    /// [`Show::clamp_levels`]), so the UI can warn first.
    pub fn check_level_limits(&self, limits: LevelLimits) -> Result<LevelChanges, Error> {
        check_limits(limits)?;
        let mut show = self.editor.show().clone();
        Ok(show.clamp_levels(show.level_limits, limits))
    }

    /// Notes this show as the one opened last (for opening it on startup).
    pub fn remember_path(&mut self) {
        if self.settings.last_show.as_ref() != Some(&self.file.path) {
            self.settings.last_show = Some(self.file.path.clone());
            self.save_settings();
        }
    }

    /// Forgets this show as the one opened last: it was closed, and the next start opens none.
    pub fn forget_path(&mut self) {
        self.settings.last_show = None;
        self.save_settings();
    }

    /// Notes how this show was created, for the next new one.
    pub fn remember_new_show(&mut self, options: NewShowOptions) {
        if self.settings.new_show != options {
            self.settings.new_show = options;
            self.save_settings();
        }
    }

    /// Notes how the show was saved as a new one, for the next time.
    pub fn remember_save_as(&mut self, options: SaveAsOptions) {
        if self.settings.save_as != options {
            self.settings.save_as = options;
            self.save_settings();
        }
    }

    pub fn settings(&self) -> &LocalSettings {
        &self.settings
    }

    /// How cue `id` sounds in a remote device's preview, which the remote
    /// server renders itself, and whether cues run (it then renders gently);
    /// refused while cues run if the settings say so.
    pub fn remote_preview(&self, id: CueId) -> Result<(jq_core::PreviewSound, bool), Error> {
        if self.preview_busy() {
            return Err(AppError::RemotePreviewBusy.into());
        }
        Ok((self.runner.preview_sound(id)?, !self.runner.is_idle()))
    }

    /// Cues run and the settings let remote devices preview only while none
    /// does.
    pub fn preview_busy(&self) -> bool {
        self.settings.remote.preview_idle_only && !self.runner.is_idle()
    }

    /// Queues the settings for writing; the show thread never waits for the
    /// disk here (layout, selection mode and the like change mid-show too).
    /// Only the newest of several queued states is written; a failure comes
    /// back as a notice from the writer.
    fn save_settings(&self) {
        let (settings, path, show) =
            (self.settings.clone(), self.settings_path.clone(), self.file.show.id.to_string());
        let key = Key::new(path.clone(), format!("settings {show}"));
        self.writer.submit(Some(key), move || {
            settings.save(&path, &show).map_err(|e| Notice::SettingsNotSaved { error: e.to_string().into() })
        });
    }

    /// Changes the display name; refused in show mode.
    pub fn rename(&mut self, name: &str) -> Result<(), Error> {
        if self.settings.show_mode {
            return Err(AppError::ShowModeLocked.into());
        }
        let name = name.trim();
        if name.is_empty() {
            return Err(AppError::NameEmpty.into());
        }
        if self.editor.show().name != name {
            self.editor.change(|show| show.name = name.to_owned());
        }
        Ok(())
    }

    /// The media folder and every stored path the show may need after
    /// saving it elsewhere: in its undo history too, and on the clipboard.
    /// Refused where renaming is.
    pub fn save_as_plan(&self) -> Result<(PathBuf, Vec<String>), Error> {
        self.check_save_as()?;
        Ok((self.file.media_dir(), media_in(self.editor.history(), &self.clipboard)))
    }

    fn check_save_as(&self) -> Result<(), Error> {
        self.check_media_at_rest(AppError::SaveAsBusyCue, AppError::SaveAsBusyFiles)
    }

    /// Refuses what moves the show or its media folder: in show mode, while a cue runs (`cue`), while files are copied
    /// or searched (`files`), and before it is decided what becomes of a recovered version.
    fn check_media_at_rest(&self, cue: AppError, files: AppError) -> Result<(), Error> {
        if self.settings.show_mode {
            return Err(AppError::ShowModeLocked.into());
        }
        if !self.runner.is_idle() {
            return Err(cue.into());
        }
        if !self.copies.is_empty() || self.search.is_some() {
            return Err(files.into());
        }
        if self.recovery.is_some() {
            return Err(AppError::DecideRecovery.into());
        }
        Ok(())
    }

    /// Saves the show in the place `prepared` for it (media already copied if
    /// wanted), as a show of its own with a new id, in the background like
    /// [`Self::save`]; once that is done [`Self::collect_saves`] goes on
    /// there. Refused if files were copied and the show has started using
    /// another one meanwhile (the new media folder would lack it). On failure
    /// what was prepared is removed again.
    pub fn save_as(&mut self, prepared: Prepared, options: SaveAsOptions, reply: Reply) {
        if let Err(e) = self.check_prepared(&prepared) {
            self.writer.submit(None, move || {
                prepared.undo();
                let _ = reply.send(Err(e));
                Ok(())
            });
            return;
        }
        let path = prepared.path.clone();
        let name = paths::title_of(&path);
        let (id, media_root) = (uuid::Uuid::new_v4(), prepared.media_root.clone());
        let show = Show { id, name, media_root, ..self.editor.show().clone() };
        let file = ShowFile::new(path, show);
        self.write_show(file, reply, Some((prepared, options)));
    }

    /// Whether the show can go on in the place `prepared` for it.
    fn check_prepared(&self, prepared: &Prepared) -> Result<(), Error> {
        self.check_save_as()?;
        if let Some(copied) = &prepared.copied {
            let copied: HashSet<&String> = copied.iter().collect();
            if media_in(self.editor.history(), &self.clipboard).iter().any(|f| !copied.contains(f)) {
                return Err(AppError::SaveAsChanged.into());
            }
        }
        Ok(())
    }

    /// Goes on as the show written to `file` from the show at `revision`.
    /// This machine's settings for the old one (routing, OSC
    /// addresses) are copied under its id. The old show stays as last saved;
    /// its autosave goes, its changes are in the new show or still unsaved
    /// there. If the show cannot go on there any more (a cue was started
    /// while it was written), the new show is removed again.
    fn go_on_as(
        &mut self,
        file: ShowFile,
        revision: u64,
        mut prepared: Prepared,
        options: SaveAsOptions,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Error> {
        if let Err(e) = self.check_prepared(&prepared) {
            self.writer.submit(None, move || {
                let _ = std::fs::remove_file(&file.path);
                prepared.undo();
                Ok(())
            });
            return Err(e);
        }
        // Lost, the old autosave would only offer changes saved here. Queued
        // after a write of it that may still be waiting.
        let (key, old) = self.autosave_target();
        self.writer.submit(key, move || {
            let _ = old.remove_autosave();
            Ok(())
        });
        self.file = file;
        let (id, show_name) = (self.file.show.id, self.file.show.name.clone());
        let media_root = self.file.show.media_root.clone();
        self.editor.change_history(|s| {
            s.id = id;
            s.name = show_name.clone();
            s.media_root = media_root.clone();
        });
        self.save_settings();
        self.editor.mark_saved(self.file.show.clone());
        // What was edited since gets an autosave next to the new file.
        self.autosaved = revision;
        // It goes on as the same show, under its new id.
        self.runner.set_show(self.editor.show().clone());
        self.media_dir_changed();
        self.refresh_media(false);
        self.remember_path();
        self.remember_save_as(options);
        notices.append(&mut prepared.warnings);
        Ok(())
    }

    pub fn set_keep_awake(&mut self, enabled: bool, notices: &mut Vec<Notice>) -> Result<(), Error> {
        self.set_settings(LocalSettings { keep_awake: enabled, ..self.settings.clone() }, notices)
    }

    pub fn set_show_mode(&mut self, enabled: bool, notices: &mut Vec<Notice>) -> Result<(), Error> {
        self.set_settings(LocalSettings { show_mode: enabled, ..self.settings.clone() }, notices)
    }

    /// A locked show stays in show mode, also when an undo or a recovery
    /// brings the lock back.
    fn enforce_show_mode_lock(&mut self, notices: &mut Vec<Notice>) {
        if self.editor.show().show_mode_locked && !self.settings.show_mode {
            self.settings.show_mode = true;
            self.end_cue_learning();
            self.runner.set_settings(self.settings.clone());
            self.update_lock(notices);
        }
    }

    /// In show mode no cue learns a MIDI control (the show cannot change): the
    /// next one pressed does what it is there for.
    fn end_cue_learning(&mut self) {
        if self.settings.show_mode && matches!(self.learning, Some(LearnTarget::Cue { .. })) {
            self.learning = None;
        }
    }

    /// Rejects a channel count the main device does not have, and bus
    /// and preview channels it does not have when the routing changes. A
    /// device picked under the routing set before may lack some of its
    /// channels: what plays there stays silent, `set_settings` warns. The
    /// devices are only probed when they change; one that cannot be found
    /// passes, opening it reports the error.
    fn check_channels(&self, settings: &LocalSettings) -> Result<(), Error> {
        let routing_changed = settings.routing != self.settings.routing
            || (&settings.preview_device, settings.preview_channel)
                != (&self.settings.preview_device, self.settings.preview_channel);
        let main = if self.audio_error.is_some() || settings.audio_differs(&self.settings) {
            AudioOutput::probe(&main_spec(settings)).ok()
        } else {
            Some(probe_of(&self.output))
        };
        if let Some(main) = main {
            let used = if routing_changed { used_channels(self.editor.show(), settings) } else { Vec::new() };
            check_used(&main, settings.channels, used)?;
        }
        if !routing_changed {
            return Ok(());
        }
        let preview_changed =
            self.preview_error.is_some() || settings.preview_device != self.settings.preview_device;
        let preview = match (&settings.preview_device, &self.preview_output) {
            (None, _) => None,
            (Some(_), Some(output)) if !preview_changed => Some(probe_of(output)),
            (Some(_), _) => preview_spec(settings, self.output.info().sample_rate)
                .and_then(|spec| AudioOutput::probe(&spec).ok()),
        };
        if let Some(preview) = preview {
            check_used(&preview, None, vec![(None, preview_channels(settings))])?;
        }
        Ok(())
    }

    /// Opens the separate preview device, at the main output's sample rate
    /// so decoded buffers fit both.
    fn open_preview(&mut self, notices: &mut Vec<Notice>) {
        self.runner.set_preview_engine(None);
        self.preview_output = None;
        let previous = self.preview_error.take();
        let Some(spec) = preview_spec(&self.settings, self.output.info().sample_rate) else { return };
        match AudioOutput::open(&spec, PREVIEW_VOICES) {
            Ok((output, controller)) => {
                output.set_keep_alive(self.settings.keep_alive());
                self.preview_output = Some(output);
                self.runner.set_preview_engine(Some(controller));
            }
            Err(e) => {
                let error = e.detail();
                if is_new(previous.as_ref(), &error) {
                    notices.push(Notice::PreviewUnavailable { error: error.clone() });
                }
                self.preview_error = Some(error);
            }
        }
        self.remember_device_names();
    }

    /// Notes the names of the set devices that are open, keeping the last
    /// known one of a device that is not, and forgets devices no longer set.
    fn remember_device_names(&mut self) {
        let main = self.audio_error.is_none().then_some(&self.output);
        let set =
            [(&self.settings.device, main), (&self.settings.preview_device, self.preview_output.as_ref())];
        let names: BTreeMap<String, String> = set
            .into_iter()
            .filter_map(|(id, output)| {
                let id = id.as_ref()?;
                let name = match output {
                    Some(output) => output.info().device.clone(),
                    None => self.settings.device_names.get(id)?.clone(),
                };
                Some((id.clone(), name))
            })
            .collect();
        if names != self.settings.device_names {
            self.settings.device_names = names;
            self.save_settings();
        }
    }

    /// Listens for OSC on the configured ports; one that listens as set stays open.
    fn listen_osc(&mut self, notices: &mut Vec<Notice>) {
        let (settings, tx) = (&self.settings, &self.midi_tx);
        // Checked as they were set and read; should one be no address after all, only this computer may send.
        let allowed = settings.osc_senders().unwrap_or_else(|_| Some(Vec::new()));
        let packets = (&mut self.osc_in, settings.osc_listen, osc::decode as Decode);
        let text = (&mut self.osc_text_in, settings.osc_text_listen, osc::decode_text as Decode);
        let mut changed: Vec<_> =
            [packets, text].into_iter().filter(|(open, port, _)| open.differs(*port, &allowed)).collect();
        // All old ones first: the ports may have been exchanged.
        for (open, ..) in &mut changed {
            open.listener = None;
        }
        for (open, port, decode) in changed {
            open.listen(port, allowed.clone(), decode, tx.clone(), notices);
        }
    }

    /// Opens the MIDI output for MIDI cues (closing the old one first) and
    /// hands it to the runner. Both happen in the background; whether it
    /// worked comes in with [`Self::midi_out_tick`].
    fn connect_midi_out(&mut self) {
        self.runner.set_midi_out(None);
        (self.midi_out, self.midi_out_name) = (None, None);
        let opening = self.midi_out_opening.take().and_then(|(_, previous)| previous);
        let previous = self.midi_out_error.take().or(opening);
        self.midi_out_setting = self.settings.midi_out.clone();
        let Some(port) = self.settings.midi_out.clone() else { return };
        let (out, opened) = MidiOutput::connect(&port, self.midi_out_failed.0.clone());
        self.runner.set_midi_out(Some(Box::new(out.clone())));
        self.midi_out = Some(out);
        self.midi_out_opening = Some((opened, previous));
    }

    /// Reports MIDI cues that could not be sent, and takes whether the MIDI
    /// output could be opened. Returns true if the show view changed.
    pub fn midi_out_tick(&mut self, notices: &mut Vec<Notice>) -> bool {
        notices.extend(self.midi_out_failed.1.try_iter());
        let Some((opened, previous)) = &self.midi_out_opening else { return false };
        let result = match opened.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            // Its thread panicked.
            Err(TryRecvError::Disconnected) => {
                let name = self.midi_out_setting.clone().unwrap_or_default();
                Err(Detail::MidiOutputHangs { name })
            }
        };
        match result {
            Ok(name) => self.midi_out_name = Some(name),
            Err(e) => {
                if is_new(previous.as_ref(), &e) {
                    notices.push(Notice::MidiOutFailed { error: e.clone() });
                }
                self.midi_out_error = Some(e);
                self.midi_out = None;
                self.runner.set_midi_out(None);
            }
        }
        self.midi_out_opening = None;
        true
    }

    /// Answers `done` once the MIDI cues fired so far are sent; at once
    /// without an output.
    pub fn flush_midi(&self, done: Reply<()>) {
        if let Some(out) = &self.midi_out {
            out.flush(done);
        }
    }

    /// An action for the runner; a load at a time (a soundboard button's) gets the lengths of the show's files first.
    pub fn act(&mut self, action: jq_core::Action, now: Instant) {
        if matches!(action, jq_core::Action::LoadAt(..) | jq_core::Action::StartAt(..)) {
            self.runner.set_file_lengths(self.file_lengths());
        }
        self.runner.handle(action, now);
    }

    /// A control for the runner; a load at a time gets the lengths of the show's files first.
    pub fn control(&mut self, control: jq_core::Control, now: Instant) {
        if matches!(control, jq_core::Control::LoadAt { .. } | jq_core::Control::StartAt { .. }) {
            self.runner.set_file_lengths(self.file_lengths());
        }
        self.runner.control(control, now);
    }

    /// The seconds of the show's files, by path. A file whose length is still being read in the background is read
    /// here and now (only its header), so it does not count as missing.
    fn file_lengths(&self) -> HashMap<PathBuf, f64> {
        let media_dir = self.file.media_dir();
        (self.media.iter())
            .filter_map(|(stored, file)| {
                let path = paths::resolve(&media_dir, stored);
                let duration = match file.duration {
                    None if file.probing => jq_media::probe_duration(&path).ok().flatten(),
                    known => known,
                };
                Some((path, duration?))
            })
            .collect()
    }

    /// Runs the actions of incoming OSC messages. Returns true if the show changed (`/reset/edits`, `/cue/{no}/armed`).
    /// A message about the selected cues goes into `for_ui`: only the UI knows them, and sends it back
    /// ([`Self::osc_message`]).
    pub fn handle_osc(
        &mut self,
        messages: Vec<osc::Message>,
        notices: &mut Vec<Notice>,
        for_ui: &mut Vec<osc::Message>,
    ) -> bool {
        let mut changed = false;
        for message in messages {
            changed |= self.osc_message(message, None, notices, for_ui);
        }
        changed
    }

    /// Runs the actions of one OSC message, as [`Self::handle_osc`]; `selected`: the selected cues, if they are known.
    pub fn osc_message(
        &mut self,
        message: osc::Message,
        selected: Option<&[CueId]>,
        notices: &mut Vec<Notice>,
        for_ui: &mut Vec<osc::Message>,
    ) -> bool {
        let (address, args) = &message;
        let running = || self.runner.running_roots();
        let named = osc::Named { playhead: self.runner.playhead_cue(), active: &running, selected };
        let incoming = osc::incoming(self.runner.show(), &named, address, args);
        if incoming.contains(&osc::Incoming::OnSelected) {
            for_ui.push(message);
            return false;
        }
        for one in &incoming {
            match one {
                osc::Incoming::Press(button, cue) => {
                    self.held.insert(Held::Osc(button.clone()), vec![*cue]);
                }
                osc::Incoming::LetGo(button) => self.let_go(&Held::Osc(button.clone())),
                _ => {}
            }
        }
        // Arming is refused in show mode, where the show is not edited.
        self.run_incoming(incoming, notices).unwrap_or(false)
    }

    /// Releases the cues that what `held` names started when it was pressed, whatever it is for by now.
    fn let_go(&mut self, held: &Held) {
        let now = Instant::now();
        for cue in self.held.remove(held).unwrap_or_default() {
            self.act(jq_core::Action::ReleaseCue(cue), now);
        }
    }

    /// Does an action to several cues at once. Toggling their pause makes them alike: paused if any of them plays, else
    /// all resumed.
    pub fn act_all(&mut self, actions: Vec<jq_core::Action>, now: Instant) {
        use jq_core::Action;
        let toggled = actions.iter().filter_map(|action| match action {
            Action::TogglePauseCue(cue) => Some(*cue),
            _ => None,
        });
        let toggled: Vec<CueId> = toggled.collect();
        let pauses = self.runner.toggling_pauses(&toggled);
        for action in actions {
            let action = match action {
                Action::TogglePauseCue(cue) if pauses => Action::PauseCue(cue),
                Action::TogglePauseCue(cue) => Action::ResumeCue(cue),
                other => other,
            };
            self.act(action, now);
        }
    }

    /// Does what OSC messages or a command ask for. Whether the show changed; an error if arming was refused.
    fn run_incoming(
        &mut self,
        incoming: Vec<osc::Incoming>,
        notices: &mut Vec<Notice>,
    ) -> Result<bool, Error> {
        let mut changed = false;
        let mut armed = Vec::new();
        // Toggling makes several cues alike: armed, unless all are. A scene marker is never disarmed.
        let toggled = incoming.iter().filter_map(|one| match one {
            osc::Incoming::Arm(cue, None) => self.editor.show().cue(*cue),
            _ => None,
        });
        let arm = jq_show::all_armed(toggled) == Some(false);
        let mut actions = Vec::new();
        for incoming in incoming {
            let now = Instant::now();
            match incoming {
                // Together, after the loop: each message or command asks for actions or for something else.
                osc::Incoming::Action(action) => actions.push(action),
                osc::Incoming::Press(_, cue) => self.act(jq_core::Action::StartCue(cue), now),
                // Done by [`Self::osc_message`], which knows what was pressed.
                osc::Incoming::LetGo(_) => {}
                osc::Incoming::Control(control) => self.control(control, now),
                // Asked of the UI before ([`Self::osc_message`]).
                osc::Incoming::OnSelected => {}
                osc::Incoming::Arm(cue, to) => {
                    let disarmed = !to.unwrap_or(arm);
                    armed.extend(self.editor.show().cue(cue).and_then(|cue| cue.with_disarmed(disarmed)));
                }
                osc::Incoming::ResetEdits => {
                    let before = self.editor.revision();
                    // A locked show keeps its edits; the rest of the reset happens all the same.
                    let _ = self.edit(EditOp::RevertToSaved, notices);
                    changed |= self.editor.revision() != before;
                    self.runner.handle(jq_core::Action::ResetShow, Instant::now());
                }
            }
        }
        self.act_all(actions, Instant::now());
        if !armed.is_empty() {
            self.edit(EditOp::UpdateCues { cues: armed }, notices)?;
            changed = true;
        }
        Ok(changed)
    }

    /// Does what was typed into the command line, `selected` being the selected cues: what came of it, or why it does
    /// nothing. The first of the pair: whether the show changed.
    pub fn command(
        &mut self,
        command: &Command,
        selected: &[CueId],
        notices: &mut Vec<Notice>,
    ) -> (bool, Result<Result<Done, command::Problem>, Error>) {
        let runner = &self.runner;
        let curves = self.libraries.curves();
        let scene = Scene {
            show: runner.show(),
            playhead: runner.playhead_cue(),
            selected,
            active: &|| runner.running_roots(),
            runs: &|cue| runner.runs(cue),
            lengths: &|cue, index| self.file_length(runner.show(), cue, index),
            edit: !self.settings.show_mode,
            undo: self.editor.can_undo(),
            redo: self.editor.can_redo(),
            clipboard: !self.clipboard.is_empty(),
            curves: &curves,
        };
        let mut plan = match command.check(&scene) {
            Ok(plan) => plan,
            Err(problem) => return (false, Ok(Err(problem))),
        };
        let (rejected, revision) = (runner.go_rejected(), self.editor.revision());
        let (show_mode, clipboard) = (self.settings.show_mode, self.clipboard.is_empty());
        let before = adds_cues(plan.edit.as_ref()).then(|| self.listed_cues());
        let done = match &mut plan.edit {
            Some(command::Edit::Undo(count)) => self.history_steps(count, true, notices),
            Some(command::Edit::Redo(count)) => self.history_steps(count, false, notices),
            Some(edit) => self.command_edit(edit, &plan.cues, notices),
            None => self.run_incoming(plan.incoming.clone(), notices).map(|_| ()),
        };
        let locked_out = self.runner.go_rejected() != rejected;
        let changed = self.editor.revision() != revision
            || self.settings.show_mode != show_mode
            || self.clipboard.is_empty() != clipboard;
        let added = before.map(|before| self.added_since(&before)).unwrap_or_default();
        (changed, done.map(|()| Ok(Done { plan, locked_out, added, revision: 0 })))
    }

    /// Every cue of the list, those in groups too.
    fn listed_cues(&self) -> HashSet<CueId> {
        let cues = &self.editor.show().cues;
        cues.iter().flat_map(|cue| std::iter::once(cue.id).chain(cue.descendants())).collect()
    }

    /// The cues of the list that are not in `before`, without those inside a new group.
    fn added_since(&self, before: &HashSet<CueId>) -> Vec<CueId> {
        let show = self.editor.show();
        let is_new = |id: CueId| !before.contains(&id);
        let in_new = |id: CueId| show.parent(id).is_some_and(|group| is_new(group.id));
        let cues = show.cues.iter().flat_map(|cue| std::iter::once(cue.id).chain(cue.descendants()));
        cues.filter(|id| is_new(*id) && !in_new(*id)).collect()
    }

    /// Takes back (`undo`) or redoes `count` edits, or as many as there are; `count` is how many it were then.
    fn history_steps(&mut self, count: &mut u32, undo: bool, notices: &mut Vec<Notice>) -> Result<(), Error> {
        let mut done = 0;
        while done < *count && if undo { self.editor.can_undo() } else { self.editor.can_redo() } {
            self.edit(if undo { EditOp::Undo } else { EditOp::Redo }, notices)?;
            done += 1;
        }
        *count = done;
        Ok(())
    }

    /// Does `edit` to `cues` as one undo step; none if it leaves them as they are.
    fn command_edit(
        &mut self,
        edit: &command::Edit,
        cues: &[CueId],
        notices: &mut Vec<Notice>,
    ) -> Result<(), Error> {
        use command::{Edit, ModeStep, Spot};
        let ids = cues.to_vec();
        let op = match edit {
            Edit::Set(settings) => self.set_op(settings, cues, notices),
            // One that is there already changes nothing, not even how it plays now.
            Edit::BusLevel { bus, level_db } if self.saved_level(bus) == Some(*level_db) => return Ok(()),
            Edit::BusLevel { bus, level_db } => EditOp::SetBusLevel { bus: bus.clone(), level_db: *level_db },
            Edit::Items(playlist) => {
                let same = self.editor.show().cue(playlist.id) == Some(&**playlist);
                EditOp::UpdateCues { cues: if same { Vec::new() } else { vec![(**playlist).clone()] } }
            }
            Edit::Delete => EditOp::Delete { ids },
            Edit::Duplicate { linked, at: Some(Spot { group, index, .. }) } => {
                EditOp::DuplicateInto { ids, group: *group, index: *index, linked: *linked }
            }
            Edit::Duplicate { linked, at: None } => match ids[..] {
                [id] => EditOp::Duplicate { id, linked: *linked },
                _ => return Ok(()),
            },
            Edit::Link { source } => {
                EditOp::LinkCues { source: *source, ids: std::iter::once(*source).chain(ids).collect() }
            }
            Edit::Unlink => EditOp::UnlinkCues { ids },
            Edit::Group => EditOp::Group { ids },
            Edit::Ungroup => EditOp::Ungroup { ids },
            Edit::Copy => EditOp::Copy { ids },
            Edit::Cut => EditOp::Cut { ids },
            Edit::Paste { at, linked } => EditOp::PasteInto {
                group: at.and_then(|at| at.group),
                index: at.map(|at| at.index),
                linked: *linked,
            },
            Edit::Replace { swap } => EditOp::PasteReplace { ids, swap: *swap },
            Edit::PresetReset => EditOp::ResetToPreset { ids, fields: None },
            Edit::PresetDetach => EditOp::DetachPreset { ids },
            Edit::Move { group, to, .. } => EditOp::MoveInto { ids, group: *group, to: *to },
            Edit::Renumber => EditOp::Renumber,
            Edit::Modes(steps) => {
                return steps.iter().try_for_each(|step| match *step {
                    ModeStep::Show(show) => self.set_show_mode(show, notices),
                    ModeStep::Locked(locked) => self.edit(EditOp::LockShowMode { locked }, notices),
                });
            }
            // Done in steps by [`Self::history_steps`], or by the UI.
            Edit::Undo(_) | Edit::Redo(_) | Edit::Ui(_) | Edit::Help(_) => return Ok(()),
        };
        match &op {
            EditOp::UpdateCues { cues } if cues.is_empty() => Ok(()),
            EditOp::SetFlags { flags } if flags.is_empty() => Ok(()),
            _ => self.edit(op, notices),
        }
    }

    /// The level of a bus in the show.
    fn saved_level(&self, bus: &str) -> Option<f64> {
        self.editor.show().bus(bus).map(|bus| bus.level_db)
    }

    /// The length of file `index` of cue `id` (a sound cue's, a playlist's items), where it is known.
    fn file_length(&self, show: &Show, id: CueId, index: usize) -> Option<f64> {
        let file = match &show.cue(id)?.kind {
            CueKind::Sound(sound) if index == 0 => &sound.file,
            CueKind::Playlist(playlist) => &playlist.items.get(index)?.file,
            _ => return None,
        };
        self.media.get(file)?.duration
    }

    /// The edit that makes `settings` on `cues`, with only those it changes. Flags have one of their own, which show mode
    /// allows.
    fn set_op(&self, settings: &[command::Setting], cues: &[CueId], notices: &mut Vec<Notice>) -> EditOp {
        let show = self.editor.show();
        let on = command::Setting { field: Field::Normalized, to: command::Given::Word("on") };
        let mut changed =
            command::changed(settings, cues, show, &|cue, index| self.file_length(show, cue, index));
        if settings.contains(&on) {
            // The offsets come from what was measured of the files.
            let mut after = show.clone();
            for cue in changed {
                let id = cue.id;
                if let Some(now) = after.cue_mut(id) {
                    *now = cue;
                }
            }
            let (offsets, waiting) = normalization(&after, cues, false, |file| self.file_offset(file));
            if waiting > 0 {
                notices.push(Notice::NormalizeWaiting { count: waiting });
            }
            set_offsets(&mut after, &offsets, false);
            let differs = |id: &CueId| after.cue(*id).filter(|cue| show.cue(*id) != Some(cue)).cloned();
            changed = cues.iter().filter_map(differs).collect();
        }
        if settings.iter().all(|setting| setting.field.in_show_mode()) {
            return EditOp::SetFlags { flags: changed.into_iter().map(|cue| (cue.id, cue.flag)).collect() };
        }
        EditOp::UpdateCues { cues: changed }
    }

    /// Opens the configured MIDI input (closing the old one first).
    fn connect_midi(&mut self, notices: &mut Vec<Notice>) {
        self.midi = None;
        let previous = self.midi_error.take();
        let Some(port) = self.settings.midi_port.clone() else { return };
        let tx = self.midi_tx.clone();
        match MidiIn::connect(&port, move |message| {
            let _ = tx.send(Request::Midi(message.to_vec()));
        }) {
            Ok(input) => self.midi = Some(input),
            Err(e) => {
                if is_new(previous.as_ref(), &e) {
                    notices.push(Notice::MidiInFailed { error: e.clone() });
                }
                self.midi_error = Some(e);
            }
        }
    }

    /// Runs what a MIDI message does (MSC, a global binding, cue triggers),
    /// or learns it. Returns true if the show view changed (something was
    /// learned). An action on the selected cue goes into `for_ui`: only the UI
    /// knows the selection.
    pub fn handle_midi(
        &mut self,
        message: &[u8],
        notices: &mut Vec<Notice>,
        for_ui: &mut Vec<ControlAction>,
    ) -> bool {
        let now = Instant::now();
        if let Some(device) = self.settings.msc_device
            && let Some(command) = midi::msc(message, device)
        {
            match midi::msc_actions(self.editor.show(), &command) {
                Ok(actions) => actions.into_iter().for_each(|a| self.act(a, now)),
                Err(error) => notices.push(Notice::MscFailed { error }),
            }
            return false;
        }
        let Some(event) = self.midi_decoder.event(message) else { return false };
        if event.pressed
            && let Some(target) = self.learning.take()
        {
            match target {
                LearnTarget::Action { action } => {
                    midi::learn(&mut self.settings.midi, action, event.trigger);
                    self.save_settings();
                    self.runner.set_settings(self.settings.clone());
                }
                LearnTarget::Cue { cue } => {
                    let Some(mut learned) = self.editor.show().cue(cue).cloned() else { return true };
                    learned.midi_trigger = Some(event.trigger);
                    self.learn(EditOp::UpdateCue { cue: Box::new(learned) }, notices);
                }
                LearnTarget::Button { button } => {
                    let midi_trigger = Some(event.trigger);
                    let op = match self.editor.show().button(button).map(|button| button.content.clone()) {
                        Some(ButtonContent::Link(link)) => {
                            BoardOp::SetLink { button, link: ButtonLink { midi_trigger, ..link } }
                        }
                        Some(ButtonContent::Action(action)) => {
                            BoardOp::SetAction { button, action: ButtonAction { midi_trigger, ..action } }
                        }
                        Some(ButtonContent::Cue(_)) | None => return true,
                    };
                    self.learn(EditOp::Board(op), notices);
                }
                LearnTarget::Page { page } => {
                    let Some(mut page) = self.editor.show().page(page).cloned() else { return true };
                    page.midi_trigger = Some(event.trigger);
                    self.learn(EditOp::Board(BoardOp::SetPage { page }), notices);
                }
            }
            return true;
        }
        for_ui.extend(midi::on_selected_cue(&self.settings.midi, event));
        let held = Held::Midi(event.trigger);
        if !event.pressed {
            self.let_go(&held);
            return false;
        }
        let actions = midi::actions(self.editor.show(), &self.settings.midi, event);
        let started = actions.iter().filter_map(|action| match action {
            jq_core::Action::StartCue(cue) => Some(*cue),
            _ => None,
        });
        self.held.insert(held, started.collect());
        for action in actions {
            self.act(action, now);
        }
        false
    }

    fn learn(&mut self, op: EditOp, notices: &mut Vec<Notice>) {
        if let Err(error) = self.edit(op, notices) {
            notices.push(Notice::LearnFailed { error });
        }
    }

    /// Waits for the next MIDI control to bind it to a global action or a
    /// cue; `None` cancels.
    pub fn midi_learn(&mut self, target: Option<LearnTarget>) -> Result<(), Error> {
        if target.is_some() && self.midi.is_none() {
            return Err(AppError::NoMidiInput.into());
        }
        match target {
            Some(LearnTarget::Action { action }) if action.keys_only() => {
                return Err(AppError::KeyboardOnly { action }.into());
            }
            Some(LearnTarget::Cue { cue }) => {
                if self.settings.show_mode {
                    return Err(AppError::ShowModeLocked.into());
                }
                if !self.editor.show().is_root(cue) {
                    return Err(AppError::MidiMainOnly.into());
                }
            }
            Some(LearnTarget::Button { .. } | LearnTarget::Page { .. }) if self.settings.show_mode => {
                return Err(AppError::ShowModeLocked.into());
            }
            _ => {}
        }
        self.learning = target;
        Ok(())
    }

    /// Opens the output from the current settings and starts a new runner
    /// on it; the playhead stays on its cue, and what outlives the device
    /// (stopwatches, GO lockout, …, see [`Runner::carry_over`]) goes with
    /// it. Only call while idle.
    fn reopen_audio(&mut self, notices: &mut Vec<Notice>) {
        let playhead = self.runner.playhead_cue();
        let asio_inputs = self.needs_asio_inputs(&self.settings);
        self.captures.leave_asio();
        if asio_inputs {
            // The driver gets its inputs only while no output runs on it.
            self.runner.set_preview_engine(None);
            self.preview_output = None;
        }
        // Release the old device first; some drivers allow only one stream.
        self.output = AudioOutput::null(48_000, 2, 1).0;
        let previous = self.audio_error.as_ref().map(AudioError::detail);
        let (output, controller, audio_error) =
            open_output(&self.settings, asio_inputs, previous.as_ref(), notices);
        (self.output, self.audio_error, self.asio_inputs) = (output, audio_error, asio_inputs);
        // The view sent now may precede the first callback; the next tick
        // publishes the size once it is known.
        self.frames_seen = None;
        let mut runner = self.new_runner(controller);
        if let Some(id) = playhead {
            runner.handle(jq_core::Action::SetPlayhead(id), Instant::now());
        }
        self.runner.carry_over(&mut runner);
        self.runner = runner;
        attach_osc_out(&mut self.runner, notices);
        self.connect_midi_out();
        self.remember_device_names();
    }

    /// Whether the main output has to be opened with its ASIO driver's inputs, going by `settings`.
    fn needs_asio_inputs(&self, settings: &LocalSettings) -> bool {
        let output = main_spec(settings);
        // (What the runner has now is among it, so that [`Session::open_asio_inputs`] never asks twice.)
        needs_asio_inputs(
            &output,
            wanted_sources(self.editor.show(), settings, self.captures.tried.as_ref())
                .chain(self.captures.sources()),
        )
    }

    fn new_runner(&self, controller: Controller) -> Runner {
        Runner::new(
            self.editor.show().clone(),
            self.file.media_dir(),
            self.settings.clone(),
            controller,
            Arc::new(FileLoader),
        )
    }

    /// [`Session::edit`] as part of run `run`: directly after another edit of
    /// the same thing in that run, both are one undo step.
    pub fn edit_in_run(&mut self, op: EditOp, run: u64, notices: &mut Vec<Notice>) -> Result<(), Error> {
        let cues = match &op {
            EditOp::UpdateCue { cue } => vec![cue.id],
            EditOp::UpdateCues { cues } => cues.iter().map(|cue| cue.id).collect(),
            EditOp::SetFlags { flags } => flags.iter().map(|(id, _)| *id).collect(),
            _ => Vec::new(),
        };
        let bus = match &op {
            EditOp::SetBusLevel { bus, .. } => Some(bus.clone()),
            _ => None,
        };
        let before = self.editor.revision();
        let mut this = LastRun { run, op: std::mem::discriminant(&op), cues, bus, revision: before };
        let joins = self.last_run.as_ref() == Some(&this);
        self.edit(op, notices)?;
        this.revision = self.editor.revision();
        if this.revision == before {
            // Nothing changed: no undo step the next one could join.
            return Ok(());
        }
        if joins {
            self.editor.join_last();
        }
        self.last_run = Some(this);
        Ok(())
    }

    pub fn edit(&mut self, op: EditOp, notices: &mut Vec<Notice>) -> Result<(), Error> {
        let in_show_mode = match op {
            EditOp::LockShowMode { .. } | EditOp::SetFlags { .. } => true,
            EditOp::RevertToSaved => !self.editor.show().show_mode_locked,
            _ => false,
        };
        if self.settings.show_mode && !in_show_mode {
            return Err(AppError::ShowModeLocked.into());
        }
        self.planned.clear();
        match op {
            // What it wraps has shown the change already.
            EditOp::Board(op @ BoardOp::Fill { .. }) => return self.edit_board(op, notices),
            EditOp::Board(op) => self.edit_board(op, notices)?,
            EditOp::UpdateCue { mut cue } => {
                check_scene(self.editor.show(), &mut cue)?;
                check_go_to(self.editor.show(), &cue)?;
                check_triggers(self.editor.show(), &self.settings, &mut cue)?;
                cue.others.as_ref().map(check_others).transpose()?;
                let show = self.editor.show();
                cue.cap_changed_levels(show.cue(cue.id), show.level_limits);
                if !self.editor.update(*cue) {
                    return Err(ShowError::CueNotFound.into());
                }
            }
            EditOp::UpdateCues { mut cues } => {
                for cue in &mut cues {
                    check_scene(self.editor.show(), cue)?;
                    check_go_to(self.editor.show(), cue)?;
                    check_triggers(self.editor.show(), &self.settings, cue)?;
                    cue.others.as_ref().map(check_others).transpose()?;
                }
                let show = self.editor.show();
                cues.iter_mut().for_each(|c| c.cap_changed_levels(show.cue(c.id), show.level_limits));
                if !self.editor.update_all(cues) {
                    return Err(ShowError::CueNotFound.into());
                }
            }
            EditOp::AddSounds { paths, index, import, group } => {
                let mut new = Vec::new();
                for path in paths {
                    let Some(stored) = self.store_media(&path, &import, notices)? else { continue };
                    let mut cue = Cue::new(CueKind::Sound(SoundCue::new(stored)));
                    cue.title = paths::title_of(&path);
                    new.push(cue);
                }
                // All files of one pick are one undo step.
                if !new.is_empty() {
                    let ids: Vec<CueId> = new.iter().map(|c| c.id).collect();
                    self.place(group, index, new)?;
                    self.normalize_when_measured(ids);
                }
            }
            EditOp::AddControl { kind, index, targets, group } => {
                let show = self.editor.show();
                // Scenes are no targets; without any other it acts on the cue before it.
                let can = |id: &CueId| show.cue(*id).is_some_and(|cue| !cue.is_scene());
                let targets = targets
                    .map(|targets| targets.into_iter().filter(can).collect::<Vec<_>>())
                    .filter(|targets| !targets.is_empty());
                // One chosen target names the cue, e.g. "Fade-Out Musik".
                let named = match targets.as_deref() {
                    Some([one]) => show.cue(*one).map(|c| c.title.clone()).filter(|t| !t.is_empty()),
                    _ => None,
                };
                let targets = targets.map_or(Targets::Previous(PreviousKeyword::Previous), Targets::Cues);
                let mut kind_value = CueKind::control(kind, targets);
                match &mut kind_value {
                    CueKind::Volume(v) => v.duration = Some(3.0),
                    CueKind::Stopwatch(w) => w.stopwatch = show.stopwatches.first().map(|w| w.id.clone()),
                    _ => {}
                }
                let mut cue = Cue::new(kind_value);
                let base = control_title(kind);
                cue.title = named.map_or_else(|| base.clone(), |t| format!("{base} {t}"));
                self.place(group, index, vec![cue])?;
            }
            EditOp::SetCueType { ids, kind } => {
                let mut cues = Vec::new();
                for id in ids {
                    let mut cue = self
                        .editor
                        .show()
                        .cue(id)
                        .cloned()
                        .ok_or_else(|| Error::from(ShowError::CueNotFound))?;
                    cue.kind =
                        cue.kind.convert(kind).ok_or_else(|| Error::from(AppError::ConvertControlOnly))?;
                    cues.push(cue);
                }
                if !self.editor.update_all(cues) {
                    return Err(ShowError::CueNotFound.into());
                }
            }
            EditOp::SetStopwatches { stopwatches } => {
                let mut ids = std::collections::HashSet::new();
                for w in &stopwatches {
                    if w.countdown.is_some_and(|secs| !(secs > 0.0 && secs <= MAX_COUNTDOWN)) {
                        return Err(AppError::CountdownRange { name: w.name.to_string() }.into());
                    }
                    if w.id.trim().is_empty() || !ids.insert(w.id.as_str()) {
                        return Err(AppError::StopwatchId { id: w.id.to_string() }.into());
                    }
                    if w.name.trim().is_empty() {
                        return Err(AppError::StopwatchName.into());
                    }
                }
                self.editor.change(|s| s.stopwatches = stopwatches);
            }
            EditOp::AddPreset { library, preset, params, index, group } => {
                let lib = self.libraries.library(library).ok_or(AppError::LibraryNotFound)?;
                let found = lib.preset(&preset).ok_or(AppError::PresetNotFound)?;
                let lang = jq_i18n::language().code();
                let mut cue = jq_library::instantiate(&lib, found, &params, lang)
                    .map_err(|error| AppError::Preset { error })?;
                take_only_input(self.editor.show(), &mut cue);
                let added = preset_devices(self.editor.show(), &lib, &mut cue, true);
                let to_add = added.clone();
                self.place_with(group, index, vec![cue], move |show| show.devices.extend(to_add))?;
                notices.extend(devices_added(added));
                self.libraries.used(PresetKey { library, preset });
            }
            EditOp::ResetToPreset { ids, fields } => {
                let show = self.editor.show();
                let mut devices: Vec<NetDevice> = Vec::new();
                let mut cues = Vec::new();
                for id in &ids {
                    let cue = show.cue(*id).ok_or(ShowError::CueNotFound)?;
                    let reference = cue.preset.as_ref().ok_or(AppError::NotFromPreset)?;
                    let mut with = show.clone();
                    with.devices.extend(devices.iter().cloned());
                    let (mut made, added) = self.made_from(&with, reference, None, true)?;
                    made.id = cue.id;
                    devices.extend(added);
                    let reset = jq_library::apply(cue, &made, fields.as_deref())
                        .map_err(|error| AppError::Preset { error })?;
                    cues.push(reset);
                }
                let added = devices.clone();
                self.editor.change(move |show| {
                    show.devices.extend(devices);
                    for cue in cues {
                        replace_keeping_link(show, cue);
                    }
                });
                notices.extend(devices_added(added));
            }
            EditOp::SetPresetParams { id, params } => {
                let show = self.editor.show();
                let cue = show.cue(id).ok_or(ShowError::CueNotFound)?;
                let reference = cue.preset.as_ref().ok_or(AppError::NotFromPreset)?;
                let lib = self.libraries.library(reference.library).ok_or(AppError::LibraryNotFound)?;
                let found = lib.preset(&reference.preset).ok_or(AppError::PresetNotFound)?;
                let (made, added) = self.made_from(show, reference, Some(&params), true)?;
                let mut changed = jq_library::apply(cue, &made, Some(&jq_library::param_fields(found)))
                    .map_err(|error| AppError::Preset { error })?;
                // Only the parameters changed: an update still waits for the operator.
                if let Some(kept) = changed.preset.as_mut() {
                    kept.revision = reference.revision;
                }
                let to_add = added.clone();
                self.editor.change(move |show| {
                    show.devices.extend(to_add);
                    replace_keeping_link(show, changed);
                });
                notices.extend(devices_added(added));
            }
            EditOp::SavePreset { id, library, draft, link } => {
                let show = self.editor.show();
                let cue = show.cue(id).ok_or(ShowError::CueNotFound)?.clone();
                let saved = self.libraries.save_preset(library, &cue, &show.devices, draft)?;
                if link {
                    let lib = self.libraries.library(library).ok_or(AppError::LibraryNotFound)?;
                    let preset = lib.preset(&saved.preset).ok_or(AppError::PresetNotFound)?;
                    // The preset's defaults are the cue's values.
                    let params = jq_library::resolve_params(preset, &BTreeMap::new())
                        .map_err(|error| AppError::Preset { error })?;
                    let reference = PresetRef {
                        library,
                        preset: saved.preset.clone(),
                        revision: preset.revision,
                        params,
                    };
                    self.editor.change(move |show| {
                        if let Some(cue) = show.cue_mut(id) {
                            cue.preset = Some(reference);
                        }
                        for device in &mut show.devices {
                            if device.template.is_none()
                                && let Some(template) = saved.devices.get(&device.id)
                            {
                                device.template =
                                    Some(DeviceTemplateRef { library, device: template.clone() });
                            }
                        }
                    });
                }
            }
            EditOp::DetachPreset { ids } => {
                if ids.iter().any(|id| self.editor.show().cue(*id).is_none()) {
                    return Err(ShowError::CueNotFound.into());
                }
                self.editor.change(|show| {
                    for id in &ids {
                        if let Some(cue) = show.cue_mut(*id) {
                            cue.preset = None;
                        }
                    }
                });
            }
            EditOp::AddOsc { index, group } => {
                let device = self.editor.show().devices.first().map(|d| d.id.clone());
                let mut cue = Cue::new(CueKind::Osc(OscCue {
                    device,
                    messages: vec![OscMessage { address: "/pb/1/go".into(), args: vec![] }],
                }));
                cue.title = "OSC".into();
                self.place(group, index, vec![cue])?;
            }
            EditOp::SetDevices { devices } => {
                let mut ids = std::collections::HashSet::new();
                for d in &devices {
                    if d.id.trim().is_empty() || !ids.insert(d.id.as_str()) {
                        return Err(AppError::DeviceId { id: d.id.to_string() }.into());
                    }
                    if d.host.trim().is_empty() || d.port == 0 {
                        return Err(AppError::DeviceAddress { name: d.name.to_string() }.into());
                    }
                }
                self.editor.change(|s| s.devices = devices);
            }
            EditOp::SetBusses { busses } => {
                check_busses(self.editor.show(), &busses)?;
                self.editor.change(|s| s.busses = busses);
            }
            EditOp::SetInputs { inputs } => {
                check_inputs(self.editor.show(), &inputs)?;
                self.editor.change(|s| s.inputs = inputs);
            }
            EditOp::SetBusLevel { bus: id, level_db } => {
                let show = self.editor.show();
                let bus = show.bus(&id).ok_or(AppError::BusNotFound)?;
                if bus.level_db != level_db {
                    check_bus_level(show, &Bus { level_db, ..bus.clone() })?;
                    self.editor.change(|s| {
                        if let Some(bus) = s.busses.iter_mut().find(|bus| bus.id == id) {
                            bus.level_db = level_db;
                        }
                    });
                    self.runner.set_show(self.editor.show().clone());
                }
                self.runner.follow_saved_level(&id);
                // A fader being dragged: no file needs a look for it.
                return Ok(());
            }
            EditOp::AddPlaylist { paths, index, import, group } => {
                let files = self.store_all(&paths, &import, notices)?;
                if files.is_empty() {
                    return Ok(());
                }
                let mut cue = Cue::new(CueKind::Playlist(PlaylistCue::new(files)));
                cue.title = t!("session.title.playlist");
                let id = cue.id;
                self.place(group, index, vec![cue])?;
                self.normalize_when_measured([id]);
            }
            EditOp::AddToPlaylist { id, paths, index, import } => {
                self.editor.show().cue(id).ok_or_else(|| Error::from(ShowError::CueNotFound))?;
                let files = self.store_all(&paths, &import, notices)?;
                if files.is_empty() {
                    return Ok(());
                }
                self.editor.change(|s| {
                    if let Some(Cue { kind: CueKind::Playlist(p), .. }) = s.cue_mut(id) {
                        let at = index.map_or(p.items.len(), |index| index.min(p.items.len()));
                        p.items.splice(at..at, files.into_iter().map(jq_show::PlaylistItem::new));
                    }
                });
                self.normalize_when_measured([id]);
            }
            EditOp::SetFile { id, path, item: Some(item), import, .. } => {
                let Some(Cue { kind: CueKind::Playlist(p), .. }) = self.editor.show().cue(id) else {
                    return Err(AppError::PlaylistNotFound.into());
                };
                if item >= p.items.len() {
                    return Err(AppError::ItemNotFound.into());
                }
                let Some(stored) = self.store_media(&path, &import, notices)? else { return Ok(()) };
                self.editor.change(|s| {
                    if let Some(Cue { kind: CueKind::Playlist(p), .. }) = s.cue_mut(id) {
                        // The entry keeps its overrides; the old file's offset does not fit.
                        let entry = &mut p.items[item];
                        (entry.file, entry.normalize_db) = (stored, None);
                    }
                });
                self.normalize_when_measured([id]);
            }
            EditOp::SetFile { id, path, retitle, import, item: None } => {
                let Some(Cue { kind: CueKind::Sound(_), .. }) = self.editor.show().cue(id) else {
                    return Err(AppError::SoundNotFound.into());
                };
                let Some(stored) = self.store_media(&path, &import, notices)? else { return Ok(()) };
                let new_title = paths::title_of(&path);
                // The old file's offset does not fit; with automatic
                // normalization the new one gets its own.
                let auto = self.editor.show().normalize_on_import;
                self.editor.change(|s| {
                    if let Some(Cue { kind: CueKind::Sound(sound), title, .. }) = s.cue_mut(id) {
                        sound.file = stored;
                        if auto {
                            sound.normalize_db = None;
                        }
                        if retitle {
                            *title = new_title;
                        }
                    }
                });
                self.normalize_when_measured([id]);
            }
            EditOp::RelinkFile { old_path, path, import } => {
                let ids = media_users(self.editor.show().roots(), &old_path);
                if ids.is_empty() {
                    return Err(AppError::FileUnused.into());
                }
                let Some(stored) = self.store_media(&path, &import, notices)? else { return Ok(()) };
                let auto = self.editor.show().normalize_on_import;
                self.editor.change(|show| {
                    for cue in show.roots_mut() {
                        replace_media_path(cue, &old_path, &stored, auto);
                    }
                });
                self.normalize_when_measured(ids);
            }
            EditOp::AddGroup { index, group } => {
                let cue = titled(CueKind::Group(GroupCue::default()), t!("session.title.group"));
                self.place(group, index, vec![cue])?;
            }
            EditOp::AddMidi { index, group } => {
                let messages = vec![MidiMessage::ProgramChange { channel: 0, program: 0 }];
                let cue = titled(CueKind::Midi(MidiCue { messages }), "MIDI");
                self.place(group, index, vec![cue])?;
            }
            EditOp::AddWait { index, group } => {
                let mut cue = titled(CueKind::Wait(WaitCue { duration: 5.0 }), t!("session.title.wait"));
                cue.follow = Follow::new(FollowWhen::End);
                self.place(group, index, vec![cue])?;
            }
            EditOp::AddScene { index } => {
                let cue = titled(CueKind::Scene(SceneCue {}), t!("session.title.scene"));
                self.place(None, index, vec![cue])?;
            }
            EditOp::AddPlaceholder { index, group } => {
                let cue = titled(CueKind::Sound(SoundCue::placeholder()), t!("session.title.placeholder"));
                self.place(group, index, vec![cue])?;
            }
            EditOp::AddLive { index, group } => {
                let input = self.editor.show().only_input();
                let cue = titled(CueKind::Live(LiveCue::new(input)), t!("session.title.live"));
                self.place(group, index, vec![cue])?;
            }
            EditOp::AddGoto { index, group } => {
                let cue = titled(CueKind::GoTo(GoToCue::default()), t!("session.title.goto"));
                self.place(group, index, vec![cue])?;
            }
            EditOp::SetExclusive { exclusive } => {
                check_exclusive(&exclusive)?;
                self.editor.change(|s| s.exclusive = exclusive);
            }
            EditOp::SetNumbering { numbering } => self.editor.change(|s| s.numbering = numbering),
            EditOp::Normalize { ids } => {
                let waiting = self.normalize(&ids, false);
                if waiting > 0 {
                    notices.push(Notice::NormalizeWaiting { count: waiting });
                }
            }
            EditOp::SetNormalization { target, on_import } => {
                check_loudness_target(target)?;
                self.editor.change(|s| (s.loudness_target, s.normalize_on_import) = (target, on_import));
            }
            EditOp::SetLevelLimits { limits } => {
                check_limits(limits)?;
                // Volumes outside are brought in at once (the UI warned with
                // `check_level_limits`), in the same undo step.
                let old = self.editor.show().level_limits;
                self.editor.change(|s| {
                    s.clamp_levels(old, limits);
                    s.level_limits = limits;
                });
            }
            EditOp::SetFlags { flags } => {
                let show = self.editor.show();
                let flagged = |(id, flag)| Some(Cue { flag, ..show.cue(id)?.clone() });
                let cues: Option<Vec<Cue>> = flags.into_iter().map(flagged).collect();
                self.editor.update_all(cues.ok_or(ShowError::CueNotFound)?);
            }
            EditOp::LockShowMode { locked } => self.editor.change(|s| s.show_mode_locked = locked),
            EditOp::RevertToSaved => {
                if self.editor.is_edited() {
                    let saved = self.editor.saved().clone();
                    self.editor.change(|s| *s = Show { show_mode_locked: s.show_mode_locked, ..saved });
                }
            }
            EditOp::Nudge { cues, volume_db, pan, rate } => {
                let show = self.editor.show();
                let playing = |playlist| self.runner.playing_item(playlist);
                let mut moved = Vec::new();
                for cue in cues {
                    let Some(before) = show.cue(cue) else { return Err(ShowError::CueNotFound.into()) };
                    let mut after = before.clone();
                    nudge(&mut after, show.level_limits, Nudge { volume_db, pan, rate }, &playing);
                    if after != *before {
                        moved.push(after);
                    }
                }
                // Nothing to move (other kinds of cues, or at a limit already): no undo step.
                if !moved.is_empty() {
                    self.editor.update_all(moved);
                }
            }
            EditOp::Delete { ids } => self.editor.delete(&ids),
            EditOp::Move { ids, to } => {
                self.editor.move_to(&ids, to);
            }
            EditOp::MoveInto { ids, group, to } => {
                self.editor.move_into(&ids, group, to)?;
            }
            EditOp::Duplicate { id, linked } => match self.duplicate_button(id, linked) {
                Some(done) => done?,
                None => {
                    self.editor.duplicate(id, linked);
                }
            },
            EditOp::LinkCues { source, ids } => self.editor.link(source, &ids)?,
            EditOp::UnlinkCues { ids } => self.editor.unlink(&ids),
            EditOp::Copy { ids } => {
                self.copy(&ids)?;
                return Ok(());
            }
            EditOp::Cut { ids } => {
                self.copy(&ids)?;
                self.editor.delete(&ids);
            }
            EditOp::Paste { after, linked } => self.paste(after, linked)?,
            EditOp::PasteReplace { ids, swap } => self.paste_replace(&ids, swap)?,
            EditOp::PasteInto { group, index, linked } => self.paste_at(group, index, linked)?,
            EditOp::DuplicateInto { ids, group, index, linked } => {
                let copies = self.copies(&ids)?;
                self.insert_copies(copies, group, Some(index), linked)?;
            }
            EditOp::Relink { dir, copy_outside } => {
                if self.search.is_some() {
                    return Err(AppError::SearchRunning.into());
                }
                let search = jobs::search(self.editor.show().clone(), self.file.media_dir(), dir);
                self.search = Some((search, copy_outside));
                return Ok(());
            }
            EditOp::Renumber => self.editor.renumber(),
            EditOp::Group { ids } => {
                self.editor.group(&ids)?;
            }
            EditOp::Ungroup { ids } => {
                self.editor.ungroup(&ids);
            }
            EditOp::Undo => {
                self.editor.undo();
            }
            EditOp::Redo => {
                self.editor.redo();
            }
        }
        // Files already measured (used by other cues too) at once.
        self.run_auto_normalize();
        // The runner learns about copies before it sees their cues.
        self.start_copies();
        self.show_changed();
        self.enforce_show_mode_lock(notices);
        Ok(())
    }

    /// A cue while it is being edited (a slider being dragged): running
    /// cues follow it, but the show and its history only change with the
    /// `UpdateCue` that ends the edit.
    pub fn live_cue(&mut self, cue: Cue) {
        if !self.settings.show_mode {
            self.runner.live_edit(cue);
        }
    }

    pub fn close_check(&self, now: Instant) -> CloseCheck {
        let state = self.runner.state(now);
        CloseCheck {
            show_mode: self.settings.show_mode,
            show_mode_locked: self.editor.show().show_mode_locked,
            dirty: self.editor.is_dirty(),
            running: state.active.len() + state.waiting.len() + state.gaps.len(),
            imports: self.copies.len(),
        }
    }

    /// The media folder, resolved.
    pub fn media_dir(&self) -> PathBuf {
        self.file.media_dir()
    }

    /// The show as edited.
    /// The show file.
    pub fn path(&self) -> &Path {
        &self.file.path
    }

    pub fn show(&self) -> &Show {
        self.editor.show()
    }

    pub fn view(&self) -> ShowView {
        let show = self.editor.show();
        let cue_info = show.all().into_iter().filter_map(|c| Some((c.id, self.cue_info(c)?))).collect();
        ShowView {
            path: self.file.path.clone(),
            name: show.name.clone(),
            media_dir_exists: self.media_dir_exists,
            media_dir: self.file.media_dir(),
            show: show.clone(),
            dirty: self.editor.is_dirty(),
            can_undo: self.editor.can_undo(),
            can_redo: self.editor.can_redo(),
            can_paste: !self.clipboard.is_empty(),
            audio: self.output.info().clone(),
            audio_frames: self.output.callback_frames(),
            audio_error: self.audio_error.as_ref().map(AudioError::detail),
            audio_lost: self.output.lost(),
            keep_alive: self.keep_alive.state().clone(),
            settings: self.settings.clone(),
            cue_info,
            recovery: self
                .recovery
                .as_ref()
                .map(|(_, at)| at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)),
            osc: OscView { packets: self.osc_in.view(), text: self.osc_text_in.view() },
            preview: PreviewView {
                device: self.preview_output.as_ref().map(|o| o.info().device.clone()),
                error: self.preview_error.clone(),
                lost: self.preview_output.as_ref().and_then(AudioOutput::lost),
            },
            midi: MidiView {
                port: self.midi.as_ref().map(|midi| midi.name().to_owned()),
                error: self.midi_error.clone(),
                learning: self.learning,
                out: self.midi_out_name.clone(),
                out_error: self.midi_out_error.clone(),
            },
            fixed_keys: keys::fixed_keys(),
            default_keys: keys::default_keys(),
        }
    }

    fn cue_info(&self, cue: &Cue) -> Option<CueInfo> {
        let (target_missing, repeat_blocked) = (target_missing(self.editor.show(), cue), repeat_blocked(cue));
        let mut info = self.media_info(cue);
        let problems = self.problems(cue);
        if target_missing || repeat_blocked || !problems.is_empty() {
            let info = info.get_or_insert_default();
            (info.target_missing, info.repeat_blocked, info.problems) =
                (target_missing, repeat_blocked, problems);
        }
        if let Some(reference) = &cue.preset {
            info.get_or_insert_default().preset = Some(self.preset_state(cue, reference));
        }
        info
    }

    fn preset_state(&self, cue: &Cue, reference: &PresetRef) -> PresetState {
        let Some(lib) = self.libraries.library(reference.library) else {
            return PresetState::Missing;
        };
        let Some(preset) = lib.preset(&reference.preset) else {
            return PresetState::Missing;
        };
        let (library, title) = (lib.name.clone(), jq_library::title_text(preset, &reference.params));
        match self.made_from(self.editor.show(), reference, None, false) {
            Ok((made, _)) => PresetState::Linked {
                library,
                title,
                modified: jq_library::diff(cue, &made, &jq_library::titles(preset, &reference.params)),
                update: (preset.revision > reference.revision).then_some(preset.revision),
            },
            Err(Error::App(AppError::Preset { error })) => PresetState::Broken { library, title, error },
            Err(_) => PresetState::Missing,
        }
    }

    /// The cue `reference`'s preset makes now (with `params`, default: the
    /// ones it was made with), its OSC devices those of `show` made from the
    /// library's templates. With `add`, devices the show lacks come back to
    /// be added; without, such a device stays unset. Live cues play the show's
    /// only input; those that are there already keep theirs ([`jq_library::apply`]).
    fn made_from(
        &self,
        show: &Show,
        reference: &PresetRef,
        params: Option<&BTreeMap<String, ParamValue>>,
        add: bool,
    ) -> Result<(Cue, Vec<NetDevice>), Error> {
        let lib = self.libraries.library(reference.library).ok_or(AppError::LibraryNotFound)?;
        let preset = lib.preset(&reference.preset).ok_or(AppError::PresetNotFound)?;
        let lang = jq_i18n::language().code();
        let mut made = jq_library::instantiate(&lib, preset, params.unwrap_or(&reference.params), lang)
            .map_err(|error| AppError::Preset { error })?;
        take_only_input(show, &mut made);
        let added = preset_devices(show, &lib, &mut made, add);
        Ok((made, added))
    }

    fn problems(&self, cue: &Cue) -> Vec<Problem> {
        let show = self.editor.show();
        let mut problems: Vec<Problem> = check_values(cue, show).into_iter().map(Problem::Value).collect();
        let mut more = Vec::new();
        more.extend(trigger_problems(show, &self.settings, cue));
        more.extend(target_problems(show, cue));
        let duration = |file: &String| self.media.get(file).and_then(|m| m.duration);
        more.extend(start_from_problems(show, cue, duration));
        more.extend(position_problems(show, cue, duration));
        if let CueKind::Live(live) = &cue.kind
            && let Some(why) = self.runner.input_problem(&live.input)
            // (Those are among the values.)
            && !matches!(why, InputProblem::NotInShow | InputProblem::BeyondLimit)
        {
            more.push(CueProblem::Input { input: show.input_name(&live.input).to_owned(), why });
        }
        // A group's files are its cues' (which report them).
        let files = if matches!(cue.kind, CueKind::Group(_)) { Vec::new() } else { cue.media_files() };
        for (i, file) in files.iter().enumerate() {
            if let Some(reason) = self.media.get(*file).and_then(|m| m.unreadable.as_ref()) {
                let item = matches!(cue.kind, CueKind::Playlist(_)).then_some(i + 1);
                more.push(CueProblem::FileUnreadable { item, reason: reason.clone() });
            }
        }
        problems.extend(more.into_iter().map(Problem::Cue));
        problems
    }

    fn media_info(&self, cue: &Cue) -> Option<CueInfo> {
        let issue = self.issues.iter().find(|i| match i {
            MediaIssue::Missing { cue: id, .. } | MediaIssue::CaseMismatch { cue: id, .. } => *id == cue.id,
        });
        // A file being copied in is not missing, only not there yet.
        let importing = |f: &String| self.copies.iter().any(|c| &c.stored == f);
        let probing = |f: &String| self.media.get(f).is_some_and(|m| m.probing);
        let missing_in = |ids: &[CueId]| {
            self.issues.iter().any(
                |i| matches!(i, MediaIssue::Missing { cue: id, stored } if ids.contains(id) && !importing(stored)),
            )
        };
        let missing = missing_in(&[cue.id]);
        let case_mismatch = match issue {
            Some(MediaIssue::CaseMismatch { actual, .. }) => Some(actual.clone()),
            _ => None,
        };
        if let CueKind::Group(_) = &cue.kind {
            // Shows whether anything inside lacks its file.
            return Some(CueInfo { missing: missing_in(&cue.descendants()), ..CueInfo::default() });
        }
        if let CueKind::Playlist(p) = &cue.kind {
            let limits = self.editor.show().level_limits;
            let items: Vec<SoundCue> = (0..p.items.len()).filter_map(|i| p.item(i)).collect();
            // All items, each from its start to its end (in its cue time) at
            // its rate, plus the gaps between them (real time); endless when
            // repeating.
            let total = items
                .iter()
                .map(|item| {
                    let d = item.cue_length(self.media.get(&item.file).and_then(|m| m.duration)?);
                    Some(
                        (item.end.unwrap_or(d).min(d) - item.start.max(0.0)).max(0.0)
                            / item.speed.factors().0,
                    )
                })
                .sum::<Option<f64>>();
            let item_timing = items.iter().map(|item| self.timing(item)).collect();
            let item_durations =
                items.iter().map(|item| self.media.get(&item.file).and_then(|m| m.duration)).collect();
            let item_versions =
                items.iter().map(|item| self.media.get(&item.file).map_or(0, |m| m.version)).collect();
            let gaps = p.gap.max(0.0) * p.items.len().saturating_sub(1) as f64;
            let duration = total.filter(|_| !p.looping).map(|t| t + gaps);
            let missing_items = items
                .iter()
                .map(|SoundCue { file: f, .. }| {
                    !importing(f)
                        && self.issues.iter().any(
                            |i| matches!(i, MediaIssue::Missing { cue: id, stored } if *id == cue.id && stored == f),
                        )
                })
                .collect();
            return Some(CueInfo {
                duration,
                missing,
                missing_items,
                item_timing,
                item_durations,
                item_versions,
                case_mismatch,
                probing: items.iter().any(|item| probing(&item.file)),
                importing: items.iter().any(|item| importing(&item.file)),
                // An item's loudest part plays that much above its level.
                level_capped: items.iter().any(|item| {
                    limits.caps(item.volume_db, item.normalize_db.unwrap_or(0.0) + item.loudest_part_db())
                }),
                level_silenced: limits.silences(p.volume_db),
                loudness: items.iter().map(|item| self.file_loudness(&item.file)).collect(),
                measuring: items.iter().any(|item| self.media.get(&item.file).is_some_and(|m| m.measuring)),
                normalize_stale: items.iter().any(|item| self.normalize_stale(item)),
                ..CueInfo::default()
            });
        }
        if let CueKind::Live(live) = &cue.kind {
            let limits = self.editor.show().level_limits;
            return Some(CueInfo {
                duration: live.length(),
                level_capped: limits.caps(live.volume_db, 0.0),
                level_silenced: limits.silences(live.volume_db),
                ..CueInfo::default()
            });
        }
        let CueKind::Sound(s) = &cue.kind else { return None };
        let file = self.media.get(&s.file);
        let file_duration = file.and_then(|f| f.duration);
        let cue_length = file_duration.map(|d| s.cue_length(d));
        let duration = cue_length.and_then(|d| {
            // Real time at the cue's rate; the gap between passes is cue time too.
            let file_range = (s.end.unwrap_or(d).min(d) - s.start).max(0.0);
            let rate = s.speed.factors().0;
            let range = file_range / rate;
            match s.loop_mode {
                // Vamps last until left.
                _ if !s.vamps.is_empty() => None,
                Repeat::Off => Some(range),
                Repeat::Times(n) => {
                    Some(range + (file_range + s.pass_gap(file_range)) / rate * (n.max(1) - 1) as f64)
                }
                Repeat::Forever => None,
            }
        });
        let timing = self.timing(s);
        Some(CueInfo {
            file_duration,
            cue_length,
            duration,
            missing,
            case_mismatch,
            file_version: file.map_or(0, |f| f.version),
            timing,
            probing: probing(&s.file),
            importing: importing(&s.file),
            // Its loudest part plays that much above the cue's level.
            level_capped: self
                .editor
                .show()
                .level_limits
                .caps(s.volume_db, s.normalize_db.unwrap_or(0.0) + s.loudest_part_db()),
            level_silenced: self.editor.show().level_limits.silences(s.volume_db),
            loudness: vec![self.file_loudness(&s.file)],
            measuring: file.is_some_and(|f| f.measuring),
            normalize_stale: self.normalize_stale(s),
            ..CueInfo::default()
        })
    }

    fn file_loudness(&self, stored: &str) -> Option<FileLoudness> {
        let loudness = self.media.get(stored)?.loudness?;
        let suggested_db = loudness.offset(self.editor.show().loudness_target, NORMALIZE_CEILING);
        Some(FileLoudness { lufs: loudness.lufs, peak_db: loudness.peak_db, suggested_db })
    }

    /// The stored offset of a sound cue (or playlist item) is off what its
    /// file needs now.
    fn normalize_stale(&self, s: &SoundCue) -> bool {
        let suggested = self.file_loudness(&s.file).and_then(|l| l.suggested_db);
        matches!((s.normalize_db, suggested), (Some(stored), Some(now)) if (stored - now).abs() > STALE_OFFSET)
    }

    /// Normalizes the cues `ids` (and a group's cues) from their files'
    /// measurements; with `only_new`, only files without an offset. Returns
    /// the number of files left out because they are not measured yet.
    fn normalize(&mut self, ids: &[CueId], only_new: bool) -> usize {
        let (changes, waiting) = normalization(self.editor.show(), ids, only_new, |f| self.file_offset(f));
        if !changes.is_empty() {
            self.editor.change(|show| set_offsets(show, &changes, only_new));
        }
        waiting
    }

    /// The offset normalizing a file needs (see [`normalization`]).
    fn file_offset(&self, stored: &str) -> Option<Option<f64>> {
        let loudness = self.media.get(stored)?.loudness?;
        Some(loudness.offset(self.editor.show().loudness_target, NORMALIZE_CEILING))
    }

    /// Has the lengths of files not seen yet read (with `report`, their timing
    /// issues reported then) and the watcher look at the show's files, all in
    /// the background: what is missing or changed comes in with
    /// [`Self::media_tick`].
    fn refresh_media(&mut self, report: bool) {
        let media = self.file.media_dir();
        self.issues = paths::media_issues(self.editor.show(), &self.states);
        let (mut files, mut watched) = (Vec::new(), Vec::new());
        for file in self.editor.show().roots().flat_map(Cue::media_files) {
            let path = paths::resolve(&media, file);
            match self.media.get_mut(file) {
                None => {
                    self.media.insert(file.clone(), MediaFile::new(report));
                    self.prober.request(file, path.clone(), 0);
                }
                Some(m) if self.watched.binary_search(&path).is_err() => m.returned = true,
                Some(_) => {}
            }
            files.push(file.clone());
            watched.push(path);
        }
        watched.sort();
        watched.dedup();
        if watched != self.watched || media != self.watched_dir {
            self.watcher.watch(media.clone(), files);
            (self.watched, self.watched_dir) = (watched, media);
        } else {
            self.watcher.rescan();
        }
    }

    /// Turns a picked file into a stored path. A file outside the media
    /// folder that is to be copied gets its name there right away; the copy
    /// is planned (see `start_copies`). Never reads a file. `None`: skipped.
    fn store_media(
        &mut self,
        path: &Path,
        import: &Import,
        notices: &mut Vec<Notice>,
    ) -> Result<Option<String>, Error> {
        let media = self.file.media_dir();
        let canonical = real_path(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let media_canonical = real_path(&media).unwrap_or(media.clone());
        if let Some(rel) = paths::relativize(&media_canonical, &canonical) {
            return Ok(Some(rel));
        }
        if !import.copy_outside {
            notices.push(Notice::OutsideShowFolder { path: path.display().to_string() });
            return Ok(Some(canonical.to_string_lossy().replace('\\', "/")));
        }
        let choice = import.on_clash.get(path).copied();
        let name = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::from(AppError::InvalidFileName))?;
        // Names of copies under way or planned are taken, too.
        let taken = |n: &str| {
            self.copies.iter().any(|c| c.stored == n) || self.planned.iter().any(|(_, _, s)| s == n)
        };
        match choice {
            Some(OnClash::Skip) => return Ok(None),
            Some(OnClash::UseExisting) if media.join(name).is_file() || taken(name) => {
                return Ok(Some(name.to_owned()));
            }
            _ => {}
        }
        let stored = paths::free_name(&media, name, taken);
        // A rename the operator chose needs no warning.
        if stored != name && choice != Some(OnClash::Rename) {
            notices.push(Notice::NameTaken { name: name.to_string(), stored: stored.clone() });
        }
        self.planned.push((canonical, paths::resolve(&media, &stored), stored.clone()));
        Ok(Some(stored))
    }

    /// `store_media` for every path, leaving out skipped ones.
    fn store_all(
        &mut self,
        paths: &[PathBuf],
        import: &Import,
        notices: &mut Vec<Notice>,
    ) -> Result<Vec<String>, Error> {
        let mut files = Vec::new();
        for path in paths {
            files.extend(self.store_media(path, import, notices)?);
        }
        Ok(files)
    }

    /// Copies of the cues, in list order, replace the clipboard.
    fn copy(&mut self, ids: &[CueId]) -> Result<(), Error> {
        self.clipboard = self.copies(ids)?;
        Ok(())
    }

    /// Copies of the cues, in list order, as the clipboard holds them.
    fn copies(&self, ids: &[CueId]) -> Result<Vec<Cue>, Error> {
        let cues: Vec<Cue> =
            self.editor.show().all().into_iter().filter(|c| ids.contains(&c.id)).cloned().collect();
        if cues.is_empty() {
            return Err(ShowError::CueNotFound.into());
        }
        Ok(cues)
    }

    fn paste(&mut self, after: Option<CueId>, linked: bool) -> Result<(), Error> {
        if self.clipboard.is_empty() {
            return Ok(());
        }
        if let Some(done) = after.and_then(|id| self.paste_on_board(id, linked)) {
            return done;
        }
        let show = self.editor.show();
        let (group, index) = match after {
            None => (None, None),
            Some(id) => {
                let list = show.siblings(id).ok_or_else(|| Error::from(ShowError::CueNotFound))?;
                let at = list.iter().position(|c| c.id == id).map(|i| i + 1);
                (show.parent(id).map(|g| g.id), at)
            }
        };
        self.paste_at(group, index, linked)
    }

    /// Deletes `ids` and pastes at the place of the first of them, one undo
    /// step; `swap` puts the deleted cues on the clipboard.
    fn paste_replace(&mut self, ids: &[CueId], swap: bool) -> Result<(), Error> {
        if self.clipboard.is_empty() || ids.is_empty() {
            return Ok(());
        }
        let show = self.editor.show();
        // The first in list order: a group comes before its cues, so the
        // place is never inside a group that goes too.
        let first = show
            .all()
            .into_iter()
            .find(|c| ids.contains(&c.id))
            .ok_or_else(|| Error::from(ShowError::CueNotFound))?
            .id;
        let index = show.siblings(first).and_then(|list| list.iter().position(|c| c.id == first));
        let group = show.parent(first).map(|g| g.id);
        let removed = self.copies(ids)?;
        if let Some(done) = self.replace_on_board(first, ids) {
            done?;
            if swap {
                self.clipboard = removed;
            }
            return Ok(());
        }
        self.editor.delete(ids);
        if let Err(e) = self.paste_at(group, index, false) {
            self.editor.revert();
            return Err(e);
        }
        self.editor.join_last();
        if swap {
            self.clipboard = removed;
        }
        Ok(())
    }

    /// Inserts the clipboard into the main list or `group`, at `index` (default: end).
    fn paste_at(&mut self, group: Option<CueId>, index: Option<usize>, linked: bool) -> Result<(), Error> {
        if self.clipboard.is_empty() {
            return Ok(());
        }
        self.insert_copies(self.clipboard.clone(), group, index, linked)
    }

    /// [`Session::paste_at`] of `new`, which are cues as they are or were in the show.
    fn insert_copies(
        &mut self,
        mut new: Vec<Cue>,
        group: Option<CueId>,
        index: Option<usize>,
        linked: bool,
    ) -> Result<(), Error> {
        let show = self.editor.show();
        if group.is_some() && new.iter().any(Cue::is_scene) {
            return Err(AppError::SceneMainOnly.into());
        }
        let taken: std::collections::HashSet<&str> =
            show.all().into_iter().map(|c| c.number.as_str()).collect();
        // Originals that get a link for their copies.
        let mut originals = Vec::new();
        for cue in &mut new {
            let original = show.cue(cue.id).filter(|o| linked && o.can_link());
            cue.renew_ids();
            cue.hotkey = None;
            cue.midi_trigger = None;
            if let Some(o) = original {
                let link = o.link.unwrap_or_default();
                cue.link = Some(link);
                originals.push((o.id, link));
            }
            if group.is_some() || taken.contains(cue.number.as_str()) {
                cue.number.clear();
            }
        }
        self.place_with(group, index, new, |s| {
            for (id, link) in originals {
                if let Some(c) = s.cue_mut(id) {
                    c.link = Some(link);
                }
            }
        })
    }

    /// Inserts new cues (one undo step) into the main list or a group, at
    /// `index` (default: end), numbering those without a number by
    /// [`new_numbers`] as the show's numbering reads them: between 2 and 3 as 2.5
    /// (decimal) or 2.1 (parts), at the end of group 7 as 7.3 … The numbered
    /// cues inside a group follow its new number, also if one of them has a
    /// number the show has already (see [`number_inside`]).
    fn place(&mut self, group: Option<CueId>, index: Option<usize>, new: Vec<Cue>) -> Result<(), Error> {
        self.place_with(group, index, new, |_| {})
    }

    /// [`Session::place`], with `also` applied in the same undo step.
    fn place_with(
        &mut self,
        group: Option<CueId>,
        index: Option<usize>,
        mut new: Vec<Cue>,
        also: impl FnOnce(&mut Show),
    ) -> Result<(), Error> {
        if let Some(place) = self.board_place.take() {
            return self.place_on_board(place, new, also);
        }
        let show = self.editor.show();
        if group.is_some() && new.iter().any(Cue::is_scene) {
            return Err(AppError::SceneMainOnly.into());
        }
        if !show.fits_in(group, &new) {
            return Err(AppError::NoGroupInGroup.into());
        }
        let (list, prefix) = match group {
            None => (&show.cues, String::new()),
            Some(g) => match show.cue(g) {
                Some(Cue { kind: CueKind::Group(gr), number, .. }) => {
                    (&gr.cues, if number.is_empty() { String::new() } else { format!("{number}.") })
                }
                _ => return Err(AppError::GroupNotFound.into()),
            },
        };
        let at = index.unwrap_or(list.len()).min(list.len());
        let mut taken: HashSet<&str> = show.all().into_iter().map(|c| c.number.as_str()).collect();
        taken.extend(new.iter().map(|c| c.number.as_str()));
        // Scene markers get no number.
        let unnumbered = |c: &Cue| c.number.is_empty() && !c.is_scene();
        let count = new.iter().filter(|c| unnumbered(c)).count();
        let numbers = new_numbers(list, &prefix, at, count, &taken, show.numbering);
        let mut renumbered = HashSet::new();
        for (cue, n) in new.iter_mut().filter(|c| unnumbered(c)).zip(numbers) {
            cue.number = n;
            renumbered.insert(cue.id);
        }
        let mut taken: HashSet<String> =
            show.all().into_iter().chain(&new).map(|c| c.number.clone()).filter(|n| !n.is_empty()).collect();
        for cue in &mut new {
            let inside = numbers_inside(cue);
            if renumbered.contains(&cue.id) || inside.iter().any(|n| taken.contains(n)) {
                number_inside(cue, list, at, &mut taken, show.numbering);
            } else {
                taken.extend(inside);
            }
        }
        self.editor.change(|s| {
            let list = match group {
                None => &mut s.cues,
                Some(g) => match s.cue_mut(g) {
                    Some(Cue { kind: CueKind::Group(gr), .. }) => &mut gr.cues,
                    _ => return,
                },
            };
            list.splice(at..at, new);
            also(s);
        });
        Ok(())
    }
}

/// The numbers of the cues inside group `cue` (none for any other cue).
fn numbers_inside(cue: &Cue) -> Vec<String> {
    with_inner([cue]).into_iter().skip(1).map(|c| c.number.clone()).filter(|n| !n.is_empty()).collect()
}

/// The stored paths the cues of `shows` and `clipboard` use, each once and
/// sorted (the undo history holds many copies of the same show).
fn media_in<'a>(shows: impl Iterator<Item = &'a Show>, clipboard: &'a [Cue]) -> Vec<String> {
    let cues = shows.flat_map(Show::roots).chain(clipboard);
    let files: std::collections::BTreeSet<&String> = cues.flat_map(Cue::media_files).collect();
    files.into_iter().cloned().collect()
}

/// The existing media folder `dir` as a show file in `show_dir` (a real path)
/// stores it.
pub(crate) fn stored_media_root(show_dir: &Path, dir: &Path) -> Result<String, Error> {
    let dir =
        real_path(dir).map_err(|e| Error::from(AppError::MediaDirUnreachable { error: e.to_string() }))?;
    if !dir.is_dir() {
        return Err(AppError::NotAFolder { path: dir.display().to_string() }.into());
    }
    paths::media_root(show_dir, &dir)
        .ok_or_else(|| AppError::MediaDirNotStorable { path: dir.display().to_string() }.into())
}

/// The sound and playlist cues among `cues` and inside them that play the file stored as `path`.
fn media_users<'a>(cues: impl IntoIterator<Item = &'a Cue>, path: &str) -> Vec<CueId> {
    let plays = |cue: &&Cue| {
        !matches!(cue.kind, CueKind::Group(_)) && cue.media_files().iter().any(|file| *file == path)
    };
    with_inner(cues).into_iter().filter(plays).map(|cue| cue.id).collect()
}

fn replace_media_path(cue: &mut Cue, old: &str, new: &str, auto_normalize: bool) {
    match &mut cue.kind {
        CueKind::Sound(sound) if sound.file == old => {
            sound.file = new.to_owned();
            if auto_normalize {
                sound.normalize_db = None;
            }
        }
        CueKind::Playlist(playlist) => {
            // The entries keep their overrides; the old file's offset does not fit.
            for item in playlist.items.iter_mut().filter(|item| item.file == old) {
                (item.file, item.normalize_db) = (new.to_owned(), None);
            }
        }
        CueKind::Group(group) => {
            for child in &mut group.cues {
                replace_media_path(child, old, new, auto_normalize);
            }
        }
        _ => {}
    }
}

/// Gives the runner a UDP socket for OSC cues.
fn attach_osc_out(runner: &mut Runner, notices: &mut Vec<Notice>) {
    match UdpOut::new() {
        Ok(out) => runner.set_osc_out(Box::new(out)),
        Err(e) => notices.push(Notice::OscSendUnavailable { error: e.to_string().into() }),
    }
}

/// Reads the messages out of what an OSC port received.
type Decode = fn(&[u8]) -> Vec<osc::Message>;

/// A port incoming OSC is received on, if one is set.
#[derive(Default)]
struct OscPort {
    listener: Option<OscListener>,
    /// Whom the listener takes OSC from (see [`OscListener::start`]).
    allowed: Option<Vec<SenderRange>>,
    /// The port that could not be opened, and why.
    error: Option<(u16, Detail)>,
}

impl OscPort {
    /// Whether it does not listen on `port` to `allowed` as set; one that failed is tried again.
    fn differs(&self, port: Option<u16>, allowed: &Option<Vec<SenderRange>>) -> bool {
        let listening = self.listener.as_ref().map(OscListener::port);
        self.error.is_some() || port != listening || (port.is_some() && *allowed != self.allowed)
    }

    /// Listens on `port`, the old one closed first; what comes in goes to the show thread.
    fn listen(
        &mut self,
        port: Option<u16>,
        allowed: Option<Vec<SenderRange>>,
        decode: Decode,
        tx: Sender<Request>,
        notices: &mut Vec<Notice>,
    ) {
        self.listener = None;
        self.allowed.clone_from(&allowed);
        let previous = self.error.take();
        let Some(port) = port else { return };
        let on_packet = move |packet: &[u8]| {
            let messages = decode(packet);
            if !messages.is_empty() {
                let _ = tx.send(Request::Osc(messages));
            }
        };
        match OscListener::start(port, allowed, on_packet) {
            Ok(listener) => self.listener = Some(listener),
            Err(e) => {
                let error = (port, Detail::text(e.to_string()));
                if is_new(previous.as_ref(), &error) {
                    notices.push(Notice::OscListenFailed { port, error: error.1.clone() });
                }
                self.error = Some(error);
            }
        }
    }

    fn view(&self) -> OscPortView {
        OscPortView { listening: self.listener.as_ref().map(OscListener::port), error: self.error.clone() }
    }
}

/// Whether a device's failure is worth a notice: not when it failed before
/// for the same reason. Every settings change (switching modes, say) tries a
/// failed device again; one still missing must not bring back the notice the
/// operator already saw (Settings keep showing the error). The error names
/// the device or port, so one set anew is told.
fn is_new<E: PartialEq>(previous: Option<&E>, error: &E) -> bool {
    previous != Some(error)
}

/// Whether applying settings opens the audio output again: always when the
/// audio settings `changed` (refused while cues run, `idle` false), and to
/// try a `failed` or lost device again only while nothing runs. Otherwise a
/// device that drops mid-show would block every other setting (show mode,
/// keep awake) until all cues are stopped; a lost one comes back by itself.
fn audio_reopen(changed: bool, failed: bool, idle: bool) -> Result<bool, Error> {
    if changed && !idle {
        return Err(AppError::AudioDeviceBusy.into());
    }
    Ok(changed || (failed && idle))
}

/// Opens the configured device, on ASIO with the driver's inputs if
/// `asio_inputs`; on failure a silent output takes its place and the error is
/// returned for display (and told unless it is `previous`, see [`is_new`]).
fn open_output(
    settings: &LocalSettings,
    asio_inputs: bool,
    previous: Option<&Detail>,
    notices: &mut Vec<Notice>,
) -> (AudioOutput, Controller, Option<AudioError>) {
    let spec = OutputSpec { asio_inputs, ..main_spec(settings) };
    match AudioOutput::open(&spec, MAX_VOICES) {
        Ok((output, controller)) => {
            output.set_keep_alive(settings.keep_alive());
            (output, controller, None)
        }
        Err(e) => {
            if is_new(previous, &e.detail()) {
                notices.push(Notice::AudioUnavailable { error: e.detail() });
            }
            let (output, controller) = AudioOutput::null(48_000, 2, MAX_VOICES);
            (output, controller, Some(e))
        }
    }
}

fn main_spec(settings: &LocalSettings) -> OutputSpec {
    OutputSpec {
        host: settings.host.clone(),
        device: settings.device.clone(),
        channels: settings.channels,
        min_channels: settings.needed_channels(),
        buffer_frames: settings.buffer_frames,
        ..Default::default()
    }
}

/// The separate preview device, if one is set.
fn preview_spec(settings: &LocalSettings, sample_rate: u32) -> Option<OutputSpec> {
    Some(OutputSpec {
        host: settings.host.clone(),
        device: Some(settings.preview_device.clone()?),
        sample_rate: Some(sample_rate),
        min_channels: u16::try_from(settings.preview_first_channel().saturating_add(2)).unwrap_or(u16::MAX),
        buffer_frames: settings.buffer_frames,
        ..Default::default()
    })
}

fn probe_of(output: &AudioOutput) -> DeviceProbe {
    DeviceProbe { name: output.info().device.clone(), max_channels: output.info().max_channels }
}

/// How far [`EditOp::Nudge`] moves.
#[derive(Clone, Copy)]
struct Nudge {
    volume_db: f64,
    pan: f64,
    rate: f64,
}

/// Whether `edit` puts cues into the list that were not there.
fn adds_cues(edit: Option<&command::Edit>) -> bool {
    use command::Edit;
    matches!(edit, Some(Edit::Duplicate { .. } | Edit::Paste { .. } | Edit::Replace { .. } | Edit::Group))
}

/// [`EditOp::Nudge`] on one cue: a sound, live or playlist cue changes, a group changes those inside it; others stay.
/// `playing` tells the item a playlist plays now.
fn nudge(cue: &mut Cue, limits: LevelLimits, by: Nudge, playing: &dyn Fn(CueId) -> Option<usize>) {
    let level = |db: &mut f64| {
        if by.volume_db != 0.0 {
            let to = (db.max(limits.min_db) + by.volume_db).min(limits.max_db);
            *db = if to <= limits.min_db { jq_show::SILENCE_DB } else { to };
        }
    };
    let pan = |pan: &mut f64| *pan = (*pan + by.pan).clamp(-1.0, 1.0);
    let rate = |rate: &mut f64| *rate = (*rate + by.rate).clamp(jq_show::RATE_MIN, jq_show::RATE_MAX);
    match &mut cue.kind {
        CueKind::Sound(s) => {
            level(&mut s.volume_db);
            pan(&mut s.pan);
            rate(&mut s.speed.rate);
        }
        CueKind::Live(l) => {
            level(&mut l.volume_db);
            pan(&mut l.pan);
        }
        CueKind::Playlist(p) => {
            level(&mut p.volume_db);
            let item = playing(cue.id).and_then(|index| p.items.get_mut(index));
            let (own_pan, own_rate) =
                item.map_or((None, None), |item| (item.overrides.pan.as_mut(), item.overrides.rate.as_mut()));
            pan(own_pan.unwrap_or(&mut p.pan));
            rate(own_rate.unwrap_or(&mut p.speed.rate));
        }
        CueKind::Group(g) => g.cues.iter_mut().for_each(|c| nudge(c, limits, by, playing)),
        _ => {}
    }
}

/// The offsets to set when normalizing the cues `ids` (and a group's
/// cues): (cue, stored file, dB) where it differs from the stored one, and
/// how many files are not measured yet. `offset` gives a file's offset;
/// `None` = not measured, `Some(None)` = silent (left as it is). With
/// `only_new`, files that have an offset are left as they are.
fn normalization(
    show: &Show,
    ids: &[CueId],
    only_new: bool,
    offset: impl Fn(&str) -> Option<Option<f64>>,
) -> (Vec<(CueId, String, f64)>, usize) {
    let mut cues: Vec<&Cue> = Vec::new();
    for cue in ids.iter().filter_map(|&id| show.cue(id)) {
        for c in std::iter::once(cue).chain(cue.descendants().into_iter().filter_map(|d| show.cue(d))) {
            if !cues.iter().any(|known| known.id == c.id) {
                cues.push(c);
            }
        }
    }
    let (mut changes, mut waiting) = (Vec::new(), 0);
    for cue in cues {
        let files: Vec<(&String, Option<f64>)> = match &cue.kind {
            CueKind::Sound(s) => vec![(&s.file, s.normalize_db)],
            CueKind::Playlist(p) => p.items.iter().map(|item| (&item.file, item.normalize_db)).collect(),
            _ => continue,
        };
        for (file, stored) in files {
            if only_new && stored.is_some() {
                continue;
            }
            match offset(file) {
                None => waiting += 1,
                Some(Some(db)) if Some(db) != stored => changes.push((cue.id, file.clone(), db)),
                Some(_) => {}
            }
        }
    }
    (changes, waiting)
}

/// Sets the offsets `changes` (from [`normalization`]) where the cue still
/// uses that file; with `only_new`, only where it has none yet. Linked
/// cues follow.
fn set_offsets(show: &mut Show, changes: &[(CueId, String, f64)], only_new: bool) {
    let wanted = |stored: Option<f64>| !only_new || stored.is_none();
    for (id, file, db) in changes {
        let changed = match show.cue_mut(*id).map(|c| &mut c.kind) {
            Some(CueKind::Sound(s)) if &s.file == file && wanted(s.normalize_db) => {
                s.normalize_db = Some(*db);
                true
            }
            Some(CueKind::Playlist(p)) => {
                let mut changed = false;
                for item in p.items.iter_mut().filter(|item| &item.file == file && wanted(item.normalize_db))
                {
                    item.normalize_db = Some(*db);
                    changed = true;
                }
                changed
            }
            _ => false,
        };
        if changed {
            show.spread_link(*id);
        }
    }
}

/// Gives the live cues in `cue` (made from a preset, which names no input) the show's only one, as a new live cue gets.
fn take_only_input(show: &Show, cue: &mut Cue) {
    cue.change_live(&mut |live| live.input = show.only_input().to_owned());
}

/// Points the OSC cues in `cue` (made from a preset of `lib`, their devices
/// still the library's template ids) at the show's devices made from those
/// templates. With `add`, a device is made for each template the show has
/// none for yet, without an address, and returned to be added.
fn preset_devices(show: &Show, lib: &jq_library::Library, cue: &mut Cue, add: bool) -> Vec<NetDevice> {
    let mut added: Vec<NetDevice> = Vec::new();
    let mut map = HashMap::new();
    for template in jq_library::device_templates(cue) {
        let reference = DeviceTemplateRef { library: lib.id, device: template.clone() };
        let existing = show.devices.iter().find(|device| device.template.as_ref() == Some(&reference));
        let id = match (existing, lib.device(&template)) {
            (Some(device), _) => Some(device.id.clone()),
            (None, Some(made_from)) if add => {
                let taken = |id: &str| show.devices.iter().chain(&added).any(|device| device.id == id);
                let id = (1..)
                    .map(|number| if number == 1 { template.clone() } else { format!("{template}-{number}") })
                    .find(|id| !taken(id))
                    .expect("a free id");
                added.push(NetDevice {
                    id: id.clone(),
                    name: made_from.name.get(jq_i18n::language().code()).to_string(),
                    host: String::new(),
                    port: made_from.port,
                    template: Some(reference),
                });
                Some(id)
            }
            _ => None,
        };
        map.insert(template, id);
    }
    jq_library::map_devices(cue, &|template| map.get(template).cloned().flatten());
    added
}

/// The notices for devices a preset's cues added to the show.
fn devices_added(added: Vec<NetDevice>) -> impl Iterator<Item = Notice> {
    added.into_iter().map(|device| Notice::LibraryDeviceAdded { name: device.name, port: device.port })
}

/// Puts `cue` in the place of the cue with its id, keeping that one's link.
fn replace_keeping_link(show: &mut Show, cue: Cue) {
    if let Some(old) = show.cue_mut(cue.id) {
        let link = old.link;
        *old = cue;
        old.link = link;
    }
}

/// A new cue with a title.
fn titled(kind: CueKind, title: impl Into<String>) -> Cue {
    Cue { title: title.into(), ..Cue::new(kind) }
}

/// Title of a new control cue.
fn control_title(kind: ControlKind) -> String {
    match kind {
        ControlKind::StartStop => t!("session.control.start"),
        ControlKind::Pause => t!("session.control.pause"),
        ControlKind::Volume => t!("session.control.fade_out"),
        ControlKind::Pan => t!("session.control.pan"),
        ControlKind::Rate => t!("session.control.rate"),
        ControlKind::Position => t!("session.control.position"),
        ControlKind::ExitLoop => t!("session.control.exit_loop"),
        ControlKind::Reset => t!("session.control.reset"),
        ControlKind::Stopwatch => t!("session.control.stopwatch"),
    }
}

/// A file being copied into the media folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportState {
    /// Stored path, as the cues use it.
    pub file: String,
    /// 0…1; 0 while waiting for the copies before it.
    pub progress: f32,
}

#[cfg(test)]
pub(crate) mod tests {
    use jq_core::BusSide;
    use jq_show::{BoardPage, BusSend, Cell};

    use super::*;

    fn device(max_channels: Option<u16>) -> DeviceProbe {
        DeviceProbe { name: "AG08".into(), max_channels }
    }

    pub(super) fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jq-session-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A new show in `dir` with the settings file next to it.
    fn open_session(dir: &Path, writer: &Writer) -> Session {
        open_session_with(dir, writer, Libraries::bundled(), &mut Vec::new())
    }

    /// [`open_session`] with these cue libraries; `notices` as given on opening.
    fn open_session_with(
        dir: &Path,
        writer: &Writer,
        libraries: Libraries,
        notices: &mut Vec<Notice>,
    ) -> Session {
        open_session_on(dir, writer, libraries, Arc::new(FakeInputs::default()), notices)
    }

    /// [`open_session_with`], with these audio inputs.
    pub(super) fn open_session_on(
        dir: &Path,
        writer: &Writer,
        libraries: Libraries,
        inputs: Arc<dyn InputOpener>,
        notices: &mut Vec<Notice>,
    ) -> Session {
        let file = ShowFile::load(&dir.join("Show.jqshow"))
            .or_else(|_| ShowFile::create(dir, Show { name: "Show".into(), ..Show::default() }, false, true))
            .unwrap();
        let (midi_tx, _) = std::sync::mpsc::channel();
        let peaks = Arc::new(PeakCache::disabled());
        let libraries = Arc::new(libraries);
        Session::open(
            file,
            false,
            dir.join("settings.json"),
            peaks,
            writer.clone(),
            midi_tx,
            libraries,
            inputs,
            notices,
        )
    }

    /// Lets the saves under way end; `answer` is what the operator is told.
    fn saved(
        session: &mut Session,
        writer: &Writer,
        answer: &Receiver<Result<u64, Error>>,
    ) -> Result<(), Error> {
        writer.flush_all();
        for (reply, result) in session.collect_saves(&mut Vec::new()) {
            let _ = reply.send(result.map(|()| 1));
        }
        answer.try_recv().expect("an answer").map(|_| ())
    }

    /// A load at a time does not wait for the lengths read in the background: one still being read is read at once.
    #[test]
    fn a_load_reads_the_lengths_still_being_read() {
        let dir = tempdir("lengths");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let media = session.file.media_dir();
        std::fs::create_dir_all(&media).unwrap();
        let frames = crate::remote::render::RATE as usize / 2;
        let mut wav = crate::remote::render::wav_header(frames).to_vec();
        wav.resize(wav.len() + frames * 4, 0);
        std::fs::write(media.join("Half.wav"), wav).unwrap();
        session.media.insert("Half.wav".into(), MediaFile::new(false));
        let lengths = session.file_lengths();
        assert_eq!(lengths.get(&paths::resolve(&media, "Half.wav")), Some(&0.5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn save(session: &mut Session, writer: &Writer) -> Result<(), Error> {
        let (reply, answer) = mpsc::channel();
        session.save(reply);
        saved(session, writer, &answer)
    }

    fn save_as(session: &mut Session, writer: &Writer, prepared: Prepared) -> Result<(), Error> {
        let (reply, answer) = mpsc::channel();
        session.save_as(prepared, SaveAsOptions::default(), reply);
        saved(session, writer, &answer)
    }

    /// Collects background work until `done` (or too long).
    fn tick_until(session: &mut Session, notices: &mut Vec<Notice>, done: impl Fn(&Session) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(session) {
            assert!(Instant::now() < deadline, "nothing happened: {notices:?}");
            session.media_tick(notices);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Makes an edit and lets the autosave queue it.
    fn edit_and_autosave(session: &mut Session, name: &str) {
        session.rename(name).unwrap();
        let now = Instant::now();
        session.autosave_tick(now);
        session.autosave_tick(now + AUTOSAVE_DELAY * 2);
    }

    #[test]
    fn settings_are_written_in_the_background() {
        let dir = tempdir("settings");
        let (writer, notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let release = writer.hold();
        session.set_layout(Some(serde_json::json!({ "root": "cues" })));
        session.set_selection_mode(SelectionMode::PlayheadFollows);
        session.set_audio_dir(Some(dir.clone()));
        // The show thread went on without waiting for the disk.
        let path = dir.join("settings.json");
        assert_eq!(LocalSettings::load(&path, "x").unwrap().layout, None);
        drop(release);
        writer.flush_all();
        let saved = LocalSettings::load(&path, &session.file.show.id.to_string()).unwrap();
        assert_eq!(saved.layout, Some(serde_json::json!({ "root": "cues" })));
        assert_eq!(
            (saved.selection_mode, saved.audio_dir),
            (SelectionMode::PlayheadFollows, Some(dir.clone()))
        );
        assert!(notices.try_iter().next().is_none());

        // A failed write is reported, not lost silently.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        session.set_audio_dir(None);
        writer.flush_all();
        let failed: Vec<Notice> = notices.try_iter().collect();
        assert!(matches!(&failed[..], [Notice::SettingsNotSaved { .. }]), "{failed:?}");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn how_shows_are_created_is_remembered() {
        let dir = tempdir("remember");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let new_show = NewShowOptions { dir: Some(dir.clone()), create_media: false, ..Default::default() };
        let save_as = SaveAsOptions { create_folder: false, copy_media: false };
        session.remember_new_show(new_show.clone());
        session.remember_save_as(save_as);
        // Settings sent by the UI leave them alone.
        session.set_settings(LocalSettings::default(), &mut Vec::new()).unwrap();
        writer.flush_all();
        let saved = LocalSettings::load_general(&dir.join("settings.json")).unwrap();
        assert_eq!((saved.new_show, saved.save_as), (new_show, save_as));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unreadable_autosave_is_backed_up_before_it_is_overwritten() {
        let dir = tempdir("autosave-unreadable");
        let (writer, _notices) = Writer::spawn();
        drop(open_session(&dir, &writer));
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(dir.join("Show.jqshow.autosave"), "{ damaged").unwrap();
        let mut notices = Vec::new();
        let mut session = open_session_with(&dir, &writer, Libraries::bundled(), &mut notices);
        let backup = dir.join("Show.jqshow.autosave.bak");
        let shown = backup.display().to_string();
        assert!(
            notices
                .iter()
                .any(|n| matches!(n, Notice::AutosaveUnreadable { backup: Some(b), .. } if *b == shown)),
            "{notices:?}"
        );
        edit_and_autosave(&mut session, "Changed");
        writer.flush_all();
        assert!(session.file.load_autosave().unwrap().is_some(), "overwritten");
        assert_eq!(std::fs::read_to_string(backup).unwrap(), "{ damaged");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn level_limits_of_a_show_edited_by_hand_are_brought_into_range() {
        let dir = tempdir("limits");
        let (writer, _notices) = Writer::spawn();
        let show = |max_db, min_db| Show {
            name: "Show".into(),
            level_limits: LevelLimits { max_db, min_db },
            ..Show::default()
        };
        let path = dir.join("Show.jqshow");
        let open = |show: Show| {
            std::fs::create_dir_all(dir.join("media")).unwrap();
            ShowFile::new(path.clone(), show).save().unwrap();
            let mut notices = Vec::new();
            let session = open_session_with(&dir, &writer, Libraries::bundled(), &mut notices);
            let corrected = notices.iter().any(|n| matches!(n, Notice::LevelLimitsCorrected { .. }));
            (session, corrected)
        };
        let (mut session, corrected) = open(show(100.0, -60.0));
        let limits = LevelLimits { max_db: 24.0, min_db: -60.0 };
        assert_eq!((session.editor.show().level_limits, corrected), (limits, true));
        assert_eq!(session.runner.show().level_limits, limits);
        // So are those of a restored autosave.
        session.recovery = Some((show(3.0, 3.0), SystemTime::now()));
        let mut notices = Vec::new();
        session.recover(true, &mut notices);
        let limits = LevelLimits { max_db: 3.0, min_db: -3.0 };
        assert_eq!(session.editor.show().level_limits, limits);
        assert!(matches!(notices[..], [Notice::LevelLimitsCorrected { min_db: -3.0, max_db: 3.0 }]));
        assert!(session.check_level_limits(limits).is_ok(), "as the settings accept them");

        let (session, corrected) = open(show(24.0, -100.0));
        assert_eq!((session.editor.show().level_limits.max_db, corrected), (24.0, false));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_show_saved_as_has_its_own_id_and_machine_settings() {
        let dir = tempdir("save-as-id");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let old = session.file.show.id;
        session.settings.set_pair("main", 3);
        session.settings.osc_hosts.insert("desk".into(), "10.0.0.5:8000".into());
        session.save_settings();
        session.rename("Changed").unwrap();
        let prepared = Prepared {
            path: dir.join("Copy.jqshow"),
            media_root: "media".into(),
            created: None,
            copied: None,
            warnings: Vec::new(),
        };
        save_as(&mut session, &writer, prepared).unwrap();
        let new = session.editor.show().id;
        assert_ne!(new, old);
        assert_eq!(session.runner.show().id, new, "still the same show for a reopened device");
        assert_eq!(ShowFile::load(&dir.join("Copy.jqshow")).unwrap().show.id, new);
        assert_eq!(ShowFile::load(&dir.join("Show.jqshow")).unwrap().show.id, old);
        writer.flush_all();
        let of = |id: uuid::Uuid| LocalSettings::load(&dir.join("settings.json"), &id.to_string()).unwrap();
        assert_eq!((of(new).routing, of(new).osc_hosts), (of(old).routing, of(old).osc_hosts));
        assert_eq!(of(new).pair_of("main"), Some(3));

        // From now on each has its own.
        session.settings.set_pair("main", 5);
        session.save_settings();
        writer.flush_all();
        assert_eq!((of(new).pair_of("main"), of(old).pair_of("main")), (Some(5), Some(3)));
        // An undo does not bring the old show's id back.
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(session.editor.show().id, new);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Saving directly in a folder the operator chose: if it is refused, only
    /// what was made for the new show goes, never the folder.
    #[test]
    fn a_refused_save_as_leaves_the_chosen_folder_alone() {
        let dir = tempdir("save-as-refused");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let target = dir.join("Other");
        std::fs::create_dir_all(target.join("media")).unwrap();
        std::fs::write(target.join("notes.txt"), b"x").unwrap();
        let prepared = || Prepared {
            path: target.join("Copy.jqshow"),
            media_root: "media".into(),
            created: Some(target.join("media")),
            copied: Some(Vec::new()),
            warnings: Vec::new(),
        };
        session.settings.show_mode = true;
        assert!(save_as(&mut session, &writer, prepared()).is_err());
        assert!(!target.join("media").exists());
        assert!(target.join("notes.txt").is_file());

        session.settings.show_mode = false;
        std::fs::create_dir(target.join("media")).unwrap();
        save_as(&mut session, &writer, prepared()).unwrap();
        assert_eq!(session.file.path, target.join("Copy.jqshow"));
        assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Copy");
        assert!(target.join("notes.txt").is_file());
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unplugged_device_keeps_its_name() {
        let dir = tempdir("device-names");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let id = "wasapi:{0.0.0.00000000}.{1234}".to_string();
        session.output = AudioOutput::null(48_000, 2, 1).0;
        session.audio_error = None;
        session.settings.device = Some(id.clone());
        session.remember_device_names();
        let name = session.output.info().device.clone();
        assert_eq!(session.settings.device_names, BTreeMap::from([(id.clone(), name.clone())]));

        // Not open (unplugged): the last known name stays, and is saved.
        session.audio_error = Some(AudioError::DeviceNotFound(id.clone()));
        session.remember_device_names();
        assert_eq!(session.settings.device_names, BTreeMap::from([(id.clone(), name.clone())]));
        writer.flush_all();
        let saved = LocalSettings::load(&dir.join("settings.json"), "x").unwrap();
        assert_eq!(saved.device_names, BTreeMap::from([(id, name)]));

        // A device no longer set is forgotten; settings never set the names.
        session.settings.device = Some("other".into());
        session.remember_device_names();
        assert!(session.settings.device_names.is_empty());
        session.audio_error = None;
        let mut settings = session.settings.clone();
        settings.device_names.insert("x".into(), "y".into());
        session.set_settings(settings, &mut Vec::new()).ok();
        assert!(!session.settings.device_names.contains_key("x"));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_device_failing_again_is_not_told_again() {
        let dir = tempdir("failing-again");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        session.output = AudioOutput::null(48_000, 2, 1).0;
        session.audio_error = None;
        let busy = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        let failures = |notices: &[Notice]| {
            notices
                .iter()
                .filter(|n| matches!(n, Notice::MidiInFailed { .. } | Notice::OscListenFailed { .. }))
                .count()
        };
        let mut notices = Vec::new();
        let settings = LocalSettings {
            midi_port: Some("no such port".into()),
            osc_listen: Some(port),
            ..session.settings.clone()
        };
        session.set_settings(settings, &mut notices).unwrap();
        assert_eq!(failures(&notices), 2, "{notices:?}");

        // Switching modes tries both again, quietly.
        for show_mode in [true, false] {
            let mut notices = Vec::new();
            let settings = LocalSettings { show_mode, ..session.settings.clone() };
            session.set_settings(settings, &mut notices).unwrap();
            assert_eq!(failures(&notices), 0, "{notices:?}");
            assert!(session.midi_error.is_some() && session.osc_in.error.is_some());
        }

        // Another port failing for the same reason is told.
        let other = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        let mut notices = Vec::new();
        let port = other.local_addr().unwrap().port();
        let settings = LocalSettings { osc_listen: Some(port), ..session.settings.clone() };
        session.set_settings(settings, &mut notices).unwrap();
        assert!(
            matches!(&notices[..], [Notice::OscListenFailed { port: p, .. }] if *p == port),
            "{notices:?}"
        );
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn osc_is_received_as_packets_and_as_text_on_ports_of_their_own() {
        let dir = tempdir("osc-ports");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        session.output = AudioOutput::null(48_000, 2, 1).0;
        session.audio_error = None;
        let (tx, received) = mpsc::channel();
        session.midi_tx = tx;
        // Two ports that are free.
        let ports = {
            let free = || std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
            [free(), free()].map(|socket| socket.local_addr().unwrap().port())
        };
        let packet = osc::encode(&jq_show::OscMessage { address: "/panic".into(), args: vec![] }).unwrap();
        let out = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let next = || match received.recv_timeout(Duration::from_secs(60)) {
            Ok(Request::Osc(messages)) => messages,
            _ => panic!("no OSC came in"),
        };
        // Then exchanged.
        for [packets, text] in [ports, [ports[1], ports[0]]] {
            let mut notices = Vec::new();
            let settings = LocalSettings {
                osc_listen: Some(packets),
                osc_text_listen: Some(text),
                ..session.settings.clone()
            };
            session.set_settings(settings, &mut notices).unwrap();
            assert!(notices.is_empty(), "{notices:?}");
            out.send_to(&packet, ("127.0.0.1", packets)).unwrap();
            assert_eq!(next(), [("/panic".to_owned(), vec![])]);
            out.send_to(b"/go\n/stop", ("127.0.0.1", text)).unwrap();
            assert_eq!(next(), [("/go".to_owned(), vec![]), ("/stop".to_owned(), vec![])]);
        }
        // One port cannot take both.
        let mut notices = Vec::new();
        let settings = LocalSettings { osc_listen: Some(ports[0]), ..session.settings.clone() };
        session.set_settings(settings, &mut notices).unwrap();
        assert!(
            matches!(&notices[..], [Notice::OscListenFailed { port, .. }] if *port == ports[0]),
            "{notices:?}"
        );
        assert_eq!(session.osc_text_in.view().listening, Some(ports[0]), "the other still listens");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_addresses_osc_may_come_from_take_effect_at_once() {
        let dir = tempdir("osc-senders");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        session.output = AudioOutput::null(48_000, 2, 1).0;
        session.audio_error = None;
        let port = std::net::UdpSocket::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port();
        let mut set = |allow_only: bool, allowed: &[&str]| {
            let settings = LocalSettings {
                osc_listen: Some(port),
                osc_allow_only: allow_only,
                osc_allowed: allowed.iter().map(|&entry| entry.into()).collect(),
                ..session.settings.clone()
            };
            let mut notices = Vec::new();
            let set = session.set_settings(settings, &mut notices);
            assert!(notices.is_empty(), "{notices:?}");
            assert_eq!(session.osc_in.view().listening, Some(port));
            set.map(|()| session.osc_in.allowed.clone())
        };
        assert_eq!(set(false, &["10.0.0.5"]), Ok(None));
        assert_eq!(set(true, &["10.0.0.5"]), Ok(Some(vec!["10.0.0.5".parse().unwrap()])));
        assert_eq!(
            set(true, &["10.0.0.5", "desk"]),
            Err(AppError::OscSender { entry: "desk".into() }.into())
        );
        assert_eq!(set(true, &[]), Ok(Some(vec![])));
        assert_eq!(set(false, &[]), Ok(None));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn routing_a_device_lacks_stays_silent_unless_set_now() {
        let dir = tempdir("missing-channels");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        session.output = AudioOutput::null(48_000, 2, 1).0;
        session.audio_error = None;
        // As after switching from a bigger device: the preview pair is gone.
        session.settings.channels = Some(2);
        session.settings.preview_channel = Some(3);
        let mut notices = Vec::new();
        let settings = LocalSettings { fade_all: 2.0, ..session.settings.clone() };
        assert!(session.set_settings(settings, &mut notices).is_ok());
        assert!(
            notices
                .iter()
                .any(|n| matches!(n, Notice::BusChannels { bus: None, missing, .. } if *missing == [3, 4])),
            "{notices:?}"
        );
        assert_eq!(session.settings.fade_all, 2.0);

        // Routing set now must exist.
        let settings = LocalSettings { preview_channel: Some(5), ..session.settings.clone() };
        assert!(session.set_settings(settings, &mut Vec::new()).is_err());
        assert_eq!(session.settings.preview_channel, Some(3));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_tried_preview_level_is_not_stored() {
        let dir = tempdir("preview-level");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let stored = || {
            writer.flush_all();
            LocalSettings::load_general(&dir.join("settings.json")).unwrap().preview_level
        };
        let at = |level: f64, session: &Session| LocalSettings {
            preview_level: level,
            ..session.settings.clone()
        };
        session.set_settings(at(-6.0, &session), &mut Vec::new()).unwrap();
        assert_eq!(stored(), -6.0);
        session.hear_preview_level(Some(-20.0));
        // Something else is stored meanwhile.
        session.set_audio_dir(Some(dir.clone()));
        assert_eq!((stored(), session.settings.preview_level), (-6.0, -6.0));
        for db in [12.5, -121.0, f64::NAN] {
            let refused = AppError::RouteLevel { min: SILENCE_DB, max: Route::MAX_DB };
            assert_eq!(session.set_settings(at(db, &session), &mut Vec::new()), Err(refused.into()));
        }
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_tried_matrix_is_not_stored() {
        use jq_core::OutputLevels;
        let dir = tempdir("output-levels");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let id = session.file.show.id.to_string();
        let stored = || {
            writer.flush_all();
            OutputMatrix::of(&LocalSettings::load(&dir.join("settings.json"), &id).unwrap())
        };
        let with = |levels: &OutputLevels, session: &Session| LocalSettings {
            output_levels: levels.clone(),
            ..session.settings.clone()
        };
        let set = OutputLevels { overall: -6.0, channels: [(2, -20.0)].into() };
        session.set_settings(with(&set, &session), &mut Vec::new()).unwrap();
        let before = stored();
        assert_eq!(before.levels, set);
        let levels = OutputLevels { overall: -30.0, ..set.clone() };
        let routing = [(Bus::MAIN.to_owned(), Vec::new())].into();
        session.hear_matrix(Some(OutputMatrix { routing, levels }));
        // Something else is stored meanwhile.
        session.set_audio_dir(Some(dir.clone()));
        assert_eq!(stored(), before);
        assert!(before.is_of(&session.settings));
        for db in [12.5, -121.0, f64::NAN] {
            let refused = AppError::RouteLevel { min: SILENCE_DB, max: Route::MAX_DB };
            for levels in [
                OutputLevels { overall: db, ..OutputLevels::default() },
                OutputLevels { overall: 0.0, channels: [(2, db)].into() },
            ] {
                let result = session.set_settings(with(&levels, &session), &mut Vec::new());
                assert_eq!(result, Err(refused.clone().into()));
            }
        }
        let none = OutputLevels { overall: 0.0, channels: [(0, 1.0)].into() };
        let result = session.set_settings(with(&none, &session), &mut Vec::new());
        assert_eq!(result, Err(AppError::ChannelsFromOne.into()));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn crosspoints_must_exist_when_they_are_set() {
        let dir = tempdir("crosspoints");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        session.output = AudioOutput::null(48_000, 2, 1).0;
        session.audio_error = None;
        session.settings.channels = Some(2);
        let mut set = |change: &dyn Fn(&mut LocalSettings)| {
            let mut settings = session.settings.clone();
            change(&mut settings);
            let mut notices = Vec::new();
            session.set_settings(settings, &mut notices)?;
            assert_eq!(session.runner.settings().routing, session.settings.routing);
            Ok::<_, Error>(notices)
        };
        let route = |channel, db| Route { side: BusSide::Left, channel, db };
        let main = |routes: Vec<Route>| {
            move |settings: &mut LocalSettings| {
                settings.routing.insert(Bus::MAIN.into(), routes.clone());
            }
        };
        assert_eq!(set(&main(vec![route(2, -6.0)])), Ok(vec![]));
        assert_eq!(set(&main(vec![route(1, 0.0), route(3, SILENCE_DB)])), Ok(vec![]), "silent, so not used");
        assert_eq!(set(&main(vec![])), Ok(vec![]), "nowhere, on purpose");
        let missing = |missing: &[usize]| AppError::ChannelsMissing {
            bus: Some("Main".into()),
            missing: missing.to_vec(),
            name: jq_audio::SILENT_DEVICE.into(),
            limit: 2,
            set: true,
        };
        assert_eq!(
            set(&main(vec![route(4, 0.0), route(1, 0.0), route(3, -20.0), route(4, 1.0)])),
            Err(missing(&[3, 4]).into())
        );
        assert_eq!(set(&main(vec![route(0, 0.0)])), Err(AppError::ChannelsFromOne.into()));
        for db in [12.5, -121.0, f64::NAN] {
            let refused = AppError::RouteLevel { min: SILENCE_DB, max: Route::MAX_DB };
            assert_eq!(set(&main(vec![route(1, db)])), Err(refused.into()), "{db}");
        }
        // Set for a bigger device: it stays, and what is silent is named.
        session.settings.routing.insert(Bus::MAIN.into(), vec![route(1, 0.0), route(8, 0.0)]);
        let mut notices = Vec::new();
        let settings = LocalSettings { fade_all: 2.0, ..session.settings.clone() };
        session.set_settings(settings, &mut notices).unwrap();
        let expected = Notice::BusChannels { bus: Some("Main".into()), missing: vec![8], channels: 2 };
        assert_eq!(notices, [expected]);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_explicit_save_comes_after_a_queued_autosave() {
        let dir = tempdir("save-order");
        let (writer, notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let autosave = session.file.autosave_path();
        let release = writer.hold();
        edit_and_autosave(&mut session, "Neu");
        assert!(!autosave.exists(), "queued, not written yet");
        // Queued behind the autosave, which it removes.
        let (reply, answer) = mpsc::channel();
        session.save(reply);
        drop(release);
        saved(&mut session, &writer, &answer).unwrap();
        assert!(!autosave.exists(), "the older autosave did not land after the save");
        assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Neu");
        assert!(!session.close_check(Instant::now()).dirty);

        // Leaving without saving removes an autosave still queued as well.
        edit_and_autosave(&mut session, "Verworfen");
        let (reply, gone) = mpsc::channel();
        session.discard_autosave(Some(reply));
        gone.recv().unwrap().unwrap();
        assert!(!autosave.exists());

        // Reopening reads back what is still queued: the autosave is offered.
        let release = writer.hold();
        edit_and_autosave(&mut session, "Absturz");
        drop(session);
        drop(release);
        let reopened = open_session(&dir, &writer);
        assert_eq!(reopened.recovery.as_ref().map(|(show, _)| show.name.as_str()), Some("Absturz"));
        assert!(notices.try_iter().next().is_none());
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn edits_while_a_save_is_under_way_stay_unsaved() {
        let dir = tempdir("save-edit");
        let (writer, notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let autosave = session.file.autosave_path();
        let release = writer.hold();
        session.rename("Saved").unwrap();
        let (reply, answer) = mpsc::channel();
        session.save(reply);
        assert!(session.collect_saves(&mut Vec::new()).is_empty() && answer.try_recv().is_err());
        assert!(session.editor.is_dirty(), "not saved before it is on disk");
        // Edited, and autosaved behind the save.
        edit_and_autosave(&mut session, "Newer");
        drop(release);
        saved(&mut session, &writer, &answer).unwrap();
        assert!(session.editor.is_dirty());
        assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Saved");
        let kept = std::fs::read_to_string(&autosave).unwrap();
        assert!(kept.contains("Newer"), "the save did not take the newer autosave with it: {kept}");
        // Back to what was written: nothing is unsaved.
        edit(&mut session, EditOp::Undo).unwrap();
        assert!(!session.editor.is_dirty());

        // Two saves in a row end in their order.
        let release = writer.hold();
        let ((first, one), (second, two)) = (mpsc::channel(), mpsc::channel());
        session.rename("First").unwrap();
        session.save(first);
        session.rename("Second").unwrap();
        session.save(second);
        drop(release);
        saved(&mut session, &writer, &one).unwrap();
        two.try_recv().unwrap().unwrap();
        assert_eq!(ShowFile::load(&session.file.path).unwrap().show.name, "Second");
        assert!(!session.editor.is_dirty() && !autosave.exists() && !session.is_saving());
        assert!(notices.try_iter().next().is_none());
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A show as 0.10 wrote it, and where the copy of it goes that is kept next to `Show.jqshow`.
    const OLD_SHOW: &str = include_str!("../../jq-show/src/migrate/fixtures/format-1.jqshow");
    const OLD_COPY: &str = "Show.format-1.jqshow.bak";

    /// The show files in `dir`: names and contents, without the media folder and the settings.
    fn show_files(dir: &Path) -> BTreeMap<String, String> {
        let files = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path());
        files
            .filter(|path| path.is_file() && !path.ends_with("settings.json"))
            .map(|path| {
                let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                (name, std::fs::read_to_string(path).unwrap())
            })
            .collect()
    }

    /// Opens [`OLD_SHOW`], converted, which is told and changes nothing on disk.
    fn open_old_show(dir: &Path, writer: &Writer) -> Session {
        let mut notices = Vec::new();
        let session = open_session_with(dir, writer, Libraries::bundled(), &mut notices);
        assert!(notices.contains(&Notice::ShowConverted), "{notices:?}");
        assert_eq!(show_files(dir)["Show.jqshow"], OLD_SHOW);
        assert!(session.view().dirty && session.close_check(Instant::now()).dirty, "counts as unsaved");
        session
    }

    #[test]
    fn a_converted_show_is_unsaved_until_a_save_that_keeps_the_original() {
        let dir = tempdir("converted");
        let (writer, notices) = Writer::spawn();
        std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
        let mut session = open_old_show(&dir, &writer);
        let now = Instant::now();
        session.autosave_tick(now);
        session.autosave_tick(now + AUTOSAVE_DELAY * 2);
        writer.flush_all();
        assert_eq!(show_files(&dir).len(), 1, "not edited, no autosave");

        // Whatever is undone, it is not what the file holds.
        session.rename("Edited").unwrap();
        edit(&mut session, EditOp::Undo).unwrap();
        assert!(session.editor.is_dirty() && !session.editor.is_edited());
        let revision = session.editor.revision();
        edit(&mut session, EditOp::RevertToSaved).unwrap();
        assert_eq!(session.editor.revision(), revision, "nothing to revert: no step");
        session.rename("Edited").unwrap();
        edit(&mut session, EditOp::RevertToSaved).unwrap();
        assert_eq!(session.editor.show().name, "Old show");
        assert!(session.editor.is_dirty());

        // Two saves in a row keep it once.
        let release = writer.hold();
        let ((first, one), (second, two)) = (mpsc::channel(), mpsc::channel());
        session.save(first);
        session.rename("Saved").unwrap();
        session.save(second);
        drop(release);
        saved(&mut session, &writer, &one).unwrap();
        two.try_recv().unwrap().unwrap();
        assert!(!session.editor.is_dirty() && session.file.converted.is_none());
        let files = show_files(&dir);
        assert_eq!(files.keys().collect::<Vec<_>>(), [OLD_COPY, "Show.jqshow"]);
        assert_eq!(files[OLD_COPY], OLD_SHOW);
        session.rename("Again").unwrap();
        save(&mut session, &writer).unwrap();
        assert_eq!(show_files(&dir).len(), 2);
        assert!(notices.try_iter().next().is_none());
        drop(session);

        let mut told = Vec::new();
        let session = open_session_with(&dir, &writer, Libraries::bundled(), &mut told);
        assert!(!told.contains(&Notice::ShowConverted) && !session.editor.is_dirty());
        assert_eq!(session.editor.show().name, "Again");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_converted_show_is_not_saved_without_a_copy_of_the_original() {
        let dir = tempdir("converted-refused");
        let (writer, _notices) = Writer::spawn();
        std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
        let mut session = open_old_show(&dir, &writer);
        // As long as names can be; that of the copy is too long.
        let path = dir.join(format!("{}.jqshow", "x".repeat(245)));
        std::fs::rename(dir.join("Show.jqshow"), &path).unwrap();
        session.file.path.clone_from(&path);
        let refused = save(&mut session, &writer);
        assert!(matches!(refused, Err(Error::Show(ShowError::OriginalNotKept { .. }))), "{refused:?}");
        assert!(session.editor.is_dirty() && session.file.converted.is_some());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), OLD_SHOW);
        assert_eq!(show_files(&dir).len(), 1);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_converted_show_saved_as_another_leaves_the_original_alone() {
        let dir = tempdir("converted-save-as");
        let (writer, _notices) = Writer::spawn();
        std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
        let mut session = open_old_show(&dir, &writer);
        let prepared = Prepared {
            path: dir.join("Copy.jqshow"),
            media_root: "media".into(),
            created: None,
            copied: None,
            warnings: Vec::new(),
        };
        save_as(&mut session, &writer, prepared).unwrap();
        assert!(!session.editor.is_dirty());
        save(&mut session, &writer).unwrap();
        let files = show_files(&dir);
        assert_eq!(files.keys().collect::<Vec<_>>(), ["Copy.jqshow", "Show.jqshow"]);
        assert_eq!(files["Show.jqshow"], OLD_SHOW);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_converted_show_is_recovered_from_an_autosave_of_either_format() {
        let dir = tempdir("converted-recover");
        let (writer, _notices) = Writer::spawn();
        std::fs::write(dir.join("Show.jqshow"), OLD_SHOW).unwrap();
        // File times can be coarse; make the autosaves clearly newer.
        std::thread::sleep(Duration::from_millis(20));
        let autosave = dir.join("Show.jqshow.autosave");
        std::fs::write(&autosave, OLD_SHOW.replace("Old show", "Crashed in 0.10")).unwrap();
        let mut session = open_old_show(&dir, &writer);
        session.recover(true, &mut Vec::new());
        assert_eq!(session.editor.show().name, "Crashed in 0.10");
        edit_and_autosave(&mut session, "Crashed again");
        drop(session);

        let mut session = open_old_show(&dir, &writer);
        assert!(std::fs::read_to_string(&autosave).unwrap().contains("\"version\": 7"));
        session.recover(true, &mut Vec::new());
        assert_eq!(session.editor.show().name, "Crashed again");
        edit(&mut session, EditOp::Undo).unwrap();
        assert!(session.editor.is_dirty(), "as opened, but not in the file");
        edit(&mut session, EditOp::Redo).unwrap();
        save(&mut session, &writer).unwrap();
        let files = show_files(&dir);
        assert_eq!(files.keys().collect::<Vec<_>>(), [OLD_COPY, "Show.jqshow"]);
        assert_eq!(files[OLD_COPY], OLD_SHOW);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_save_is_told_and_autosaved() {
        let dir = tempdir("save-failed");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let (path, autosave) = (session.file.path.clone(), session.file.autosave_path());
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        session.rename("Unsaved").unwrap();
        assert!(matches!(save(&mut session, &writer), Err(Error::Show(ShowError::FileIo { .. }))));
        assert!(session.editor.is_dirty());
        let now = Instant::now();
        session.autosave_tick(now);
        session.autosave_tick(now + AUTOSAVE_DELAY * 2);
        writer.flush_all();
        assert!(std::fs::read_to_string(&autosave).unwrap().contains("Unsaved"));

        // Told also if the show is left meanwhile.
        let release = writer.hold();
        let (reply, answer) = mpsc::channel();
        session.save(reply);
        drop(session);
        drop(release);
        assert!(answer.recv().unwrap().is_err());
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A cue started while the new show is written goes on in the old one: the media folder cannot change under it.
    #[test]
    fn a_go_during_save_as_is_not_held_up_and_the_old_show_stays() {
        let dir = tempdir("save-as-go");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let wait = add_wait(&mut session);
        add_wait(&mut session);
        let target = dir.join("Copy");
        let prepared = || {
            std::fs::create_dir_all(&target).unwrap();
            Prepared {
                path: target.join("Copy.jqshow"),
                media_root: "media".into(),
                created: Some(target.clone()),
                copied: None,
                warnings: Vec::new(),
            }
        };
        let release = writer.hold();
        let (reply, answer) = mpsc::channel();
        session.save_as(prepared(), SaveAsOptions::default(), reply);
        assert!(session.is_saving_as());
        session.runner.handle(jq_core::Action::SetPlayhead(wait), Instant::now());
        session.runner.handle(jq_core::Action::Go, Instant::now());
        drop(release);
        let result = saved(&mut session, &writer, &answer);
        assert!(matches!(result, Err(Error::App(AppError::SaveAsBusyCue))), "{result:?}");
        writer.flush_all();
        assert_eq!(session.file.path, dir.join("Show.jqshow"));
        assert!(!target.exists() && session.editor.is_dirty() && !session.is_saving());

        // Edits made meanwhile are unsaved in the new show.
        session.runner.handle(jq_core::Action::Panic, Instant::now());
        session.runner.tick(Instant::now() + Duration::from_secs(60));
        let release = writer.hold();
        let (reply, answer) = mpsc::channel();
        session.save_as(prepared(), SaveAsOptions::default(), reply);
        add_wait(&mut session);
        drop(release);
        saved(&mut session, &writer, &answer).unwrap();
        assert_eq!(session.file.path, target.join("Copy.jqshow"));
        assert_eq!(ShowFile::load(&session.file.path).unwrap().show.cues.len(), 2);
        assert!(session.editor.is_dirty());
        edit(&mut session, EditOp::Undo).unwrap();
        assert!(!session.editor.is_dirty());
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_edits_change_about_files_is_looked_up_in_the_background() {
        let dir = tempdir("background-check");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let media = dir.join("media");
        std::fs::write(media.join("Wind.wav"), b"x").unwrap();
        let mut ids = Vec::new();
        for file in ["Wind.wav", "gone.wav"] {
            let cue = Cue::new(CueKind::Sound(SoundCue::new(file)));
            ids.push(cue.id);
            session.editor.change(|show| show.cues.push(cue));
        }
        let mut notices = Vec::new();
        session.show_changed();
        let missing = |session: &Session| {
            let view = session.view();
            ids.iter().filter(|id| view.cue_info[id].missing).copied().collect::<Vec<_>>()
        };
        assert!(missing(&session).is_empty(), "not looked yet");
        tick_until(&mut session, &mut notices, |s| !missing(s).is_empty());
        assert_eq!(missing(&session), [ids[1]]);
        tick_until(&mut session, &mut notices, |s| s.media.values().all(|m| !m.probing));
        assert!(notices.is_empty(), "an edit is no change on disk: {notices:?}");

        // The folder going away and coming back.
        assert!(session.view().media_dir_exists);
        std::fs::remove_dir_all(&media).unwrap();
        tick_until(&mut session, &mut notices, |s| !s.view().media_dir_exists && missing(s).len() == 2);
        assert!(notices.contains(&Notice::FileNowMissing { file: "Wind.wav".into() }), "{notices:?}");
        std::fs::create_dir(&media).unwrap();
        std::fs::write(media.join("Wind.wav"), b"x").unwrap();
        tick_until(&mut session, &mut notices, |s| s.view().media_dir_exists && missing(s) == [ids[1]]);
        assert!(notices.contains(&Notice::FileBack { file: "Wind.wav".into() }), "{notices:?}");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_restored_autosave_brings_its_media_folder() {
        let dir = tempdir("recover-media");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let sounds = dir.join("sounds");
        std::fs::create_dir(&sounds).unwrap();
        std::fs::write(sounds.join("a.wav"), b"x").unwrap();
        session.set_media_dir(sounds.clone()).unwrap();
        let import = Import { copy_outside: false, ..Import::default() };
        let add = EditOp::AddSounds { paths: vec![sounds.join("a.wav")], index: None, import, group: None };
        edit(&mut session, add).unwrap();
        // File times can be coarse; make the autosave clearly newer.
        std::thread::sleep(Duration::from_millis(20));
        edit_and_autosave(&mut session, "Absturz");
        drop(session);

        let mut session = open_session(&dir, &writer);
        session.recover(true, &mut Vec::new());
        assert_eq!(session.media_dir(), sounds);
        assert!(session.issues.is_empty(), "its file is there: {:?}", session.issues);
        let cue = session.editor.show().cues[0].id;
        assert_eq!(session.runner.preview_sound(cue).unwrap().path, sounds.join("a.wav"), "playback too");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What is on disk still needs its files if saving the show without them
    /// failed.
    #[test]
    fn a_failed_save_keeps_the_saved_shows_files_in_use() {
        let dir = tempdir("failed-save");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let cue = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        let id = cue.id;
        session.editor.change(|show| show.cues.push(cue));
        save(&mut session, &writer).unwrap();
        edit(&mut session, EditOp::Delete { ids: vec![id] }).unwrap();
        let path = session.file.path.clone();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(save(&mut session, &writer).is_err());
        assert_eq!(session.file.show.cues.len(), 1, "as last saved");
        assert!(session.editor.is_dirty());
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn show_mode_ends_learning_a_cues_midi_control() {
        let dir = tempdir("learning");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let cue = add_wait(&mut session);
        session.learning = Some(LearnTarget::Cue { cue });
        session.set_show_mode(true, &mut Vec::new()).unwrap();
        assert_eq!(session.learning, None, "the next control pressed acts");
        // A global action can be learned in show mode too.
        session.learning = Some(LearnTarget::Action { action: ControlAction::Go });
        session.set_show_mode(false, &mut Vec::new()).unwrap();
        session.set_show_mode(true, &mut Vec::new()).unwrap();
        assert!(session.learning.is_some());
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn midi_on_the_selected_cue_goes_to_the_ui() {
        let dir = tempdir("midi-selected");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let note = jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 };
        midi::learn(&mut session.settings.midi, ControlAction::FadeCue, note);
        let mut for_ui = Vec::new();
        session.handle_midi(&[0x90, 60, 100], &mut Vec::new(), &mut for_ui);
        session.handle_midi(&[0x80, 60, 0], &mut Vec::new(), &mut for_ui);
        assert_eq!(for_ui, [ControlAction::FadeCue], "once, when pressed");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What a MIDI control or an OSC button started is released when it is let go of, whatever it is for by then.
    #[test]
    fn letting_go_releases_what_the_press_started() {
        let dir = tempdir("held");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let id = add_wait(&mut session);
        let note = jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 };
        let mut cue = session.editor.show().cue(id).unwrap().clone();
        (cue.release_trigger, cue.second_trigger, cue.midi_trigger) = (true, SecondTrigger::Stop, Some(note));
        edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue.clone()) }).unwrap();
        let links = BoardOp::AddLinks { page: None, cell: Cell::new(0, 0), cues: vec![id] };
        edit(&mut session, EditOp::Board(links)).unwrap();
        let midi = |session: &mut Session, message: [u8; 3]| {
            session.handle_midi(&message, &mut Vec::new(), &mut Vec::new());
            session.runner.running_roots()
        };
        assert_eq!(midi(&mut session, [0x90, 60, 100]), [id]);
        cue.midi_trigger = None;
        edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
        assert!(midi(&mut session, [0x80, 60, 0]).is_empty(), "though the note is no trigger any more");
        let press = |session: &mut Session, down: i32| {
            let messages = osc::decode_text(format!("/board/press/1/1 {down}").as_bytes());
            session.handle_osc(messages, &mut Vec::new(), &mut Vec::new());
            session.runner.running_roots()
        };
        assert_eq!(press(&mut session, 1), [id]);
        assert!(press(&mut session, 0).is_empty());
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Toggling the pause of several cues makes them alike, instead of swapping which of them is paused.
    #[test]
    fn toggling_the_pause_of_several_cues_makes_them_alike() {
        use jq_core::Action;
        let dir = tempdir("pause-alike");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let cues: Vec<CueId> = (0..2).map(|_| add_wait(&mut session)).collect();
        let now = Instant::now();
        cues.iter().for_each(|cue| session.act(Action::StartCue(*cue), now));
        session.act(Action::PauseCue(cues[0]), now);
        let toggle = |session: &mut Session| {
            session.act_all(cues.iter().map(|cue| Action::TogglePauseCue(*cue)).collect(), now);
            cues.iter().map(|cue| session.runner.toggling_pauses(&[*cue])).collect::<Vec<_>>()
        };
        assert_eq!(toggle(&mut session), [false, false], "one still ran: both paused");
        assert_eq!(toggle(&mut session), [true, true], "both resumed");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn osc_on_the_selected_cues_goes_to_the_ui_and_comes_back() {
        let dir = tempdir("osc-selected");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let cues: Vec<CueId> = (0..3).map(|_| add_wait(&mut session)).collect();
        let sent = |address: &str| vec![(address.to_owned(), Vec::new())];
        let (mut notices, mut for_ui) = (Vec::new(), Vec::new());
        session.handle_osc(sent("/cue/selected/start"), &mut notices, &mut for_ui);
        assert!(session.runner.running_roots().is_empty(), "not known here");
        let message = for_ui.pop().expect("left to the UI");
        let mut selected = vec![cues[0], cues[2]];
        session.osc_message(message, Some(&selected), &mut notices, &mut for_ui);
        let mut running = session.runner.running_roots();
        running.sort();
        selected.sort();
        assert_eq!(running, selected);
        session.handle_osc(sent("/cue/running/stop"), &mut notices, &mut for_ui);
        assert!(session.runner.running_roots().is_empty());
        assert!(for_ui.is_empty());
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Arming by OSC edits the show: several cues as one undo step, and nothing in show mode.
    #[test]
    fn osc_arms_and_disarms_cues() {
        let dir = tempdir("osc-armed");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let cues: Vec<CueId> = (0..2).map(|_| add_wait(&mut session)).collect();
        let toggle = |session: &mut Session| {
            let message = ("/cue/*/armed/toggle".to_owned(), Vec::new());
            session.handle_osc(vec![message], &mut Vec::new(), &mut Vec::new())
        };
        let disarmed = |session: &Session| {
            cues.iter().map(|&id| session.editor.show().cue(id).unwrap().disarmed).collect::<Vec<_>>()
        };
        assert!(toggle(&mut session));
        assert_eq!(disarmed(&session), [true, true]);
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(disarmed(&session), [false, false], "one step");
        let one = session.editor.show().cue(cues[1]).unwrap().clone();
        edit(&mut session, EditOp::UpdateCues { cues: vec![Cue { disarmed: true, ..one }] }).unwrap();
        assert!(toggle(&mut session));
        assert_eq!(disarmed(&session), [false, false], "where they differ all are armed");
        session.settings.show_mode = true;
        assert!(!toggle(&mut session));
        assert_eq!(disarmed(&session), [false, false]);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_file_copied_in_during_show_mode_is_locked_too() {
        let dir = tempdir("lock-copied");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let picked = dir.join("picked.wav");
        std::fs::write(&picked, b"x").unwrap();
        let import = Import { copy_outside: true, ..Import::default() };
        edit(&mut session, EditOp::AddSounds { paths: vec![picked], index: None, import, group: None })
            .unwrap();
        // Show mode as it began before the copy was there.
        session.settings.show_mode = true;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !session.copies.is_empty() {
            assert!(Instant::now() < deadline, "not copied in time");
            std::thread::sleep(Duration::from_millis(5));
            session.media_tick(&mut Vec::new());
        }
        let copied = session.media_dir().join("picked.wav");
        assert!(std::fs::write(&copied, b"y").is_err(), "held like the others");
        session.set_show_mode(false, &mut Vec::new()).unwrap();
        std::fs::write(&copied, b"y").unwrap();
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_files_found_during_show_mode_are_taken_once_it_ends() {
        let dir = tempdir("search-show-mode");
        let (writer, _notices) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let sounds = dir.join("sounds");
        std::fs::create_dir(&sounds).unwrap();
        std::fs::write(sounds.join("a.wav"), b"a").unwrap();
        session.editor.change(|show| show.cues.push(Cue::new(CueKind::Sound(SoundCue::new("gone/a.wav")))));
        let file = |session: &Session| match &session.editor.show().cues[0].kind {
            CueKind::Sound(s) => s.file.clone(),
            _ => unreachable!(),
        };
        let mut notices = Vec::new();
        session.edit(EditOp::Relink { dir: sounds, copy_outside: false }, &mut notices).unwrap();
        session.set_show_mode(true, &mut notices).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.searching() {
            assert!(Instant::now() < deadline);
            session.media_tick(&mut notices);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(file(&session), "gone/a.wav", "show mode changes no cue");
        session.set_show_mode(false, &mut notices).unwrap();
        assert!(file(&session).ends_with("sounds/a.wav"), "{}", file(&session));
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(file(&session), "gone/a.wav", "one undo step");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn scene_markers_stay_in_the_main_list_and_drop_what_plays() {
        let mut marker = Cue::new(CueKind::Scene(SceneCue {}));
        marker.follow = Follow::new(FollowWhen::Start);
        marker.pre_wait = 2.0;
        marker.hotkey = Some(Chord::new("KeyA", "a"));
        marker.repeat = Repeat::Forever;
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![marker.clone()], ..GroupCue::default() }));
        let show = Show { cues: vec![marker.clone()], ..Show::default() };
        let mut cue = marker.clone();
        check_scene(&show, &mut cue).unwrap();
        assert_eq!(
            (cue.follow, cue.pre_wait, cue.hotkey, cue.repeat),
            (Follow::default(), 0.0, None, Repeat::Off)
        );
        let show = Show { cues: vec![group], ..Show::default() };
        assert_eq!(check_scene(&show, &mut marker.clone()), Err(AppError::SceneMainOnly.into()));
    }

    #[test]
    fn relinking_media_path_replaces_all_cue_uses() {
        let quieter = jq_show::ItemOverrides { gain_db: -6.0, ..Default::default() };
        let sound =
            Cue::new(CueKind::Sound(SoundCue { normalize_db: Some(1.0), ..SoundCue::new("missing.wav") }));
        let mut list = PlaylistCue::new(vec!["missing.wav".into(), "missing.wav".into(), "other.wav".into()]);
        list.items.iter_mut().zip([2.0, 2.0, 3.0]).for_each(|(item, db)| item.normalize_db = Some(db));
        list.items[1].overrides = quieter;
        let playlist = Cue::new(CueKind::Playlist(list));
        let mut group = Cue::new(CueKind::Group(GroupCue {
            cues: vec![sound.clone(), playlist.clone()],
            ..GroupCue::default()
        }));

        assert_eq!(media_users([&group], "missing.wav"), [sound.id, playlist.id]);

        replace_media_path(&mut group, "missing.wav", "replacement.wav", true);
        let CueKind::Group(group) = group.kind else { panic!("expected group") };
        let CueKind::Sound(sound) = &group.cues[0].kind else { panic!("expected sound cue") };
        assert_eq!(sound.file, "replacement.wav");
        assert_eq!(sound.normalize_db, None);
        let CueKind::Playlist(playlist) = &group.cues[1].kind else { panic!("expected playlist cue") };
        let items: Vec<_> = playlist
            .items
            .iter()
            .map(|item| (item.file.as_str(), item.normalize_db, item.overrides))
            .collect();
        let none = jq_show::ItemOverrides::default();
        assert_eq!(
            items,
            [
                ("replacement.wav", None, none),
                ("replacement.wav", None, quieter),
                ("other.wav", Some(3.0), none)
            ],
            "the entries keep their overrides"
        );
    }

    #[test]
    fn triggers_are_checked_against_fixed_and_global_keys() {
        let settings = LocalSettings::default();
        let mut cue = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        let inner = Cue::new(CueKind::Sound(SoundCue::new("b.wav")));
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner.clone()], ..GroupCue::default() }));
        let show = Show { cues: vec![cue.clone(), group], ..Show::default() };
        let check = |mut cue: Cue| check_triggers(&show, &settings, &mut cue).map(|()| cue);

        cue.hotkey = Some(Chord::new("Space", " ").ctrl());
        assert!(check(cue.clone()).is_ok(), "Ctrl+Space is free");
        cue.hotkey = Some(Chord::new("Space", " "));
        assert_eq!(
            check(cue.clone()).unwrap_err(),
            AppError::HotkeyGlobal { key: Chord::new("Space", " "), action: ControlAction::Go }.into()
        );
        cue.hotkey = Some(Chord::new("KeyY", "z").ctrl());
        assert!(check(cue.clone()).is_err(), "Ctrl+Z (QWERTZ) undoes");
        cue.hotkey = Some(Chord::new("", ""));
        assert_eq!(check(cue.clone()).unwrap().hotkey, None, "an empty key is none");
        let mut nested = inner.clone();
        nested.hotkey = Some(Chord::new("F5", ""));
        assert!(check(nested).is_err(), "main list only");

        // A trigger bound globally is refused, and a problem once the binding comes later.
        let note = jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 };
        cue.hotkey = Some(Chord::new("F5", ""));
        cue.midi_trigger = Some(note);
        assert!(check(cue.clone()).is_ok());
        assert_eq!(trigger_problems(&show, &settings, &cue), []);
        let mut bound = settings.clone();
        midi::learn(&mut bound.midi, ControlAction::Go, note);
        bound.keys.push(keys::KeyBinding { chord: Chord::new("F5", ""), action: ControlAction::StopAll });
        assert_eq!(
            trigger_problems(&show, &bound, &cue),
            [
                CueProblem::HotkeyTakenGlobally { key: Chord::new("F5", ""), action: ControlAction::StopAll },
                CueProblem::MidiTakenGlobally { action: ControlAction::Go },
            ]
        );
        cue.release_trigger = true;
        assert_eq!(trigger_problems(&show, &settings, &cue), [CueProblem::ReleaseIgnored]);
        cue.hotkey = Some(Chord::new("", "ab"));
        assert_eq!(trigger_problems(&show, &settings, &cue)[0], CueProblem::HotkeyNoKey);
    }

    #[test]
    fn normalization_sets_measured_offsets() {
        let sound = |file: &str, db: Option<f64>| {
            Cue::new(CueKind::Sound(SoundCue { normalize_db: db, ..SoundCue::new(file) }))
        };
        let (fresh, done, silent, pending) =
            (sound("a.wav", None), sound("a.wav", Some(-2.0)), sound("s.wav", None), sound("p.wav", None));
        let mut playlist = PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
        playlist.items[1].normalize_db = Some(1.0);
        let list = Cue::new(CueKind::Playlist(playlist));
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![pending], ..GroupCue::default() }));
        let ids = [fresh.id, done.id, silent.id, list.id, group.id];
        let show = Show { cues: vec![fresh, done, silent, list, group], ..Show::default() };
        let offset = |file: &str| match file {
            "a.wav" => Some(Some(-4.0)),
            "b.wav" => Some(Some(3.0)),
            "s.wav" => Some(None),
            _ => None,
        };

        let (changes, waiting) = normalization(&show, &ids, false, offset);
        let changed: Vec<(CueId, &str, f64)> =
            changes.iter().map(|(id, f, db)| (*id, f.as_str(), *db)).collect();
        assert_eq!(
            changed,
            [
                (ids[0], "a.wav", -4.0),
                (ids[1], "a.wav", -4.0),
                (ids[3], "a.wav", -4.0),
                (ids[3], "b.wav", 3.0)
            ]
        );
        assert_eq!(waiting, 1, "the group's cue is not measured yet");

        // Automatic: only what has no offset yet.
        let (changes, _) = normalization(&show, &ids, true, offset);
        let changed: Vec<(CueId, &str)> = changes.iter().map(|(id, f, _)| (*id, f.as_str())).collect();
        assert_eq!(changed, [(ids[0], "a.wav"), (ids[3], "a.wav")]);
    }

    #[test]
    fn go_to_targets_stay_at_the_top_level_and_may_go_missing() {
        let inner = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        let inner_id = inner.id;
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner], ..GroupCue::default() }));
        let group_id = group.id;
        let show = Show { cues: vec![group], ..Show::default() };
        let go_to = |target| Cue::new(CueKind::GoTo(GoToCue { target: Some(target), start: false }));
        assert!(check_go_to(&show, &go_to(group_id)).is_ok());
        assert!(check_go_to(&show, &go_to(inner_id)).is_err());
        let gone = CueId::new();
        assert!(check_go_to(&show, &go_to(gone)).is_ok(), "deleted meanwhile");
        assert!(!target_missing(&show, &go_to(group_id)));
        assert!(target_missing(&show, &go_to(inner_id)) && target_missing(&show, &go_to(gone)));

        let mut exit = Cue::new(CueKind::control(ControlKind::ExitLoop, Targets::Cues(vec![group_id])));
        exit.follow = Follow::new(FollowWhen::LoopExit { of: Some(inner_id) });
        assert!(!target_missing(&show, &exit));
        exit.follow.when = FollowWhen::LoopExit { of: Some(gone) };
        assert!(target_missing(&show, &exit));
    }

    #[test]
    fn control_cues_without_a_target_count_as_missing() {
        let mut show = Show::default();
        let empty = Cue::new(CueKind::control(ControlKind::Pan, Targets::Cues(vec![])));
        assert!(target_missing(&show, &empty));
        let previous =
            Cue::new(CueKind::control(ControlKind::Pan, Targets::Previous(PreviousKeyword::Previous)));
        assert!(!target_missing(&show, &previous));
        let mut watch = Cue::new(CueKind::control(ControlKind::Stopwatch, Targets::Cues(vec![])));
        assert!(!target_missing(&show, &watch), "none chosen yet is no missing one");
        if let CueKind::Stopwatch(w) = &mut watch.kind {
            w.stopwatch = Some("w".into());
        }
        assert!(target_missing(&show, &watch));
        show.stopwatches.push(Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None });
        assert!(!target_missing(&show, &watch));
    }

    /// How problems name a cue with a number and no title.
    fn number(number: &str) -> CueName {
        CueName { number: number.into(), title: String::new() }
    }

    #[test]
    fn a_start_from_past_the_end_is_a_problem() {
        let mut sound = Cue::new(CueKind::Sound(SoundCue { start: 1.0, ..SoundCue::new("kurz.wav") }));
        sound.number = "1".into();
        let mut cut = Cue::new(CueKind::Sound(SoundCue { end: Some(4.0), ..SoundCue::new("lang.wav") }));
        cut.number = "2".into();
        let mut wait = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        wait.number = "3".into();
        let ids = vec![sound.id, cut.id, wait.id];
        let start = |from: f64, targets: Targets| {
            let mut c = Cue::new(CueKind::control(ControlKind::StartStop, targets));
            if let CueKind::StartStop(s) = &mut c.kind {
                s.from = Some(from);
            }
            c
        };
        let show = Show { cues: vec![sound, cut, wait], ..Show::default() };
        let length = |file: &String| Some(if file == "kurz.wav" { 2.2 } else { 300.0 });
        assert_eq!(
            start_from_problems(&show, &start(3.0, Targets::Cues(ids.clone())), length),
            [
                CueProblem::StartFromAfterEnd { time: 3.0, cue: number("1"), end: 2.2 },
                CueProblem::StartFromSoundOnly { cue: number("3") },
            ]
        );
        assert_eq!(
            start_from_problems(&show, &start(5.0, Targets::Cues(ids.clone())), length)[1],
            CueProblem::StartFromAfterEnd { time: 5.0, cue: number("2"), end: 4.0 },
            "its own end, not the file's"
        );
        assert_eq!(
            start_from_problems(&show, &start(0.5, Targets::Cues(vec![ids[0]])), length),
            [CueProblem::StartFromBeforeStart { time: 0.5, cue: number("1"), start: 1.0 }]
        );
        assert!(start_from_problems(&show, &start(1.5, Targets::Cues(vec![ids[0]])), length).is_empty());
        assert!(
            start_from_problems(&show, &start(9.0, Targets::Cues(vec![ids[0]])), |_| None).is_empty(),
            "length not known yet"
        );
    }

    #[test]
    fn unusable_targets_are_problems() {
        let sound = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        let sound_id = sound.id;
        let control = |kind, targets| Cue::new(CueKind::control(kind, targets));
        let mut show = Show { cues: vec![sound], ..Show::default() };
        let check = |show: &Show, cue: &Cue| target_problems(show, cue);
        let first = control(ControlKind::Pan, Targets::Previous(PreviousKeyword::Previous));
        assert_eq!(check(&show, &first), [CueProblem::NoPrevious]);
        assert!(check(&show, &control(ControlKind::Pan, Targets::Cues(vec![]))).is_empty());
        let gone = CueId::new();
        assert_eq!(
            check(&show, &control(ControlKind::Pan, Targets::Cues(vec![gone]))),
            [CueProblem::TargetDeleted]
        );
        assert_eq!(
            check(&show, &control(ControlKind::Pan, Targets::Cues(vec![sound_id, gone]))),
            [CueProblem::TargetsDeleted { gone: 1, total: 2 }]
        );
        assert!(check(&show, &control(ControlKind::Pan, Targets::All(jq_show::AllKeyword::All))).is_empty());
        assert_eq!(
            check(&show, &control(ControlKind::Volume, Targets::Bus { bus: "weg".into() })),
            [CueProblem::BusMissing { bus: "weg".into() }]
        );
        assert!(check(&show, &control(ControlKind::Volume, Targets::Bus { bus: "main".into() })).is_empty());
        let fader = |bus: &str| control(ControlKind::Volume, Targets::BusFader { bus_fader: bus.into() });
        assert_eq!(check(&show, &fader("weg")), [CueProblem::BusMissing { bus: "weg".into() }]);
        assert!(check(&show, &fader("main")).is_empty() && !target_missing(&show, &fader("main")));
        let mut start_all = control(ControlKind::StartStop, Targets::All(jq_show::AllKeyword::All));
        assert_eq!(check(&show, &start_all), [CueProblem::StartNeedsChosen]);
        if let CueKind::StartStop(s) = &mut start_all.kind {
            s.action = jq_show::StartStopAction::Stop;
        }
        assert!(check(&show, &start_all).is_empty(), "stopping all is fine");

        // Start cues starting themselves, directly or in a ring; a pre-wait breaks the ring.
        let mut own = control(ControlKind::StartStop, Targets::Cues(vec![]));
        if let CueKind::StartStop(s) = &mut own.kind {
            s.targets = Targets::Cues(vec![own.id]);
        }
        let mut a = control(ControlKind::StartStop, Targets::Cues(vec![]));
        let b = control(ControlKind::StartStop, Targets::Cues(vec![a.id]));
        if let CueKind::StartStop(s) = &mut a.kind {
            s.targets = Targets::Cues(vec![b.id]);
        }
        show.cues.extend([own.clone(), a.clone(), b]);
        let looping = CueProblem::StartsItself;
        assert_eq!(check(&show, &own), std::slice::from_ref(&looping));
        assert_eq!(check(&show, &a), [looping]);
        show.cues.last_mut().unwrap().pre_wait = 1.0;
        assert!(check(&show, &a).is_empty(), "b waits before it starts a again");
        let stopwatch = |watch: Option<&str>| {
            let mut c = control(ControlKind::Stopwatch, Targets::Cues(vec![]));
            if let CueKind::Stopwatch(w) = &mut c.kind {
                w.stopwatch = watch.map(Into::into);
            }
            c
        };
        assert_eq!(check(&show, &stopwatch(None)), [CueProblem::NoStopwatch]);
        assert_eq!(check(&show, &stopwatch(Some("weg"))), [CueProblem::StopwatchDeleted]);
    }

    /// With parts a sound cue lasts as long as they do; the file keeps its own length, and the loudest part
    /// counts into the show's maximum.
    #[test]
    fn a_cue_with_parts_lasts_as_long_as_they_do() {
        let dir = tempdir("parts-length");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let parts = vec![jq_show::Part::file(2.0, 4.0).times(2), jq_show::Part::silence(1.0)];
        let mut cue = Cue::new(CueKind::Sound(SoundCue { parts, ..SoundCue::new("a.wav") }));
        cue.number = "1".into();
        let id = cue.id;
        let mut jump = Cue::new(CueKind::control(ControlKind::Position, Targets::Cues(vec![id])));
        if let CueKind::Position(p) = &mut jump.kind {
            p.to = PositionTo::Absolute { secs: 6.0 };
        }
        session.editor.change(|show| show.cues = vec![cue, jump.clone()]);
        session.media.insert("a.wav".into(), MediaFile { duration: Some(30.0), ..MediaFile::new(false) });
        let info = |session: &Session| session.cue_info(session.editor.show().cue(id).unwrap()).unwrap();
        let i = info(&session);
        assert_eq!((i.file_duration, i.cue_length, i.duration), (Some(30.0), Some(5.0), Some(5.0)));
        assert!(!i.level_capped);
        let problems = session.problems(session.editor.show().cue(jump.id).unwrap());
        assert_eq!(
            problems,
            [Problem::Cue(CueProblem::PositionAfterEnd { time: 6.0, cue: number("1"), end: 5.0 })],
            "past the end of the parts"
        );
        // Its loudest part at +12 dB: above the show's maximum of +6.
        session.editor.change(|show| {
            if let CueKind::Sound(s) = &mut show.cues[0].kind {
                s.parts[0] = s.parts[0].gain(12.0);
            }
        });
        assert!(info(&session).level_capped);
        drop(session);
        writer.flush_all();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The same for a playlist's items: each lasts as long as its parts from its start, its file keeps its length and
    /// version, and its loudest part counts into the show's maximum.
    #[test]
    fn a_playlist_item_with_parts_lasts_as_long_as_they_do() {
        let dir = tempdir("item-parts-length");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let mut list = PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
        list.items[0].parts = vec![jq_show::Part::file(2.0, 4.0).times(2), jq_show::Part::silence(1.0)];
        list.items[0].overrides.start = 1.0;
        list.gap = 0.5;
        let cue = Cue::new(CueKind::Playlist(list));
        let id = cue.id;
        session.editor.change(|show| show.cues = vec![cue]);
        let file =
            |duration, version| MediaFile { duration: Some(duration), version, ..MediaFile::new(false) };
        session.media.insert("a.wav".into(), file(30.0, 3));
        session.media.insert("b.wav".into(), file(2.0, 1));
        let info = |session: &Session| session.cue_info(session.editor.show().cue(id).unwrap()).unwrap();
        let i = info(&session);
        assert_eq!(i.duration, Some(4.0 + 0.5 + 2.0), "5 s of parts from 1 s on, the gap, the second file");
        assert_eq!((i.item_durations, i.item_versions), (vec![Some(30.0), Some(2.0)], vec![3, 1]));
        assert!(i.item_timing.iter().all(Vec::is_empty) && !i.level_capped);
        session.editor.change(|show| {
            if let CueKind::Playlist(p) = &mut show.cues[0].kind {
                p.items[0].parts[0] = p.items[0].parts[0].gain(12.0);
            }
        });
        assert!(info(&session).level_capped);
        drop(session);
        writer.flush_all();
        let _ = std::fs::remove_dir_all(dir);
    }

    fn live(number: &str, live: LiveCue) -> Cue {
        Cue { number: number.into(), ..Cue::new(CueKind::Live(live)) }
    }

    #[test]
    fn a_new_live_cue_takes_the_only_input() {
        let dir = tempdir("add-live");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let add = |session: &mut Session, inputs: &[&str]| {
            let inputs = inputs.iter().map(|id| Input::new(*id, *id)).collect();
            session.editor.change(|show| show.inputs = inputs);
            edit(session, EditOp::AddLive { index: None, group: None }).unwrap();
            let cue = session.editor.show().cues.last().unwrap();
            let CueKind::Live(live) = &cue.kind else { panic!("a live cue") };
            (cue.title.clone(), live.clone())
        };
        let title = t!("session.title.live");
        assert_eq!(add(&mut session, &[]), (title.clone(), LiveCue::new("")), "none to take");
        assert_eq!(add(&mut session, &["mic"]), (title.clone(), LiveCue::new("mic")));
        assert_eq!(add(&mut session, &["mic", "line"]), (title, LiveCue::new("")), "which is not known");
        // Into a group, and onto the soundboard.
        edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
        let group = session.editor.show().cues.last().unwrap().id;
        edit(&mut session, EditOp::AddLive { index: None, group: Some(group) }).unwrap();
        assert!(matches!(group_cues(&session, group)[0].kind, CueKind::Live(_)));
        let op = Box::new(EditOp::AddLive { index: None, group: None });
        edit(&mut session, EditOp::Board(BoardOp::Fill { page: None, cell: jq_show::Cell::new(0, 0), op }))
            .unwrap();
        let button = &session.editor.show().soundboard[0].buttons[0];
        assert!(matches!(&button.content, ButtonContent::Cue(cue) if matches!(cue.kind, CueKind::Live(_))));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A preset has no input: a cue made from it takes the show's only one, and one that is there keeps its own.
    #[test]
    fn a_live_cue_of_a_preset_plays_an_input_of_the_show() {
        let dir = tempdir("preset-live");
        let (writer, _) = Writer::spawn();
        let libraries = Libraries::load(Some(dir.join("libraries")), None, None);
        let mut session = open_session_with(&dir, &writer, libraries, &mut Vec::new());
        let inputs =
            |ids: &[&str]| EditOp::SetInputs { inputs: ids.iter().map(|id| Input::new(*id, *id)).collect() };
        edit(&mut session, inputs(&["mic"])).unwrap();
        edit(&mut session, EditOp::AddLive { index: None, group: None }).unwrap();
        let id = session.editor.show().cues[0].id;
        let name = jq_library::Text(BTreeMap::from([("en".into(), "Mine".into())]));
        let library = session.libraries.create(name, String::new()).unwrap();
        let draft = serde_json::from_value(serde_json::json!({ "title": { "en": "Host" } })).unwrap();
        edit(&mut session, EditOp::SavePreset { id, library, draft, link: true }).unwrap();
        let input = |session: &Session, id: CueId| match &session.editor.show().cue(id).unwrap().kind {
            CueKind::Live(live) => live.input.clone(),
            _ => panic!("a live cue"),
        };
        let add = |session: &mut Session| {
            let params = BTreeMap::new();
            let op = EditOp::AddPreset { library, preset: "host".into(), params, index: None, group: None };
            edit(session, op).unwrap();
            session.editor.show().cues.last().unwrap().id
        };
        let only = add(&mut session);
        assert_eq!(input(&session, only), "mic");
        edit(&mut session, inputs(&["mic", "line"])).unwrap();
        let open = add(&mut session);
        assert_eq!(input(&session, open), "", "which one is not known");
        for (id, own) in [(id, "mic"), (only, "mic"), (open, "")] {
            let reference = session.editor.show().cue(id).unwrap().preset.clone().unwrap();
            let state = session.preset_state(session.editor.show().cue(id).unwrap(), &reference);
            let PresetState::Linked { modified, .. } = state else { panic!("{state:?}") };
            assert!(modified.iter().all(|field| field == "title"), "{modified:?}");
            edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: None }).unwrap();
            assert_eq!(input(&session, id), own);
        }
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What a device plays itself is rendered from a file.
    #[test]
    fn a_live_cue_is_no_preview_for_a_remote_device() {
        let dir = tempdir("remote-live");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        edit(&mut session, EditOp::AddLive { index: None, group: None }).unwrap();
        let id = session.editor.show().cues[0].id;
        assert!(matches!(session.remote_preview(id), Err(Error::App(AppError::PreviewNotSound))));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Rate, position and loops are a file's.
    #[test]
    fn a_live_cue_as_target_is_a_problem_of_what_it_does_not_have() {
        let cue = live("1", LiveCue { duration: Some(10.0), ..LiveCue::new("mic") });
        let id = cue.id;
        let show = Show { cues: vec![cue], ..Show::default() };
        let of = |kind| Cue::new(CueKind::control(kind, Targets::Cues(vec![id])));
        let target = [CueProblem::TargetLive { cue: number("1") }];
        for kind in [ControlKind::Rate, ControlKind::ExitLoop] {
            assert_eq!(target_problems(&show, &of(kind)), target, "{kind:?}");
        }
        for kind in [ControlKind::Volume, ControlKind::Pan, ControlKind::Pause, ControlKind::Position] {
            assert_eq!(target_problems(&show, &of(kind)), [], "{kind:?}");
        }
        assert_eq!(position_problems(&show, &of(ControlKind::Position), |_| None), target);
        let start = |from| {
            let mut cue = of(ControlKind::StartStop);
            let CueKind::StartStop(start) = &mut cue.kind else { unreachable!() };
            start.from = Some(from);
            start_from_problems(&show, &cue, |_| None)
        };
        assert_eq!(start(5.0), []);
        assert_eq!(start(10.0), [CueProblem::StartFromAfterEnd { time: 10.0, cue: number("1"), end: 10.0 }]);
    }

    #[test]
    fn a_live_cue_tells_its_length_and_what_is_wrong_with_its_input() {
        let dir = tempdir("live");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let cue = LiveCue { duration: Some(10.0), volume_db: 40.0, ..LiveCue::new("mic") };
        session.editor.change(|show| show.cues = vec![live("1", cue)]);
        session.runner.set_show(session.editor.show().clone());
        let info = |session: &Session| session.cue_info(&session.editor.show().cues[0]).unwrap();
        let unknown = Problem::Value(ValueIssue::InputUnknown { input: "mic".into() });
        assert_eq!(info(&session).problems, [unknown], "said once");
        assert_eq!((info(&session).duration, info(&session).level_capped), (Some(10.0), true));
        session.editor.change(|show| show.inputs = vec![jq_show::Input::new("mic", "Lectern")]);
        session.runner.set_show(session.editor.show().clone());
        let why = InputProblem::NotAssigned;
        assert_eq!(
            info(&session).problems,
            [Problem::Cue(CueProblem::Input { input: "Lectern".into(), why })]
        );
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn position_jumps_that_cannot_be_made_are_problems() {
        let mut sound = Cue::new(CueKind::Sound(SoundCue {
            marks: vec![4.0, 8.0],
            start: 1.0,
            ..SoundCue::new("a.wav")
        }));
        sound.number = "1".into();
        let mut bare = Cue::new(CueKind::Sound(SoundCue::new("b.wav")));
        bare.number = "2".into();
        let mut list = Cue::new(CueKind::Playlist(PlaylistCue::new(vec!["a.wav".into()])));
        list.number = "3".into();
        let ids = [sound.id, bare.id, list.id];
        let group =
            Cue::new(CueKind::Group(GroupCue { cues: vec![sound, bare, list], ..GroupCue::default() }));
        let group_id = group.id;
        let show = Show { cues: vec![group], ..Show::default() };
        let length = |_: &String| Some(30.0);
        let check = |to: PositionTo, targets: Vec<CueId>| {
            let mut c = Cue::new(CueKind::control(ControlKind::Position, Targets::Cues(targets)));
            if let CueKind::Position(p) = &mut c.kind {
                p.to = to;
            }
            position_problems(&show, &c, length)
        };
        assert_eq!(
            check(PositionTo::Absolute { secs: 99.0 }, vec![ids[0]]),
            [CueProblem::PositionAfterEnd { time: 99.0, cue: number("1"), end: 30.0 }]
        );
        assert_eq!(
            check(PositionTo::Absolute { secs: 0.5 }, vec![ids[0]]),
            [CueProblem::PositionBeforeStart { time: 0.5, cue: number("1"), start: 1.0 }]
        );
        assert!(check(PositionTo::Absolute { secs: 10.0 }, vec![ids[0]]).is_empty());
        assert_eq!(
            check(PositionTo::Mark { index: 3 }, vec![ids[0]]),
            [CueProblem::MarkMissing { index: 3, cue: number("1"), count: 2 }]
        );
        assert!(check(PositionTo::Mark { index: 2 }, vec![ids[0]]).is_empty());
        assert_eq!(check(PositionTo::NextMark, vec![ids[1]]), [CueProblem::NoMarks { cue: number("2") }]);
        assert!(check(PositionTo::Relative { secs: 5.0 }, vec![ids[2]]).is_empty());
        let playlist = check(PositionTo::Absolute { secs: 5.0 }, vec![ids[2]]);
        assert_eq!(playlist, [CueProblem::PositionPlaylist { cue: number("3") }]);
        // A group as target: what is inside.
        assert_eq!(check(PositionTo::PreviousMark, vec![group_id]).len(), 2, "no marks on 2, playlist 3");
    }

    #[test]
    fn repeat_is_blocked_for_endless_cues_that_ignore_a_go() {
        let mut cue =
            Cue::new(CueKind::Sound(SoundCue { loop_mode: Repeat::Forever, ..SoundCue::new("a.wav") }));
        cue.repeat = Repeat::Times(2);
        assert!(repeat_blocked(&cue));
        cue.second_trigger = SecondTrigger::Restart;
        assert!(!repeat_blocked(&cue));
    }

    #[test]
    fn busses_in_use_and_main_stay() {
        let bus = |id: &str, name: &str| Bus::new(id, name);
        let mut show = Show::default();
        show.busses.push(bus("mon", "Monitor"));
        let mut cue = Cue::new(CueKind::Sound(SoundCue {
            busses: vec![BusSend::new("main"), BusSend::new("mon")],
            ..SoundCue::new("a.wav")
        }));
        cue.number = "3".into();
        show.cues.push(cue);

        let renamed = [bus("main", "Saal"), bus("mon", "Bühne"), bus("foyer", "Foyer")];
        assert!(check_busses(&show, &renamed).is_ok());
        assert_eq!(
            check_busses(&show, &[bus("main", "Main")]),
            Err(AppError::BusInUse { bus: "Monitor".into(), cue: number("3") }.into())
        );
        // Also by a cue that acts on what goes to it, or fades it.
        for targets in [Targets::Bus { bus: "mon".into() }, Targets::BusFader { bus_fader: "mon".into() }] {
            let mut stop = Cue::new(CueKind::control(ControlKind::Volume, targets));
            stop.number = "4".into();
            let acting = Show { cues: vec![stop], ..show.clone() };
            assert_eq!(
                check_busses(&acting, &[bus("main", "Main")]),
                Err(AppError::BusInUse { bus: "Monitor".into(), cue: number("4") }.into())
            );
        }
        // Or fades how loud others go to it, in a group too.
        let all = Targets::All(jq_show::AllKeyword::All);
        let mut fade = Cue::new(CueKind::control(ControlKind::Volume, all));
        fade.number = "5".into();
        let CueKind::Volume(volume) = &mut fade.kind else { unreachable!() };
        volume.set_action(jq_show::VolumeAction::FadeTo);
        volume.sends = vec![BusSend::new("mon")];
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![fade.clone()], ..GroupCue::default() }));
        for cue in [fade, group] {
            let fading = Show { cues: vec![cue], ..show.clone() };
            assert_eq!(
                check_busses(&fading, &[bus("main", "Main")]),
                Err(AppError::BusInUse { bus: "Monitor".into(), cue: number("5") }.into())
            );
        }
        assert!(check_busses(&show, &[bus("mon", "Monitor")]).is_err(), "main stays");
        assert!(check_busses(&show, &[bus("main", "A"), bus("main", "B")]).is_err(), "unique");
        assert!(check_busses(&show, &[bus("main", " ")]).is_err(), "named");
    }

    #[test]
    fn busses_have_a_limit_and_levels_within_theirs() {
        let busses = |count: usize| -> Vec<Bus> {
            let more = (1..count).map(|n| Bus::new(format!("b{n}"), format!("Bus {n}")));
            std::iter::once(Bus::new("main", "Main")).chain(more).collect()
        };
        let mut show = Show::default();
        let too_many = Err(AppError::TooManyBusses { max: MAX_BUSSES }.into());
        assert!(check_busses(&show, &busses(MAX_BUSSES)).is_ok());
        assert_eq!(check_busses(&show, &busses(MAX_BUSSES + 1)), too_many);
        // A show that has more can be changed, but gets none.
        show.busses = busses(MAX_BUSSES + 2);
        assert!(check_busses(&show, &busses(MAX_BUSSES + 2)).is_ok());
        assert!(check_busses(&show, &busses(MAX_BUSSES + 1)).is_ok());
        assert_eq!(check_busses(&show, &busses(MAX_BUSSES + 3)), too_many);

        let mut show = Show::default();
        let main = |level_db| [Bus { level_db, ..Bus::new("main", "Hall") }];
        for level in [6.0, 0.0, -70.0, SILENCE_DB] {
            assert!(check_busses(&show, &main(level)).is_ok(), "{level}");
        }
        let refused = Err(AppError::BusLevel { bus: "Hall".into(), min: SILENCE_DB, max: 6.0 }.into());
        for level in [6.1, -121.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(check_busses(&show, &main(level)), refused, "{level}");
        }
        // One read from the file stays until it is changed.
        show.busses[0].level_db = 9.0;
        assert!(check_busses(&show, &main(9.0)).is_ok());
        assert_eq!(check_busses(&show, &main(8.0)), refused);
        // However low the cues are kept, a bus can stand at 0 dB.
        show.level_limits = LevelLimits { min_db: -60.0, max_db: -10.0 };
        assert!(check_busses(&show, &main(0.0)).is_ok());
        assert!(check_busses(&show, &main(0.5)).is_err());
    }

    #[test]
    fn channels_must_fit_the_device() {
        let ag08 = device(Some(8));
        let used = |monitor: &[usize]| {
            vec![(Some("Main".to_string()), vec![1, 2]), (Some("Monitor".to_string()), monitor.to_vec())]
        };
        assert!(check_used(&ag08, None, used(&[7, 8])).is_ok());
        assert_eq!(
            check_used(&ag08, None, used(&[8, 9, 10])),
            Err(AppError::ChannelsMissing {
                bus: Some("Monitor".into()),
                missing: vec![9, 10],
                name: "AG08".into(),
                limit: 8,
                set: false
            }
            .into())
        );
        assert!(check_used(&device(None), None, vec![(None, vec![31, 32])]).is_ok(), "unknown passes");
    }

    #[test]
    fn channels_must_fit_a_set_channel_count() {
        let ag08 = device(Some(8));
        assert_eq!(
            check_used(&ag08, Some(4), vec![(Some("Main".to_string()), vec![4, 5])]),
            Err(AppError::ChannelsMissing {
                bus: Some("Main".into()),
                missing: vec![5],
                name: "AG08".into(),
                limit: 4,
                set: true
            }
            .into())
        );
        assert_eq!(
            check_used(&ag08, Some(10), vec![(Some("Main".to_string()), vec![1, 2])]),
            Err(AppError::DeviceTooFewChannels { name: "AG08".into(), max: 8, channels: 10 }.into())
        );
    }

    #[test]
    fn media_in_use_covers_the_undo_and_redo_history() {
        let sound = |file: &str| Cue::new(CueKind::Sound(SoundCue::new(file)));
        let (kept, deleted) = (sound("bleibt.wav"), sound("geloescht.wav"));
        let id = deleted.id;
        let mut editor = Editor::new(Show { cues: vec![kept, deleted], ..Show::default() });
        editor.mark_saved(editor.show().clone());
        editor.delete(&[id]);
        editor.mark_saved(editor.show().clone());
        // Deleted and saved: only undo can bring it back, so its file stays.
        assert_eq!(media_in(editor.history(), &[]), ["bleibt.wav", "geloescht.wav"]);
        editor.undo();
        editor.change(|s| s.cues.clear());
        editor.undo();
        assert_eq!(
            media_in(editor.history(), &[sound("ablage.wav")]),
            ["ablage.wav", "bleibt.wav", "geloescht.wav"]
        );
    }

    #[test]
    fn a_failed_device_does_not_block_settings_while_cues_run() {
        // Changed audio settings: reopened, refused while cues run.
        assert_eq!(audio_reopen(true, false, true), Ok(true));
        assert!(audio_reopen(true, true, false).is_err());
        // Only failed or lost: tried again while idle, else left alone.
        assert_eq!(audio_reopen(false, true, true), Ok(true));
        assert_eq!(audio_reopen(false, true, false), Ok(false), "e.g. entering show mode mid-show");
        assert_eq!(audio_reopen(false, false, false), Ok(false));
    }

    #[test]
    fn a_reopened_runner_keeps_the_stopwatches() {
        let watch = Stopwatch { id: "w".into(), name: "Pause".into(), countdown: Some(600.0) };
        let show = Show { stopwatches: vec![watch], ..Show::default() };
        let runner = |output: &mut Vec<AudioOutput>| {
            let (out, controller) = AudioOutput::null(48_000, 2, 4);
            output.push(out);
            Runner::new(
                show.clone(),
                PathBuf::new(),
                LocalSettings::default(),
                controller,
                Arc::new(FileLoader),
            )
        };
        let mut outputs = Vec::new();
        let mut old = runner(&mut outputs);
        let start = Instant::now();
        old.stopwatch("w", jq_show::StopwatchAction::Start, start);
        let mut new = runner(&mut outputs);
        old.carry_over(&mut new);
        let later = start + Duration::from_secs(90);
        let w = &new.state(later).stopwatches[0];
        assert_eq!((w.running, w.elapsed, w.remaining), (true, 90, Some(510)));
    }

    #[test]
    fn automatic_offsets_join_the_history_and_keep_redo() {
        let mut manual = SoundCue::new("b.wav");
        manual.normalize_db = Some(2.0);
        let (auto, manual) =
            (Cue::new(CueKind::Sound(SoundCue::new("a.wav"))), Cue::new(CueKind::Sound(manual)));
        let (auto_id, manual_id) = (auto.id, manual.id);
        let mut editor = Editor::new(Show { cues: vec![auto, manual], ..Show::default() });
        editor.change(|s| s.name = "eins".into());
        editor.change(|s| s.name = "zwei".into());
        editor.undo();
        let changes = vec![(auto_id, "a.wav".to_string(), -3.0), (manual_id, "b.wav".to_string(), -5.0)];
        editor.amend(|show| set_offsets(show, &changes, true));
        let offset = |show: &Show, id| match &show.cue(id).unwrap().kind {
            CueKind::Sound(s) => s.normalize_db,
            _ => None,
        };
        assert!(editor.can_redo(), "redo is kept");
        assert!(editor.is_dirty());
        assert_eq!(offset(editor.show(), auto_id), Some(-3.0));
        assert_eq!(offset(editor.show(), manual_id), Some(2.0), "a set offset stays");
        editor.undo();
        assert_eq!(offset(editor.show(), auto_id), Some(-3.0), "undo does not take it back");
        editor.redo();
        editor.redo();
        assert_eq!((editor.show().name.as_str(), offset(editor.show(), auto_id)), ("zwei", Some(-3.0)));
    }

    #[test]
    fn previous_targets_are_found_as_playback_finds_them() {
        let sound = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        let previous = || Targets::Previous(PreviousKeyword::Previous);
        let fade = Cue::new(CueKind::control(ControlKind::Volume, previous()));
        let mut position = Cue::new(CueKind::control(ControlKind::Position, previous()));
        if let CueKind::Position(p) = &mut position.kind {
            p.to = PositionTo::NextMark;
        }
        let show = Show { cues: vec![sound.clone(), fade.clone(), position.clone()], ..Show::default() };
        assert_eq!(chosen_targets(&show, &position), [sound.id], "the fade cue in between is passed over");
        assert!(target_problems(&show, &position).is_empty());
        assert_eq!(position_problems(&show, &position, |_| Some(10.0)).len(), 1, "the sound has no marks");

        let wait = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        let show = Show { cues: vec![wait, fade.clone()], ..Show::default() };
        assert_eq!(target_problems(&show, &fade), [CueProblem::NoPrevious]);
    }

    fn edit(session: &mut Session, op: EditOp) -> Result<(), Error> {
        session.edit(op, &mut Vec::new())
    }

    #[test]
    fn quick_steps_of_a_field_are_one_undo_step() {
        let dir = tempdir("run");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let (first, second) = (add_wait(&mut session), add_wait(&mut session));
        let pre_wait = |session: &Session, id| session.editor.show().cue(id).unwrap().pre_wait;
        let step = |session: &mut Session, id, secs, run| {
            let mut cue = session.editor.show().cue(id).unwrap().clone();
            cue.pre_wait = secs;
            let op = EditOp::UpdateCue { cue: Box::new(cue) };
            session.edit_in_run(op, run, &mut Vec::new()).unwrap();
        };
        step(&mut session, first, 1.0, 1);
        step(&mut session, first, 2.0, 1);
        step(&mut session, first, 3.0, 1);
        step(&mut session, first, 4.0, 2);
        // The same run on another cue is another change.
        step(&mut session, second, 5.0, 2);
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!((pre_wait(&session, first), pre_wait(&session, second)), (4.0, 0.0));
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(pre_wait(&session, first), 3.0);
        // After an undo, or with another edit in between, the run starts anew.
        step(&mut session, first, 6.0, 2);
        add_wait(&mut session);
        step(&mut session, first, 7.0, 2);
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(pre_wait(&session, first), 6.0);
        for _ in 0..3 {
            edit(&mut session, EditOp::Undo).unwrap();
        }
        assert_eq!(pre_wait(&session, first), 0.0, "the first run at once");
        assert_eq!(session.editor.show().cues.len(), 2);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_dragged_bus_fader_is_one_undo_step() {
        let dir = tempdir("bus-level");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        edit(&mut session, EditOp::SetBusses { busses: vec![Bus::new("main", "Main"), Bus::new("b", "B")] })
            .unwrap();
        // Saved, and as it is heard.
        let levels = |session: &Session| {
            let state = session.runner.state(Instant::now()).busses;
            let saved = session.editor.show().busses.iter().map(|bus| bus.level_db);
            saved.zip(state).map(|(saved, bus)| (saved, bus.level_db)).collect::<Vec<_>>()
        };
        let live = |session: &mut Session, db: f64| {
            let level = jq_core::Control::BusLevel { bus: "main".into(), db, fade: 0.0, relative: false };
            session.control(level, Instant::now());
        };
        let to = |bus: &str, level_db: f64| EditOp::SetBusLevel { bus: bus.into(), level_db };
        let drag = |session: &mut Session, bus: &str, run: u64, dbs: &[f64]| {
            for &db in dbs {
                session.edit_in_run(to(bus, db), run, &mut Vec::new()).unwrap();
            }
        };
        live(&mut session, -30.0);
        assert_eq!(levels(&session), [(0.0, -30.0), (0.0, 0.0)]);
        // The first move is where it stands: no step, but it is heard there.
        let revision = session.editor.revision();
        drag(&mut session, "main", 1, &[0.0]);
        assert_eq!((session.editor.revision(), levels(&session)[0]), (revision, (0.0, 0.0)));
        drag(&mut session, "main", 1, &[-1.0, -2.0, -2.0, -3.0]);
        drag(&mut session, "b", 1, &[-4.0, -5.0]);
        drag(&mut session, "b", 2, &[-6.0]);
        assert_eq!(levels(&session), [(-3.0, -3.0), (-6.0, -6.0)]);
        live(&mut session, -30.0);
        for want in [[-3.0, -5.0], [-3.0, 0.0], [0.0, 0.0]] {
            edit(&mut session, EditOp::Undo).unwrap();
            let saved: Vec<f64> = levels(&session).iter().map(|(saved, _)| *saved).collect();
            assert_eq!(saved, want);
        }
        assert_eq!(levels(&session)[0], (0.0, 0.0), "the undo of its level replaced the live one");
        assert_eq!(session.editor.show().busses.len(), 2, "the step before is still there");
        edit(&mut session, EditOp::Redo).unwrap();
        assert_eq!(levels(&session)[0], (-3.0, -3.0));

        assert_eq!(edit(&mut session, to("gone", 0.0)), Err(AppError::BusNotFound.into()));
        for db in [6.5, -121.0, f64::NAN, f64::INFINITY] {
            let refused = AppError::BusLevel { bus: "Main".into(), min: SILENCE_DB, max: 6.0 };
            assert_eq!(edit(&mut session, to("main", db)), Err(refused.into()), "{db}");
        }
        // Show mode takes no edit, but live moves.
        session.settings.show_mode = true;
        assert_eq!(edit(&mut session, to("main", -8.0)), Err(AppError::ShowModeLocked.into()));
        let refused = session.edit_in_run(to("main", -8.0), 3, &mut Vec::new());
        assert_eq!(refused, Err(AppError::ShowModeLocked.into()));
        live(&mut session, -9.0);
        assert_eq!(levels(&session)[0], (-3.0, -9.0));
        assert!(!session.editor.show().busses.iter().any(|bus| bus.level_db == -9.0));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `set` writes a bus's level into the show as one undo step and never only plays; the other lines never write it.
    #[test]
    fn commands_mix_the_busses() {
        let dir = tempdir("command-bus");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        edit(
            &mut session,
            EditOp::SetBusses { busses: vec![Bus::new("main", "Main"), Bus::new("b", "Foyer")] },
        )
        .unwrap();
        edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
        let run = |session: &mut Session, line: &str| {
            let command = command::parse(line).unwrap().unwrap();
            let (changed, done) = session.command(&command, &[], &mut Vec::new());
            done.unwrap().map(|_| changed)
        };
        let foyer = |session: &Session| {
            let state = session.runner.state(Instant::now()).busses.swap_remove(1);
            (session.editor.show().busses[1].level_db, state.level_db, state.muted)
        };
        let show = |session: &Session| session.editor.show().clone();
        for show_mode in [false, true] {
            session.settings.show_mode = show_mode;
            let (before, revision) = (show(&session), session.editor.revision());
            for (line, after) in [
                ("bus 'foyer' live volume -20", (0.0, -20.0, false)),
                ("bus 'foyer' live volume by 5", (0.0, -15.0, false)),
                ("bus 'foyer' mute", (0.0, -15.0, true)),
                ("bus 'foyer' mute toggle", (0.0, -15.0, false)),
                ("bus 'foyer' mute toggle", (0.0, -15.0, true)),
                ("bus 'foyer' mute off", (0.0, -15.0, false)),
                ("bus 'foyer' mute on", (0.0, -15.0, true)),
                ("bus 'foyer' reset", (0.0, 0.0, false)),
            ] {
                assert_eq!(run(&mut session, line), Ok(false), "{line}");
                assert_eq!(foyer(&session), after, "{line}");
            }
            assert_eq!((show(&session), session.editor.revision()), (before, revision), "none is an edit");
        }
        assert_eq!(run(&mut session, "bus 'Foyer' set volume -3"), Err(command::Problem::ShowMode));
        session.settings.show_mode = false;

        assert_eq!(run(&mut session, "bus 'Foyer' set volume -3"), Ok(true));
        assert_eq!(foyer(&session), (-3.0, -3.0, false));
        assert_eq!(run(&mut session, "bus 'Foyer' set volume by -3"), Ok(true));
        assert_eq!(foyer(&session).0, -6.0);
        run(&mut session, "undo").unwrap();
        assert_eq!(foyer(&session).0, -3.0, "each its own step");
        // What it is already: no step, and it plays on as it does.
        run(&mut session, "bus 'Foyer' live volume -30").unwrap();
        assert_eq!(run(&mut session, "bus 'Foyer' set volume -3"), Ok(false));
        assert_eq!(foyer(&session), (-3.0, -30.0, false));
        assert_eq!(run(&mut session, "bus 'Foyer' set volume 90"), Ok(true));
        assert_eq!(foyer(&session).0, session.editor.show().level_limits.of_busses().max_db);

        for line in
            ["cue 1 set bus 'Foyer'", "cue 1 add bus 'Foyer' at -6", "cue 1 set bus 'Main' at -1 + 'Foyer'"]
        {
            let same = show(&session);
            assert_eq!(run(&mut session, line), Ok(true), "{line}");
            assert_ne!(show(&session), same, "{line}");
            run(&mut session, "undo").unwrap();
            assert_eq!(show(&session), same, "{line} is one undo step");
        }
        run(&mut session, "cue 1 add bus 'Foyer' at -6").unwrap();
        assert_eq!(run(&mut session, "cue 1 add bus 'Foyer'"), Ok(false), "it keeps its level there");
        assert_eq!(run(&mut session, "cue 1 remove bus 'Main'"), Ok(true));
        assert_eq!(run(&mut session, "cue 1 remove bus 'Foyer'"), Err(command::Problem::LastBus));

        // The sends a volume cue fades, with all else in the line.
        let kind = ControlKind::Volume;
        edit(&mut session, EditOp::AddControl { kind, index: None, targets: None, group: None }).unwrap();
        let id = session.editor.show().cues[1].id;
        edit(&mut session, EditOp::Renumber).unwrap();
        let same = show(&session);
        let line = "cue 2 set action fade-to and bus 'Foyer' at -10 and volume none";
        assert_eq!(run(&mut session, line), Ok(true));
        let CueKind::Volume(volume) = &session.editor.show().cue(id).unwrap().kind else { panic!() };
        assert_eq!((volume.sends[0].level_db, volume.fades_level()), (-10.0, false));
        assert_eq!(run(&mut session, line), Ok(false), "it is that already");
        let after = show(&session);
        let nothing = "cue 2 set duration 9 and bus none";
        assert_eq!(run(&mut session, nothing), Err(command::Problem::FadesNothing));
        assert_eq!(show(&session), after, "all or nothing");
        run(&mut session, "undo").unwrap();
        assert_eq!(show(&session), same, "one undo step");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn numbers(cues: &[Cue]) -> Vec<&str> {
        cues.iter().map(|c| c.number.as_str()).collect()
    }

    fn group_cues(session: &Session, id: CueId) -> &[Cue] {
        match &session.editor.show().cue(id).unwrap().kind {
            CueKind::Group(g) => &g.cues,
            _ => panic!("not a group"),
        }
    }

    fn add_wait(session: &mut Session) -> CueId {
        edit(session, EditOp::AddWait { index: None, group: None }).unwrap();
        session.editor.show().cues.last().unwrap().id
    }

    #[test]
    fn new_cues_are_numbered_as_the_show_reads_numbers() {
        let dir = tempdir("numbering");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        add_wait(&mut session);
        add_wait(&mut session);
        edit(&mut session, EditOp::AddWait { index: Some(1), group: None }).unwrap();
        edit(&mut session, EditOp::SetNumbering { numbering: Numbering::Parts }).unwrap();
        edit(&mut session, EditOp::AddWait { index: Some(1), group: None }).unwrap();
        assert_eq!(numbers(&session.editor.show().cues), ["1", "1.1", "1.5", "2"], "numbers given stay");
        edit(&mut session, EditOp::Undo).unwrap();
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(session.editor.show().numbering, Numbering::Decimal, "an undo step of its own");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_cues_are_numbered_where_they_go() {
        let dir = tempdir("add");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let first = add_wait(&mut session);
        add_wait(&mut session);
        edit(&mut session, EditOp::AddWait { index: Some(1), group: None }).unwrap();
        edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
        let group = session.editor.show().cues.last().unwrap().id;
        edit(&mut session, EditOp::AddPlaceholder { index: None, group: Some(group) }).unwrap();
        edit(&mut session, EditOp::AddGoto { index: None, group: Some(group) }).unwrap();
        edit(&mut session, EditOp::AddScene { index: Some(0) }).unwrap();
        let cues = &session.editor.show().cues;
        assert_eq!(numbers(cues), ["", "1", "1.5", "2", "3"], "scene markers get no number");
        assert_eq!(numbers(group_cues(&session, group)), ["3.1", "3.2"]);
        let wait = session.editor.show().cue(first).unwrap();
        assert_eq!((wait.title.as_str(), wait.follow.when), ("Wait", FollowWhen::End));

        // A control cue on one target is named after it.
        edit(
            &mut session,
            EditOp::AddControl {
                kind: ControlKind::Volume,
                index: None,
                targets: Some(vec![first]),
                group: None,
            },
        )
        .unwrap();
        let fade = session.editor.show().cues.last().unwrap();
        assert_eq!(fade.title, format!("{} Wait", control_title(ControlKind::Volume)));
        assert!(
            matches!(&fade.kind, CueKind::Volume(v) if v.duration == Some(3.0) && v.targets == Targets::Cues(vec![first]))
        );
        let watch = Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None };
        edit(&mut session, EditOp::SetStopwatches { stopwatches: vec![watch] }).unwrap();
        edit(
            &mut session,
            EditOp::AddControl { kind: ControlKind::Stopwatch, index: None, targets: None, group: None },
        )
        .unwrap();
        let stopwatch = session.editor.show().cues.last().unwrap();
        assert!(matches!(&stopwatch.kind, CueKind::Stopwatch(w) if w.stopwatch.as_deref() == Some("w")));
        assert_eq!(stopwatch.title, control_title(ControlKind::Stopwatch), "no single target");

        // Each addition is one undo step; the runner follows.
        let count = session.editor.show().cues.len();
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(session.editor.show().cues.len(), count - 1);
        assert_eq!(session.runner.show().cues.len(), count - 1);
        assert!(edit(&mut session, EditOp::AddWait { index: None, group: Some(CueId::new()) }).is_err());
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn revert_to_saved_undoes_the_edits_since_in_one_step() {
        let dir = tempdir("revert");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        add_wait(&mut session);
        add_wait(&mut session);
        let revision = session.editor.revision();
        assert!(session.editor.is_dirty());
        edit(&mut session, EditOp::RevertToSaved).unwrap();
        assert!(session.editor.show().cues.is_empty() && !session.editor.is_dirty());
        assert!(session.runner.show().cues.is_empty(), "the runner follows");
        edit(&mut session, EditOp::RevertToSaved).unwrap();
        assert_eq!(session.editor.revision(), revision + 1, "nothing to revert: no step");
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(session.editor.show().cues.len(), 2, "one undo brings both back");

        // In show mode while not locked; the lock stays as it is.
        session.settings.show_mode = true;
        edit(&mut session, EditOp::RevertToSaved).unwrap();
        assert!(session.editor.show().cues.is_empty());
        session.settings.show_mode = false;
        edit(&mut session, EditOp::Undo).unwrap();
        edit(&mut session, EditOp::LockShowMode { locked: true }).unwrap();
        assert_eq!(edit(&mut session, EditOp::RevertToSaved), Err(AppError::ShowModeLocked.into()));
        session.settings.show_mode = false;
        edit(&mut session, EditOp::RevertToSaved).unwrap();
        assert!(session.editor.show().cues.is_empty() && session.editor.show().show_mode_locked);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nudge_moves_level_pan_and_rate_within_their_limits() {
        let dir = tempdir("nudge");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
        let id = session.editor.show().cues[0].id;
        let sound = |session: &Session| match &session.editor.show().cue(id).unwrap().kind {
            CueKind::Sound(s) => (s.volume_db, s.pan, s.speed.rate),
            _ => unreachable!(),
        };
        let nudge = |session: &mut Session, volume_db, pan, rate| {
            edit(session, EditOp::Nudge { cues: vec![id], volume_db, pan, rate }).unwrap();
        };
        let (db, ..) = sound(&session);
        nudge(&mut session, 1.0, 0.1, 1.0);
        let (after, pan, rate) = sound(&session);
        assert!((after - (db + 1.0)).abs() < 1e-9 && (pan - 0.1).abs() < 1e-9 && (rate - 101.0).abs() < 1e-9);
        nudge(&mut session, 100.0, 5.0, 100.0);
        let limits = session.editor.show().level_limits;
        assert_eq!(sound(&session), (limits.max_db, 1.0, 150.0), "within the limits");
        nudge(&mut session, -200.0, 0.0, 0.0);
        assert_eq!(sound(&session).0, jq_show::SILENCE_DB, "at the minimum it is silence");
        nudge(&mut session, 1.0, 0.0, 0.0);
        assert_eq!(sound(&session).0, limits.min_db + 1.0, "from silence it starts at the minimum");
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(sound(&session).0, jq_show::SILENCE_DB, "each nudge is an undo step");
        assert!(
            edit(
                &mut session,
                EditOp::Nudge { cues: vec![CueId::new()], volume_db: 1.0, pan: 0.0, rate: 0.0 }
            )
            .is_err()
        );
        // Quick steps (one run, as the program sends them) are one undo step.
        let before = sound(&session);
        let step = |session: &mut Session, volume_db: f64, pan: f64| {
            let op = EditOp::Nudge { cues: vec![id], volume_db, pan, rate: 0.0 };
            session.edit_in_run(op, 7, &mut Vec::new()).unwrap();
        };
        step(&mut session, 1.0, 0.0);
        step(&mut session, 1.0, 0.0);
        step(&mut session, 0.0, -0.1);
        assert_ne!(sound(&session), before);
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(sound(&session), before, "one undo takes back the whole run");
        nudge(&mut session, 0.0, 0.0, 200.0);
        let revision = session.editor.revision();
        nudge(&mut session, 0.0, 0.0, 1.0);
        assert_eq!(session.editor.revision(), revision, "at the limit already: no step");
        session.settings.show_mode = true;
        assert!(
            edit(&mut session, EditOp::Nudge { cues: vec![id], volume_db: 1.0, pan: 0.0, rate: 0.0 })
                .is_err()
        );
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What the command line does to the show is one undo step each; what it does comes back with the answer.
    #[test]
    fn commands_edit_and_play() {
        let dir = tempdir("command");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        for _ in 0..2 {
            edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
        }
        let ids: Vec<CueId> = session.editor.show().cues.iter().map(|cue| cue.id).collect();
        let levels = |session: &Session| -> Vec<(f64, f64)> {
            let cues = session.editor.show().cues.iter();
            cues.filter_map(|cue| match &cue.kind {
                CueKind::Sound(s) => Some((s.volume_db, s.speed.transpose)),
                _ => None,
            })
            .collect()
        };
        let run = |session: &mut Session, line: &str| {
            let command = command::parse(line).unwrap().unwrap();
            let (changed, done) = session.command(&command, &ids, &mut Vec::new());
            done.unwrap().map(|done| (changed, done))
        };
        let before = levels(&session);
        let (changed, done) = run(&mut session, "set volume -12 and transpose by -2").unwrap();
        assert!(changed && done.plan.edits && done.plan.cues == ids);
        assert_eq!(levels(&session), [(-12.0, -2.0); 2]);
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(levels(&session), before, "all of it is one undo step");
        run(&mut session, "selected set volume 90").unwrap();
        assert_eq!(levels(&session)[0].0, session.editor.show().level_limits.max_db);
        run(&mut session, "set volume -inf").unwrap();
        assert_eq!(levels(&session)[1].0, jq_show::SILENCE_DB);
        assert!(run(&mut session, "armed toggle").unwrap().0);
        assert!(session.editor.show().cues.iter().all(|cue| cue.disarmed));
        let problem = run(&mut session, "selected stop").unwrap_err();
        assert_eq!(problem, command::Problem::NotRunning { cues: ids.clone() });

        let show = |session: &Session| session.editor.show().clone();
        let numbers = |session: &Session| -> Vec<String> {
            session.editor.show().cues.iter().map(|cue| cue.number.clone()).collect()
        };
        let before = show(&session);
        for line in [
            "cue 1 thru 2 set title 'Both'",
            "cue 1 set number 7",
            "cue 2 set notes \"quiet please\"",
            "flag 'again'",
            "flag",
            "set pre-wait by 2 and volume -8 and color #abc",
            "set follow end by 3",
            "set fade-in 1.5",
            "cue 1 set midi 'note 1 60'",
            "cue 1 set loop forever",
            "cue 1 add marks 2 + 3",
            "cue 1 move after cue 2",
            "cue 1 link to cue 2",
            "cue 1 thru 2 group",
            "cue 1 duplicate",
            "cue 1 duplicate linked",
            "cue 1 duplicate linked after cue 2",
            "cue 1 thru 2 duplicate before cue 1",
            "cue 1 delete",
            "cue 1 cut",
            "paste",
            "paste before cue 1",
            "duplicate",
            "cut",
            "cue 2 replace",
        ] {
            let same = show(&session);
            let (changed, _) =
                run(&mut session, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
            assert!(changed, "{line}");
            assert_ne!(show(&session), same, "{line}");
            assert!(run(&mut session, "undo").unwrap().0);
            assert_eq!(show(&session), same, "{line} is one undo step");
        }
        assert_eq!(show(&session), before);
        for line in
            ["cue 1 set number 1", "cue 1 set bus 'main'", "cue 1 set volume -inf and pan 0", "cue 1 copy"]
        {
            assert!(!run(&mut session, line).unwrap().0, "{line} changes nothing: no undo step");
        }
        assert_eq!(show(&session), before);
        // All or nothing.
        assert!(run(&mut session, "set volume -3 and number 5").is_err());
        assert_eq!(show(&session), before);

        run(&mut session, "cue 1 move after cue 2").unwrap();
        assert_eq!(numbers(&session), ["2", "1"]);
        run(&mut session, "show renumber").unwrap();
        assert_eq!(numbers(&session), ["1", "2"]);
        run(&mut session, "undo 2").unwrap();
        assert_eq!(numbers(&session), ["1", "2"]);
        assert_eq!(show(&session), before);
        run(&mut session, "cue 1 set pre-wait 99:59:59").unwrap();
        run(&mut session, "cue 1 set pre-wait by 99:00:00").unwrap();
        let pre_wait = |session: &Session| session.editor.show().cue(ids[0]).unwrap().pre_wait;
        assert_eq!(pre_wait(&session), command::MAX_SECS, "not beyond the longest time");
        run(&mut session, "undo 2").unwrap();
        assert_eq!(pre_wait(&session), 0.0);
        let (_, done) = run(&mut session, "redo 9").unwrap();
        assert_eq!(done.plan.edit, Some(command::Edit::Redo(2)), "as many as there were");
        run(&mut session, "undo 2").unwrap();

        // What is new is named, to be selected; a group without what is in it.
        for (line, count) in
            [("cue 1 duplicate", 1), ("cue 1 thru 2 duplicate after cue 2", 2), ("cue 1 thru 2 group", 1)]
        {
            let (_, done) = run(&mut session, line).unwrap();
            assert_eq!(done.added.len(), count, "{line}");
            assert!(done.added.iter().all(|id| session.editor.show().index_of(*id).is_some()));
            run(&mut session, "undo").unwrap();
        }

        run(&mut session, "show set locked on").unwrap();
        assert!(session.settings.show_mode && session.editor.show().show_mode_locked);
        assert_eq!(run(&mut session, "show set mode edit"), Err(command::Problem::ModeLocked));
        run(&mut session, "show set locked off and mode edit").unwrap();
        assert!(!session.settings.show_mode && !session.editor.show().show_mode_locked);

        let wait = add_wait(&mut session);
        assert!(run(&mut session, "show set mode show").unwrap().0);
        assert!(session.settings.show_mode);
        assert!(run(&mut session, "cue 1 flag 'loud'").unwrap().0, "also during the show");
        for line in ["undo", "armed", "set volume 0"] {
            assert_eq!(run(&mut session, line), Err(command::Problem::ShowMode), "{line}");
        }
        let command = command::parse("selected start").unwrap().unwrap();
        let (changed, done) = session.command(&command, &[wait], &mut Vec::new());
        assert!(!changed && done.unwrap().is_ok());
        assert!(session.runner.runs(wait));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `normalized on` takes the offsets from what was measured, in the same undo step as the rest of the line, and says
    /// how many files are not measured yet.
    #[test]
    fn a_command_normalizes() {
        let dir = tempdir("command-normalize");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let inner = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner.clone()], ..GroupCue::default() }));
        let playlist = Cue::new(CueKind::Playlist(PlaylistCue::new(vec!["b.wav".into()])));
        let cues = vec![group.clone(), playlist.clone()];
        session.editor.change(|show| show.cues.clone_from(&cues));
        // Any edit: the runner gets the show with it.
        edit(&mut session, EditOp::SetNumbering { numbering: Numbering::default() }).unwrap();
        let loud = Loudness { lufs: Some(-10.0), peak_db: Some(-6.0) };
        session.media.insert("a.wav".into(), MediaFile { loudness: Some(loud), ..MediaFile::new(false) });
        let before = session.editor.show().clone();
        let command = command::parse("set volume -3 and normalized on").unwrap().unwrap();
        let mut notices = Vec::new();
        let (changed, done) = session.command(&command, &[group.id, inner.id, playlist.id], &mut notices);
        done.unwrap().unwrap();
        assert!(changed);
        assert_eq!(notices, [Notice::NormalizeWaiting { count: 1 }]);
        let CueKind::Sound(sound) = &session.editor.show().cue(inner.id).unwrap().kind else {
            unreachable!()
        };
        let target = session.editor.show().loudness_target;
        assert_eq!((sound.volume_db, sound.normalize_db), (-3.0, loud.offset(target, NORMALIZE_CEILING)));
        assert!(sound.normalize_db.is_some());
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(*session.editor.show(), before);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nudge_moves_level_and_pan_of_a_live_cue() {
        let mut cue = live("1", LiveCue::new("mic"));
        nudge(&mut cue, LevelLimits::default(), Nudge { volume_db: -2.0, pan: 0.5, rate: 10.0 }, &|_| None);
        assert_eq!(cue.kind, CueKind::Live(LiveCue { volume_db: -2.0, pan: 0.5, ..LiveCue::new("mic") }));
    }

    #[test]
    fn nudge_on_a_playlist_moves_what_is_heard() {
        let mut list = jq_show::PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
        list.items[1].overrides.pan = Some(-1.0);
        list.items[1].overrides.rate = Some(80.0);
        let mut cue = Cue::new(CueKind::Playlist(list));
        let limits = LevelLimits::default();
        let by = Nudge { volume_db: 1.0, pan: 0.5, rate: 10.0 };
        let values = |cue: &Cue| match &cue.kind {
            CueKind::Playlist(p) => {
                let own = &p.items[1].overrides;
                (p.volume_db, p.pan, p.speed.rate, own.pan, own.rate)
            }
            _ => unreachable!(),
        };
        let (db, ..) = values(&cue);
        nudge(&mut cue, limits, by, &|_| Some(1));
        assert_eq!(
            values(&cue),
            (db + 1.0, 0.0, 100.0, Some(-0.5), Some(90.0)),
            "the item's own pan and rate"
        );
        nudge(&mut cue, limits, by, &|_| Some(0));
        assert_eq!(
            values(&cue),
            (db + 2.0, 0.5, 110.0, Some(-0.5), Some(90.0)),
            "an item without: the playlist's"
        );
        nudge(&mut cue, limits, by, &|_| None);
        assert_eq!(
            values(&cue),
            (db + 3.0, 1.0, 120.0, Some(-0.5), Some(90.0)),
            "none plays: the playlist's"
        );
    }

    /// Flags are set in show mode, also in a locked show; the note after the flag is one undo step with it, and a cue
    /// that is gone refuses them all.
    #[test]
    fn flags_are_set_in_show_mode() {
        let dir = tempdir("flags");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let id = add_wait(&mut session);
        session.settings.show_mode = true;
        let flag = |note: &str| EditOp::SetFlags { flags: vec![(id, Some(note.into()))] };
        let now = |session: &Session| session.editor.show().cue(id).unwrap().flag.clone();
        session.edit_in_run(flag(""), 1, &mut Vec::new()).unwrap();
        assert_eq!(now(&session).as_deref(), Some(""));
        session.edit_in_run(flag("too loud"), 1, &mut Vec::new()).unwrap();
        assert_eq!(now(&session).as_deref(), Some("too loud"));
        let gone = EditOp::SetFlags { flags: vec![(id, None), (CueId::new(), None)] };
        assert_eq!(edit(&mut session, gone), Err(ShowError::CueNotFound.into()));
        session.settings.show_mode = false;
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(now(&session), None, "flag and note");
        edit(&mut session, EditOp::LockShowMode { locked: true }).unwrap();
        edit(&mut session, flag("late")).unwrap();
        assert_eq!(now(&session).as_deref(), Some("late"));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_locked_show_takes_no_edits() {
        let dir = tempdir("locked");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        add_wait(&mut session);
        edit(&mut session, EditOp::LockShowMode { locked: true }).unwrap();
        assert!(session.settings.show_mode, "locking enters show mode");
        assert_eq!(
            edit(&mut session, EditOp::AddWait { index: None, group: None }),
            Err(AppError::ShowModeLocked.into())
        );
        assert_eq!(edit(&mut session, EditOp::Undo), Err(AppError::ShowModeLocked.into()));
        assert_eq!(session.editor.show().cues.len(), 1);

        // Unlocking is an edit show mode takes.
        edit(&mut session, EditOp::LockShowMode { locked: false }).unwrap();
        assert!(session.settings.show_mode, "unlocking does not leave show mode");
        session.settings.show_mode = false;
        // An undo that brings the lock back enters show mode again.
        edit(&mut session, EditOp::Undo).unwrap();
        assert!(session.editor.show().show_mode_locked && session.settings.show_mode);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pasted_copies_get_new_ids_numbers_and_no_triggers() {
        let dir = tempdir("paste");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let a = add_wait(&mut session);
        add_wait(&mut session);
        edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
        let group = session.editor.show().cues.last().unwrap().id;
        edit(&mut session, EditOp::AddWait { index: None, group: Some(group) }).unwrap();
        let inner = group_cues(&session, group)[0].id;
        let mut cue = session.editor.show().cue(a).unwrap().clone();
        cue.hotkey = Some(Chord::new("F5", ""));
        cue.midi_trigger = Some(jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 });
        edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();

        assert!(!session.view().can_paste);
        assert_eq!(
            edit(&mut session, EditOp::Copy { ids: vec![CueId::new()] }),
            Err(ShowError::CueNotFound.into())
        );
        edit(&mut session, EditOp::Copy { ids: vec![a] }).unwrap();
        assert!(session.view().can_paste);
        edit(&mut session, EditOp::Undo).unwrap();
        assert!(session.editor.show().cue(a).unwrap().hotkey.is_none(), "copying was no undo step");
        edit(&mut session, EditOp::Redo).unwrap();

        edit(&mut session, EditOp::Paste { after: Some(a), linked: false }).unwrap();
        let copy = &session.editor.show().cues[1];
        assert_ne!(copy.id, a);
        assert_eq!((copy.number.as_str(), copy.hotkey.clone(), copy.midi_trigger), ("1.5", None, None));
        assert_eq!(copy.link, None);
        edit(&mut session, EditOp::Paste { after: Some(inner), linked: false }).unwrap();
        assert_eq!(numbers(group_cues(&session, group)), ["3.1", "3.2"], "a number of the group");

        edit(&mut session, EditOp::Paste { after: None, linked: true }).unwrap();
        let linked = session.editor.show().cues.last().unwrap();
        assert!(linked.link.is_some());
        assert_eq!(linked.link, session.editor.show().cue(a).unwrap().link, "the original is linked too");

        // Groups go into groups, three deep at most.
        edit(&mut session, EditOp::Copy { ids: vec![group] }).unwrap();
        edit(&mut session, EditOp::Paste { after: Some(inner), linked: false }).unwrap();
        let in_copy = group_cues(&session, group)
            .iter()
            .find_map(|cue| match &cue.kind {
                CueKind::Group(copy) => copy.cues.first().map(|cue| cue.id),
                _ => None,
            })
            .expect("the copy in the group");
        edit(&mut session, EditOp::Copy { ids: vec![group] }).unwrap();
        assert_eq!(
            edit(&mut session, EditOp::Paste { after: Some(in_copy), linked: false }),
            Err(AppError::NoGroupInGroup.into()),
            "two levels into the second"
        );
        // Scene markers stay out of groups.
        edit(&mut session, EditOp::AddScene { index: None }).unwrap();
        let scene = session.editor.show().cues.last().unwrap().id;
        edit(&mut session, EditOp::Copy { ids: vec![scene] }).unwrap();
        assert_eq!(
            edit(&mut session, EditOp::Paste { after: Some(inner), linked: false }),
            Err(AppError::SceneMainOnly.into())
        );
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_pasted_groups_cues_are_numbered_after_it() {
        let dir = tempdir("paste-group");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        add_wait(&mut session);
        edit(&mut session, EditOp::AddGroup { index: None, group: None }).unwrap();
        let group = session.editor.show().cues[1].id;
        for _ in 0..3 {
            edit(&mut session, EditOp::AddWait { index: None, group: Some(group) }).unwrap();
        }
        let mut bare = group_cues(&session, group)[1].clone();
        bare.number.clear();
        edit(&mut session, EditOp::UpdateCue { cue: Box::new(bare) }).unwrap();
        let numbers = |session: &Session, index: usize| {
            let cue = &session.editor.show().cues[index];
            (
                cue.number.clone(),
                group_cues(session, cue.id).iter().map(|c| c.number.clone()).collect::<Vec<_>>(),
            )
        };
        let expected =
            |group: &str, inside: [&str; 3]| (group.to_owned(), inside.map(str::to_owned).to_vec());
        assert_eq!(numbers(&session, 1), expected("2", ["2.1", "", "2.3"]));

        edit(&mut session, EditOp::Copy { ids: vec![group] }).unwrap();
        edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
        edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
        assert_eq!(numbers(&session, 1), expected("2", ["2.1", "", "2.3"]));
        assert_eq!(numbers(&session, 2), expected("3", ["3.1", "", "3.2"]));
        assert_eq!(numbers(&session, 3), expected("4", ["4.1", "", "4.2"]));

        // Moved by cutting: nothing has its numbers, so it keeps them.
        edit(&mut session, EditOp::Cut { ids: vec![group] }).unwrap();
        edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
        assert_eq!(numbers(&session, 3), expected("2", ["2.1", "", "2.3"]));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cut_and_paste_replace_swap_cues_in_one_step() {
        let dir = tempdir("replace");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let (a, b, c) = (add_wait(&mut session), add_wait(&mut session), add_wait(&mut session));
        let title = |session: &mut Session, id: CueId, title: &str| {
            let mut cue = session.editor.show().cue(id).unwrap().clone();
            cue.title = title.into();
            edit(session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
        };
        title(&mut session, a, "A");
        title(&mut session, c, "C");
        let titles = |session: &Session| -> Vec<String> {
            session.editor.show().cues.iter().map(|c| c.title.clone()).collect()
        };

        edit(&mut session, EditOp::Cut { ids: vec![c] }).unwrap();
        assert_eq!(titles(&session), ["A", "Wait"]);
        edit(&mut session, EditOp::PasteReplace { ids: vec![a], swap: true }).unwrap();
        assert_eq!(titles(&session), ["C", "Wait"]);
        assert_eq!(session.editor.show().cues[1].id, b);
        // The replaced cue is on the clipboard now.
        edit(&mut session, EditOp::Paste { after: None, linked: false }).unwrap();
        assert_eq!(titles(&session), ["C", "Wait", "A"]);

        edit(&mut session, EditOp::Undo).unwrap();
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(titles(&session), ["A", "Wait"], "deleting and pasting were one step");
        edit(&mut session, EditOp::PasteReplace { ids: vec![], swap: false }).unwrap();
        assert_eq!(titles(&session), ["A", "Wait"], "nothing to replace");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn show_settings_are_checked_before_they_change() {
        let dir = tempdir("show-settings");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let watch =
            |id: &str, name: &str, countdown| Stopwatch { id: id.into(), name: name.into(), countdown };
        for bad in [
            vec![watch("w", "Pause", Some(0.0))],
            vec![watch("w", "Pause", Some(MAX_COUNTDOWN + 1.0))],
            vec![watch("w", "Pause", None), watch("w", "Akt", None)],
            vec![watch(" ", "Pause", None)],
            vec![watch("w", " ", None)],
        ] {
            assert!(
                edit(&mut session, EditOp::SetStopwatches { stopwatches: bad.clone() }).is_err(),
                "{bad:?}"
            );
        }
        assert!(session.editor.show().stopwatches.is_empty());
        let fine = vec![watch("w", "Pause", Some(900.0)), watch("v", "Akt", None)];
        edit(&mut session, EditOp::SetStopwatches { stopwatches: fine.clone() }).unwrap();
        assert_eq!(session.editor.show().stopwatches, fine);

        let device = |id: &str, host: &str, port| NetDevice {
            id: id.into(),
            name: "Licht".into(),
            host: host.into(),
            port,
            template: None,
        };
        for bad in [
            vec![device("l", "", 8000)],
            vec![device("l", "10.0.0.2", 0)],
            vec![device("l", "10.0.0.2", 8000), device("l", "10.0.0.3", 8000)],
        ] {
            assert!(edit(&mut session, EditOp::SetDevices { devices: bad.clone() }).is_err(), "{bad:?}");
        }
        edit(&mut session, EditOp::SetDevices { devices: vec![device("l", "10.0.0.2", 8000)] }).unwrap();
        edit(&mut session, EditOp::AddOsc { index: None, group: None }).unwrap();
        let osc = session.editor.show().cues.last().unwrap();
        assert!(matches!(&osc.kind, CueKind::Osc(o) if o.device.as_deref() == Some("l")), "the first device");

        assert!(edit(&mut session, EditOp::SetNormalization { target: -50.0, on_import: true }).is_err());
        edit(&mut session, EditOp::SetNormalization { target: -23.0, on_import: true }).unwrap();
        let show = session.editor.show();
        assert_eq!((show.loudness_target, show.normalize_on_import), (-23.0, true));

        let fade = Exclusive { on: true, fade: -1.0, ..Exclusive::default() };
        assert!(edit(&mut session, EditOp::SetExclusive { exclusive: fade }).is_err(), "no negative fade");
        let mut cue = session.editor.show().cues.last().unwrap().clone();
        cue.others = Some(jq_show::OthersEffect { duck_db: 5.0, ..Default::default() });
        let changed = EditOp::UpdateCue { cue: Box::new(cue.clone()) };
        assert!(edit(&mut session, changed).is_err(), "ducking lowers");
        for (threshold_db, fits) in [(3.0, false), (f64::NAN, false), (-30.0, true)] {
            let key = Some(jq_show::DuckKey { threshold_db, ..Default::default() });
            cue.others = Some(jq_show::OthersEffect { key, ..Default::default() });
            let changed = EditOp::UpdateCue { cue: Box::new(cue.clone()) };
            assert_eq!(edit(&mut session, changed).is_ok(), fits, "{threshold_db}");
        }
        let on = Exclusive { on: true, ..Exclusive::default() };
        edit(&mut session, EditOp::SetExclusive { exclusive: on.clone() }).unwrap();
        assert_eq!(session.editor.show().exclusive, on);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cue_edits_are_checked_and_capped() {
        let dir = tempdir("update");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
        let mut sound = session.editor.show().cues[0].clone();
        let wait = add_wait(&mut session);

        if let CueKind::Sound(s) = &mut sound.kind {
            s.volume_db = 20.0;
        }
        edit(&mut session, EditOp::UpdateCue { cue: Box::new(sound.clone()) }).unwrap();
        let volume = |session: &Session| match &session.editor.show().cues[0].kind {
            CueKind::Sound(s) => s.volume_db,
            _ => panic!(),
        };
        assert_eq!(volume(&session), LevelLimits::default().max_db, "capped at the show's maximum");
        let unknown = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        assert_eq!(
            edit(&mut session, EditOp::UpdateCue { cue: Box::new(unknown.clone()) }),
            Err(ShowError::CueNotFound.into())
        );
        assert_eq!(
            edit(&mut session, EditOp::UpdateCues { cues: vec![sound.clone(), unknown] }),
            Err(ShowError::CueNotFound.into())
        );
        sound.hotkey = Some(Chord::new("Space", " "));
        assert!(edit(&mut session, EditOp::UpdateCue { cue: Box::new(sound.clone()) }).is_err(), "GO's key");

        // New limits bring the volumes in at once.
        assert!(
            edit(&mut session, EditOp::SetLevelLimits { limits: LevelLimits { max_db: 0.0, min_db: -3.0 } })
                .is_err()
        );
        edit(&mut session, EditOp::SetLevelLimits { limits: LevelLimits { max_db: -6.0, min_db: -60.0 } })
            .unwrap();
        assert_eq!(volume(&session), -6.0);
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(volume(&session), 6.0, "with the limits, in one step");

        assert_eq!(
            edit(&mut session, EditOp::SetCueType { ids: vec![wait], kind: ControlKind::Pan }),
            Err(AppError::ConvertControlOnly.into())
        );
        edit(
            &mut session,
            EditOp::AddControl { kind: ControlKind::Volume, index: None, targets: None, group: None },
        )
        .unwrap();
        let fade = session.editor.show().cues.last().unwrap().id;
        edit(&mut session, EditOp::SetCueType { ids: vec![fade], kind: ControlKind::Pan }).unwrap();
        assert!(matches!(session.editor.show().cue(fade).unwrap().kind, CueKind::Pan(_)));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn picked_files_are_stored_relative_linked_or_copied() {
        let dir = tempdir("import");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let media = session.file.media_dir();
        let outside = dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        for path in [
            media.join("inside.wav"),
            media.join("clash.wav"),
            outside.join("clash.wav"),
            outside.join("far.wav"),
        ] {
            std::fs::write(&path, path.to_string_lossy().as_bytes()).unwrap();
        }
        let add = |session: &mut Session, path: PathBuf, import: Import| {
            let mut notices = Vec::new();
            session
                .edit(EditOp::AddSounds { paths: vec![path], index: None, import, group: None }, &mut notices)
                .unwrap();
            notices
        };
        let last_file = |session: &Session| match &session.editor.show().cues.last().unwrap().kind {
            CueKind::Sound(s) => s.file.clone(),
            _ => panic!(),
        };
        let copy = |choice: Option<OnClash>| Import {
            copy_outside: true,
            on_clash: choice.map(|c| (outside.join("clash.wav"), c)).into_iter().collect(),
        };

        assert!(add(&mut session, media.join("inside.wav"), Import::default()).is_empty());
        assert_eq!(last_file(&session), "inside.wav");
        assert_eq!(session.editor.show().cues[0].title, "inside");

        let notices = add(&mut session, outside.join("far.wav"), Import::default());
        assert!(
            matches!(&notices[..], [Notice::OutsideShowFolder { path }] if path.contains("far.wav")),
            "{notices:?}"
        );
        let linked = last_file(&session);
        assert!(Path::new(&linked).is_absolute() && !linked.contains('\\'), "{linked}");

        let count = session.editor.show().cues.len();
        assert!(add(&mut session, outside.join("clash.wav"), copy(Some(OnClash::Skip))).is_empty());
        assert_eq!(session.editor.show().cues.len(), count, "skipped");
        add(&mut session, outside.join("clash.wav"), copy(Some(OnClash::UseExisting)));
        assert_eq!(last_file(&session), "clash.wav");
        assert!(session.copies.is_empty(), "the file there is used");

        let notices = add(&mut session, outside.join("clash.wav"), copy(None));
        let renamed = last_file(&session);
        assert_ne!(renamed, "clash.wav");
        assert!(
            matches!(&notices[..], [Notice::NameTaken { stored, .. }] if stored == &renamed),
            "{notices:?}"
        );
        assert!(session.view().cue_info.values().any(|i| i.importing), "plays once copied");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !session.copies.is_empty() && Instant::now() < deadline {
            session.media_tick(&mut Vec::new());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            std::fs::read(media.join(&renamed)).unwrap(),
            std::fs::read(outside.join("clash.wav")).unwrap()
        );
        let gone = EditOp::AddSounds {
            paths: vec![outside.join("gone.wav")],
            index: None,
            import: Import::default(),
            group: None,
        };
        let error = edit(&mut session, gone).unwrap_err();
        assert!(error.to_string().contains("gone.wav"), "{error}");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    const X32: &str = "ddad2594-fb4e-4094-9c37-e7f283ecf29f";

    fn add_preset(
        session: &mut Session,
        preset: &str,
        params: &[(&str, f64)],
        notices: &mut Vec<Notice>,
    ) -> CueId {
        let params =
            params.iter().map(|(key, value)| (key.to_string(), ParamValue::Number(*value))).collect();
        let op = EditOp::AddPreset {
            library: X32.parse().unwrap(),
            preset: preset.into(),
            params,
            index: None,
            group: None,
        };
        session.edit(op, notices).unwrap();
        session.editor.show().cues.last().unwrap().id
    }

    fn osc_of(session: &Session, id: CueId) -> OscCue {
        match &session.editor.show().cue(id).unwrap().kind {
            CueKind::Osc(osc) => osc.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn preset_state(session: &Session, id: CueId) -> PresetState {
        session.cue_info(session.editor.show().cue(id).unwrap()).unwrap().preset.unwrap()
    }

    #[test]
    fn presets_add_cues_and_their_device_in_one_step() {
        let dir = tempdir("preset-add");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let mut notices = Vec::new();
        let mute = add_preset(&mut session, "ch-mute", &[("ch", 5.0)], &mut notices);
        let cue = session.editor.show().cue(mute).unwrap();
        assert_eq!((cue.number.as_str(), cue.title.as_str()), ("1", "Ch 5: Mute"));
        assert_eq!(osc_of(&session, mute).messages[0].address, "/ch/05/mix/on");
        let devices = &session.editor.show().devices;
        assert_eq!(devices.len(), 1);
        assert_eq!((devices[0].id.as_str(), devices[0].host.as_str(), devices[0].port), ("x32", "", 10023));
        assert_eq!(osc_of(&session, mute).device.as_deref(), Some("x32"));
        assert!(matches!(&notices[..], [Notice::LibraryDeviceAdded { port: 10023, .. }]));
        // The next one goes to the same device.
        notices.clear();
        let scene = add_preset(&mut session, "scene", &[("scene", 3.0)], &mut notices);
        assert_eq!(osc_of(&session, scene).device.as_deref(), Some("x32"));
        assert_eq!(session.editor.show().devices.len(), 1);
        assert!(notices.is_empty());
        assert!(
            matches!(preset_state(&session, scene), PresetState::Linked { ref modified, update: None, .. } if modified.is_empty())
        );
        // Undo takes the cue and the device it brought.
        edit(&mut session, EditOp::Undo).unwrap();
        edit(&mut session, EditOp::Undo).unwrap();
        assert!(session.editor.show().cues.is_empty() && session.editor.show().devices.is_empty());
        // Out-of-range parameters change nothing.
        let op = EditOp::AddPreset {
            library: X32.parse().unwrap(),
            preset: "ch-mute".into(),
            params: BTreeMap::from([("ch".to_string(), ParamValue::Number(33.0))]),
            index: None,
            group: None,
        };
        assert!(matches!(edit(&mut session, op), Err(Error::App(AppError::Preset { .. }))));
        assert!(session.editor.show().cues.is_empty());
    }

    #[test]
    fn preset_cues_reset_per_field_or_whole_and_take_new_parameters() {
        let dir = tempdir("preset-reset");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let id = add_preset(&mut session, "ch-fader", &[("ch", 2.0), ("level", -10.0)], &mut Vec::new());
        let mut cue = session.editor.show().cue(id).unwrap().clone();
        cue.notes = "check".into();
        cue.pre_wait = 2.0;
        if let CueKind::Osc(osc) = &mut cue.kind {
            osc.messages[0].address = "/ch/03/mix/fader".into();
        }
        edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
        let PresetState::Linked { modified, .. } = preset_state(&session, id) else { panic!() };
        assert_eq!(modified, vec!["messages", "notes", "pre_wait"]);
        edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: Some(vec!["messages".into()]) })
            .unwrap();
        assert_eq!(osc_of(&session, id).messages[0].address, "/ch/02/mix/fader");
        assert_eq!(session.editor.show().cue(id).unwrap().notes, "check");
        edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: None }).unwrap();
        let cue = session.editor.show().cue(id).unwrap();
        assert_eq!((cue.notes.as_str(), cue.pre_wait, cue.number.as_str()), ("", 0.0, "1"));
        // Other parameters: the address and title follow, the rest stays.
        let mut with_notes = cue.clone();
        with_notes.notes = "kept".into();
        edit(&mut session, EditOp::UpdateCue { cue: Box::new(with_notes) }).unwrap();
        let params = BTreeMap::from([
            ("ch".to_string(), ParamValue::Number(7.0)),
            ("level".into(), ParamValue::Number(0.0)),
        ]);
        edit(&mut session, EditOp::SetPresetParams { id, params }).unwrap();
        let cue = session.editor.show().cue(id).unwrap();
        assert_eq!((cue.title.as_str(), cue.notes.as_str()), ("Ch 7 fader to 0 dB", "kept"));
        assert_eq!(osc_of(&session, id).messages[0].args, vec![jq_show::OscArg::Float(0.75)]);
        assert_eq!(cue.preset.as_ref().unwrap().params["ch"], ParamValue::Number(7.0));
        // Detached, it is a plain cue.
        edit(&mut session, EditOp::DetachPreset { ids: vec![id] }).unwrap();
        assert!(session.editor.show().cue(id).unwrap().preset.is_none());
        assert!(matches!(
            edit(&mut session, EditOp::ResetToPreset { ids: vec![id], fields: None }),
            Err(Error::App(AppError::NotFromPreset))
        ));
    }

    #[test]
    fn a_show_works_without_the_library_its_cues_came_from() {
        let dir = tempdir("preset-missing");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let id = add_preset(&mut session, "dca-mute", &[("n", 4.0)], &mut Vec::new());
        let made = session.editor.show().clone();
        save(&mut session, &writer).unwrap();
        drop(session);
        // Another machine: no libraries at all.
        let mut elsewhere = open_session_with(&dir, &writer, Libraries::none(), &mut Vec::new());
        let show = elsewhere.editor.show();
        assert_eq!(show.cues, made.cues, "the cue is all in the show file");
        assert_eq!(show.devices, made.devices);
        assert_eq!(osc_of(&elsewhere, id).messages[0].address, "/dca/4/on");
        assert!(matches!(preset_state(&elsewhere, id), PresetState::Missing));
        // It edits like any cue; only resetting needs the library.
        let mut cue = elsewhere.editor.show().cue(id).unwrap().clone();
        cue.title = "Band off".into();
        edit(&mut elsewhere, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
        assert!(matches!(
            edit(&mut elsewhere, EditOp::ResetToPreset { ids: vec![id], fields: None }),
            Err(Error::App(AppError::LibraryNotFound))
        ));
        assert_eq!(elsewhere.editor.show().cue(id).unwrap().preset, made.cues[0].preset);
    }

    #[test]
    fn a_cue_saved_as_a_preset_links_to_it_and_its_cues_reuse_the_device() {
        let dir = tempdir("preset-save");
        let libraries_dir = dir.join("libraries");
        let (writer, _) = Writer::spawn();
        let mut session = open_session_with(
            &dir,
            &writer,
            Libraries::load(Some(libraries_dir), None, None),
            &mut Vec::new(),
        );
        edit(
            &mut session,
            EditOp::SetDevices {
                devices: vec![NetDevice {
                    id: "lx".into(),
                    name: "Desk".into(),
                    host: "10.0.0.9".into(),
                    port: 9000,
                    template: None,
                }],
            },
        )
        .unwrap();
        edit(&mut session, EditOp::AddOsc { index: None, group: None }).unwrap();
        let id = session.editor.show().cues[0].id;
        let library = session
            .libraries
            .create(jq_library::Text(BTreeMap::from([("en".into(), "Mine".into())])), String::new())
            .unwrap();
        let draft: jq_library::PresetDraft = serde_json::from_value(serde_json::json!({
            "title": { "en": "Go {pb}" },
            "params": [{
                "id": "pb", "label": { "en": "Playback" }, "type": "int", "min": 1, "max": 10, "default": 1,
                "targets": [{ "pointer": "/messages/0/address", "segment": 2 }]
            }]
        }))
        .unwrap();
        // The default cue sends "/pb/1/go".
        edit(&mut session, EditOp::SavePreset { id, library, draft, link: true }).unwrap();
        let cue = session.editor.show().cue(id).unwrap();
        let reference = cue.preset.clone().unwrap();
        assert_eq!(
            (reference.preset.as_str(), reference.params["pb"].clone()),
            ("go-pb", ParamValue::Number(1.0))
        );
        assert_eq!(
            session.editor.show().devices[0].template,
            Some(DeviceTemplateRef { library, device: "desk".into() })
        );
        // A cue from the new preset goes to the same device, adding none.
        let mut notices = Vec::new();
        let op = EditOp::AddPreset {
            library,
            preset: "go-pb".into(),
            params: BTreeMap::from([("pb".to_string(), ParamValue::Number(4.0))]),
            index: None,
            group: None,
        };
        session.edit(op, &mut notices).unwrap();
        assert!(notices.is_empty());
        let added = session.editor.show().cues.last().unwrap().id;
        assert_eq!(osc_of(&session, added).device.as_deref(), Some("lx"));
        assert_eq!(osc_of(&session, added).messages[0].address, "/pb/4/go");
        assert_eq!(session.editor.show().devices.len(), 1);
        // Bundled libraries are not changed in place.
        let x32: uuid::Uuid = X32.parse().unwrap();
        let draft = serde_json::from_value(serde_json::json!({ "title": { "en": "X" } })).unwrap();
        assert!(matches!(
            edit(&mut session, EditOp::SavePreset { id, library: x32, draft, link: false }),
            Err(Error::App(AppError::LibraryNotOwn))
        ));
    }

    fn board(session: &mut Session, op: BoardOp) -> Result<(), Error> {
        edit(session, EditOp::Board(op))
    }

    /// Carries out an op that adds cues with them on buttons.
    fn fill(session: &mut Session, cell: Cell, op: EditOp) -> Result<(), Error> {
        let page = session.show().soundboard.first().map(|page| page.id);
        board(session, BoardOp::Fill { page, cell, op: Box::new(op) })
    }

    /// The cells of the first page's buttons and the titles of their cues, row by row.
    fn board_titles(session: &Session) -> Vec<(u8, u8, String)> {
        let show = session.show();
        let mut titles: Vec<_> = show.soundboard[0]
            .buttons
            .iter()
            .map(|b| (b.cell.row, b.cell.column, show.cue(b.cue_id().unwrap()).unwrap().title.clone()))
            .collect();
        titles.sort();
        titles
    }

    #[test]
    fn files_dropped_on_the_board_fill_cells_and_are_known_everywhere() {
        let dir = tempdir("board-files");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let media = session.media_dir();
        std::fs::create_dir_all(&media).unwrap();
        let paths: Vec<PathBuf> = ["a.wav", "b.wav", "c.wav"].iter().map(|name| media.join(name)).collect();
        paths.iter().for_each(|path| std::fs::write(path, b"x").unwrap());
        let sounds = |paths: &[PathBuf]| EditOp::AddSounds {
            paths: paths.to_vec(),
            index: None,
            import: Import::default(),
            group: None,
        };
        fill(&mut session, Cell::new(4, 0), sounds(&paths[..2])).unwrap();
        let show = session.show();
        assert_eq!((show.soundboard.len(), show.cues.len()), (1, 0), "a first page, nothing in the list");
        assert_eq!(board_titles(&session), [(0, 4, "a".into()), (1, 0, "b".into())]);
        let cue = session.show().board_cues().next().unwrap().clone();
        assert_eq!((cue.number.as_str(), cue.second_trigger), ("", SecondTrigger::Restart));
        let used = session.used_media().unwrap().files;
        assert_eq!(used, ["a.wav", "b.wav"], "the clean-up leaves them");
        assert!(session.media.contains_key("a.wav"), "their lengths are read");

        // Relinked like a cue of the list.
        let op = EditOp::RelinkFile {
            old_path: "a.wav".into(),
            path: paths[2].clone(),
            import: Import::default(),
        };
        edit(&mut session, op).unwrap();
        assert_eq!(session.show().cue(cue.id).unwrap().media_files(), ["c.wav"]);

        save(&mut session, &writer).unwrap();
        let before = session.show().clone();
        drop(session);
        let mut session = open_session(&dir, &writer);
        assert_eq!(session.show(), &before, "saved and read again");
        edit(&mut session, EditOp::Delete { ids: vec![cue.id] }).unwrap();
        assert_eq!(session.show().buttons().count(), 1);
        assert!(session.used_media().unwrap().files.contains(&"c.wav".to_owned()), "undo brings it back");
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(session.show(), &before);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cues_move_between_the_list_and_the_board_by_the_clipboard() {
        let dir = tempdir("board-clipboard");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let placeholder = || EditOp::AddPlaceholder { index: None, group: None };
        edit(&mut session, placeholder()).unwrap();
        let listed = session.show().cues[0].id;
        edit(&mut session, EditOp::Copy { ids: vec![listed] }).unwrap();
        let paste = || EditOp::Paste { after: None, linked: false };
        fill(&mut session, Cell::new(1, 1), paste()).unwrap();
        let own = session.show().board_cues().next().unwrap().id;
        assert_ne!(own, listed);

        // A copy of the button and what is pasted "after" it go beside it, never into the list.
        edit(&mut session, EditOp::Duplicate { id: own, linked: false }).unwrap();
        edit(&mut session, EditOp::Paste { after: Some(own), linked: false }).unwrap();
        let cells: Vec<Cell> = session.show().buttons().map(|button| button.cell).collect();
        assert_eq!(cells, [Cell::new(1, 1), Cell::new(2, 1), Cell::new(3, 1)]);
        assert_eq!(session.show().cues.len(), 1);

        // In place of a button, as one step.
        edit(&mut session, EditOp::PasteReplace { ids: vec![own], swap: false }).unwrap();
        assert!(session.show().cue(own).is_none());
        assert!(session.show().soundboard[0].at(Cell::new(1, 1)).is_some());
        edit(&mut session, EditOp::Undo).unwrap();
        assert!(session.show().cue(own).is_some());

        // Back into the list it gets a number again.
        edit(&mut session, EditOp::Cut { ids: vec![own] }).unwrap();
        edit(&mut session, paste()).unwrap();
        assert_eq!(numbers(&session.show().cues), ["1", "2"]);
        assert_eq!(session.show().buttons().count(), 2);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn buttons_swap_and_pages_keep_room_for_them() {
        let dir = tempdir("board-cells");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let goto = || EditOp::AddGoto { index: None, group: None };
        fill(&mut session, Cell::new(0, 0), goto()).unwrap();
        fill(&mut session, Cell::new(4, 3), goto()).unwrap();
        board(&mut session, BoardOp::AddPage).unwrap();
        let (first, second) = (session.show().soundboard[0].id, session.show().soundboard[1].id);
        let ids: Vec<ButtonId> = session.show().buttons().map(|button| button.id).collect();
        let place = |session: &Session, id: ButtonId| {
            let page = session.show().soundboard.iter().position(|p| p.buttons.iter().any(|b| b.id == id));
            (page.unwrap(), session.show().button(id).unwrap().cell)
        };
        let step = |button, page, cell| BoardOp::MoveButton { button, page, cell };
        board(&mut session, step(ids[0], first, Cell::new(4, 3))).unwrap();
        assert_eq!(place(&session, ids[0]), (0, Cell::new(4, 3)));
        assert_eq!(place(&session, ids[1]), (0, Cell::new(0, 0)));
        board(&mut session, step(ids[0], second, Cell::new(2, 2))).unwrap();
        assert_eq!(place(&session, ids[0]), (1, Cell::new(2, 2)));
        assert!(board(&mut session, step(ids[0], second, Cell::new(5, 0))).is_err(), "outside the grid");

        let small = BoardPage { columns: 1, rows: 1, ..session.show().soundboard[1].clone() };
        board(&mut session, BoardOp::SetPage { page: BoardPage { buttons: vec![], ..small } }).unwrap();
        let page = &session.show().soundboard[1];
        assert_eq!((page.columns, page.rows, page.buttons.len()), (3, 3, 1));

        board(&mut session, BoardOp::DuplicatePage { page: second }).unwrap();
        board(&mut session, BoardOp::MovePage { page: second, to: 0 }).unwrap();
        assert_eq!(session.show().soundboard[0].id, second);
        board(&mut session, BoardOp::DeletePage { page: second }).unwrap();
        assert_eq!(session.show().soundboard.len(), 2);
        edit(&mut session, EditOp::Undo).unwrap();
        assert_eq!(session.show().soundboard[0].buttons.len(), 1, "page and buttons in one step");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_full_page_grows_and_then_refuses() {
        let dir = tempdir("board-full");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let placeholder = || EditOp::AddPlaceholder { index: None, group: None };
        for _ in 0..21 {
            fill(&mut session, Cell::new(0, 0), placeholder()).unwrap();
        }
        assert_eq!(session.show().soundboard[0].rows, 5);
        for _ in 21..50 {
            fill(&mut session, Cell::new(0, 0), placeholder()).unwrap();
        }
        let refused = fill(&mut session, Cell::new(0, 0), placeholder());
        assert!(matches!(refused, Err(Error::App(AppError::BoardFull { free: 0, wanted: 1 }))));
        let wait = EditOp::AddWait { index: None, group: None };
        assert!(matches!(fill(&mut session, Cell::new(0, 0), wait), Err(Error::App(AppError::NotOnBoard))));
        // A refused one leaves nothing behind that would send the next cue to the board.
        edit(&mut session, placeholder()).unwrap();
        assert_eq!(session.show().cues.len(), 1);
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_button_starting_a_listed_cue_has_triggers_of_its_own() {
        let dir = tempdir("board-link");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
        let listed = session.show().cues[0].id;
        let links = BoardOp::AddLinks { page: None, cell: Cell::new(0, 0), cues: vec![listed] };
        board(&mut session, links).unwrap();
        let button = session.show().buttons().next().unwrap().id;
        let key = Chord::new("KeyB", "b");
        let with = |hotkey: &Chord| BoardOp::SetLink {
            button,
            link: ButtonLink { hotkey: Some(hotkey.clone()), ..ButtonLink::new(listed) },
        };
        assert!(board(&mut session, with(&Chord::new("Space", " "))).is_err(), "GO's key");
        board(&mut session, with(&key)).unwrap();
        assert_eq!(session.show().buttons().next().unwrap().hotkey(), Some(&key));
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn listed_cues_are_copied_onto_buttons_with_their_references() {
        let dir = tempdir("board-copies");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        for _ in 0..2 {
            edit(&mut session, EditOp::AddPlaceholder { index: None, group: None }).unwrap();
        }
        edit(&mut session, EditOp::AddGoto { index: None, group: None }).unwrap();
        let ids: Vec<CueId> = session.show().cues.iter().map(|cue| cue.id).collect();
        let (first, stop, goto) = (ids[0], ids[1], ids[2]);
        session.editor.change(|show| {
            show.cues[0].hotkey = Some(Chord::new("KeyB", "b"));
            show.cues[1].kind = CueKind::StartStop(jq_show::StartStopCue::new(
                Targets::Cues(vec![first]),
                jq_show::StartStopAction::Stop,
            ));
            if let CueKind::GoTo(go) = &mut show.cues[2].kind {
                go.target = Some(first);
            }
        });
        let copies = BoardOp::AddCopies { page: None, cell: Cell::new(0, 0), cues: vec![goto, stop, first] };
        board(&mut session, copies).unwrap();
        let show = session.show();
        assert_eq!(show.cues.len(), 3, "the list keeps its cues");
        let own: Vec<&Cue> = show.board_cues().collect();
        assert_eq!(own.len(), 3);
        assert!(own.iter().all(|cue| cue.number.is_empty() && cue.hotkey.is_none()), "no number, no key");
        assert!(own.iter().all(|cue| !ids.contains(&cue.id)));
        let CueKind::StartStop(control) = &own[1].kind else { panic!("in list order: {:?}", own[1].kind) };
        assert_eq!(control.targets, Targets::Cues(vec![own[0].id]), "it acts on the copy");
        let CueKind::GoTo(go) = &own[2].kind else { panic!("{:?}", own[2].kind) };
        assert_eq!(go.target, Some(first), "only the list's cues can be gone to");
        assert_eq!(show.cues[0].hotkey, Some(Chord::new("KeyB", "b")), "the original keeps its key");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_button_can_do_an_action_instead_of_starting_a_cue() {
        let dir = tempdir("board-action");
        let (writer, _) = Writer::spawn();
        let mut session = open_session(&dir, &writer);
        let add = |page, action| BoardOp::AddAction { page, cell: Cell::new(1, 0), action };
        board(&mut session, add(None, jq_show::BoardAction::FadeAll)).unwrap();
        let page = session.show().soundboard[0].id;
        board(&mut session, add(Some(page), jq_show::BoardAction::OpenPage(page))).unwrap();
        let buttons: Vec<_> = session.show().buttons().map(|b| (b.id, b.cell, b.content.clone())).collect();
        assert_eq!(buttons[1].1, Cell::new(2, 0), "the next free cell");

        let (button, ButtonContent::Action(action)) = (buttons[0].0, &buttons[0].2) else { unreachable!() };
        let with = |hotkey, label: &str| BoardOp::SetAction {
            button,
            action: ButtonAction { hotkey: Some(hotkey), label: Some(label.into()), ..action.clone() },
        };
        assert!(board(&mut session, with(Chord::new("Space", " "), "")).is_err(), "GO's key");
        board(&mut session, with(Chord::new("KeyB", "b"), " ")).unwrap();
        session.learning = Some(LearnTarget::Button { button });
        session.handle_midi(&[0x90, 60, 100], &mut Vec::new(), &mut Vec::new());
        let ButtonContent::Action(action) = &session.show().button(button).unwrap().content else {
            unreachable!()
        };
        assert_eq!((action.label.as_deref(), action.action), (None, jq_show::BoardAction::FadeAll));
        assert!(action.hotkey.is_some() && action.midi_trigger.is_some());
        let link = ButtonLink::new(CueId::new());
        assert!(board(&mut session, BoardOp::SetLink { button, link }).is_err(), "it stays an action");
        drop(session);
        writer.flush_all();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
