//! What a frontend is shown of the open show ([`ShowView`]): the show itself, how its devices do and what is found about
//! each cue.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use jq_audio::{AudioError, AudioOutput, OutputInfo};
use jq_core::error::{AppError, Error};
use jq_core::{InputProblem, LocalSettings, keys};
use jq_i18n::Detail;
use jq_show::paths::MediaIssue;
use jq_show::{
    Chord, Cue, CueId, CueKind, MarkPlace, MediaPlace, Outside, PresetRef, Repeat, Show, SoundCue,
    TimingIssue, check_values, with_inner,
};

use super::Session;
use super::control::LearnTarget;
use super::loudness::FileLoudness;
use super::problems::{CueProblem, Problem, *};
use crate::keepalive::KeepAliveState;

/// Everything the UI needs to show the cue list; sent after every change.
#[derive(Clone, Debug, Default)]
pub struct ShowView {
    /// The show file.
    pub path: PathBuf,
    pub name: String,
    /// The media folder, resolved.
    pub media_dir: PathBuf,
    /// Files that are not where the show says ([`Self::media_file`]).
    pub media_outside: Option<Arc<Outside>>,
    pub media_dir_exists: bool,
    pub show: Show,
    /// It is the copy of another computer's show, which only that one saves.
    pub is_copy: bool,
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

impl ShowView {
    /// By which path the file `stored` is found from [`Self::media_dir`]: by itself, or the absolute one of a file that is
    /// kept apart.
    pub fn media_file(&self, stored: &str) -> String {
        let place = MediaPlace { dir: self.media_dir.clone(), outside: self.media_outside.clone() };
        place.elsewhere(stored).map_or_else(|| stored.to_owned(), |path| path.to_string_lossy().into_owned())
    }
}

/// The show a cue is looked at in: the open one, or that with the working copy in it ([`super::working`]).
#[derive(Clone, Copy)]
pub(super) struct Looked<'a> {
    pub(super) show: &'a Show,
    /// Its files that are not found.
    pub(super) issues: &'a [MediaIssue],
}

impl Session {
    pub fn view(&self) -> ShowView {
        self.view_of(self.looked())
    }

    /// The open show, to be looked at.
    pub(super) fn looked(&self) -> Looked<'_> {
        Looked { show: self.editor.show(), issues: &self.issues }
    }

    /// [`Session::view`] with `of` as the show.
    pub(super) fn view_of(&self, of: Looked<'_>) -> ShowView {
        let show = of.show;
        let cue_info = show.all().into_iter().filter_map(|c| Some((c.id, self.cue_info(of, c)?))).collect();
        ShowView {
            path: self.file.path.clone(),
            name: show.name.clone(),
            media_dir_exists: self.media_dir_exists,
            media_dir: self.file.media_dir(),
            media_outside: self.file.media_place().outside,
            show: show.clone(),
            is_copy: self.is_copy,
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
                port: self.midi_name.clone(),
                error: self.midi_error.clone(),
                learning: self.learning,
                out: self.midi_out_name.clone(),
                out_error: self.midi_out_error.clone(),
            },
            fixed_keys: keys::fixed_keys(),
            default_keys: keys::default_keys(),
        }
    }

    pub(super) fn cue_info(&self, of: Looked<'_>, cue: &Cue) -> Option<CueInfo> {
        let (target_missing, repeat_blocked) = (target_missing(of.show, cue), repeat_blocked(cue));
        let mut info = self.media_info(of, cue);
        let problems = self.problems(of, cue);
        if target_missing || repeat_blocked || !problems.is_empty() {
            let info = info.get_or_insert_default();
            (info.target_missing, info.repeat_blocked, info.problems) =
                (target_missing, repeat_blocked, problems);
        }
        if let Some(reference) = &cue.preset {
            info.get_or_insert_default().preset = Some(self.preset_state(of.show, cue, reference));
        }
        info
    }

    pub(super) fn preset_state(&self, show: &Show, cue: &Cue, reference: &PresetRef) -> PresetState {
        let Some(lib) = self.libraries.library(reference.library) else {
            return PresetState::Missing;
        };
        let Some(preset) = lib.preset(&reference.preset) else {
            return PresetState::Missing;
        };
        let (library, title) = (lib.name.clone(), jq_library::title_text(preset, &reference.params));
        match self.made_from(show, reference, None, false) {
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

    pub(super) fn problems(&self, of: Looked<'_>, cue: &Cue) -> Vec<Problem> {
        let show = of.show;
        let mut problems: Vec<Problem> = check_values(cue, show).into_iter().map(Problem::Value).collect();
        let mut more = Vec::new();
        more.extend(trigger_problems(show, &self.settings, cue));
        more.extend(target_problems(show, cue));
        let duration = |file: &String| self.media.get(file).and_then(|m| m.duration);
        more.extend(start_from_problems(show, cue, duration));
        more.extend(position_problems(show, cue, duration));
        more.extend(mark_problems(show, cue));
        let channels = self.output.info().channels as usize;
        // (Without a device nobody knows what it would have.)
        let channels = if self.audio_error.is_some() { usize::MAX } else { channels };
        more.extend(timecode_problems(show, &self.settings, channels, cue, duration));
        if let CueKind::Live(live) = &cue.kind
            && let Some(why) = self.runner.input_problem(&live.input)
            // (Those are among the values.)
            && !matches!(why, InputProblem::NotInShow | InputProblem::BeyondLimit)
        {
            more.push(CueProblem::Input { input: show.input_name(&live.input).to_owned(), why });
        }
        // A group's files are its cues' (which report them).
        let files = if cue.is_group() { Vec::new() } else { cue.media_files() };
        for (i, file) in files.iter().enumerate() {
            if let Some(reason) = self.media.get(*file).and_then(|m| m.unreadable.as_ref()) {
                let item = matches!(cue.kind, CueKind::Playlist(_)).then_some(i + 1);
                more.push(CueProblem::FileUnreadable { item, reason: reason.clone() });
            }
        }
        problems.extend(more.into_iter().map(Problem::Cue));
        problems.extend(self.own_cue_problems(of, cue));
        problems
    }

    /// What is wrong with the own cues of the triggers of `cue`, which are shown nowhere else.
    pub(super) fn own_cue_problems(&self, of: Looked<'_>, cue: &Cue) -> Vec<Problem> {
        let own = cue.triggers().filter_map(|(place, trigger)| Some((place, trigger.own_cue()?)));
        own.flat_map(|(place, own)| self.own_problems(of, place, own)).collect()
    }

    /// Those of the cue `own` of the trigger at `place`.
    pub(super) fn own_problems(&self, of: Looked<'_>, place: MarkPlace, own: &Cue) -> Vec<Problem> {
        let mut found = Vec::new();
        for cue in with_inner([own]) {
            let Some(info) = self.cue_info(of, cue) else { continue };
            // (A group is missing what the cues in it are.)
            let missing = (info.missing && !cue.is_group()).then_some(CueProblem::FileMissing);
            let target = matches!(cue.kind, CueKind::GoTo(_)) && info.target_missing;
            let more = missing.into_iter().chain(target.then_some(CueProblem::TargetDeleted));
            let timing = info.timing.into_iter().chain(info.item_timing.into_iter().flatten());
            let all =
                info.problems.into_iter().chain(more.map(Problem::Cue)).chain(timing.map(Problem::Timing));
            found.extend(all.map(|problem| Problem::OwnCue {
                place,
                title: cue.title.clone(),
                problem: Box::new(problem),
            }));
        }
        found
    }

    fn media_info(&self, of: Looked<'_>, cue: &Cue) -> Option<CueInfo> {
        let issue = of.issues.iter().find(|i| match i {
            MediaIssue::Missing { cue: id, .. } | MediaIssue::CaseMismatch { cue: id, .. } => *id == cue.id,
        });
        // A file being copied in is not missing, only not there yet.
        let importing = |f: &String| self.copies.iter().any(|c| &c.stored == f);
        let probing = |f: &String| self.media.get(f).is_some_and(|m| m.probing);
        let missing_in = |ids: &[CueId]| {
            of.issues.iter().any(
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
            let limits = of.show.level_limits;
            let items: Vec<SoundCue> = (0..p.items.len()).filter_map(|i| p.item(i)).collect();
            // All items, each from its start to its end (in its cue time) at
            // its rate, plus the gaps between them (real time); endless when
            // repeating.
            let total = items
                .iter()
                .map(|item| {
                    let file_secs = self.media.get(&item.file).and_then(|m| m.duration)?;
                    Some(item.range_secs(file_secs) / item.speed.factors().0)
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
                        && of.issues.iter().any(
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
                loudness: items.iter().map(|item| self.file_loudness(of.show, &item.file)).collect(),
                measuring: items.iter().any(|item| self.media.get(&item.file).is_some_and(|m| m.measuring)),
                normalize_stale: items.iter().any(|item| self.normalize_stale(of.show, item)),
                ..CueInfo::default()
            });
        }
        if let CueKind::Live(live) = &cue.kind {
            let limits = of.show.level_limits;
            return Some(CueInfo {
                duration: live.length(),
                level_capped: limits.caps(live.volume_db, 0.0),
                level_silenced: limits.silences(live.volume_db),
                ..CueInfo::default()
            });
        }
        if let CueKind::Timecode(timecode) = &cue.kind {
            return Some(CueInfo { duration: timecode.length(), ..CueInfo::default() });
        }
        let CueKind::Sound(s) = &cue.kind else { return None };
        let file = self.media.get(&s.file);
        let file_duration = file.and_then(|f| f.duration);
        let cue_length = file_duration.map(|d| s.cue_length(d));
        let duration = file_duration.and_then(|file_secs| {
            // Real time at the cue's rate; the gap between passes is cue time too.
            let file_range = s.range_secs(file_secs);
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
            level_capped: of
                .show
                .level_limits
                .caps(s.volume_db, s.normalize_db.unwrap_or(0.0) + s.loudest_part_db()),
            level_silenced: of.show.level_limits.silences(s.volume_db),
            loudness: vec![self.file_loudness(of.show, &s.file)],
            measuring: file.is_some_and(|f| f.measuring),
            normalize_stale: self.normalize_stale(of.show, s),
            ..CueInfo::default()
        })
    }
}
