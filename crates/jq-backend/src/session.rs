//! One open show: file, editor, runner, audio output and keep-alive. What a `Session` does is divided among the
//! modules below; here is what it consists of and how a show is opened.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};

use jq_audio::{AudioError, AudioOutput};
use jq_core::error::{AppError, Error};
use jq_core::midi::MidiDecoder;
use jq_core::{
    CueName, FileLoader, LocalSettings, MediaWatcher, Notice, PeakCache, Prewarmer, Runner, SharedSettings,
};
use jq_i18n::Detail;
use jq_show::paths::{self, FileState, MediaIssue};
use jq_show::{Cue, CueId, Editor, MediaPlace, Show, ShowFile};

use crate::backend::{CloseCheck, Request};
use crate::jobs::{Copier, Copy, Found, Prober};
use crate::keepalive::KeepAlive;
pub use crate::keepalive::KeepAliveState;
use crate::library::Libraries;
use crate::media_lock::MediaLock;
use crate::midi_out::MidiOutput;
use crate::midi_port::{MidiInput, PortNews};
use crate::writer::Writer;

mod board;
pub(crate) mod bringing;
mod checks;
mod clipboard;
mod commands;
mod control;
mod devices;
mod edit;
mod follow;
mod import;
mod inputs;
mod loudness;
mod media;
mod problems;
pub(crate) mod redundancy;
mod saving;
mod settings;
mod view;
pub(crate) mod working;

pub use board::BoardOp;
pub use bringing::Brought;
pub(crate) use checks::check_preset;
use checks::limits_in_range;
pub use control::LearnTarget;
use control::{Held, OscPort, attach_osc_out};
pub use devices::OutputNow;
use devices::{main_spec, open_output};
pub use edit::EditOp;
use edit::LastRun;
pub(crate) use import::stored_media_root;
pub use import::{Import, ImportCheck, ImportClash, ImportState, OnClash, check_import};
use inputs::{Captures, needs_asio_inputs, wanted_sources};
pub use inputs::{
    DirectSound, InputDevices, InputOpener, InputState, InputStates, OpenInput, SystemInputs, ToneIn,
};
pub use loudness::FileLoudness;
use media::MediaFile;
pub use media::UsedMedia;
pub use problems::{CueProblem, Problem};
use saving::Saving;
pub use view::{CueInfo, MidiView, OscPortView, OscView, PresetState, PreviewView, ShowView};
pub use working::{
    OpenWorking, WorkingDone, WorkingDraft, WorkingEnd, WorkingEvent, WorkingHost, WorkingId, WorkingRequest,
    WorkingView,
};

#[cfg(test)]
pub(crate) use inputs::tests::FakeInputs;

/// Longest wait on opening a show for writes still queued (the previous
/// show's settings and autosave) before the files are read anyway.
const OPEN_FLUSH_TIMEOUT: Duration = Duration::from_secs(5);
/// How often media files are checked for changes on disk when polling
/// ([`jq_core::WatchMode::Poll`]).
const WATCH_INTERVAL: Duration = Duration::from_secs(1);
/// How long the show must be quiet before peaks are built in the background.
const PREWARM_QUIET: Duration = Duration::from_secs(3);

pub(crate) struct Session {
    /// See [`Session::serial`].
    serial: u64,
    /// See [`Session::is_copy`].
    is_copy: bool,
    /// How many saves have come to their end.
    saves: u64,
    /// This computer's own settings, while those another one shares with it lie over them.
    own_settings: Option<Box<SharedSettings>>,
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
    /// Cues that got their offset by it since the view was last sent for what was measured: an edit made from the view
    /// before does not have it and must not take it back.
    unseen_offsets: HashSet<CueId>,
    /// Loudness measured since the view was last sent for it, and when that
    /// was: while a show's files are measured one by one, the view goes out
    /// at most every `media::MEASURED_INTERVAL`.
    measured: (bool, Instant),
    issues: Vec<MediaIssue>,
    /// Looks at the media folder and the files in the background.
    watcher: MediaWatcher,
    /// How the files are found, by stored path, as last looked at; a new one
    /// is not in it until then.
    states: HashMap<String, FileState>,
    /// The media folder was there when last looked at.
    media_dir_exists: bool,
    /// See `Session::media_news`.
    media_news: u64,
    /// The media folder and the files the watcher was given last, as stored and where they are: one file can have
    /// several names.
    watched_place: MediaPlace,
    watched_names: Vec<String>,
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
    midi: Option<(MidiInput, Receiver<PortNews>)>,
    /// The port that is open.
    midi_name: Option<String>,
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
    /// What becomes of its port.
    midi_out_news: Option<Receiver<PortNews>>,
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
    /// What is known of the presets that effects follow (see `follow.rs`).
    following: follow::Following,
    /// Reads media file lengths in the background.
    prober: Prober,
    /// Copies files into the media folder in the background.
    copier: Copier,
    /// Copies queued or under way; their cues exist already.
    copies: Vec<Copy>,
    /// Copies an edit plans (source, target, stored path); queued once the
    /// edit succeeds.
    planned: Vec<(PathBuf, PathBuf, String)>,
    /// New cues go there, not into the list (while [`BoardOp::Fill`] runs, or a cue is made for a trigger).
    new_place: Option<board::NewPlace>,
    /// How the files on the clipboard were picked, if they were copied from the working copy.
    clipboard_files: bringing::Picks,
    /// Takes how files are picked while an edit of the working copy runs; `None`: they are the show's at once.
    picks: Option<bringing::Picks>,
    /// The own cue of a trigger that is edited apart from the show.
    working: Option<working::WorkingCopy>,
    /// The last one that is over, and why.
    working_end: Option<(WorkingId, WorkingEnd)>,
    /// The files of the own cues that dialogs have taken into their drafts of these cues, until those are over
    /// ([`crate::backend::Request::DraftOver`]): also of those that only an undo there brings back.
    drafts: HashMap<CueId, HashSet<String>>,
    /// A cue that comes into the show once its files are copied.
    bringing: Option<bringing::Bringing>,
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
                notices.push(Notice::LinkSynced { cue: CueName::of(&file.show, cue) });
            }
        }
        let tone = settings.tone_source();
        let sources = wanted_sources(&file.show, &settings, None).chain(&tone);
        let asio_inputs = needs_asio_inputs(&main_spec(&settings), sources);
        let (output, controller, audio_error) = open_output(&settings, asio_inputs, None, notices);
        let mut keep_alive = KeepAlive::new();
        if let KeepAliveState::Failed(e) = keep_alive.set_enabled(settings.keep_awake) {
            notices.push(Notice::KeepAwakeFailed { error: e.to_string().into() });
        }
        let mut runner = Runner::new(
            file.show.clone(),
            file.media_place(),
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
            serial: redundancy::next_serial(),
            is_copy: false,
            saves: 0,
            own_settings: None,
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
            unseen_offsets: HashSet::new(),
            measured: (false, Instant::now()),
            issues: Vec::new(),
            watcher,
            states: HashMap::new(),
            media_dir_exists: false,
            media_news: 0,
            watched_place: MediaPlace::default(),
            watched_names: Vec::new(),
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
            midi_name: None,
            midi_error: None,
            midi_tx,
            midi_decoder: MidiDecoder::default(),
            held: HashMap::new(),
            learning: None,
            osc_in: OscPort::default(),
            osc_text_in: OscPort::default(),
            midi_out: None,
            midi_out_news: None,
            midi_out_failed: mpsc::channel(),
            midi_out_name: None,
            midi_out_error: None,
            midi_out_setting: None,
            clipboard: Vec::new(),
            following: follow::Following::default(),
            prober: Prober::new(),
            copier: Copier::new(),
            copies: Vec::new(),
            planned: Vec::new(),
            new_place: None,
            clipboard_files: bringing::Picks::default(),
            picks: None,
            working: None,
            working_end: None,
            drafts: HashMap::new(),
            bringing: None,
            search: None,
            found: None,
            prewarmer: Prewarmer::new(peaks, PREWARM_QUIET),
        };
        session.listen_osc(notices);
        session.connect_midi_out();
        session.connect_midi();
        session.open_preview(notices);
        session.recovery = session.file.load_autosave().unwrap_or_else(|e| {
            // The next autosave or save takes its place.
            let backup = jq_show::files::keep_backup(&session.file.autosave_path());
            let backup = backup.map(|path| path.display().to_string());
            notices.push(Notice::AutosaveUnreadable { error: e.to_string().into(), backup });
            None
        });
        // Looked at here, so what is missing is told with the show.
        let media = session.file.media_place();
        session.media_dir_exists = media.dir.is_dir();
        let files = session.editor.show().roots().flat_map(Cue::media_files);
        session.states = paths::check_files(&media, files.map(String::as_str));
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

    /// Hands the show as edited now to the runner and looks at its files,
    /// in its media folder if that changed too (also by an undo or a
    /// recovery).
    fn show_changed(&mut self) {
        self.runner.set_show(self.editor.show().clone());
        if self.file.show.media_root != self.editor.show().media_root {
            let before = self.file.media_place();
            self.file.show.media_root = self.editor.show().media_root.clone();
            if self.file.media_place() != before {
                self.media_dir_changed();
            }
        }
        self.refresh_media(false);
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

    pub fn close_check(&self, now: Instant) -> CloseCheck {
        let state = self.runner.state(now);
        CloseCheck {
            show_mode: self.settings.show_mode,
            show_mode_locked: self.editor.show().show_mode_locked,
            dirty: self.editor.is_dirty(),
            running: state.active.len() + state.waiting.len() + state.gaps.len(),
            imports: self.imports().len(),
            other_lacks_changes: false,
        }
    }

    /// The show file.
    pub fn path(&self) -> &Path {
        &self.file.path
    }

    /// The show as edited.
    pub fn show(&self) -> &Show {
        self.editor.show()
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

#[cfg(test)]
pub(crate) mod tests;
