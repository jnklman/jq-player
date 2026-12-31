//! What went wrong, worded as the remote page words it (`remote/src/lib/errors.ts`): a command's rejection ([`Error`])
//! or a [`Detail`] of a layer below (a text of a system, shown as it is, or a message with its data). Every kind is
//! named here, so a new one does not compile without its text.

use jq_core::error::{AppError, Error, Setting};
use jq_core::keys::KeyError;
use jq_i18n::{Detail, MidiValue, RegionProblem};
use jq_library::template::TemplateError;
use jq_library::{CueProblem, LibraryError, ParamProblem};
use jq_show::ShowError;

use crate::cue::cue_name;
use crate::format::{channel_list, device_name, file_size, number};
use crate::i18n::t;
use crate::keys::{action_name, key_text};

/// Why a command was refused, in the current language.
pub fn error_text(error: &Error) -> String {
    match error {
        Error::App(error) => app_error_text(error),
        Error::Show(error) => show_error_text(error),
        Error::Keys(error) => key_error_text(error),
        Error::Detail(detail) => detail_text(detail),
    }
}

/// Who plays on channels a device lacks: a bus by its name, or (`None`) the preview.
pub fn channel_user(bus: Option<&str>) -> String {
    bus.map_or_else(|| t!("notice.preview"), |bus| t!("error.bus_named", bus = bus))
}

fn app_error_text(error: &AppError) -> String {
    use AppError as A;
    match error {
        A::NoShow => t!("error.no_show"),
        A::NoReply => t!("error.no_reply"),
        A::ThreadEnded => t!("error.thread_ended"),
        A::WriterPanicked => t!("notice.writer_panicked"),
        A::PeakCacheNotCleared { error } => t!("error.peak_cache_not_cleared", error = error),
        A::MediaDirNotFound { path } => t!("error.media_dir_not_found", path = path),
        A::LibraryFile { path, error } => {
            t!("error.library_file", path = path, error = library_error_text(error))
        }
        A::LibraryIo { path, error } => t!("error.library_io", path = path, error = error),
        A::NoLibraryFolder => t!("error.no_library_folder"),
        A::LibraryNotFound => t!("error.library_not_found"),
        A::PresetNotFound => t!("error.preset_not_found"),
        A::LibraryBuiltIn => t!("error.library_built_in"),
        A::Preset { error } => library_error_text(error),
        A::NotFromPreset => t!("error.not_from_preset"),
        A::LibraryNotOwn => t!("error.library_not_own"),
        A::ShowModeLocked => t!("error.show_mode_locked"),
        A::MediaDirBusyCue => t!("error.media_dir_busy_cue"),
        A::MediaDirBusyFiles => t!("error.media_dir_busy_files"),
        A::DecideRecovery => t!("error.decide_recovery"),
        A::MediaDirUnreachable { error } => t!("error.media_dir_unreachable", error = error),
        A::NotAFolder { path } => t!("error.not_a_folder", path = path),
        A::ShowDirUnreachable { error } => t!("error.show_dir_unreachable", error = error),
        A::MediaDirNotStorable { path } => t!("error.media_dir_not_storable", path = path),
        A::MediaDirHasShow => t!("error.media_dir_has_show"),
        A::NameEmpty => t!("error.name_empty"),
        A::SaveAsBusyCue => t!("error.save_as_busy_cue"),
        A::SaveAsBusyFiles => t!("error.save_as_busy_files"),
        A::SaveAsChanged => t!("error.save_as_changed"),
        A::MediaNotCopied { error } => t!("error.media_not_copied", error = detail_text(error)),
        A::ConvertControlOnly => t!("error.convert_control_only"),
        A::CountdownRange { name } => t!("error.countdown_range", name = name),
        A::StopwatchId { id } => t!("error.stopwatch_id", id = id),
        A::StopwatchName => t!("error.stopwatch_name"),
        A::DeviceId { id } => t!("error.device_id", id = id),
        A::DeviceAddress { name } => t!("error.device_address", name = name),
        A::PlaylistNotFound => t!("error.playlist_not_found"),
        A::ItemNotFound => t!("error.item_not_found"),
        A::SoundNotFound => t!("error.sound_not_found"),
        A::FileUnused => t!("error.file_unused"),
        A::LoudnessRange { min, max } => {
            t!("error.loudness_range", min = number(*min, None), max = number(*max, None))
        }
        A::SearchRunning => t!("error.search_running"),
        A::InvalidFileName => t!("error.invalid_file_name"),
        A::NoGroupInGroup => t!("error.no_group_in_group"),
        A::GroupNotFound => t!("error.group_not_found"),
        A::BusId { id } => t!("error.bus_id", id = id),
        A::BusName => t!("error.bus_name"),
        A::BusNotFound => t!("error.bus_not_found"),
        A::EffectNotFound => t!("error.effect_not_found"),
        A::MainBus => t!("error.main_bus"),
        A::TooManyBusses { max } => t!("error.too_many_busses", max = max),
        A::BusLevel { bus, min, max } => {
            t!("error.bus_level", bus = bus, min = number(*min, None), max = number(*max, None))
        }
        A::BusInUse { bus, cue } => t!("error.bus_in_use", bus = bus, cue = cue_name(cue)),
        A::InputId { id } => t!("error.input_id", id = id),
        A::InputName => t!("error.input_name"),
        A::TooManyInputs { max } => t!("error.too_many_inputs", max = max),
        A::InputInUse { input, cue } => t!("error.input_in_use", input = input, cue = cue_name(cue)),
        A::LevelLimits { min, max } => {
            t!("error.level_limits", min = number(*min, None), max = number(*max, None))
        }
        A::LevelGap => t!("error.level_gap"),
        A::NextItemPlaylistOnly => t!("error.next_item_playlist_only"),
        A::SceneMainOnly => t!("error.scene_main_only"),
        A::GotoTopLevel => t!("error.goto_top_level"),
        A::OthersFade { max } => t!("error.others_fade", max = number(*max, None)),
        A::OthersDuck => t!("error.others_duck"),
        A::OthersKey => t!("error.others_key"),
        A::OnlyOwnCue => t!("error.only_own_cue"),
        A::WorkingCopyGone => t!("error.working_copy_gone"),
        A::WorkingCopyBusy => t!("error.working_copy_busy"),
        A::OneOwnCue => t!("error.one_own_cue"),
        A::NotOnBoard => t!("error.not_on_board"),
        A::BoardFull { free, wanted } => t!("error.board_full", count = *wanted, free = free),
        A::ButtonNotFound => t!("error.button_not_found"),
        A::PageNotFound => t!("error.page_not_found"),
        A::HotkeyMainOnly => t!("error.hotkey_main_only"),
        A::HotkeyFixed { key } => t!("error.key_fixed", key = key_text(key)),
        A::HotkeyGlobal { key, action } => {
            t!("error.hotkey_global", key = key_text(key), action = action_name(*action))
        }
        A::MidiMainOnly => t!("error.midi_main_only"),
        A::MidiGlobal { action } => t!("error.midi_global", action = action_name(*action)),
        A::NoMidiInput => t!("error.no_midi_input"),
        A::KeyboardOnly { action } => t!("error.keyboard_only", action = action_name(*action)),
        A::SettingNegative { setting } => t!("error.setting_negative", what = setting_name(*setting)),
        A::SettingPositive { setting } => t!("error.setting_positive", what = setting_name(*setting)),
        A::JumpTimes => t!("error.jump_times"),
        A::KeepAliveLevel { min, max } => {
            t!("error.keep_alive_level", min = number(*min, None), max = number(*max, None))
        }
        A::PreloadMemory { min, max } => t!("error.preload_memory", min = min, max = max),
        A::MscDevice => t!("error.msc_device"),
        A::BufferSize { min, max } => t!("error.buffer_size", min = min, max = max),
        A::OscPort => t!("error.osc_port"),
        A::OscSender { entry } => t!("error.osc_sender", entry = entry),
        A::ChannelsFromOne => t!("error.channels_from_one"),
        A::MinChannels => t!("error.min_channels"),
        A::InputChannels { input } => t!("error.input_channels", input = input),
        A::InputGain { input, min, max } => {
            t!("error.input_gain", input = input, min = number(*min, None), max = number(*max, None))
        }
        A::InputProgram { input } => t!("error.input_program", input = input),
        A::SettingsShowModeLocked => t!("error.settings_show_mode_locked"),
        A::AudioDeviceBusy => t!("error.audio_device_busy"),
        A::DeviceTooFewChannels { name, max, channels } => {
            t!("error.device_too_few_channels", name = device_name(name), max = max, channels = channels)
        }
        A::RouteLevel { min, max } => {
            t!("error.route_level", min = number(*min, None), max = number(*max, None))
        }
        A::ChannelsMissing { bus, missing, name, limit, set } => {
            let user = channel_user(bus.as_deref());
            let (name, count, list) = (device_name(name), missing.len(), channel_list(missing));
            if *set {
                t!(
                    "error.channels_missing_set",
                    count = count,
                    user = user,
                    list = list,
                    name = name,
                    limit = limit
                )
            } else {
                t!(
                    "error.channels_missing_has",
                    count = count,
                    user = user,
                    list = list,
                    name = name,
                    limit = limit
                )
            }
        }
        A::RemotePort => t!("error.remote_port"),
        A::RemoteNotAllowed => t!("error.remote_not_allowed"),
        A::RemoteBadCall { error } => t!("error.remote_bad_call", error = error),
        A::RemoteCrashed => t!("error.remote_crashed"),
        A::RemoteTooManyRequests => t!("error.remote_too_many_requests"),
        A::RemoteNameMissing => t!("error.remote_name_missing"),
        A::RemoteBadRole => t!("error.remote_bad_role"),
        A::RemoteTooLate => t!("error.remote_too_late"),
        A::RemoteUnknownClient => t!("error.remote_unknown_client"),
        A::RemotePreviewBusy => t!("error.remote_preview_busy"),
        A::RemotePreviewSlow => t!("error.remote_preview_slow"),
        A::RemoteKeyAction { action } => t!("error.remote_key_action", action = action_name(*action)),
        A::PreviewNotSound => t!("error.preview_not_sound"),
        A::PreviewPlaceholder => t!("notice.preview_placeholder"),
        A::IsBackup => t!("error.is_backup"),
        A::StoodDown => t!("error.stood_down"),
        A::NothingToTakeOver => t!("error.nothing_to_take_over"),
        A::NoFolderWanted => t!("error.no_folder_wanted"),
        A::NoSpace { needed, free } => {
            t!("error.no_space", needed = file_size(*needed), free = file_size(*free))
        }
        A::NoPeer => t!("error.no_peer"),
        A::RedundancyAddress => t!("error.redundancy_address"),
        A::RedundancyPort => t!("error.redundancy_port"),
        A::RedundancyListen { port, error } => {
            t!("notice.redundancy_listen_failed", port = port, error = detail_text(error))
        }
        A::UpdateCheckFailed { error } => t!("error.update_check_failed", error = detail_text(error)),
        A::UpdateInstallFailed { error } => t!("error.update_install_failed", error = detail_text(error)),
        A::UpdateBusy => t!("error.update_busy"),
        A::UpdateLocked => t!("error.update_locked"),
        A::UpdateUnsaved => t!("error.update_unsaved"),
        A::UpdateNonePending => t!("error.update_none_pending"),
        A::UpdateWritesPending => t!("error.update_writes_pending"),
        A::UpdatePortable => t!("error.update_portable"),
        A::UpdateNotBundled => t!("error.update_not_bundled"),
    }
}

fn show_error_text(error: &ShowError) -> String {
    use ShowError as S;
    match error {
        S::CueNotFound => t!("error.cue_not_found"),
        S::LinkNeedsTwo => t!("error.link_needs_two"),
        S::LinkNotGroups => t!("error.link_not_groups"),
        S::LinkSameType => t!("error.link_same_type"),
        S::NothingSelected => t!("error.nothing_selected"),
        S::OwnCueStays => t!("error.own_cue_stays"),
        S::GroupMainOnly => t!("error.group_main_only"),
        S::GroupNotScenes => t!("error.group_not_scenes"),
        S::GroupNotNested => t!("error.group_not_nested"),
        S::FileIo { path, error } => format!("{path}: {error}"),
        S::FileInvalid { path, error } => t!("error.file_invalid", path = path, error = error),
        S::FileWrongFormat { path, found } => t!("error.file_wrong_format", path = path, found = found),
        S::FileTooNew { path, found, current } => {
            t!("error.file_too_new", path = path, found = found, current = current)
        }
        S::OriginalNotKept { path, error } => t!("error.original_not_kept", path = path, error = error),
        S::FileChangedElsewhere { path } => t!("error.file_changed_elsewhere", path = path),
        S::InvalidName { name } => t!("error.invalid_name", name = name),
        S::Exists { path } => t!("error.exists", path = path),
    }
}

fn key_error_text(error: &KeyError) -> String {
    use KeyError as K;
    match error {
        K::KeyMissing { action } => t!("error.key_missing", action = action_name(*action)),
        K::KeyFixed { key } => t!("error.key_fixed", key = key_text(key)),
        K::KeyTaken { key, action } => {
            t!("error.key_taken", key = key_text(key), action = action_name(*action))
        }
        K::TooManyKeys { action, max } => t!("error.too_many_keys", action = action_name(*action), max = max),
    }
}

/// What went wrong below, in the current language. A system's text stays as it is.
pub fn detail_text(detail: &Detail) -> String {
    use Detail as D;
    match detail {
        D::AudioHostUnavailable { name, available } => {
            t!("error.audio_host_unavailable", name = name, available = available)
        }
        D::AudioNoDefaultDevice => t!("error.audio_no_default_device"),
        D::AudioDeviceNotFound { name } => t!("error.audio_device_not_found", name = name),
        D::AudioUnsupportedFormat { format } => t!("error.audio_unsupported_format", format = format),
        D::AudioCpal { error } => t!("error.audio_cpal", error = error),
        D::AudioStopped => t!("error.audio_stopped"),
        D::AudioDriverHangs => t!("error.audio_driver_hangs"),
        D::AudioChannels => t!("error.audio_channels"),
        D::AudioDeviceGone => t!("error.audio_device_gone"),
        D::AudioStreamInvalidated => t!("error.audio_stream_invalidated"),
        D::AudioHostLost => t!("error.audio_host_lost"),
        D::AudioDefaultChanged => t!("error.audio_default_changed"),
        D::AudioNoData => t!("error.audio_no_data"),
        D::AudioXruns { count } => t!("error.audio_xruns", count = count),
        D::AudioLostRecovering { reason } => t!("error.audio_lost_recovering", reason = detail_text(reason)),
        D::AudioLostLastAttempt { reason, error } => {
            t!("error.audio_lost_last_attempt", reason = detail_text(reason), error = detail_text(error))
        }
        D::AudioNoDefaultInput => t!("error.audio_no_default_input"),
        D::AudioInputNotFound { name } => t!("error.audio_input_not_found", name = name),
        D::AudioInputDenied => t!("error.audio_input_denied"),
        D::AudioInputChannel { channel, channels } => {
            t!("error.audio_input_channel", channel = channel, channels = channels)
        }
        D::AudioAsioInputsClosed => t!("error.audio_asio_inputs_closed"),
        D::AudioAsioOtherDriver { name } => t!("error.audio_asio_other_driver", name = name),
        D::AudioAsioOutputDown => t!("error.audio_asio_output_down"),
        D::AudioNoProgramCapture => t!("error.audio_no_program_capture"),
        D::AudioProgramCaptureTooOld => t!("error.audio_program_capture_too_old"),
        D::AudioProgramNotRunning { name } => t!("error.audio_program_not_running", name = name),
        D::AudioProgramOwn => t!("error.audio_program_own"),
        D::AudioProgramParent { name } => t!("error.audio_program_parent", name = name),
        D::AudioProgramCapture { error } => t!("error.audio_program_capture", error = error),
        D::EngineQueueFull => t!("error.engine_queue_full"),
        D::EngineSampleRateMismatch { buffer, engine } => {
            t!("error.engine_sample_rate_mismatch", buffer = buffer, engine = engine)
        }
        D::EngineInvalidRegion { problem } => {
            t!("error.engine_invalid_region", problem = region_problem_text(*problem))
        }
        D::EngineOutputChannel { first, second, channels } => {
            t!("error.engine_output_channel", first = first, second = second, channels = channels)
        }
        D::MediaFile { path, reason } => t!("error.media_file", path = path, reason = detail_text(reason)),
        D::MediaNoAudioTrack => t!("error.media_no_audio_track"),
        D::MediaUnsupportedCodec { codec } => t!("error.media_unsupported_codec", codec = codec),
        D::MediaMidi => t!("error.media_midi"),
        D::MediaResampleFailed { message } => t!("error.media_resample_failed", message = message),
        D::MediaCancelled => t!("error.media_cancelled"),
        D::MediaReadError { error } => t!("error.media_read_error", error = error),
        D::MediaNoAnswer => t!("error.media_no_answer"),
        D::MediaUnsupported => t!("error.media_unsupported"),
        D::MediaCorrupt => t!("error.media_corrupt"),
        D::MediaSeekFailed => t!("error.media_seek_failed"),
        D::MediaTooLarge => t!("error.media_too_large"),
        D::MediaDecodeError => t!("error.media_decode_error"),
        D::CopyNoFileName => t!("error.copy_no_file_name"),
        D::CopyCancelled => t!("error.copy_cancelled"),
        D::Exists { path } => t!("error.exists", path = path),
        D::OutsideMedia => t!("error.outside_media"),
        D::MidiUnavailable { error } => t!("error.midi_unavailable", error = error),
        D::MidiNoInput { name } => t!("error.midi_no_input", name = name),
        D::MidiInputError { name, error } => t!("error.midi_input_error", name = name, error = error),
        D::MidiPortGone { name } => t!("error.midi_port_gone", name = name),
        D::MidiNoOutput { name } => t!("error.midi_no_output", name = name),
        D::MidiOutputError { name, error } => t!("error.midi_output_error", name = name, error = error),
        D::MidiOutputHangs { name } => t!("error.midi_output_hangs", name = name),
        D::MidiMscNoCue { number } => t!("error.midi_msc_no_cue", number = number),
        D::MidiOutOfRange { what, value } => {
            t!("error.midi_out_of_range", what = midi_value_name(*what), value = value)
        }
        D::MidiBadChannel { channel } => t!("error.midi_bad_channel", channel = channel),
        D::MidiMscCueDigits { text } => t!("error.midi_msc_cue_digits", text = text),
        D::OscSenderStopped { target } => t!("error.osc_sender_stopped", target = target),
        D::OscAddressNotFound { target } => t!("error.osc_address_not_found", target = target),
        D::OscAddressSlash { address } => t!("error.osc_address_slash", address = address),
        D::OscEncodeFailed { error } => t!("error.osc_encode_failed", error = error),
        D::RunnerStillCopying => t!("error.runner_still_copying"),
        D::RunnerFileNotLoadable { error } => {
            t!("error.runner_file_not_loadable", error = detail_text(error))
        }
        D::RunnerNoOscDevice => t!("error.runner_no_osc_device"),
        D::RunnerOscNoAddress { device } => t!("error.runner_osc_no_address", device = device),
        D::RunnerOscDeviceMissing { device } => t!("error.runner_osc_device_missing", device = device),
        D::RunnerOscUnavailable => t!("error.runner_osc_unavailable"),
        D::RunnerNoMidiOutput => t!("error.runner_no_midi_output"),
        D::UpdateNoDownload => t!("error.update_no_download"),
        D::UpdateBadSignature => t!("error.update_bad_signature"),
        D::UpdateWrongFormat => t!("error.update_wrong_format"),
        D::UpdatePackageFailed => t!("error.update_package_failed"),
        D::UpdateTooLarge => t!("error.update_too_large"),
        D::UpdateNotBundled => t!("error.update_not_bundled"),
        D::Text(text) => text.clone(),
    }
}

/// The name of a checked setting.
fn setting_name(setting: Setting) -> String {
    match setting {
        Setting::FadeAll => t!("error.setting.fade_all"),
        Setting::EndWarning => t!("error.setting.end_warning"),
        Setting::PanicFade => t!("error.setting.panic_fade"),
        Setting::GoLockout => t!("error.setting.go_lockout"),
        Setting::VolumeStep => t!("error.setting.volume_step"),
        Setting::PanStep => t!("error.setting.pan_step"),
        Setting::RateStep => t!("error.setting.rate_step"),
    }
}

fn region_problem_text(problem: RegionProblem) -> String {
    match problem {
        RegionProblem::StartAfterEnd => t!("error.engine_region.start_after_end"),
        RegionProblem::LoopBackwards => t!("error.engine_region.loop_backwards"),
        RegionProblem::LoopPastEnd => t!("error.engine_region.loop_past_end"),
        RegionProblem::LoopsUnordered => t!("error.engine_region.loops_unordered"),
        RegionProblem::MarksUnsorted => t!("error.engine_region.marks_unsorted"),
    }
}

/// The name of a value of a MIDI message.
fn midi_value_name(what: MidiValue) -> String {
    match what {
        MidiValue::Program => t!("midi.what.program"),
        MidiValue::Controller => t!("midi.what.controller"),
        MidiValue::Value => t!("midi.what.value"),
        MidiValue::Note => t!("midi.what.note"),
        MidiValue::Velocity => t!("midi.what.velocity"),
        MidiValue::MscDevice => t!("midi.what.msc_device"),
    }
}

/// What is wrong with a library file or a preset's parameters.
pub fn library_error_text(error: &LibraryError) -> String {
    use LibraryError as L;
    match error {
        L::TooLarge { max } => {
            t!("library_error.too_large", max = format!("{:.0}", *max as f64 / (1024.0 * 1024.0)))
        }
        L::Invalid { error } => t!("library_error.invalid", error = error),
        L::WrongFormat { found } => {
            t!("library_error.wrong_format", found = if found.is_empty() { "–" } else { found })
        }
        L::TooNew { found, current } => t!("library_error.too_new", found = found, current = current),
        L::Duplicate { id, .. } => t!("library_error.duplicate", id = id),
        L::UnknownCategory { preset, category } => {
            t!("library_error.unknown_category", preset = preset, category = category)
        }
        L::Param { preset, param, problem } => {
            t!("library_error.param", preset = preset, param = param, problem = param_problem_text(problem))
        }
        L::Template { preset, error } => {
            let problem = match error {
                TemplateError::Syntax { text } => text,
                TemplateError::UnknownParam { param }
                | TemplateError::NoLabel { param }
                | TemplateError::NotANumber { param } => param,
            };
            t!("library_error.template", preset = preset, problem = problem)
        }
        L::Cue { preset, problem } => cue_problem_text(preset, problem),
        L::NoName => t!("library_error.no_name"),
        L::NoTitle { preset } => t!("library_error.no_title", preset = preset),
        L::Draft { .. } => t!("library_error.draft"),
    }
}

fn cue_problem_text(preset: &str, problem: &CueProblem) -> String {
    match problem {
        CueProblem::Invalid { error } => t!("library_error.cue_invalid", preset = preset, error = error),
        CueProblem::Media => t!("library_error.cue_media", preset = preset),
        CueProblem::Stopwatch => t!("library_error.cue_stopwatch", preset = preset),
        CueProblem::Trigger => t!("library_error.cue_trigger", preset = preset),
        CueProblem::OutsideTarget => t!("library_error.cue_outside", preset = preset),
        CueProblem::UnknownDevice { device } => {
            t!("library_error.cue_device", preset = preset, device = device)
        }
    }
}

fn param_problem_text(problem: &ParamProblem) -> String {
    match problem {
        ParamProblem::Range => t!("library_error.problem.range"),
        ParamProblem::Map => t!("library_error.problem.map"),
        ParamProblem::Pattern => t!("library_error.problem.pattern"),
        ParamProblem::Choices => t!("library_error.problem.choices"),
        ParamProblem::WrongType => t!("library_error.problem.wrong_type"),
        value => crate::library::problem_text(value),
    }
}

#[cfg(test)]
mod tests {
    use jq_core::CueName;
    use jq_core::keys::ControlAction;
    use jq_show::Chord;

    use super::*;

    fn key() -> Chord {
        Chord::new("F5", "")
    }

    #[test]
    fn cues_keys_actions_numbers_and_settings_are_filled_in() {
        let error = |error: AppError| error_text(&error.into());
        assert_eq!(
            error(AppError::HotkeyGlobal { key: key(), action: ControlAction::Go }),
            "F5 is assigned globally to “GO”"
        );
        let cue = CueName { number: "1".into(), title: "Rain".into(), trigger_of: None };
        assert_eq!(
            error(AppError::BusInUse { bus: "Monitor".into(), cue }),
            "Bus “Monitor” is still used by cue 1 “Rain”"
        );
        assert_eq!(
            error(AppError::BusLevel { bus: "Monitor".into(), min: -120.0, max: 6.0 }),
            "The level of bus “Monitor” must be between -120 and 6 dB"
        );
        assert_eq!(
            error(AppError::SettingNegative { setting: Setting::FadeAll }),
            "FADE ALL time must be a number ≥ 0"
        );
        let pair = |bus: Option<&str>, limit: u16, set: bool| AppError::ChannelsMissing {
            bus: bus.map(str::to_owned),
            missing: vec![9, 10],
            name: "AG08".into(),
            limit,
            set,
        };
        assert_eq!(error(pair(None, 8, false)), "Preview: channels 9/10 do not exist, “AG08” has 8 channels");
        assert!(error(pair(Some("A"), 1, true)).contains("is set to 1 channels"));
        let one = AppError::ChannelsMissing {
            bus: Some("A".into()),
            missing: vec![3],
            name: "AG08".into(),
            limit: 2,
            set: false,
        };
        assert_eq!(error(one), "Bus “A”: channel 3 does not exist, “AG08” has 2 channels");
        // A whole number without decimals.
        let range = error(AppError::LoudnessRange { min: -40.0, max: -6.5 });
        assert!(range.contains("between -40 and -6.5 LUFS"), "{range}");
        assert_eq!(
            error_text(&KeyError::KeyFixed { key: key() }.into()),
            "F5 is reserved and cannot be assigned"
        );
    }

    #[test]
    fn nested_details_and_the_programs_own_devices() {
        let reason = Box::new(Detail::MediaUnsupported);
        assert_eq!(
            detail_text(&Detail::MediaFile { path: "/m/a.wav".into(), reason }),
            "/m/a.wav: not a supported audio format"
        );
        assert_eq!(
            detail_text(&Detail::AudioLostRecovering { reason: Box::new(Detail::AudioDeviceGone) }),
            "Device no longer available; the audio engine is being recovered"
        );
        assert_eq!(
            detail_text(&Detail::MidiOutOfRange { what: MidiValue::Velocity, value: 200 }),
            "Velocity 200 is not in 0–127"
        );
        let name = jq_audio::DEFAULT_DEVICE.to_owned();
        assert_eq!(
            error_text(&AppError::DeviceTooFewChannels { name, max: 2, channels: 4 }.into()),
            "“Default device” only has 2 channels, 4 are set"
        );
    }

    #[test]
    fn a_systems_text_shows_as_it_is() {
        assert_eq!(detail_text(&Detail::text("refused")), "refused");
        assert_eq!(error_text(&"refused".into()), "refused");
    }

    #[test]
    fn library_errors() {
        let too_large = library_error_text(&LibraryError::TooLarge { max: 5 * 1024 * 1024 });
        assert!(too_large.contains("5 MB"), "{too_large}");
        let wrong = library_error_text(&LibraryError::WrongFormat { found: String::new() });
        assert!(wrong.contains('–'), "{wrong}");
        let error = TemplateError::Syntax { text: "bad {".into() };
        let template = library_error_text(&LibraryError::Template { preset: "p".into(), error });
        assert!(template.contains("bad {"), "{template}");
        let problem = CueProblem::UnknownDevice { device: "X32".into() };
        let cue = library_error_text(&LibraryError::Cue { preset: "p".into(), problem });
        assert!(cue.contains("X32"), "{cue}");
    }
}
