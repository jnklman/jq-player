//! The machine's settings as the open show uses them: checked, applied and kept.

use std::path::PathBuf;
use std::time::Instant;

use jq_audio::AudioOutput;
use jq_core::error::{AppError, Error};
use jq_core::{
    InputPatches, LocalSettings, LtcOut, NewShowOptions, Notice, OutputMatrix, SaveAsOptions, SelectionMode,
};
use jq_show::{LevelChanges, LevelLimits};

use super::Session;
use super::checks::*;
use super::devices::{audio_reopen, main_spec, preview_spec, probe_of};
use crate::keepalive::KeepAliveState;
use crate::writer::Key;

impl Session {
    /// Applies and saves machine settings. A changed audio device is opened
    /// again, which is refused while cues run; a failed or lost one is tried
    /// again only while none run (see `audio_reopen`). The layout is left
    /// as it is: only `set_layout` changes it.
    pub fn set_settings(&mut self, settings: LocalSettings, notices: &mut Vec<Notice>) -> Result<(), Error> {
        self.apply_settings(settings, false, notices)
    }

    /// [`Self::set_settings`]; with `stops` all cues are stopped where it would be refused because they run, once
    /// nothing else speaks against the settings.
    pub fn apply_settings(
        &mut self,
        mut settings: LocalSettings,
        stops: bool,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Error> {
        settings.keep_own(&self.settings);
        settings.check(self.editor.show())?;
        if !settings.show_mode && self.editor.show().show_mode_locked {
            return Err(AppError::SettingsShowModeLocked.into());
        }
        self.check_channels(&settings)?;
        let show_mode_changed = settings.show_mode != self.settings.show_mode;
        let audio_changed =
            settings.audio_differs(&self.settings) || self.output.needs_channels(settings.needed_channels());
        let stops = stops && audio_changed && !self.runner.is_idle();
        let reopen = audio_reopen(
            audio_changed,
            self.audio_error.is_some()
                || self.output.lost().is_some()
                || self.output.needs_channels(settings.wanted_channels())
                || (!self.asio_inputs && self.needs_asio_inputs(&settings)),
            stops || self.runner.is_idle(),
        )?;
        if stops {
            self.stop_and_hear_out();
        }
        if settings.media_watch != self.settings.media_watch {
            self.watcher.set_mode(settings.media_watch);
        }
        let reconnect = settings.midi_in != self.settings.midi_in;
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
            self.connect_midi();
        }
        // After reopening, the new runner was connected already. (A port that is not there is connected once it is.)
        if !reopen && self.settings.midi_out != self.midi_out_setting {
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
            self.run_auto_normalize();
            // Also takes back a slider still held ([`Session::live_cue`]): its end can no longer be written.
            self.runner.set_show(self.editor.show().clone());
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

    /// See [`jq_core::Runner::hear_matrix`]; the settings stay as they are.
    pub fn hear_matrix(&mut self, matrix: Option<OutputMatrix>) {
        self.runner.hear_matrix(matrix);
    }

    /// See [`jq_core::Runner::hear_preview_level`]; the settings stay as they are.
    pub fn hear_preview_level(&mut self, db: Option<f64>) {
        self.runner.hear_preview_level(db);
    }

    /// See [`jq_core::Runner::hear_inputs`]; the settings stay as they are.
    pub fn hear_inputs(&mut self, inputs: Option<InputPatches>) {
        self.captures.tried.clone_from(&inputs);
        self.runner.hear_inputs(inputs);
    }

    /// See [`jq_core::Runner::test_timecode`]; the settings stay as they are.
    pub fn test_timecode(&mut self, out: Option<LtcOut>, now: Instant) {
        self.runner.test_timecode(out, now);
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
    /// [`jq_show::Show::clamp_levels`]), so the UI can warn first.
    pub fn check_level_limits(&self, limits: LevelLimits) -> Result<LevelChanges, Error> {
        check_limits(limits)?;
        let mut show = self.editor.show().clone();
        Ok(show.clamp_levels(show.level_limits, limits))
    }

    /// Notes this show as the one opened last (for opening it on startup).
    pub fn remember_path(&mut self) {
        if !self.is_copy && self.settings.last_show.as_ref() != Some(&self.file.path) {
            self.settings.last_show = Some(self.file.path.clone());
            self.save_settings();
        }
    }

    /// Forgets this show as the one opened last: it was closed, and the next start opens none.
    pub fn forget_path(&mut self) {
        if self.is_copy {
            return;
        }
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

    /// Queues the settings for writing; the show thread never waits for the
    /// disk here (layout, selection mode and the like change mid-show too).
    /// Only the newest of several queued states is written; a failure comes
    /// back as a notice from the writer.
    pub(super) fn save_settings(&self) {
        let (mut settings, path, show) =
            (self.settings.clone(), self.settings_path.clone(), self.file.show.id.to_string());
        if let Some(own) = &self.own_settings {
            own.lay_over(&mut settings);
        }
        let key = Key::new(path.clone(), format!("settings {show}"));
        self.writer.submit(Some(key), move || {
            settings.save(&path, &show).map_err(|e| Notice::SettingsNotSaved { error: e.to_string().into() })
        });
    }

    pub fn set_keep_awake(&mut self, enabled: bool, notices: &mut Vec<Notice>) -> Result<(), Error> {
        self.set_settings(LocalSettings { keep_awake: enabled, ..self.settings.clone() }, notices)
    }

    pub fn set_show_mode(&mut self, enabled: bool, notices: &mut Vec<Notice>) -> Result<(), Error> {
        self.set_settings(LocalSettings { show_mode: enabled, ..self.settings.clone() }, notices)
    }

    /// A locked show stays in show mode, also when an undo or a recovery
    /// brings the lock back.
    pub(super) fn enforce_show_mode_lock(&mut self, notices: &mut Vec<Notice>) {
        if self.editor.show().show_mode_locked && !self.settings.show_mode {
            self.settings.show_mode = true;
            self.end_cue_learning();
            self.runner.set_settings(self.settings.clone());
            self.update_lock(notices);
        }
    }

    /// Rejects a channel count the main device does not have, and bus
    /// and preview channels it does not have when the routing changes. A
    /// device picked under the routing set before may lack some of its
    /// channels: what plays there stays silent, `set_settings` warns. The
    /// devices are only probed when they change; one that cannot be found
    /// passes, opening it reports the error.
    fn check_channels(&self, settings: &LocalSettings) -> Result<(), Error> {
        let routing_changed = settings.output_routing != self.settings.output_routing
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
}
