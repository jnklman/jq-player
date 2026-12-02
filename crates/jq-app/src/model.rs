//! What the UI shows, read from the backend's events (`show`, `state`) as `app/src/lib/api.ts` describes them
//! (`ShowView`, `RuntimeState`). Only the parts some region uses are mirrored; a region that needs more adds its
//! fields here. The UI holds no show state of its own: both are replaced by every event.

use std::collections::HashMap;

use jq_core::LocalSettings;
use jq_show::{Cue, CueId, CueKind, Show};
use serde::Deserialize;

use crate::layout::Mode;

/// The `show` event; `view` is `None` while no show is open.
#[derive(Deserialize)]
struct ShowEvent {
    view: Option<View>,
}

/// `ShowView`.
#[derive(Default, Deserialize)]
pub struct View {
    pub name: String,
    pub dirty: bool,
    #[serde(default)]
    pub can_undo: bool,
    #[serde(default)]
    pub can_redo: bool,
    pub show: Show,
    pub settings: LocalSettings,
    #[serde(default)]
    pub audio: OutputInfo,
    /// Why the device could not be opened (a `Detail`: a text or a typed error).
    #[serde(default)]
    pub audio_error: Option<serde_json::Value>,
    /// Why the open device stopped playing (a `Detail`); cues run silently meanwhile.
    #[serde(default)]
    pub audio_lost: Option<serde_json::Value>,
    #[serde(default)]
    pub keep_alive: KeepAlive,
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
    pub sample_format: String,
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

/// A cue in the list, groups flattened.
pub struct Row {
    pub id: CueId,
    pub depth: usize,
    pub number: String,
    pub title: String,
    pub script_ref: String,
    pub kind: &'static str,
    /// `0xrrggbb` of the cue's colour.
    pub color: Option<u32>,
}

/// The open show.
pub struct ShowModel {
    pub view: View,
    pub rows: Vec<Row>,
    /// Row of each cue.
    pub index: HashMap<CueId, usize>,
}

impl ShowModel {
    /// The show of a `show` event; `None`: no show is open.
    pub fn parse(json: &str) -> Result<Option<Self>, serde_json::Error> {
        let event: ShowEvent = serde_json::from_str(json)?;
        Ok(event.view.map(Self::new))
    }

    pub fn new(view: View) -> Self {
        let mut rows = Vec::new();
        flatten(&view.show.cues, 0, &mut rows);
        let index = rows.iter().enumerate().map(|(i, row)| (row.id, i)).collect();
        Self { view, rows, index }
    }

    pub fn mode(&self) -> Mode {
        if self.view.settings.show_mode { Mode::Show } else { Mode::Edit }
    }

    pub fn row(&self, cue: CueId) -> Option<&Row> {
        self.index.get(&cue).and_then(|&i| self.rows.get(i))
    }
}

fn flatten(cues: &[Cue], depth: usize, rows: &mut Vec<Row>) {
    for cue in cues {
        rows.push(Row {
            id: cue.id,
            depth,
            number: cue.number.clone(),
            title: cue.title.clone(),
            script_ref: cue.script_ref.clone(),
            kind: cue.kind.type_name(),
            color: cue
                .color
                .as_deref()
                .and_then(|text| u32::from_str_radix(text.trim_start_matches('#'), 16).ok()),
        });
        if let CueKind::Group(group) = &cue.kind {
            flatten(&group.cues, depth + 1, rows);
        }
    }
}

/// `ActiveState`: a running sound, playlist or group cue.
#[derive(Clone, Debug, Deserialize)]
pub struct Active {
    pub cue: CueId,
    pub elapsed: f64,
    pub remaining: Option<f64>,
    pub progress: f64,
    pub paused: bool,
}

/// `FadingState`: a volume, pan, reset or wait cue in progress.
#[derive(Clone, Debug, Deserialize)]
pub struct Fading {
    pub cue: CueId,
}

/// `RuntimeState`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RunState {
    pub playhead: Option<CueId>,
    pub active: Vec<Active>,
    pub fading: Vec<Fading>,
    pub playhead_armed: bool,
    pub stopwatches: Vec<WatchState>,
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
    pub fn active(&self, cue: CueId) -> Option<&Active> {
        self.active.iter().find(|active| active.cue == cue)
    }

    pub fn fading(&self, cue: CueId) -> bool {
        self.fading.iter().any(|fading| fading.cue == cue)
    }
}
