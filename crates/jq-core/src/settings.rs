//! Machine-specific settings, never part of the show, so a show runs
//! unchanged on a machine with a different sound card. They live in one file
//! per machine (the app's config folder), not in the show folder, so copying
//! a show to another machine takes none of them along.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use jq_show::{FadeCurve, SILENCE_DB, ShowPreset};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::keys::{KEYS_ROUND, KeyBinding, add_new_defaults, default_keys};
use crate::midi::MidiBinding;
use crate::osc::SenderRange;

/// A side of a stereo bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BusSide {
    Left,
    Right,
}

/// A crosspoint of the routing matrix: one side of a bus on a channel of the
/// audio device.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub side: BusSide,
    /// 1-based.
    pub channel: usize,
    /// Up to [`Route::MAX_DB`]; [`SILENCE_DB`] is as if there was none.
    #[serde(default)]
    pub db: f64,
}

/// Bus id → its crosspoints. A bus without an entry plays on channels 1/2,
/// one with an empty list nowhere.
pub type Routing = BTreeMap<String, Vec<Route>>;

impl Route {
    /// The loudest crosspoint, dB.
    pub const MAX_DB: f64 = 12.0;

    /// Left and right at 0 dB on the pair from channel `first` on.
    pub const fn pair(first: usize) -> [Self; 2] {
        [
            Self { side: BusSide::Left, channel: first, db: 0.0 },
            Self { side: BusSide::Right, channel: first.saturating_add(1), db: 0.0 },
        ]
    }

    pub fn is_silent(&self) -> bool {
        self.db <= SILENCE_DB
    }
}

/// What the matrix adds to the level of its crosspoints, dB, each up to
/// [`Route::MAX_DB`]; [`SILENCE_DB`] is silence.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputLevels {
    /// On every channel.
    pub overall: f64,
    /// Channel of the device (1-based) → on that one; those at 0 dB are left
    /// out ([`OutputLevels::set_channel`]).
    pub channels: BTreeMap<usize, f64>,
}

/// One of the [`OutputLevels`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutputLevel {
    Overall,
    /// 1-based.
    Channel(usize),
}

impl OutputLevels {
    pub fn get(&self, level: OutputLevel) -> f64 {
        match level {
            OutputLevel::Overall => self.overall,
            OutputLevel::Channel(channel) => self.channel(channel),
        }
    }

    pub fn set(&mut self, level: OutputLevel, db: f64) {
        match level {
            OutputLevel::Overall => self.overall = db,
            OutputLevel::Channel(channel) => self.set_channel(channel, db),
        }
    }

    /// The level of a channel (1-based) alone.
    pub fn channel(&self, channel: usize) -> f64 {
        self.channels.get(&channel).copied().unwrap_or(0.0)
    }

    pub fn set_channel(&mut self, channel: usize, db: f64) {
        if db == 0.0 {
            self.channels.remove(&channel);
        } else {
            self.channels.insert(channel, db);
        }
    }

    /// The level at which a crosspoint is heard, dB: its own and those of its
    /// channel and of all. Silence of one is silence.
    pub fn heard(&self, route: &Route) -> f64 {
        let levels = [route.db, self.channel(route.channel), self.overall];
        if levels.iter().any(|db| *db <= SILENCE_DB) { SILENCE_DB } else { levels.iter().sum() }
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Takes out what cannot be set, as [`ShowSettings::mend`].
    fn mend(&mut self) {
        let sane = |db: f64| db.clamp(SILENCE_DB, Route::MAX_DB);
        self.overall = sane(self.overall);
        self.channels.retain(|channel, db| {
            *db = sane(*db);
            *channel >= 1 && *db != 0.0
        });
    }
}

/// Where the busses play and the levels over that, the part of the settings
/// that is tried before it is set ([`crate::Runner::hear_matrix`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutputMatrix {
    pub routing: Routing,
    pub levels: OutputLevels,
}

impl OutputMatrix {
    pub fn of(settings: &LocalSettings) -> Self {
        Self { routing: settings.output_routing.clone(), levels: settings.output_levels.clone() }
    }

    /// Whether it is that of `settings`.
    pub fn is_of(&self, settings: &LocalSettings) -> bool {
        self.routing == settings.output_routing && self.levels == settings.output_levels
    }
}

/// Where a bus plays: channels 1/2 unless set.
pub(crate) fn routes_of<'a>(routing: &'a Routing, bus: &str) -> &'a [Route] {
    const DEFAULT: [Route; 2] = Route::pair(1);
    routing.get(bus).map_or(&DEFAULT, Vec::as_slice)
}

/// What an input of the show is on this computer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InputPatch {
    pub source: InputSource,
    /// Within [`InputPatch::GAIN_RANGE`], dB.
    #[serde(default)]
    pub gain_db: f64,
}

impl InputPatch {
    /// Of `gain_db`.
    pub const GAIN_RANGE: RangeInclusive<f64> = -40.0..=40.0;

    /// `source` at 0 dB.
    pub fn new(source: InputSource) -> Self {
        Self { source, gain_db: 0.0 }
    }

    /// The gain within its range; no number is 0 dB.
    pub fn gain(&self) -> f64 {
        let (min, max) = Self::GAIN_RANGE.into_inner();
        if self.gain_db.is_nan() { 0.0 } else { self.gain_db.clamp(min, max) }
    }

    /// Brings it to what can be set; false if it names no source then.
    fn mend(&mut self) -> bool {
        self.gain_db = self.gain();
        match &mut self.source {
            InputSource::Device { channels, .. } => {
                channels.retain(|channel| *channel >= 1);
                channels.truncate(2);
                !channels.is_empty()
            }
            InputSource::Program { name, .. } => !name.trim().is_empty(),
        }
    }
}

/// Where an input comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InputSource {
    /// Channels of an audio device.
    Device {
        /// Audio host, as [`LocalSettings::host`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// Part of its name or its id; `None` = the system's default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<String>,
        /// 1-based: one is heard on both sides, two are left and right.
        #[serde(default)]
        channels: Vec<u16>,
    },
    /// What another program plays.
    Program {
        /// Its executable's name, e.g. "player.exe".
        name: String,
        /// It is heard only here, no longer on the device it plays on.
        #[serde(default)]
        take_over: bool,
    },
}

impl InputSource {
    /// What its display name is kept under in [`LocalSettings::input_names`]; `None` for the system's default device.
    pub fn name_key(&self) -> Option<String> {
        match self {
            Self::Device { device, .. } => device.clone(),
            Self::Program { name, .. } => Some(format!("program:{}", name.trim().to_lowercase())),
        }
    }
}

/// Input id → what it is on this computer; one without an entry is not assigned.
pub type InputPatches = BTreeMap<String, InputPatch>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalSettings {
    /// Prevent sleep and screen blanking while a show is open.
    pub keep_awake: bool,
    /// Show mode: editing is locked so a stray click changes nothing. Not
    /// saved: each show opens in show mode.
    pub show_mode: bool,
    /// Audio host, e.g. "ALSA", "JACK", "WASAPI"; `None` = system default.
    pub host: Option<String>,
    /// Output device (part of its name or its id); `None` = system default.
    pub device: Option<String>,
    /// Stream channel count; `None` = device default.
    pub channels: Option<u16>,
    /// Bus id → where it plays on the device ([`LocalSettings::routes`]).
    /// [`crate::Runner::hear_matrix`] tries another, with its levels.
    pub output_routing: Routing,
    /// The levels of the matrix as a whole and of the device's channels.
    pub output_levels: OutputLevels,
    /// Input id → what it is on this computer and its gain.
    pub input_routing: InputPatches,
    /// Display names of the devices and programs of `input_routing` ([`InputSource::name_key`]), as
    /// [`LocalSettings::device_names`]. Set by the backend, not by `set_settings`.
    pub input_names: BTreeMap<String, String>,
    /// FADE ALL time in seconds.
    pub fade_all: f64,
    /// The curve of FADE ALL, and of fading out a single cue.
    pub fade_all_curve: FadeCurve,
    /// Rehearsal jump steps and the "jump to end" lead time, seconds.
    pub jump_back: f64,
    pub jump_forward: f64,
    pub jump_end: f64,
    /// Seconds before its end from which a running cue shows the warning
    /// colour; 0 = never.
    pub end_warning: f64,
    /// What the mouse wheel does over the cue list. Owned by the UI.
    pub wheel: WheelMode,
    /// Fixed callback buffer of the audio device in frames; `None` = the
    /// host's default.
    pub buffer_frames: Option<u32>,
    /// What Esc does while a dialog, menu, list or popover is open.
    pub escape: EscapeMode,
    /// Fade time of a panic (Esc); 0 = stop at once. A second panic while
    /// the fade runs stops at once.
    pub panic_fade: f64,
    pub panic_curve: FadeCurve,
    /// Shortest time between two GOs, seconds; a GO sooner after the last
    /// one is dropped. 0 = off.
    pub go_lockout: f64,
    /// Whether the last show is opened when the app starts.
    pub open_last: OpenLast,
    /// The show opened last; set by the backend, not by `set_settings`.
    pub last_show: Option<PathBuf>,
    /// Separate preview device (e.g. headphones); `None` with a
    /// `preview_channel` = a channel pair of the main device.
    pub preview_device: Option<String>,
    /// Display names of `device` and `preview_device` by their stored value,
    /// from when they were last opened, so one that is unplugged still shows
    /// by name. Set by the backend, not by `set_settings`.
    pub device_names: BTreeMap<String, String>,
    /// First channel (1-based) of the preview pair; both `None` = no preview.
    pub preview_channel: Option<usize>,
    /// Level of the preview output, dB, up to [`Route::MAX_DB`];
    /// [`SILENCE_DB`] is silence. [`crate::Runner::hear_preview_level`] tries
    /// another.
    pub preview_level: f64,
    /// MIDI input port (part of its name); `None` = no MIDI.
    pub midi_port: Option<String>,
    pub midi: Vec<MidiBinding>,
    /// MIDI Show Control device id (0–126) this machine answers to (and the
    /// all call); `None` = MSC is ignored.
    pub msc_device: Option<u8>,
    /// Global shortcuts (see [`crate::keys`]).
    pub keys: Vec<KeyBinding>,
    /// The newest default keys `keys` was given ([`crate::keys::KEYS_ROUND`]); 0 in files from before there were any.
    #[serde(default)]
    pub keys_round: u32,
    /// Steps of the "+/−" actions on the selected cue: dB, pan (−1…1) and
    /// rate percent points.
    pub volume_step: f64,
    pub pan_step: f64,
    pub rate_step: f64,
    /// A clear warning while the window does not have the keyboard focus
    /// (keys do nothing then).
    pub focus_warning: bool,
    /// MIDI output port for MIDI cues (part of its name); `None` = none.
    pub midi_out: Option<String>,
    /// UDP port for incoming OSC; `None` = not listening.
    pub osc_listen: Option<u16>,
    /// UDP port for incoming OSC written as plain text; `None` = not listening.
    pub osc_text_listen: Option<u16>,
    /// Take OSC only from `osc_allowed` and this computer; off = from anyone.
    pub osc_allow_only: bool,
    /// IPv4 addresses and ranges of them (see [`SenderRange`]) OSC may come
    /// from.
    pub osc_allowed: Vec<String>,
    /// Show device id → `host:port` on this machine, overriding the show.
    pub osc_hosts: BTreeMap<String, String>,
    /// Folder the audio file picker starts in; `None` = the show's media
    /// folder.
    pub audio_dir: Option<PathBuf>,
    /// Arrangement of the main window's panels. Owned by the UI and stored
    /// as it comes; `None` = the UI's default.
    pub layout: Option<serde_json::Value>,
    /// How the cue list's selection and the playhead go together. Owned by
    /// the UI, set with its own command.
    pub selection_mode: SelectionMode,
    /// How changes of media files on disk are noticed.
    pub media_watch: WatchMode,
    /// Language of the program: "auto" (the system language, English if that
    /// is not offered) or the code of an offered language ("en", "de").
    /// Texts of the backend and of the UI follow it.
    pub language: String,
    /// Look for a newer release a few seconds after the program starts (a
    /// request to GitHub). Only tells the operator; installing is always
    /// their decision.
    pub check_updates: bool,
    /// Warn about silence played because a streamed file did not come from
    /// the disk in time (not preloaded far enough), and about cues started
    /// directly (hotkey, OSC) that were not preloaded.
    pub underrun_warning: bool,
    /// Memory for the sounds of cues that can be started at any moment
    /// (hotkey, MIDI), in MB (see [`PRELOAD_RANGE`]); the next cues of the
    /// list do not count.
    pub preload_memory_mb: u32,
    /// Mix inaudible noise into the audio outputs, so devices that power
    /// down after a few seconds of silence (notebook speakers) stay awake
    /// and do not cut off the start of the next cue.
    pub keep_alive_signal: bool,
    /// Peak of that noise in dBFS (see [`KEEP_ALIVE_RANGE`]).
    pub keep_alive_level: f64,
    /// The remote-control server for other devices on the network.
    pub remote: RemoteSettings,
    /// How the last new show was created: what the next one starts from. Set
    /// by the backend, not by `set_settings`.
    pub new_show: NewShowOptions,
    /// How a show was last saved as a new one; likewise.
    pub save_as: SaveAsOptions,
}

/// Where and how a new show is created.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewShowOptions {
    /// The folder chosen; `None` = none yet.
    pub dir: Option<PathBuf>,
    /// The show gets a folder of its own in `dir`, named after it; otherwise
    /// its file goes directly into `dir`.
    pub create_folder: bool,
    /// A new media folder next to the show file; otherwise `media_dir`.
    pub create_media: bool,
    /// The existing media folder chosen, kept while a new one is created.
    pub media_dir: Option<PathBuf>,
    /// The show's settings.
    pub show: ShowPreset,
}

impl Default for NewShowOptions {
    fn default() -> Self {
        Self {
            dir: None,
            create_folder: true,
            create_media: true,
            media_dir: None,
            show: ShowPreset::default(),
        }
    }
}

/// How a show is saved as a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SaveAsOptions {
    /// Like [`NewShowOptions::create_folder`].
    pub create_folder: bool,
    /// The files the show uses are copied into a media folder of its own;
    /// otherwise it uses the old show's media folder.
    pub copy_media: bool,
}

impl Default for SaveAsOptions {
    fn default() -> Self {
        Self { create_folder: true, copy_media: true }
    }
}

/// The remote-control server: devices on the network (a tablet at the
/// desk, the stage manager's phone) watch the show and, if allowed, operate
/// it in a browser. Which devices are allowed is kept apart from these
/// settings (`remote-clients.json` in the config folder).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteSettings {
    pub enabled: bool,
    /// TCP port of its web page and WebSocket, on every network interface.
    pub port: u16,
    /// Devices allowed to preview cues (each one by the host) may do so only
    /// while no cue runs: rendering a preview takes CPU and disk.
    pub preview_idle_only: bool,
}

/// Port of the remote-control server unless set otherwise.
pub const DEFAULT_REMOTE_PORT: u16 = 8642;

impl Default for RemoteSettings {
    fn default() -> Self {
        Self { enabled: false, port: DEFAULT_REMOTE_PORT, preview_idle_only: true }
    }
}

/// Levels offered for the keep-alive noise, dBFS: from about one step of a
/// 16-bit output up to where it may become audible on quiet speakers.
pub const KEEP_ALIVE_RANGE: std::ops::RangeInclusive<f64> = -96.0..=-50.0;

/// Memory offered for sounds kept ready for a direct start, MB.
pub const PRELOAD_RANGE: std::ops::RangeInclusive<u32> = 64..=8192;

impl LocalSettings {
    /// The keep-alive noise's level for the audio outputs; `None` = off.
    pub fn keep_alive(&self) -> Option<f64> {
        self.keep_alive_signal.then_some(self.keep_alive_level)
    }
}

/// How changes of media files on disk are noticed (see [`crate::MediaWatcher`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchMode {
    /// The system's file events: no load while nothing changes, but blind
    /// to changes other machines make on a network share.
    #[default]
    Events,
    /// The files are looked at every second.
    Poll,
}

/// How the cue list's selection and the playhead go together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionMode {
    /// Each moves on its own.
    #[default]
    Separate,
    /// Selecting a cue moves the playhead to it.
    PlayheadFollows,
    /// When the playhead moves, its cue gets selected.
    SelectionFollows,
    /// Both: selection and playhead are always on the same cue.
    Linked,
}

/// What the mouse wheel does over the cue list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WheelMode {
    /// Scrolls the list.
    #[default]
    Scroll,
    /// Moves the selection.
    Selection,
    /// Moves the playhead.
    Playhead,
}

/// What Esc does while a dialog or menu is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscapeMode {
    /// Panic; the dialog or menu stays open.
    #[default]
    StopAll,
    /// Only closes the dialog or menu; Esc panics when nothing is open.
    CloseFirst,
}

/// Whether the last show is opened when the app starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenLast {
    #[default]
    Off,
    /// Opened right away, as if it was given on the command line.
    Last,
    /// The start screen asks.
    Ask,
}

impl Default for LocalSettings {
    fn default() -> Self {
        Self {
            keep_awake: true,
            show_mode: false,
            host: None,
            device: None,
            channels: None,
            output_routing: Routing::new(),
            output_levels: OutputLevels::default(),
            input_routing: InputPatches::new(),
            input_names: BTreeMap::new(),
            fade_all: 5.0,
            fade_all_curve: FadeCurve::FADE_OUT,
            jump_back: 10.0,
            jump_forward: 10.0,
            jump_end: 10.0,
            end_warning: 10.0,
            wheel: WheelMode::Scroll,
            buffer_frames: None,
            escape: EscapeMode::StopAll,
            panic_fade: 1.0,
            panic_curve: FadeCurve::DECIBEL,
            go_lockout: 0.3,
            open_last: OpenLast::Off,
            last_show: None,
            preview_device: None,
            device_names: BTreeMap::new(),
            preview_channel: None,
            preview_level: 0.0,
            midi_port: None,
            midi: Vec::new(),
            msc_device: None,
            keys: default_keys(),
            keys_round: KEYS_ROUND,
            volume_step: 1.0,
            pan_step: 0.1,
            rate_step: 1.0,
            focus_warning: true,
            midi_out: None,
            osc_listen: None,
            osc_text_listen: None,
            osc_allow_only: false,
            osc_allowed: Vec::new(),
            osc_hosts: BTreeMap::new(),
            audio_dir: None,
            layout: None,
            selection_mode: SelectionMode::Separate,
            media_watch: WatchMode::Events,
            language: jq_i18n::AUTO.into(),
            check_updates: false,
            underrun_warning: false,
            preload_memory_mb: 512,
            keep_alive_signal: false,
            keep_alive_level: -80.0,
            remote: RemoteSettings::default(),
            new_show: NewShowOptions::default(),
            save_as: SaveAsOptions::default(),
        }
    }
}

/// The parts of [`LocalSettings`] that refer to one show's busses, inputs
/// and devices, kept per show.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct ShowSettings {
    /// `None` until the routing is changed: it is that of `outputs` then.
    #[serde(skip_serializing_if = "Option::is_none")]
    output_routing: Option<Routing>,
    /// Bus id → first channel of its stereo pair (1-based): the routing as
    /// programs up to 0.10 have it. Only read, and kept for them as it is.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    outputs: BTreeMap<String, usize>,
    #[serde(skip_serializing_if = "OutputLevels::is_default")]
    output_levels: OutputLevels,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    input_routing: InputPatches,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    input_names: BTreeMap<String, String>,
    osc_hosts: BTreeMap<String, String>,
}

impl ShowSettings {
    fn routing(&self) -> Routing {
        self.output_routing.clone().unwrap_or_else(|| {
            let pairs = self.outputs.iter();
            pairs.map(|(bus, &first)| (bus.clone(), Route::pair(first.max(1)).to_vec())).collect()
        })
    }

    /// Takes out of the matrix and the inputs what cannot be set, or any change of the settings would be refused along
    /// with it.
    fn mend(&mut self) {
        for routes in self.output_routing.iter_mut().flat_map(BTreeMap::values_mut) {
            routes.retain(|route| route.channel >= 1);
            for route in routes {
                route.db = route.db.clamp(SILENCE_DB, Route::MAX_DB);
            }
        }
        self.output_levels.mend();
        self.input_routing.retain(|_, patch| patch.mend());
    }
}

/// The machine's settings file: the general settings at the top level, each
/// show's [`ShowSettings`] under `shows`, keyed by show id.
///
/// The file may come from a newer version of the program (the same machine
/// runs several). What this one does not know is kept: a field it does not
/// know stays in the file as it is, and a value it cannot read (a choice added
/// later, such as a new action of a shortcut) is the default here but stays in
/// the file until that setting is changed. A shortcut or MIDI binding that
/// cannot be read is left out here and stays in the file until the list is
/// changed.
#[derive(Debug, Default)]
struct SettingsFile {
    general: LocalSettings,
    shows: BTreeMap<String, ShowSettings>,
    /// Set while a show opened at startup has not yet run for a while; still
    /// set on the next start means it crashed the app.
    startup_pending: bool,
    /// The file as it was read (`Null` = none): what is written goes over it.
    raw: Value,
    /// What this program read from it, as it would write it: a value equal to
    /// it in what is written is unchanged, and `raw`'s is kept.
    read_as: Value,
}

/// What this program reads of the settings file.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Stored {
    #[serde(flatten)]
    general: LocalSettings,
    shows: BTreeMap<String, ShowSettings>,
    startup_pending: bool,
}

impl SettingsFile {
    /// `None` if there is no file yet. An error only if it cannot be read or
    /// is no JSON object at all.
    fn read(path: &Path) -> Result<Option<Self>, String> {
        let error = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(error(&e)),
        };
        let raw: Value = serde_json::from_str(&text).map_err(|e| error(&e))?;
        let mut readable = raw.clone();
        read_exclusive(&mut readable);
        readable_part(&mut readable, &|value| Stored::deserialize(value).is_ok());
        let Stored { mut general, mut shows, startup_pending } =
            Stored::deserialize(&readable).map_err(|e| error(&e))?;
        // Fewer than two channels cannot be set, and any change of the settings would be refused along with them: the
        // device's default instead.
        general.channels = general.channels.filter(|&channels| channels >= 2);
        general.preview_level = general.preview_level.clamp(SILENCE_DB, Route::MAX_DB);
        // A key reserved since it was bound (Left and Right, for groups) does nothing, and any change of the settings
        // would be refused along with it: the binding goes.
        general.keys.retain(|binding| !crate::keys::is_fixed(&binding.chord));
        // What is no address likewise.
        general.osc_allowed.retain(|entry| entry.parse::<SenderRange>().is_ok());
        shows.values_mut().for_each(ShowSettings::mend);
        let mut file = Self { general, shows, startup_pending, raw, read_as: Value::Null };
        file.read_as = file.to_value();
        // The default keys that came since; after `read_as`, so they are written with the next change.
        add_new_defaults(&mut file.general.keys, file.general.keys_round);
        file.general.keys_round = file.general.keys_round.max(KEYS_ROUND);
        Ok(Some(file))
    }

    /// What this program has to write, without what it keeps of the file.
    fn to_value(&self) -> Value {
        let mut json = serde_json::to_value(&self.general).expect("settings serialize");
        let map = json.as_object_mut().expect("settings are an object");
        // Only per show.
        map.remove("output_routing");
        map.remove("output_levels");
        map.remove("input_routing");
        map.remove("input_names");
        map.remove("osc_hosts");
        // Per session.
        map.remove("show_mode");
        map.insert("shows".into(), serde_json::to_value(&self.shows).expect("settings serialize"));
        if self.startup_pending {
            map.insert("startup_pending".into(), true.into());
        }
        write_exclusive(&mut json);
        json
    }

    fn write(&self, path: &Path) -> Result<(), String> {
        let mut json = self.raw.clone();
        let new = self.to_value();
        write_over(&mut json, &self.read_as, &new);
        // A curve belongs to its effect: an installed program's duck curve does not become the exclusive mode's.
        let effect = "/new_show/show/others/effect";
        if new.pointer(effect) != self.read_as.pointer(effect)
            && new.pointer("/new_show/show/others/curve").is_none()
            && let Some(others) = json.pointer_mut("/new_show/show/others").and_then(Value::as_object_mut)
        {
            others.remove("curve");
        }
        let text = serde_json::to_vec_pretty(&json).expect("settings serialize");
        jq_show::write_with_folder(path, &text)
    }
}

/// The settings of the last new show as its exclusive mode is stored: as the effect on the other cues, which installed
/// programs read, so under their names.
const STORED_SHOW: &str = "/new_show/show";

/// The exclusive mode of the last new show as stored, turned into this program's. An effect that is not fading the
/// others out (a duck among them, whose curve goes) is off.
fn read_exclusive(settings: &mut Value) {
    let Some(show) = settings.pointer_mut(STORED_SHOW).and_then(Value::as_object_mut) else { return };
    if !show.get("others").is_some_and(Value::is_object) {
        return;
    }
    let Some(Value::Object(mut others)) = show.remove("others") else { return };
    let on = others.remove("effect").is_some_and(|effect| effect == "fade_stop" || effect == "fade_out");
    others.remove("duck_db");
    if !on {
        others.remove("curve");
    }
    if others.get("scope").is_some_and(|scope| scope == "output") {
        others.insert("scope".into(), "bus".into());
    }
    others.insert("on".into(), on.into());
    show.insert("exclusive".into(), others.into());
}

/// The exclusive mode of the last new show in the form it is stored in.
fn write_exclusive(settings: &mut Value) {
    let Some(show) = settings.pointer_mut(STORED_SHOW).and_then(Value::as_object_mut) else { return };
    let Some(Value::Object(mut others)) = show.remove("exclusive") else { return };
    let on = others.remove("on").is_some_and(|on| on == true);
    others.insert("effect".into(), if on { "fade_stop" } else { "none" }.into());
    if others.get("scope").is_some_and(|scope| scope == "bus") {
        others.insert("scope".into(), "output".into());
    }
    show.insert("others".into(), others.into());
}

/// Leaves of `value` only what can be read: `fits` says whether a value in
/// its place can. Of an object that cannot, each field is tried alone, and of
/// a list each item; what cannot be read even so goes (and the program uses
/// the default in its place). False if nothing of `value` can be read.
fn readable_part(value: &mut Value, fits: &dyn Fn(&Value) -> bool) -> bool {
    if fits(value) {
        return true;
    }
    match value {
        Value::Object(map) => map.retain(|key, field| {
            readable_part(field, &|field| {
                fits(&Value::Object(Map::from_iter([(key.clone(), field.clone())])))
            })
        }),
        Value::Array(items) => {
            items.retain_mut(|item| readable_part(item, &|item| fits(&Value::Array(vec![item.clone()]))))
        }
        _ => return false,
    }
    fits(value)
}

/// Puts `new` into `file`, read as `old`: a field of `file` neither of them
/// has stays, and so does a value that is the same in `old` and `new`; a field
/// `new` no longer has goes.
fn write_over(file: &mut Value, old: &Value, new: &Value) {
    match (file, old, new) {
        (Value::Object(file), Value::Object(old), Value::Object(new)) => {
            for (key, value) in new {
                match (file.get_mut(key), old.get(key)) {
                    (Some(field), Some(was)) => write_over(field, was, value),
                    _ => {
                        file.insert(key.clone(), value.clone());
                    }
                }
            }
            for key in old.keys().filter(|key| !new.contains_key(*key)) {
                file.remove(key);
            }
        }
        (file, old, new) if old != new => *file = new.clone(),
        _ => {}
    }
}

impl SettingsFile {
    fn settings(self, show: &str) -> LocalSettings {
        let of_show = self.shows.get(show).cloned().unwrap_or_default();
        LocalSettings {
            output_routing: of_show.routing(),
            output_levels: of_show.output_levels,
            input_routing: of_show.input_routing,
            input_names: of_show.input_names,
            osc_hosts: of_show.osc_hosts,
            ..self.general
        }
    }
}

impl LocalSettings {
    /// The settings for show `show` from the machine's settings file at
    /// `path`; a missing file gives the defaults.
    pub fn load(path: &Path, show: &str) -> Result<Self, String> {
        Ok(SettingsFile::read(path)?.unwrap_or_default().settings(show))
    }

    /// Saves to the machine's settings file: the general settings for all
    /// shows, the matrix, inputs and OSC addresses for `show`. Other shows' entries are
    /// read again first, so another instance's changes are kept.
    pub fn save(&self, path: &Path, show: &str) -> Result<(), String> {
        // An unreadable file was reported (and ignored) on loading. Keep a copy
        // before it is overwritten, so other shows' entries are not lost for good.
        let mut file = match SettingsFile::read(path) {
            Ok(file) => file.unwrap_or_default(),
            Err(_) => {
                jq_show::keep_backup(path);
                SettingsFile::default()
            }
        };
        let of_show = file.shows.entry(show.to_owned()).or_default();
        if of_show.routing() != self.output_routing {
            of_show.output_routing = Some(self.output_routing.clone());
        }
        of_show.output_levels = self.output_levels.clone();
        of_show.input_routing = self.input_routing.clone();
        of_show.input_names = self.input_names.clone();
        of_show.osc_hosts = self.osc_hosts.clone();
        file.general = self.clone();
        file.write(path)
    }

    /// The general settings, without any show's matrix, inputs and OSC addresses;
    /// a missing file gives the defaults.
    pub fn load_general(path: &Path) -> Result<Self, String> {
        Ok(SettingsFile::read(path)?.unwrap_or_default().general)
    }

    /// True if `other` needs the audio output to be opened again.
    pub fn audio_differs(&self, other: &Self) -> bool {
        (&self.host, &self.device, self.channels, self.buffer_frames)
            != (&other.host, &other.device, other.channels, other.buffer_frames)
    }

    pub fn preview_enabled(&self) -> bool {
        self.preview_device.is_some() || self.preview_channel.is_some()
    }

    /// Whom OSC is taken from besides this computer; `None` = anyone. The
    /// first entry that is no address is the error.
    pub fn osc_senders(&self) -> Result<Option<Vec<SenderRange>>, &str> {
        if !self.osc_allow_only {
            return Ok(None);
        }
        self.osc_allowed
            .iter()
            .map(|entry| entry.parse().map_err(|_| entry.as_str()))
            .collect::<Result<_, _>>()
            .map(Some)
    }

    /// Device channels the busses and a preview pair on the main device
    /// reach up to (at least stereo).
    pub fn needed_channels(&self) -> u16 {
        let preview = if self.preview_device.is_none() { self.preview_channel } else { None };
        let routes = self.output_routing.values().flatten().filter(|route| !route.is_silent());
        let preview = preview.map(|first| first.saturating_add(1));
        let last = routes.map(|route| route.channel).chain(preview).max().unwrap_or(2);
        u16::try_from(last).unwrap_or(u16::MAX).max(2)
    }

    /// Zero-based first channel of the preview pair.
    pub fn preview_first_channel(&self) -> usize {
        self.preview_channel.map_or(0, |c| c.saturating_sub(1))
    }

    /// Where a bus plays on the device: channels 1/2 unless set.
    pub fn routes(&self, bus: &str) -> &[Route] {
        routes_of(&self.output_routing, bus)
    }

    /// The first channel (1-based) of the pair a bus plays on, left and right
    /// at 0 dB; `None` if it is routed in any other way.
    pub fn pair_of(&self, bus: &str) -> Option<usize> {
        let routes = self.routes(bus);
        let first = routes.iter().find(|route| route.side == BusSide::Left)?.channel;
        let pair = Route::pair(first);
        (routes.len() == 2 && pair.iter().all(|route| routes.contains(route))).then_some(first)
    }

    /// Lays a bus onto the pair from channel `first` (1-based) on; nothing
    /// changes if it plays there already.
    pub fn set_pair(&mut self, bus: &str, first: usize) {
        if self.pair_of(bus) != Some(first) {
            self.output_routing.insert(bus.to_owned(), Route::pair(first).to_vec());
        }
    }
}

/// What happens with the last show when the app starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Startup {
    Nothing,
    /// Opened right away, like a show given on the command line.
    Open(PathBuf),
    /// The start screen asks whether to open it.
    Ask(PathBuf),
}

impl Startup {
    /// Decides from the settings file at `path`; `cli` = a show was given on
    /// the command line, which always wins. An unreadable file decides
    /// nothing.
    pub fn read(path: &Path, cli: bool) -> Self {
        match SettingsFile::read(path) {
            Ok(Some(file)) => Self::decide(&file.general, file.startup_pending, cli, Path::exists),
            _ => Self::Nothing,
        }
    }

    /// `pending` = the last start opened a show and did not get past it;
    /// that show is then only offered, so a show that crashes the app does
    /// not do so on every start.
    fn decide(settings: &LocalSettings, pending: bool, cli: bool, exists: impl Fn(&Path) -> bool) -> Self {
        let Some(last) = settings.last_show.clone().filter(|p| !cli && exists(p)) else {
            return Self::Nothing;
        };
        match settings.open_last {
            OpenLast::Off => Self::Nothing,
            OpenLast::Last if !pending => Self::Open(last),
            OpenLast::Last | OpenLast::Ask => Self::Ask(last),
        }
    }

    /// Marks in the settings file at `path` that a show opened at startup
    /// has not yet run for a while (`true`), or that it has (`false`).
    pub fn set_pending(path: &Path, pending: bool) -> Result<(), String> {
        let mut file = SettingsFile::read(path)?.unwrap_or_default();
        if file.startup_pending == pending {
            return Ok(());
        }
        file.startup_pending = pending;
        file.write(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("jq-core-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unreadable_file_is_backed_up_before_save() {
        let dir = tempdir("backup");
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"language": "de", "shows": {"x": {}}"#).unwrap();
        assert!(LocalSettings::load(&path, "a").is_err());
        LocalSettings::default().save(&path, "a").unwrap();
        let bak = dir.join("settings.json.bak");
        assert!(std::fs::read_to_string(bak).unwrap().contains("\"x\""));
        assert!(LocalSettings::load(&path, "a").is_ok());
        std::fs::write(&path, "[]").unwrap();
        assert!(LocalSettings::load(&path, "a").is_err(), "no object");
    }

    fn binding(code: &str, action: &str) -> serde_json::Value {
        serde_json::json!({ "chord": { "code": code, "label": "" }, "action": action })
    }

    #[test]
    fn what_a_newer_version_wrote_is_the_default_and_kept() {
        let path = tempdir("newer").join("settings.json");
        let file = serde_json::json!({
            "fade_all": 2.0,
            "wheel": "sideways",
            "keys": [binding("KeyQ", "go"), binding("KeyW", "time_travel")],
            "keys_round": KEYS_ROUND,
            "remote": { "enabled": true, "port": "auto", "colour": "red" },
            "shows": { "a": { "outputs": { "main": 3, "side": "far" } } },
            "future": { "setting": [1, 2] },
        });
        std::fs::write(&path, file.to_string()).unwrap();

        let s = LocalSettings::load(&path, "a").unwrap();
        assert_eq!((s.fade_all, s.wheel), (2.0, WheelMode::Scroll));
        assert_eq!(s.keys.len(), 1, "the binding with an unknown action is left out");
        assert_eq!(s.keys[0].action, crate::keys::ControlAction::Go);
        assert!(s.remote.enabled);
        assert_eq!(s.remote.port, DEFAULT_REMOTE_PORT);
        assert_eq!(s.output_routing, pairs(&[("main", 3)]));

        // Saved with another setting changed: what this version could not read stays as it was.
        LocalSettings { end_warning: 5.0, ..s.clone() }.save(&path, "a").unwrap();
        let read = |path: &Path| -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        };
        let saved = read(&path);
        for key in ["wheel", "keys", "future"] {
            assert_eq!(saved[key], file[key], "{key}");
        }
        assert_eq!(saved["remote"]["port"], "auto");
        assert_eq!(saved["remote"]["colour"], "red");
        assert_eq!(saved["shows"]["a"]["outputs"]["side"], "far");
        assert_eq!(saved["end_warning"], 5.0);
        assert_eq!(saved["go_lockout"], 0.3, "the settings this version knows are all written");

        // Changed, they are written as they are now.
        let s = LocalSettings::load(&path, "a").unwrap();
        let changed = LocalSettings {
            wheel: WheelMode::Playhead,
            keys: Vec::new(),
            remote: RemoteSettings { port: 9000, ..s.remote },
            ..s
        };
        changed.save(&path, "a").unwrap();
        let saved = read(&path);
        assert_eq!(saved["wheel"], "playhead");
        assert_eq!(saved["keys"], serde_json::json!([]));
        assert_eq!(saved["remote"]["port"], 9000);
        assert_eq!(saved["remote"]["colour"], "red", "a field this version does not know stays");
        assert_eq!(saved["future"], file["future"]);
        assert_eq!(LocalSettings::load(&path, "a").unwrap(), changed);
    }

    /// The exclusive mode is stored as the effect on others, which earlier programs read, under their names.
    #[test]
    fn the_last_new_shows_exclusive_mode_is_stored_as_an_effect() {
        use jq_show::{FadeCurve, OthersScope};
        let path = tempdir("exclusive").join("settings.json");
        let stored = |path: &Path| -> serde_json::Value {
            let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            saved["new_show"]["show"].clone()
        };
        let others = r#"{ "effect": "fade_stop", "duck_db": -7.0, "fade": 3.0, "scope": "output" }"#;
        std::fs::write(&path, format!(r#"{{ "new_show": {{ "show": {{ "others": {others} }} }} }}"#))
            .unwrap();
        let mut s = LocalSettings::load(&path, "a").unwrap();
        let read = &s.new_show.show.exclusive;
        assert_eq!((read.on, read.fade, read.scope), (true, 3.0, OthersScope::Bus));
        s.end_warning = 5.0;
        s.save(&path, "a").unwrap();
        let saved = stored(&path);
        assert!(saved.get("exclusive").is_none(), "{saved}");
        assert_eq!(saved["others"]["effect"], "fade_stop");
        assert_eq!(saved["others"]["scope"], "output");
        assert_eq!(saved["others"]["duck_db"], -7.0, "what only they use stays");

        s.new_show.show.exclusive.on = false;
        s.new_show.show.exclusive.scope = OthersScope::All;
        s.new_show.show.exclusive.curve = Some(FadeCurve::LINEAR);
        s.save(&path, "a").unwrap();
        let saved = stored(&path);
        assert_eq!((&saved["others"]["effect"], &saved["others"]["scope"]), (&"none".into(), &"all".into()));
        assert!(!LocalSettings::load(&path, "a").unwrap().new_show.show.exclusive.on);
        s.new_show.show.exclusive.on = true;
        s.save(&path, "a").unwrap();
        assert_eq!(stored(&path)["others"]["effect"], "fade_stop");
        assert_eq!(LocalSettings::load(&path, "a").unwrap(), s);
    }

    /// An installed program's duck reads as off, and stays stored as long as the mode is not changed.
    #[test]
    fn a_stored_duck_reads_as_off() {
        let path = tempdir("duck").join("settings.json");
        let others =
            r#"{ "effect": "duck", "fade": 1.0, "curve": { "domain": "decibel", "shape": "s_curve" } }"#;
        std::fs::write(&path, format!(r#"{{ "new_show": {{ "show": {{ "others": {others} }} }} }}"#))
            .unwrap();
        let stored = |path: &Path| -> serde_json::Value {
            let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            saved["new_show"]["show"]["others"].clone()
        };
        let mut s = LocalSettings::load(&path, "a").unwrap();
        let read = &s.new_show.show.exclusive;
        assert_eq!((read.on, read.fade, &read.curve), (false, 1.0, &None));
        s.end_warning = 5.0;
        s.save(&path, "a").unwrap();
        assert_eq!(stored(&path)["effect"], "duck");
        s.new_show.show.exclusive.on = true;
        s.save(&path, "a").unwrap();
        let saved = stored(&path);
        assert_eq!(saved["effect"], "fade_stop");
        assert!(saved.get("curve").is_none(), "{saved}");
    }

    #[test]
    fn pending_startup_keeps_what_a_newer_version_wrote() {
        let path = tempdir("newer-pending").join("settings.json");
        std::fs::write(&path, r#"{ "wheel": "sideways", "future": 1 }"#).unwrap();
        Startup::set_pending(&path, true).unwrap();
        Startup::set_pending(&path, false).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!((&saved["wheel"], &saved["future"]), (&"sideways".into(), &1.into()));
        assert!(saved.get("startup_pending").is_none());
    }

    #[test]
    fn too_few_channels_in_the_file_are_the_default() {
        let path = tempdir("channels").join("settings.json");
        for (stored, read) in [(0, None), (1, None), (2, Some(2)), (8, Some(8))] {
            std::fs::write(&path, format!(r#"{{"channels": {stored}}}"#)).unwrap();
            assert_eq!(LocalSettings::load(&path, "a").unwrap().channels, read);
            assert_eq!(LocalSettings::load_general(&path).unwrap().channels, read);
        }
    }

    #[test]
    fn general_settings_are_shared_and_routing_is_per_show() {
        let path = tempdir("settings").join("config").join("settings.json");
        assert_eq!(LocalSettings::load(&path, "a").unwrap(), LocalSettings::default());

        let mut a = LocalSettings { device: Some("Interface".into()), ..LocalSettings::default() };
        a.set_pair("main", 3);
        a.osc_hosts.insert("desk".into(), "10.0.0.5:8000".into());
        a.show_mode = true;
        a.layout = Some(serde_json::json!({ "root": "cues" }));
        a.selection_mode = SelectionMode::PlayheadFollows;
        a.save(&path, "a").unwrap();

        let b = LocalSettings::load(&path, "b").unwrap();
        assert_eq!(b.device.as_deref(), Some("Interface"));
        assert!(b.output_routing.is_empty() && b.osc_hosts.is_empty());
        assert!(!b.show_mode, "show mode is not saved");
        assert_eq!(b.layout, a.layout, "the layout is the same for every show");
        assert_eq!(b.selection_mode, SelectionMode::PlayheadFollows);

        let b = LocalSettings { fade_all: 2.0, output_routing: pairs(&[("main", 5)]), ..b };
        b.save(&path, "b").unwrap();
        let a = LocalSettings::load(&path, "a").unwrap();
        assert_eq!((a.fade_all, a.pair_of("main")), (2.0, Some(3)));
        assert_eq!(a.osc_hosts["desk"], "10.0.0.5:8000");
        assert_eq!(LocalSettings::load(&path, "b").unwrap().pair_of("main"), Some(5));
    }

    fn pairs(of: &[(&str, usize)]) -> Routing {
        of.iter().map(|&(bus, first)| (bus.to_owned(), Route::pair(first).to_vec())).collect()
    }

    fn json_of(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    /// The pairs of a program up to 0.10 are read as crosspoints at 0 dB, and stay in the file for it. Another show's
    /// entry is not touched by it.
    #[test]
    fn output_pairs_of_older_programs_become_routing() {
        let path = tempdir("outputs").join("settings.json");
        let old = serde_json::json!({ "shows": {
            "a": { "outputs": { "main": 3, "foyer": 1, "odd": 0 }, "osc_hosts": { "desk": "10.0.0.5:8000" } },
            "b": { "outputs": { "main": 7 }, "osc_hosts": {} },
        } });
        std::fs::write(&path, old.to_string()).unwrap();
        let mut a = LocalSettings::load(&path, "a").unwrap();
        assert_eq!(a.output_routing, pairs(&[("main", 3), ("foyer", 1), ("odd", 1)]));
        assert_eq!((a.pair_of("main"), a.pair_of("new"), a.needed_channels()), (Some(3), Some(1), 4));

        // Something else is changed: the older program's entry goes on counting for both.
        a.fade_all = 2.0;
        a.save(&path, "a").unwrap();
        assert_eq!(json_of(&path)["shows"], old["shows"]);

        let foyer = vec![Route { side: BusSide::Left, channel: 5, db: -6.0 }];
        a.output_routing.insert("foyer".into(), foyer);
        a.output_routing.insert("main".into(), Vec::new());
        a.save(&path, "a").unwrap();
        let saved = json_of(&path);
        assert_eq!(saved["shows"]["a"]["outputs"], old["shows"]["a"]["outputs"]);
        assert_eq!(saved["shows"]["b"], old["shows"]["b"]);
        assert_eq!(
            saved["shows"]["a"]["output_routing"]["foyer"],
            serde_json::json!([{ "side": "left", "channel": 5, "db": -6.0 }])
        );
        let read = LocalSettings::load(&path, "a").unwrap();
        assert_eq!(read, a);
        assert!(read.routes("main").is_empty(), "nowhere, not the default");
        assert_eq!(LocalSettings::load(&path, "b").unwrap().output_routing, pairs(&[("main", 7)]));

        // Back to what the older program has: stored all the same.
        a.output_routing = pairs(&[("main", 3), ("foyer", 1), ("odd", 1)]);
        a.save(&path, "a").unwrap();
        assert_eq!(LocalSettings::load(&path, "a").unwrap().output_routing, a.output_routing);
    }

    #[test]
    fn routing_a_newer_version_wrote_or_a_hand_broke_is_read_as_far_as_it_goes() {
        let path = tempdir("newer-routing").join("settings.json");
        let file = serde_json::json!({ "shows": { "a": { "output_routing": {
            "main": [
                { "side": "left", "channel": 1, "db": 0.0, "delay": 3 },
                { "side": "centre", "channel": 3, "db": 0.0 },
                { "side": "right", "channel": 0, "db": 0.0 },
                { "side": "right", "channel": 2, "db": 40.0 },
            ],
            "foyer": "everywhere",
        } } } });
        std::fs::write(&path, file.to_string()).unwrap();
        let mut a = LocalSettings::load(&path, "a").unwrap();
        let left = Route { side: BusSide::Left, channel: 1, db: 0.0 };
        assert_eq!(a.routes("main"), [left, Route { side: BusSide::Right, channel: 2, db: 12.0 }]);
        assert_eq!(a.pair_of("main"), None);
        a.fade_all = 2.0;
        a.save(&path, "a").unwrap();
        assert_eq!(
            json_of(&path)["shows"]["a"]["output_routing"],
            file["shows"]["a"]["output_routing"],
            "kept"
        );

        // Routing of a form not known at all: the pairs count, until it is changed here.
        let file = serde_json::json!({ "shows": { "a": { "output_routing": 5, "outputs": { "main": 3 } } } });
        std::fs::write(&path, file.to_string()).unwrap();
        let mut a = LocalSettings::load(&path, "a").unwrap();
        assert_eq!(a.pair_of("main"), Some(3));
        a.save(&path, "a").unwrap();
        assert_eq!(json_of(&path)["shows"]["a"]["output_routing"], 5);
        a.set_pair("main", 5);
        a.save(&path, "a").unwrap();
        assert_eq!(LocalSettings::load(&path, "a").unwrap().pair_of("main"), Some(5));
    }

    /// The levels of the matrix are kept per show, not at all while at 0 dB, and read as far as they can be set.
    #[test]
    fn output_levels_are_per_show_and_mended() {
        let path = tempdir("output-levels").join("settings.json");
        let mut a = LocalSettings::default();
        a.save(&path, "a").unwrap();
        assert!(json_of(&path)["shows"]["a"].get("output_levels").is_none());
        a.output_levels.overall = -6.0;
        a.output_levels.set_channel(3, 2.5);
        a.output_levels.set_channel(4, 1.0);
        a.output_levels.set_channel(4, 0.0);
        a.save(&path, "a").unwrap();
        assert_eq!(LocalSettings::load(&path, "a").unwrap(), a);
        assert_eq!(LocalSettings::load(&path, "b").unwrap().output_levels, OutputLevels::default());
        let saved = json_of(&path);
        assert!(saved.get("output_levels").is_none(), "only per show");
        let levels = &saved["shows"]["a"]["output_levels"];
        assert_eq!(*levels, serde_json::json!({ "overall": -6.0, "channels": { "3": 2.5 } }));

        let file = serde_json::json!({ "shows": { "a": { "output_levels": {
            "overall": 40.0,
            "channels": { "0": 3.0, "1": -500.0, "2": 0.0, "3": "loud", "4": -3.0, "left": 1.0 },
        } } } });
        std::fs::write(&path, file.to_string()).unwrap();
        let read = LocalSettings::load(&path, "a").unwrap().output_levels;
        let channels = BTreeMap::from([(1, SILENCE_DB), (4, -3.0)]);
        assert_eq!(read, OutputLevels { overall: Route::MAX_DB, channels });
    }

    /// The inputs are kept per show, and read as far as they can be set.
    #[test]
    fn inputs_are_per_show_and_mended() {
        let path = tempdir("inputs").join("settings.json");
        let mut a = LocalSettings::default();
        a.save(&path, "a").unwrap();
        assert!(json_of(&path)["shows"]["a"].get("input_routing").is_none());
        let device = |channels: &[u16]| InputSource::Device {
            host: None,
            device: Some("Desk".into()),
            channels: channels.to_vec(),
        };
        let mic = InputPatch { source: device(&[3]), gain_db: 12.0 };
        let program = InputSource::Program { name: "player.exe".into(), take_over: true };
        a.input_routing = [("mic".to_owned(), mic), ("music".to_owned(), InputPatch::new(program))].into();
        a.input_names = [("Desk".to_owned(), "Mixing desk".to_owned())].into();
        a.save(&path, "a").unwrap();
        assert_eq!(LocalSettings::load(&path, "a").unwrap(), a);
        assert!(LocalSettings::load(&path, "b").unwrap().input_routing.is_empty());
        let saved = json_of(&path);
        assert!(saved.get("input_routing").is_none() && saved.get("input_names").is_none(), "only per show");
        assert_eq!(
            saved["shows"]["a"]["input_routing"]["music"],
            serde_json::json!({ "source": { "kind": "program", "name": "player.exe", "take_over": true }, "gain_db": 0.0 })
        );

        let file = serde_json::json!({ "shows": { "a": { "input_routing": {
            "loud": { "source": { "kind": "device", "device": "Desk", "channels": [0, 1, 2, 3] }, "gain_db": 90.0 },
            "nowhere": { "source": { "kind": "device", "channels": [0] } },
            "nobody": { "source": { "kind": "program", "name": " " } },
            "later": { "source": { "kind": "network", "address": "x" }, "gain_db": 3.0 },
            "odd": { "source": { "kind": "device", "device": "Desk", "channels": [2] }, "gain_db": "loud" },
        } } } });
        std::fs::write(&path, file.to_string()).unwrap();
        let mut read = LocalSettings::load(&path, "a").unwrap();
        let expected = [
            ("loud".to_owned(), InputPatch { source: device(&[1, 2]), gain_db: 40.0 }),
            ("odd".to_owned(), InputPatch::new(device(&[2]))),
        ];
        assert_eq!(read.input_routing, expected.into());
        read.fade_all = 2.0;
        read.save(&path, "a").unwrap();
        assert_eq!(
            json_of(&path)["shows"]["a"]["input_routing"],
            file["shows"]["a"]["input_routing"],
            "kept"
        );
        assert_eq!(InputPatch { source: device(&[1]), gain_db: f64::NAN }.gain(), 0.0);
    }

    /// The preview's level goes with its device: for all shows.
    #[test]
    fn the_preview_level_is_per_computer_and_mended() {
        let path = tempdir("preview-level").join("settings.json");
        let settings = LocalSettings { preview_level: -12.5, ..LocalSettings::default() };
        settings.save(&path, "a").unwrap();
        assert_eq!(LocalSettings::load(&path, "b").unwrap().preview_level, -12.5);
        for (stored, read) in [(40.0, Route::MAX_DB), (-500.0, SILENCE_DB)] {
            std::fs::write(&path, serde_json::json!({ "preview_level": stored }).to_string()).unwrap();
            assert_eq!(LocalSettings::load(&path, "a").unwrap().preview_level, read);
        }
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(LocalSettings::load(&path, "a").unwrap().preview_level, 0.0);
    }

    #[test]
    fn a_crosspoint_is_heard_with_the_levels_over_it() {
        let mut levels = OutputLevels { overall: -3.0, ..OutputLevels::default() };
        levels.set_channel(2, -4.0);
        let heard =
            |levels: &OutputLevels, channel, db| levels.heard(&Route { side: BusSide::Left, channel, db });
        assert_eq!([heard(&levels, 1, 1.0), heard(&levels, 2, 1.0)], [-2.0, -6.0]);
        assert_eq!(heard(&levels, 1, SILENCE_DB), SILENCE_DB);
        levels.set_channel(2, SILENCE_DB);
        levels.overall = Route::MAX_DB;
        assert_eq!(heard(&levels, 2, Route::MAX_DB), SILENCE_DB, "silent, however loud the others are");
    }

    #[test]
    fn a_pair_is_two_crosspoints_at_0_db() {
        let mut s = LocalSettings::default();
        s.set_pair("main", 1);
        assert!(s.output_routing.is_empty(), "there already");
        s.set_pair("main", 3);
        s.output_routing.get_mut("main").unwrap().reverse();
        assert_eq!((s.pair_of("main"), s.needed_channels()), (Some(3), 4));
        let right = Route { side: BusSide::Right, channel: 9, db: SILENCE_DB };
        s.output_routing.get_mut("main").unwrap().push(right);
        assert_eq!((s.pair_of("main"), s.needed_channels()), (None, 4), "a silent one needs no channel");
        s.output_routing.insert("main".into(), vec![Route { db: -1.0, ..right }]);
        assert_eq!((s.pair_of("main"), s.needed_channels()), (None, 9));
        s.output_routing.insert("main".into(), Vec::new());
        assert_eq!((s.pair_of("main"), s.needed_channels()), (None, 2));
        s.set_pair("main", usize::MAX);
        assert_eq!(s.needed_channels(), u16::MAX);
    }

    #[test]
    fn missing_shortcuts_are_the_defaults() {
        let path = tempdir("keys").join("settings.json");
        std::fs::write(&path, r#"{ "fade_all": 2.0 }"#).unwrap();
        let s = LocalSettings::load(&path, "a").unwrap();
        assert_eq!(s.keys, crate::keys::default_keys());
        assert!(s.focus_warning && s.msc_device.is_none());
        let write = |keys: &[serde_json::Value]| {
            let file = serde_json::json!({ "keys": keys, "keys_round": KEYS_ROUND });
            std::fs::write(&path, file.to_string()).unwrap();
        };
        write(&[]);
        assert!(LocalSettings::load(&path, "a").unwrap().keys.is_empty(), "an empty list stays empty");
        write(&[binding("ArrowLeft", "go")]);
        assert!(LocalSettings::load(&path, "a").unwrap().keys.is_empty(), "a reserved key is let go");
    }

    #[test]
    fn shortcuts_from_before_get_the_new_default_keys_once() {
        let path = tempdir("new-keys").join("settings.json");
        let file = serde_json::json!({ "keys": [binding("KeyQ", "go")] });
        std::fs::write(&path, file.to_string()).unwrap();
        let mut s = LocalSettings::load(&path, "a").unwrap();
        assert_eq!(s.keys[0].action, crate::keys::ControlAction::Go);
        assert!(s.keys.len() > 1);
        // Another setting is changed: they are stored with it.
        s.fade_all = 2.0;
        s.save(&path, "a").unwrap();
        assert_eq!(LocalSettings::load(&path, "a").unwrap(), s);
        // Taken away, they stay away.
        s.keys.truncate(1);
        s.save(&path, "a").unwrap();
        assert_eq!(LocalSettings::load(&path, "a").unwrap().keys, s.keys);
    }

    #[test]
    fn osc_senders_count_only_while_switched_on() {
        let path = tempdir("osc-senders").join("settings.json");
        std::fs::write(&path, r#"{ "osc_allowed": ["10.0.0.5", "desk"] }"#).unwrap();
        let mut s = LocalSettings::load(&path, "a").unwrap();
        assert_eq!(s.osc_allowed, ["10.0.0.5"], "what is no address is let go");
        assert_eq!(s.osc_senders(), Ok(None));
        s.osc_allow_only = true;
        assert_eq!(s.osc_senders(), Ok(Some(vec!["10.0.0.5".parse().unwrap()])));
        s.osc_allowed.push("desk".into());
        assert_eq!(s.osc_senders(), Err("desk"));
    }

    #[test]
    fn startup_opens_or_offers_the_last_show() {
        let last = LocalSettings {
            open_last: OpenLast::Last,
            last_show: Some("/shows/a.jqshow".into()),
            ..LocalSettings::default()
        };
        let exists = |_: &Path| true;
        let open = Startup::Open("/shows/a.jqshow".into());
        let ask = Startup::Ask("/shows/a.jqshow".into());
        assert_eq!(Startup::decide(&last, false, false, exists), open);
        assert_eq!(Startup::decide(&last, true, false, exists), ask, "crashed last time");
        assert_eq!(Startup::decide(&last, false, true, exists), Startup::Nothing, "command line wins");
        assert_eq!(Startup::decide(&last, false, false, |_| false), Startup::Nothing, "file gone");
        let asking = LocalSettings { open_last: OpenLast::Ask, ..last.clone() };
        assert_eq!(Startup::decide(&asking, false, false, exists), ask);
        let off = LocalSettings { open_last: OpenLast::Off, ..last };
        assert_eq!(Startup::decide(&off, false, false, exists), Startup::Nothing);
    }

    #[test]
    fn startup_pending_survives_saving_settings() {
        let path = tempdir("pending").join("settings.json");
        Startup::set_pending(&path, true).unwrap();
        let s = LocalSettings {
            open_last: OpenLast::Last,
            last_show: Some(path.clone()),
            ..LocalSettings::default()
        };
        s.save(&path, "a").unwrap();
        assert_eq!(Startup::read(&path, false), Startup::Ask(path.clone()));
        Startup::set_pending(&path, false).unwrap();
        assert_eq!(Startup::read(&path, false), Startup::Open(path.clone()));
        assert_eq!(LocalSettings::load_general(&path).unwrap().open_last, OpenLast::Last);
    }
}
