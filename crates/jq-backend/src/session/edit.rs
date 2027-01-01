//! Editing the show: every change goes through [`Session::edit`].

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use jq_core::Notice;
use jq_core::error::{AppError, Error};
use jq_i18n::t;
use jq_show::paths::{self, real_path};
use jq_show::{
    Bus, Chain, ControlKind, Cue, CueId, CueKind, DeviceTemplateRef, EffectId, Exclusive, Follow, FollowWhen,
    FrameRate, GoToCue, GroupCue, Input, LevelLimits, LiveCue, MAX_COUNTDOWN, MidiCue, MidiMessage,
    NetDevice, Numbering, OscCue, OscMessage, ParamValue, PlaylistCue, PresetRef, PreviousKeyword, SceneCue,
    Show, ShowError, SoundCue, Stopwatch, Targets, TimecodeCue, VolumeCue, WaitCue,
};

use super::Session;
use super::board::BoardOp;
use super::checks::*;
use super::import::{Import, stored_media_root};
use super::media::{media_users, replace_media_path, set_item_file, set_sound_file};
use crate::jobs;
use crate::library::PresetKey;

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
    /// are one undo step with `Session::edit_in_run`.
    SetBusLevel {
        bus: String,
        level_db: f64,
    },
    /// Sets the chain of effects of the bus with this id, brought into what can be set. The moves of a dragged value are
    /// one undo step with `Session::edit_in_run`.
    SetBusEffects {
        bus: String,
        effects: Chain,
    },
    /// Switches one effect of the bus with this id off or on.
    SetBusEffectOff {
        bus: String,
        effect: EffectId,
        off: bool,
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
    /// Adds a timecode cue, which runs until it is stopped.
    AddTimecode {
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
    /// The frame rate of the show's timecode. Addresses it does not count stay as they are.
    SetTimecodeRate {
        rate: FrameRate,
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
    /// hotkey, follow, second trigger and effect on others). Only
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

impl EditOp {
    /// Whether it adds cues that can stand by themselves on a button of the soundboard. (A trigger may start a wait
    /// cue as well.)
    pub(super) fn makes_own_cue(&self) -> bool {
        matches!(
            self,
            Self::AddSounds { .. }
                | Self::AddControl { .. }
                | Self::AddPreset { .. }
                | Self::AddOsc { .. }
                | Self::AddMidi { .. }
                | Self::AddPlaylist { .. }
                | Self::AddPlaceholder { .. }
                | Self::AddLive { .. }
                | Self::AddTimecode { .. }
                | Self::AddGoto { .. }
                | Self::AddGroup { .. }
                | Self::Paste { .. }
        )
    }
}

/// An edit made in a run: the run, what it changed and the editor's revision
/// after it.
#[derive(PartialEq)]
pub(super) struct LastRun {
    run: u64,
    op: std::mem::Discriminant<EditOp>,
    cues: Vec<CueId>,
    bus: Option<String>,
    pub(super) revision: u64,
}

impl LastRun {
    /// `op` as part of run `run`; `revision` is that before it.
    pub(super) fn of(run: u64, op: &EditOp, revision: u64) -> Self {
        let cues = match op {
            EditOp::UpdateCue { cue } => vec![cue.id],
            EditOp::UpdateCues { cues } => cues.iter().map(|cue| cue.id).collect(),
            EditOp::SetFlags { flags } => flags.iter().map(|(id, _)| *id).collect(),
            _ => Vec::new(),
        };
        let bus = match op {
            EditOp::SetBusLevel { bus, .. } | EditOp::SetBusEffects { bus, .. } => Some(bus.clone()),
            _ => None,
        };
        Self { run, op: std::mem::discriminant(op), cues, bus, revision }
    }
}

impl Session {
    /// Makes an existing folder the show's media folder, one undo step.
    /// Refused in show mode, and while anything still uses the old one.
    pub fn set_media_dir(&mut self, dir: PathBuf) -> Result<(), Error> {
        self.check_media_at_rest(AppError::MediaDirBusyCue, AppError::MediaDirBusyFiles)?;
        if self.is_copy {
            self.set_media_at(dir.into());
            return Ok(());
        }
        let show_dir = real_path(self.file.dir())
            .map_err(|e| Error::from(AppError::ShowDirUnreachable { error: e.to_string() }))?;
        let media_root = stored_media_root(&show_dir, &dir)?;
        if self.editor.show().media_root == media_root {
            return Ok(());
        }

        // What came from another computer may be somewhere else, but the files are in this folder now.
        self.file.media_at = None;
        self.editor.change(|show| show.media_root = media_root);
        self.show_changed();
        self.media_dir_exists = true;
        Ok(())
    }

    /// [`Session::edit`] as part of run `run`: directly after another edit of
    /// the same thing in that run, both are one undo step.
    pub fn edit_in_run(&mut self, op: EditOp, run: u64, notices: &mut Vec<Notice>) -> Result<(), Error> {
        let before = self.editor.revision();
        let mut this = LastRun::of(run, &op, before);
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

    /// Sets the chain of a bus, unless it is that already.
    fn set_bus_effects(&mut self, id: &str, mut effects: Chain) -> Result<(), Error> {
        let bus = self.editor.show().bus(id).ok_or(AppError::BusNotFound)?;
        effects.mend();
        if bus.effects != effects {
            self.editor.change(|s| {
                if let Some(bus) = s.bus_mut(id) {
                    bus.effects = effects;
                }
            });
            // A value being dragged: no file needs a look for it.
            self.runner.set_show(self.editor.show().clone());
        }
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
        if self.apply(op, notices)? {
            // Files already measured (used by other cues too) at once.
            self.run_auto_normalize();
            // The runner learns about copies before it sees their cues.
            self.start_copies();
            self.show_changed();
            self.enforce_show_mode_lock(notices);
        }
        Ok(())
    }

    /// What `op` does in the editor; whether the runner and the watched files have to be brought in line with the show
    /// after it, which is up to the caller.
    pub(super) fn apply(&mut self, op: EditOp, notices: &mut Vec<Notice>) -> Result<bool, Error> {
        match op {
            // What it wraps has shown the change already.
            EditOp::Board(op @ BoardOp::Fill { .. }) => {
                self.edit_board(op, notices)?;
                return Ok(false);
            }
            EditOp::Board(op) => self.edit_board(op, notices)?,
            EditOp::UpdateCue { cue } => self.update_cues(vec![*cue])?,
            EditOp::UpdateCues { cues } => self.update_cues(cues)?,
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
                    CueKind::Volume(v) => v.duration = Some(VolumeCue::FADE),
                    CueKind::Effect(e) => e.duration = VolumeCue::FADE,
                    CueKind::Stopwatch(w) => w.stopwatch = show.stopwatches.first().map(|w| w.id.clone()),
                    _ => {}
                }
                let mut cue = Cue::new(kind_value);
                let base = control_title(kind);
                cue.title = named.map_or_else(|| base.clone(), |t| format!("{base} {t}"));
                let id = cue.id;
                self.place(group, index, vec![cue])?;
                self.fill_effect_cue(id);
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
                    self.editor.show().fill_effect_cue(&mut cue);
                    cues.push(cue);
                }
                if !self.editor.update_all(cues) {
                    return Err(ShowError::CueNotFound.into());
                }
            }
            EditOp::SetStopwatches { stopwatches } => {
                unique_ids(stopwatches.iter().map(|w| &w.id), |id| AppError::StopwatchId { id })?;
                for w in &stopwatches {
                    if w.countdown.is_some_and(|secs| !(secs > 0.0 && secs <= MAX_COUNTDOWN)) {
                        return Err(AppError::CountdownRange { name: w.name.to_string() }.into());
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
                unique_ids(devices.iter().map(|d| &d.id), |id| AppError::DeviceId { id })?;
                for d in &devices {
                    if d.host.trim().is_empty() || d.port == 0 {
                        return Err(AppError::DeviceAddress { name: d.name.to_string() }.into());
                    }
                }
                self.editor.change(|s| s.devices = devices);
            }
            EditOp::SetBusses { mut busses } => {
                check_busses(self.editor.show(), &busses)?;
                busses.iter_mut().for_each(|bus| bus.effects.mend());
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
                        if let Some(bus) = s.bus_mut(&id) {
                            bus.level_db = level_db;
                        }
                    });
                    self.runner.set_show(self.editor.show().clone());
                }
                self.runner.follow_saved_level(&id);
                // A fader being dragged: no file needs a look for it.
                return Ok(false);
            }
            EditOp::SetBusEffects { bus, effects } => {
                self.set_bus_effects(&bus, effects)?;
                return Ok(false);
            }
            EditOp::SetBusEffectOff { bus: id, effect, off } => {
                let bus = self.editor.show().bus(&id).ok_or(AppError::BusNotFound)?;
                let mut effects = bus.effects.clone();
                let own = effects.iter_mut().find(|own| own.id == effect);
                own.ok_or(AppError::EffectNotFound)?.off = off;
                self.set_bus_effects(&id, effects)?;
                self.runner.follow_saved_effect(&id, effect);
                return Ok(false);
            }
            EditOp::AddPlaylist { paths, index, import, group } => {
                let files = self.store_all(&paths, &import, notices)?;
                if files.is_empty() {
                    return Ok(false);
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
                    return Ok(false);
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
                let Some(stored) = self.store_media(&path, &import, notices)? else { return Ok(false) };
                let auto = self.editor.show().normalize_on_import;
                self.editor.change(|s| {
                    if let Some(Cue { kind: CueKind::Playlist(p), .. }) = s.cue_mut(id) {
                        set_item_file(&mut p.items[item], stored, auto);
                    }
                });
                self.normalize_when_measured([id]);
            }
            EditOp::SetFile { id, path, retitle, import, item: None } => {
                let Some(Cue { kind: CueKind::Sound(_), .. }) = self.editor.show().cue(id) else {
                    return Err(AppError::SoundNotFound.into());
                };
                let Some(stored) = self.store_media(&path, &import, notices)? else { return Ok(false) };
                let new_title = paths::title_of(&path);
                let auto = self.editor.show().normalize_on_import;
                self.editor.change(|s| {
                    if let Some(Cue { kind: CueKind::Sound(sound), title, .. }) = s.cue_mut(id) {
                        set_sound_file(sound, stored, auto);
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
                let Some(stored) = self.store_media(&path, &import, notices)? else { return Ok(false) };
                let auto = self.editor.show().normalize_on_import;
                self.editor.change(|show| {
                    show.change_roots(|cue| replace_media_path(cue, &old_path, &stored, auto));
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
            EditOp::AddTimecode { index, group } => {
                let cue = titled(CueKind::Timecode(TimecodeCue::default()), t!("session.title.timecode"));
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
            EditOp::SetTimecodeRate { rate } => self.editor.change(|s| s.timecode_rate = rate),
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
                    if !self.settings.show_mode {
                        self.decline_presets();
                    }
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
                None if self.editor.show().own_cues().iter().any(|own| own.id == id) => {
                    return Err(ShowError::OwnCueStays.into());
                }
                None => {
                    self.editor.duplicate(id, linked);
                }
            },
            EditOp::LinkCues { source, ids } => self.editor.link(source, &ids)?,
            EditOp::UnlinkCues { ids } => self.editor.unlink(&ids),
            EditOp::Copy { ids } => {
                self.copy(&ids)?;
                return Ok(false);
            }
            EditOp::Cut { ids } => {
                self.copy(&ids)?;
                self.editor.delete(&ids);
            }
            EditOp::Paste { after, linked } => self.paste(after, linked, notices)?,
            EditOp::PasteReplace { ids, swap } => self.paste_replace(&ids, swap, notices)?,
            EditOp::PasteInto { group, index, linked } => self.paste_at(group, index, linked, notices)?,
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
                return Ok(false);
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
        Ok(true)
    }

    /// [`jq_show::Show::fill_effect_cue`] of a cue just added, as part of that step.
    fn fill_effect_cue(&mut self, id: CueId) {
        let show = self.editor.show();
        let Some(cue) = show.cue(id) else { return };
        let mut filled = cue.clone();
        show.fill_effect_cue(&mut filled);
        if filled != *cue && self.editor.update_all(vec![filled]) {
            self.editor.join_last();
        }
    }

    pub(super) fn update_cues(&mut self, mut cues: Vec<Cue>) -> Result<(), Error> {
        self.check_cues(&mut cues)?;
        self.editor.update_all(cues);
        self.auto_normalize.extend(&self.unseen_offsets);
        Ok(())
    }

    /// Whether the cues with the ids of `cues` can become these; what they cannot have is brought in line.
    pub(super) fn check_cues(&self, cues: &mut [Cue]) -> Result<(), Error> {
        let show = self.editor.show();
        for cue in cues.iter_mut() {
            check_scene(show, cue)?;
            check_go_to(show, cue)?;
            check_triggers(show, &self.settings, cue)?;
            cue.others.as_ref().map(check_others).transpose()?;
            cue.own_cues().into_iter().try_for_each(|own| check_own_cue(show, own))?;
            cue.cap_changed_levels(show.cue(cue.id), show.level_limits);
        }
        if cues.iter().any(|cue| show.cue(cue.id).is_none()) {
            return Err(ShowError::CueNotFound.into());
        }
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

    /// The cue `reference`'s preset makes now (with `params`, default: the
    /// ones it was made with), its OSC devices those of `show` made from the
    /// library's templates. With `add`, devices the show lacks come back to
    /// be added; without, such a device stays unset. Live cues play the show's
    /// only input; those that are there already keep theirs ([`jq_library::apply`]).
    pub(super) fn made_from(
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
}

/// How far [`EditOp::Nudge`] moves.
#[derive(Clone, Copy)]
pub(super) struct Nudge {
    pub(super) volume_db: f64,
    pub(super) pan: f64,
    pub(super) rate: f64,
}

/// [`EditOp::Nudge`] on one cue: a sound, live or playlist cue changes, a group changes those inside it; others stay.
/// `playing` tells the item a playlist plays now.
pub(super) fn nudge(cue: &mut Cue, limits: LevelLimits, by: Nudge, playing: &dyn Fn(CueId) -> Option<usize>) {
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
                let taken: Vec<&str> =
                    show.devices.iter().chain(&added).map(|device| device.id.as_str()).collect();
                let id = jq_library::unique_id(&template, &taken);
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
pub(super) fn devices_added(added: Vec<NetDevice>) -> impl Iterator<Item = Notice> {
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
pub(super) fn control_title(kind: ControlKind) -> String {
    match kind {
        ControlKind::StartStop => t!("session.control.start"),
        ControlKind::Pause => t!("session.control.pause"),
        ControlKind::Volume => t!("session.control.fade_out"),
        ControlKind::Pan => t!("session.control.pan"),
        ControlKind::Rate => t!("session.control.rate"),
        ControlKind::Effect => t!("session.control.effect"),
        ControlKind::Position => t!("session.control.position"),
        ControlKind::ExitLoop => t!("session.control.exit_loop"),
        ControlKind::Reset => t!("session.control.reset"),
        ControlKind::Stopwatch => t!("session.control.stopwatch"),
    }
}
