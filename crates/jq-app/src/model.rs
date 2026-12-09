//! What the UI shows, read from the backend's events (`show`, `state`: `ShowView`, `RuntimeState`). Only the parts some
//! region uses are mirrored; a region that needs more adds its fields here. The UI holds no show state of its own: both
//! are replaced by every event.

use std::collections::HashMap;
use std::time::Instant;

use jq_core::LocalSettings;
use jq_show::{Cue, CueId, CueKind, Show};
use serde::Deserialize;

use crate::layout::Mode;
use crate::problems::{Problem, Timing};

/// The `show` event; `view` is `None` while no show is open. `revision` numbers the views (a command's reply names
/// the one that shows its change).
#[derive(Deserialize)]
struct ShowEvent {
    #[serde(default)]
    revision: u64,
    view: Option<View>,
}

/// `ShowView`.
#[derive(Default, Deserialize)]
pub struct View {
    pub name: String,
    /// The show file.
    #[serde(default)]
    pub path: String,
    /// The media folder, resolved.
    #[serde(default)]
    pub media_dir: String,
    #[serde(default)]
    pub media_dir_exists: bool,
    /// Time of an autosave with changes lost in a crash, not yet decided on.
    #[serde(default)]
    pub recovery: Option<u64>,
    pub dirty: bool,
    #[serde(default)]
    pub can_undo: bool,
    #[serde(default)]
    pub can_redo: bool,
    /// The clipboard holds cues.
    #[serde(default)]
    pub can_paste: bool,
    pub show: Show,
    /// What the backend found out about cues (sound, playlist and group cues have an entry, others only with a
    /// problem).
    #[serde(default)]
    pub cue_info: HashMap<CueId, CueInfo>,
    pub settings: LocalSettings,
    #[serde(default)]
    pub audio: OutputInfo,
    /// Frames per callback as the device runs it; `None` before the first.
    #[serde(default)]
    pub audio_frames: Option<u32>,
    /// Why the device could not be opened (a `Detail`: a text or a typed error).
    #[serde(default)]
    pub audio_error: Option<serde_json::Value>,
    /// Why the open device stopped playing (a `Detail`); cues run silently meanwhile.
    #[serde(default)]
    pub audio_lost: Option<serde_json::Value>,
    #[serde(default)]
    pub keep_alive: KeepAlive,
    #[serde(default)]
    pub midi: MidiView,
    #[serde(default)]
    pub osc: OscView,
    #[serde(default)]
    pub preview: PreviewView,
    /// Keys the app keeps for itself; they cannot be bound.
    #[serde(default)]
    pub fixed_keys: Vec<jq_show::Chord>,
    /// The keys of a new machine.
    #[serde(default)]
    pub default_keys: Vec<jq_core::keys::KeyBinding>,
}

/// `ShowView.osc`: incoming OSC. Only what the settings read.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct OscView {
    /// UDP port incoming OSC is received on.
    pub listening: Option<u16>,
    /// Why the port could not be opened (a `Detail`).
    pub error: Option<serde_json::Value>,
}

/// `ShowView.preview`: the preview device. Only what the settings read.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PreviewView {
    /// Why the preview device could not be opened (a `Detail`).
    pub error: Option<serde_json::Value>,
}

/// `ShowView.midi`: the machine's MIDI ports and learning. Only what the inspector and the settings read.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MidiView {
    /// Name of the open input port.
    pub port: Option<String>,
    /// Waiting for a control to learn for this.
    pub learning: Option<jq_backend::session::LearnTarget>,
    /// Name of the open output port (MIDI cues).
    pub out: Option<String>,
    /// Why the input could not be opened (a `Detail`).
    pub error: Option<serde_json::Value>,
    /// Why the output could not be opened (a `Detail`).
    pub out_error: Option<serde_json::Value>,
}

/// `OutputInfo`: the open audio device.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct OutputInfo {
    pub host: String,
    /// Short name (`jq_audio::SILENT_DEVICE`, `DEFAULT_DEVICE` for the program's own).
    pub device: String,
    /// Full description for tooltips.
    pub device_detail: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// Most channels the device takes; `None` if it cannot tell.
    pub max_channels: Option<u16>,
    pub sample_format: String,
}

/// `LevelChanges`: the cues new level limits would change.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct LevelChanges {
    pub capped: Vec<CueId>,
    pub silenced: Vec<CueId>,
}

/// `KeepAliveState`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", content = "error", rename_all = "snake_case")]
pub enum KeepAlive {
    #[default]
    Off,
    Active,
    /// The inhibitor could not be set; the system's error text.
    Failed(String),
}

/// `PresetState`: how a cue made from a library preset compares with the preset installed now.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PresetState {
    /// The library or the preset is not installed here.
    Missing,
    /// The preset does not take the cue's parameters any more; `error` is a `LibraryError`, worded by
    /// [`crate::errors::library_error_text`].
    Broken { library: jq_library::Text, title: jq_library::Text, error: serde_json::Value },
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

/// `CueInfo`: what the backend found out about a cue (its file, its problems). Only what the cue list and the
/// inspector read.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CueInfo {
    pub file_duration: Option<f64>,
    /// Including loops, real time at the cue's rate; `None` if unknown or endless.
    pub duration: Option<f64>,
    pub missing: bool,
    /// Per playlist item: its file is missing.
    pub missing_items: Vec<bool>,
    /// The actual spelling if the file only matches ignoring case.
    pub case_mismatch: Option<String>,
    /// Grows when the file changes on disk; views of it (the waveform) read it again.
    pub file_version: u32,
    /// Positions and fade times that do not fit the file.
    pub timing: Vec<Timing>,
    /// Per playlist item, in order: its start and end that do not fit its file.
    pub item_timing: Vec<Vec<Timing>>,
    /// The file's length is still being read.
    pub probing: bool,
    /// The file is still being copied into the media folder.
    pub importing: bool,
    pub level_capped: bool,
    pub level_silenced: bool,
    /// Further problems, worded by [`crate::problems`].
    pub problems: Vec<Problem>,
    /// A go-to's, control cue's or stopwatch cue's target is gone.
    pub target_missing: bool,
    /// The normalization no longer matches the file or the show's loudness target.
    pub normalize_stale: bool,
    /// Repeat never takes effect: the cue does not end by itself and ignores GO.
    pub repeat_blocked: bool,
    /// For a cue made from a library preset: how it compares with the preset installed now.
    pub preset: Option<PresetState>,
    /// Per file (a playlist's in order); `None` until measured.
    pub loudness: Vec<Option<FileLoudness>>,
    /// Some file is still being measured.
    pub measuring: bool,
    /// Other cues with the same hotkey.
    pub hotkey_shared: Vec<CueId>,
}

/// `FileLoudness`: a file's measured loudness.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct FileLoudness {
    /// Integrated loudness, LUFS; `None` for a silent file.
    pub lufs: Option<f64>,
    /// True peak, dBTP.
    pub peak_db: Option<f64>,
    /// The offset that brings it to the show's target; `None` for a silent file.
    pub suggested_db: Option<f64>,
}

/// The open show.
pub struct ShowModel {
    pub view: View,
    /// The number of the view (`ShowEvent.revision`).
    pub revision: u64,
    /// Place of each cue of the main list in it.
    pub index: HashMap<CueId, usize>,
}

impl ShowModel {
    /// The show of a `show` event; `None`: no show is open.
    pub fn parse(json: &str) -> Result<Option<Self>, serde_json::Error> {
        let event: ShowEvent = serde_json::from_str(json)?;
        let revision = event.revision;
        Ok(event.view.map(|view| Self { revision, ..Self::new(view) }))
    }

    pub fn new(view: View) -> Self {
        let index = view.show.cues.iter().enumerate().map(|(i, cue)| (cue.id, i)).collect();
        Self { view, revision: 0, index }
    }

    pub fn mode(&self) -> Mode {
        if self.view.settings.show_mode { Mode::Show } else { Mode::Edit }
    }

    /// The main list (`cues()`): groups' cues are inside their group.
    pub fn cues(&self) -> &[Cue] {
        &self.view.show.cues
    }

    /// Place of the cue in the main list.
    pub fn position(&self, id: CueId) -> Option<usize> {
        self.index.get(&id).copied()
    }

    /// Every cue, groups' cues after their group.
    pub fn all_cues(&self) -> Vec<&Cue> {
        fn walk<'a>(list: &'a [Cue], all: &mut Vec<&'a Cue>) {
            for cue in list {
                all.push(cue);
                if let CueKind::Group(group) = &cue.kind {
                    walk(&group.cues, all);
                }
            }
        }
        let mut all = Vec::new();
        walk(self.cues(), &mut all);
        all
    }

    /// The cue `id`, also inside groups.
    pub fn cue(&self, id: CueId) -> Option<&Cue> {
        if let Some(i) = self.position(id) {
            return self.cues().get(i);
        }
        self.siblings_of(id).iter().find(|cue| cue.id == id)
    }

    pub fn info(&self, id: CueId) -> Option<&CueInfo> {
        self.view.cue_info.get(&id)
    }

    /// The list holding the cue `id`: the main list or a group's; empty if there is no such cue.
    pub fn siblings_of(&self, id: CueId) -> &[Cue] {
        fn find(list: &[Cue], id: CueId) -> Option<&[Cue]> {
            if list.iter().any(|cue| cue.id == id) {
                return Some(list);
            }
            list.iter().find_map(|cue| match &cue.kind {
                CueKind::Group(group) => find(&group.cues, id),
                _ => None,
            })
        }
        find(&self.view.show.cues, id).unwrap_or(&[])
    }
}

/// `ActiveState`: a running sound, playlist or group cue.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Active {
    pub cue: CueId,
    pub elapsed: f64,
    pub remaining: Option<f64>,
    pub progress: f64,
    /// What `progress` grows by per second; 0 while it stands (here and below).
    pub progress_per_sec: f64,
    /// Level as it plays now, dB; `None` for silence.
    pub level_db: Option<f64>,
    /// Balance as it plays now (−1 … +1).
    pub pan: f64,
    /// Rate as it plays now, percent (100 = original).
    pub rate: f64,
    /// Transposition as it plays now, semitones.
    pub transpose: f64,
    pub paused: bool,
    pub looping: bool,
    /// The item of a playlist cue.
    pub item: Option<Item>,
    /// A playlist item another one follows: `next_item` goes on.
    pub has_next: bool,
    /// The pass through a loop or vamp.
    pub pass: Option<Pass>,
    /// In the silence between two passes of a loop.
    pub loop_gap: Option<LoopGap>,
    /// Waits for its streamed file's start.
    pub loading: bool,
}

impl Default for Active {
    /// At the original rate.
    fn default() -> Self {
        Self {
            cue: CueId::default(),
            elapsed: 0.0,
            remaining: None,
            progress: 0.0,
            progress_per_sec: 0.0,
            level_db: None,
            pan: 0.0,
            rate: 100.0,
            transpose: 0.0,
            paused: false,
            looping: false,
            item: None,
            has_next: false,
            pass: None,
            loop_gap: None,
            loading: false,
        }
    }
}

/// `ItemState`: a playlist item, `index` in the playing order (from 0) of `count`.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Item {
    pub index: usize,
    pub count: usize,
}

/// `PassState`: pass (from 1) of `count` (`None`: until devamped), of vamp `vamp` (from 1; `None`: the loop).
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Pass {
    pub pass: u32,
    pub count: Option<u32>,
    pub vamp: Option<u32>,
}

/// `LoopGapState`.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default)]
pub struct LoopGap {
    pub remaining: f64,
    pub progress: f64,
    pub progress_per_sec: f64,
}

/// `FadingState`: a volume, pan, reset or wait cue in progress.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Fading {
    pub cue: CueId,
    pub elapsed: f64,
    pub remaining: f64,
    pub progress: f64,
    pub progress_per_sec: f64,
    pub paused: bool,
}

/// A cue in its pre-wait (`RuntimeState.waiting`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Waiting {
    pub cue: CueId,
    pub remaining: f64,
    pub paused: bool,
    /// The first cue of its chain (the cue itself when its own GO started it).
    pub root: CueId,
}

/// `GapState`: a playlist between two items.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Gap {
    pub cue: CueId,
    pub remaining: f64,
    /// The item that starts then.
    pub next: Item,
    pub paused: bool,
}

/// `FollowState`: `cue` waits to be started by the chain from `after`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Follow {
    pub cue: CueId,
    pub after: CueId,
    /// The first cue of the chain (the one its GO started).
    pub root: CueId,
    /// `after` is paused; `remaining` stands.
    pub paused: bool,
    /// Seconds until it starts; `None` while unknown (open vamp, loop exit).
    pub remaining: Option<f64>,
}

/// `RuntimeState.repeat`: GOs taken on the playhead cue if it has Repeat.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RepeatState {
    pub done: u32,
}

/// A file being copied into the media folder (`RuntimeState.imports`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Import {
    pub file: String,
    pub progress: f64,
}

/// `RuntimeState`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RunState {
    pub playhead: Option<CueId>,
    pub active: Vec<Active>,
    pub fading: Vec<Fading>,
    pub playhead_armed: bool,
    /// Cues in their pre-wait.
    pub waiting: Vec<Waiting>,
    /// Playlists between two items.
    pub gaps: Vec<Gap>,
    /// GOs dropped by the GO lockout so far; GO flashes when it grows.
    pub go_rejected: u64,
    /// Something is paused: PAUSE ALL then resumes.
    pub any_paused: bool,
    pub stopwatches: Vec<WatchState>,
    /// Cues waiting to be started by a chain.
    pub following: Vec<Follow>,
    pub repeat: Option<RepeatState>,
    pub imports: Vec<Import>,
    /// A search for missing files is under way.
    pub searching: bool,
    /// The cue on the preview output.
    pub preview: Option<Preview>,
    /// When it was right (`None` in tests): bars move on from then.
    #[serde(skip)]
    pub at: Option<Instant>,
}

/// How far a progress bar is and how it moves on until the next state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    /// 0…1 at `at`.
    pub fraction: f64,
    /// What it grows by per second.
    pub per_sec: f64,
    /// `None`: it stands.
    pub at: Option<Instant>,
}

impl Progress {
    /// A bar that only moves with a new state (files being copied).
    pub fn standing(fraction: f64) -> Self {
        Self { fraction, ..Self::default() }
    }
}

/// `RuntimeState.preview`: the cue on the preview output; `playing` is false while its file loads.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Preview {
    pub cue: CueId,
    pub playing: bool,
    pub progress: f64,
    pub progress_per_sec: f64,
    /// Where in the file it plays, seconds.
    pub position: f64,
}

/// A stopwatch in `RuntimeState.stopwatches`: whole seconds as shown.
#[derive(Clone, Debug, Deserialize)]
pub struct WatchState {
    pub id: String,
    /// Since the last reset, rounded down.
    pub elapsed: f64,
    /// A countdown's time left (rounded up, negative in overtime); `None` for one counting up.
    pub remaining: Option<f64>,
    pub running: bool,
}

impl RunState {
    /// The bar of a running cue: where it plays, or how much of the silence between two loop passes is over.
    pub fn active_progress(&self, active: &Active) -> Progress {
        let (fraction, per_sec) = active
            .loop_gap
            .map_or((active.progress, active.progress_per_sec), |gap| (gap.progress, gap.progress_per_sec));
        Progress { fraction, per_sec, at: self.at }
    }

    /// The bar of a fade or wait.
    pub fn fading_progress(&self, fading: &Fading) -> Progress {
        Progress { fraction: fading.progress, per_sec: fading.progress_per_sec, at: self.at }
    }

    /// The preview's bar.
    pub fn preview_progress(&self, preview: &Preview) -> Progress {
        Progress { fraction: preview.progress, per_sec: preview.progress_per_sec, at: self.at }
    }

    pub fn active(&self, cue: CueId) -> Option<&Active> {
        self.active.iter().find(|active| active.cue == cue)
    }

    pub fn fading(&self, cue: CueId) -> Option<&Fading> {
        self.fading.iter().find(|fading| fading.cue == cue)
    }

    pub fn gap(&self, cue: CueId) -> Option<&Gap> {
        self.gaps.iter().find(|gap| gap.cue == cue)
    }

    pub fn waiting(&self, cue: CueId) -> Option<&Waiting> {
        self.waiting.iter().find(|waiting| waiting.cue == cue)
    }

    /// Copy progress (0…1) of a file being copied in, by stored path.
    pub fn import(&self, file: &str) -> Option<f64> {
        self.imports.iter().find(|copy| copy.file == file).map(|copy| copy.progress)
    }

    /// Anything still plays: running, waiting, fading or between items, and not paused. Like the backend's toggle,
    /// PAUSE ALL pauses then, else it resumes what is paused.
    pub fn playing(&self) -> bool {
        self.active.iter().any(|active| !active.paused)
            || self.fading.iter().any(|fading| !fading.paused)
            || self.waiting.iter().any(|waiting| !waiting.paused)
            || self.gaps.iter().any(|gap| !gap.paused)
    }

    /// PAUSE ALL resumes: nothing plays and something is paused.
    pub fn resumes(&self) -> bool {
        !self.playing() && self.any_paused
    }
}
