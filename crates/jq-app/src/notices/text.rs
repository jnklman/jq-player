//! The wording of every [`Notice`] and the key by which a newer notice replaces a shown one.

use jq_core::{DeviceRole, FadingIgnores, Notice, PortKind};
use jq_show::EffectRef;

use crate::control::effect_name;
use crate::cue::cue_name;
use crate::errors::{channel_user, detail_text, error_text};
use crate::format::{channel_list, device_name, joined, number};
use crate::i18n::t;
use crate::problems::{input_problem_text, timing_text};

/// Which of the two audio devices.
fn device_role_name(device: DeviceRole) -> String {
    match device {
        DeviceRole::Main => t!("notice.device.main"),
        DeviceRole::Preview => t!("notice.device.preview"),
    }
}

fn effects_text(effects: &[EffectRef]) -> String {
    effects.iter().map(|&effect| effect_name(effect)).collect::<Vec<_>>().join(", ")
}

/// The text of a notice, in the current language.
pub fn notice_text(notice: &Notice) -> String {
    use Notice as N;
    match notice {
        N::AlreadyFading { cue } => t!("notice.already_fading", cue = cue_name(cue)),
        N::TooLateToTakeBack { cue } => t!("notice.too_late_to_take_back", cue = cue_name(cue)),
        N::Underrun { file, ms } => t!("notice.underrun", file = file, ms = ms),
        N::TooManyStretchers { cue } => t!("notice.too_many_stretchers", cue = cue_name(cue)),
        N::TooManyReverbs { cue } => t!("notice.too_many_reverbs", cue = cue_name(cue)),
        N::EffectsNotAdded { cue, effects } => {
            t!("notice.effects_not_added", cue = cue_name(cue), effects = effects_text(effects))
        }
        N::BusEffectsNotAdded { bus, effects } => {
            t!("notice.bus_effects_not_added", bus = bus, effects = effects_text(effects))
        }
        N::TooManyVoices => t!("notice.too_many_voices"),
        N::AlreadyRunning { cue } => t!("notice.already_running", cue = cue_name(cue)),
        N::Disarmed { cue } => t!("notice.disarmed", cue = cue_name(cue)),
        N::CueGone => t!("notice.cue_gone"),
        N::PageGone => t!("notice.page_gone"),
        N::LoadRefused { cue, why } => match why {
            jq_core::LoadRefusal::Running => t!("notice.load_refused_running", cue = cue_name(cue)),
            jq_core::LoadRefusal::NotInList => t!("notice.load_refused_not_in_list", cue = cue_name(cue)),
            jq_core::LoadRefusal::Endless => t!("notice.load_refused_endless", cue = cue_name(cue)),
        },
        N::Placeholder { cue } => t!("notice.placeholder", cue = cue_name(cue)),
        N::NoStopwatchChosen { cue } => t!("notice.no_stopwatch_chosen", cue = cue_name(cue)),
        N::StopwatchMissing { cue } => t!("notice.stopwatch_missing", cue = cue_name(cue)),
        N::CueFailed { cue, item: None, error } => {
            t!("notice.cue_failed", cue = cue_name(cue), error = detail_text(error))
        }
        N::CueFailed { cue, item: Some(item), error } => {
            t!("notice.item_failed", cue = cue_name(cue), item = item, error = detail_text(error))
        }
        N::NoTarget { cue } => t!("notice.no_target", cue = cue_name(cue)),
        N::TargetInGroup { cue, target } => {
            t!("notice.target_in_group", cue = cue_name(cue), target = cue_name(target))
        }
        N::TargetMissing { cue } => t!("notice.target_missing", cue = cue_name(cue)),
        N::GotoLoop { cue } => t!("notice.goto_loop", cue = cue_name(cue)),
        N::StartLoop { cue } => t!("notice.start_loop", cue = cue_name(cue)),
        N::NotPreloaded { cue } => t!("notice.not_preloaded", cue = cue_name(cue)),
        N::NotHeard { cue, others: 0 } => t!("notice.not_heard", cue = cue_name(cue)),
        N::NotHeard { cue, others } => {
            t!("notice.not_heard_with", count = others, cue = cue_name(cue))
        }
        N::LiveSilent { cue, input, .. } if input.is_empty() => {
            t!("notice.live_no_input", cue = cue_name(cue))
        }
        N::LiveSilent { cue, others: 0, input, why } => {
            t!("notice.live_silent", cue = cue_name(cue), input = input, why = input_problem_text(why))
        }
        N::LiveSilent { cue, others, input, why } => t!(
            "notice.live_silent_with",
            count = others,
            cue = cue_name(cue),
            input = input,
            why = input_problem_text(why)
        ),
        N::InputLost { input, why } => {
            t!("notice.input_lost", input = input, why = input_problem_text(why))
        }
        N::InputBack { input } => t!("notice.input_back", input = input),
        N::InputDoubled { input } => t!("notice.input_doubled", input = input),
        N::FadingNoEffect { cue, ignores } => {
            let what = match ignores {
                FadingIgnores::Reset => t!("notice.ignores.reset"),
                FadingIgnores::FadeToLevel => t!("notice.ignores.fade_to_level"),
                FadingIgnores::FadeByStep => t!("notice.ignores.fade_by_step"),
            };
            t!("notice.fading_no_effect", cue = cue_name(cue), what = what)
        }
        N::MarkMissing { cue } => t!("notice.mark_missing", cue = cue_name(cue)),
        N::PreviewPlaceholder => t!("notice.preview_placeholder"),
        N::NoPreviewOutput => t!("notice.no_preview_output"),
        N::PreviewNotLoadable { error } => t!("notice.preview_not_loadable", error = detail_text(error)),
        N::PreviewFailed { error } => t!("notice.preview_failed", error = detail_text(error)),
        N::EngineFailed { error } => t!("notice.engine_failed", error = detail_text(error)),
        N::WatcherUnavailable { error } => t!("notice.watcher_unavailable", error = detail_text(error)),
        N::AudioUnavailable { error } => t!("notice.audio_unavailable", error = detail_text(error)),
        N::PreviewUnavailable { error } => t!("notice.preview_unavailable", error = detail_text(error)),
        N::StreamError { device: DeviceRole::Main, error } => {
            t!("notice.stream_error.main", error = detail_text(error))
        }
        N::StreamError { device: DeviceRole::Preview, error } => {
            t!("notice.stream_error.preview", error = detail_text(error))
        }
        N::DeviceLost { device, name, reason } => t!(
            "notice.device_lost",
            device = device_role_name(*device),
            name = device_name(name),
            reason = detail_text(reason)
        ),
        N::DeviceBack { device, name } => {
            t!("notice.device_back", device = device_role_name(*device), name = device_name(name))
        }
        N::DeviceSwitched { device, name } => {
            t!("notice.device_switched", device = device_role_name(*device), name = device_name(name))
        }
        N::BusChannels { bus, missing, channels } => t!(
            "notice.bus_channels",
            count = missing.len(),
            user = channel_user(bus.as_deref()),
            list = channel_list(missing),
            channels = channels
        ),
        N::KeepAwakeFailed { error } => t!("notice.keep_awake_failed", error = detail_text(error)),
        N::OscListenFailed { port, error } => {
            t!("notice.osc_listen_failed", port = port, error = detail_text(error))
        }
        N::OscFromSelf => t!("notice.osc_from_self"),
        N::OscSendUnavailable { error } => t!("notice.osc_send_unavailable", error = detail_text(error)),
        N::MidiFailed { error, .. } | N::MscFailed { error } => detail_text(error),
        N::MidiLost { port: PortKind::Input, name } => t!("notice.midi_in_lost", name = name),
        N::MidiLost { port: PortKind::Output, name } => t!("notice.midi_out_lost", name = name),
        N::MidiBack { port: PortKind::Input, name } => t!("notice.midi_in_back", name = name),
        N::MidiBack { port: PortKind::Output, name } => t!("notice.midi_out_back", name = name),
        N::LearnFailed { error } | N::ImportFailed { error } => error_text(error),
        N::WritesPending => t!("notice.writes_pending"),
        N::SettingsIgnored { error } => t!("notice.settings_ignored", error = detail_text(error)),
        N::ShowConverted => t!("notice.show_converted"),
        N::ShowCopied { file } => t!("notice.show_copied", file = file),
        N::LinkSynced { cue } => t!("notice.link_synced", cue = cue_name(cue)),
        N::LevelLimitsCorrected { min_db, max_db } => {
            t!("notice.level_limits_corrected", min = number(*min_db, None), max = number(*max_db, None))
        }
        N::LibraryDeviceAdded { name, port } => t!("notice.library_device_added", name = name, port = port),
        N::EffectsUpdated { presets, cues, busses } => {
            let cues = (*cues > 0).then(|| t!("notice.effects_updated.cues", count = *cues));
            let busses = (*busses > 0).then(|| t!("notice.effects_updated.busses", count = *busses));
            let places = joined(cues.into_iter().chain(busses));
            t!("notice.effects_updated", presets = presets.join(", "), places = places)
        }
        N::AutosaveUnreadable { error, backup: None } => {
            t!("notice.autosave_unreadable", error = detail_text(error))
        }
        N::AutosaveUnreadable { error, backup: Some(path) } => {
            t!("notice.autosave_unreadable_kept", error = detail_text(error), path = path)
        }
        N::AutosaveNotDeleted { error } => t!("notice.autosave_not_deleted", error = detail_text(error)),
        N::FileMissing { file } => t!("notice.file_missing", file = file),
        N::CaseMismatch { file, actual } => t!("notice.case_mismatch", file = file, actual = actual),
        N::ChangedWhilePlaying { cue } => t!("notice.changed_while_playing", cue = cue_name(cue)),
        N::FileNowMissing { file } => t!("notice.file_now_missing", file = file),
        N::FileBack { file } => t!("notice.file_back", file = file),
        N::FileChanged { file } => t!("notice.file_changed", file = file),
        N::Timing { cue, item: None, issue } => {
            t!("notice.timing", cue = cue_name(cue), issue = timing_text(issue))
        }
        N::Timing { cue, item: Some(item), issue } => {
            t!("notice.timing_item", cue = cue_name(cue), item = item, issue = timing_text(issue))
        }
        N::LockFailed { count, file, error } => {
            t!("notice.lock_failed", count = count, file = file, error = detail_text(error))
        }
        N::NotCopied { file, error } => t!("notice.not_copied", file = file, error = detail_text(error)),
        N::SearchAborted => t!("notice.search_aborted"),
        N::RelinkedSome { relinked, missing } => {
            t!("notice.relinked_some", relinked = relinked, missing = missing)
        }
        N::NormalizeWaiting { count } => t!("notice.normalize_waiting", count = count),
        N::OutsideShowFolder { path } => t!("notice.outside_show_folder", path = path),
        N::NameTaken { name, stored } => t!("notice.name_taken", name = name, stored = stored),
        N::SaveAsMissing { count, file } => t!("notice.save_as_missing", count = count, file = file),
        N::SaveAsOutside { count, file } => t!("notice.save_as_outside", count = count, file = file),
        N::StartupOpenFailed { path, error } => {
            t!("notice.startup_open_failed", path = path, error = error_text(error))
        }
        N::SettingsNotSaved { error } => t!("notice.settings_not_saved", error = detail_text(error)),
        N::AutosaveFailed { error } => t!("notice.autosave_failed", error = detail_text(error)),
        N::WriterPanicked => t!("notice.writer_panicked"),
        N::InternalError => t!("notice.internal_error"),
        N::RemoteStopped { error } => t!("notice.remote_stopped", error = error_text(error)),
        N::RemoteListenFailed { port, error } => {
            t!("notice.remote_listen_failed", port = port, error = error_text(error))
        }
        N::RemoteClientsNotSaved { error } => {
            t!("notice.remote_clients_not_saved", error = detail_text(error))
        }
        N::RemoteJoinRequest { name } => t!("notice.remote_join_request", name = name),
        N::StoodDown { name } => t!("notice.stood_down", name = name),
        N::NotTakenOver { cue } => t!("notice.not_taken_over", cue = cue_name(cue)),
        N::VersionKept { file, .. } => t!("notice.version_kept", file = file),
        N::VersionNotKept { error } => t!("notice.version_not_kept", error = detail_text(error)),
        N::CopyGone { show } if show.is_empty() => t!("notice.copies_gone"),
        N::CopyGone { show } => t!("notice.copy_gone", show = show),
        N::RedundancyNotSaved { error } => t!("notice.redundancy_not_saved", error = detail_text(error)),
        N::RedundancyListenFailed { port, error } => {
            t!("notice.redundancy_listen_failed", port = port, error = detail_text(error))
        }
        N::ShowNotTaken { error } => t!("notice.show_not_taken", error = error_text(error)),
    }
}

/// Notices with the same key replace each other: the newer one says what is true now. Kinds about one thing that
/// changes (a device, a file, a count) share a key for that thing; any other notice is replaced only by the same one
/// again, so a repeated warning does not pile up.
pub fn notice_key(notice: &Notice) -> String {
    use Notice as N;
    let kind = match notice {
        N::Underrun { file, .. } => return format!("underrun:{file}"),
        N::StreamError { device, .. } => return format!("stream_error:{device:?}"),
        N::DeviceLost { device, .. } | N::DeviceBack { device, .. } | N::DeviceSwitched { device, .. } => {
            return format!("device:{device:?}");
        }
        N::FileMissing { file }
        | N::FileNowMissing { file }
        | N::FileBack { file }
        | N::FileChanged { file } => {
            return format!("file:{file}");
        }
        // What is true of the input now, whoever plays it.
        N::LiveSilent { input, .. } | N::InputLost { input, .. } | N::InputBack { input } => {
            return format!("input:{input}");
        }
        N::InputDoubled { input } => return format!("input_doubled:{input}"),
        N::BusChannels { bus, .. } => return format!("bus_channels:{bus:?}"),
        N::OscListenFailed { port, .. } => return format!("osc_listen_failed:{port}"),
        N::AudioUnavailable { .. } => "audio_unavailable",
        N::PreviewUnavailable { .. } => "preview_unavailable",
        N::EngineFailed { .. } => "engine_failed",
        // One notice, however many cues start.
        N::NotHeard { .. } => "not_heard",
        N::PreviewFailed { .. } => "preview_failed",
        N::KeepAwakeFailed { .. } => "keep_awake_failed",
        N::OscSendUnavailable { .. } => "osc_send_unavailable",
        N::OscFromSelf => "osc_from_self",
        // How the port is now.
        N::MidiFailed { port, .. } | N::MidiLost { port, .. } | N::MidiBack { port, .. } => {
            return format!("midi:{port:?}");
        }
        N::SettingsIgnored { .. } => "settings_ignored",
        N::SettingsNotSaved { .. } => "settings_not_saved",
        N::AutosaveFailed { .. } => "autosave_failed",
        N::LockFailed { .. } => "lock_failed",
        N::RelinkedSome { .. } => "relinked_some",
        N::NormalizeWaiting { .. } => "normalize_waiting",
        N::WritesPending => "writes_pending",
        N::RedundancyNotSaved { .. } => "redundancy_not_saved",
        N::RedundancyListenFailed { .. } => "redundancy_listen_failed",
        N::StoodDown { .. } => "stood_down",
        N::ShowNotTaken { .. } => "show_not_taken",
        N::VersionKept { .. } | N::VersionNotKept { .. } => "version_kept",
        N::RemoteClientsNotSaved { .. } => "remote_clients_not_saved",
        // Whether the web remote runs: the newer state replaces the older.
        N::RemoteStopped { .. } | N::RemoteListenFailed { .. } => "remote_server",
        _ => return format!("{notice:?}"),
    };
    kind.to_owned()
}

#[cfg(test)]
mod tests {
    use jq_core::CueName;
    use jq_i18n::Lang;
    use jq_show::TimingIssue;

    use super::*;
    use crate::i18n::translate_in;

    fn cue() -> CueName {
        CueName { number: "12".into(), title: "Rain".into(), trigger_of: None }
    }

    #[test]
    fn kinds_are_worded_with_their_data() {
        let en = |key: &str, args: &[(&str, &dyn std::fmt::Display)]| translate_in(Lang::En, key, args);
        let text = notice_text(&Notice::AlreadyRunning { cue: cue() });
        assert!(text.contains("12"), "{text}");
        assert!(text.contains("Rain"), "{text}");
        assert_eq!(
            notice_text(&Notice::FileMissing { file: "a.wav".into() }),
            en("notice.file_missing", &[("file", &"a.wav")])
        );
        assert!(notice_text(&Notice::Underrun { file: "a.wav".into(), ms: 40 }).contains("40"));
        let failed = |item| notice_text(&Notice::CueFailed { cue: cue(), item, error: "boom".into() });
        let item = failed(Some(7));
        assert!(item.contains("boom") && item.contains('7'), "{item}");
        assert!(!failed(None).contains('7'));
        let (device, name) = (DeviceRole::Main, "USB".to_owned());
        let lost = notice_text(&Notice::DeviceLost { device, name, reason: "gone".into() });
        assert!(lost.contains("USB") && lost.contains("gone"), "{lost}");
        assert_eq!(
            notice_text(&Notice::MidiFailed { port: PortKind::Input, error: "no port".into() }),
            "no port"
        );
    }

    #[test]
    fn counts_choose_the_plural_form() {
        let one = notice_text(&Notice::NormalizeWaiting { count: 1 });
        let many = notice_text(&Notice::NormalizeWaiting { count: 3 });
        assert_ne!(one, many);
        let unheard = |others| notice_text(&Notice::NotHeard { cue: cue(), others });
        assert!(unheard(0).contains("12") && !unheard(0).contains("more"), "{}", unheard(0));
        assert!(unheard(4).contains("4 more"), "{}", unheard(4));
        assert!(many.contains('3'));
    }

    #[test]
    fn a_silent_live_cue_is_told_with_its_input_and_the_reason() {
        use jq_core::InputProblem;
        let silent = |others, input: &str, why| {
            notice_text(&Notice::LiveSilent { cue: cue(), others, input: input.into(), why })
        };
        let one = silent(0, "Lectern", InputProblem::NotFound("unplugged".into()));
        assert!(["12", "Lectern", "unplugged"].iter().all(|part| one.contains(part)), "{one}");
        assert!(silent(2, "Lectern", InputProblem::NoSignal).contains("2 more"));
        assert!(silent(0, "Lectern", InputProblem::Muted).contains(&t!("input.muted")));
        let none = silent(0, "", InputProblem::NotInShow);
        assert_eq!(none, t!("notice.live_no_input", cue = cue_name(&cue())));
    }

    #[test]
    fn effects_without_room_are_named() {
        let reverb = |number| EffectRef { kind: jq_show::EffectType::Reverb, number };
        let effects = vec![reverb(1), reverb(2)];
        let named = format!("{0}, {0} 2", t!("fx.reverb"));
        let text = notice_text(&Notice::EffectsNotAdded { cue: cue(), effects: effects.clone() });
        assert!(text.contains(&named) && text.contains("12"), "{text}");
        let text = notice_text(&Notice::BusEffectsNotAdded { bus: "Foyer".into(), effects });
        assert!(text.contains(&named) && text.contains("Foyer"), "{text}");
    }

    #[test]
    fn timing_issues_are_worded() {
        let text = notice_text(&Notice::Timing { cue: cue(), item: None, issue: TimingIssue::StartPastEnd });
        assert!(text.contains(&t!("timing.start_past_end")), "{text}");
    }

    #[test]
    fn keys_group_what_changes_and_keep_the_rest_apart() {
        let missing = |file: &str| notice_key(&Notice::FileMissing { file: file.into() });
        assert_eq!(missing("a.wav"), notice_key(&Notice::FileBack { file: "a.wav".into() }));
        assert_ne!(missing("a.wav"), missing("b.wav"));
        let lost =
            |device| notice_key(&Notice::DeviceLost { device, name: "USB".into(), reason: "gone".into() });
        let back = Notice::DeviceBack { device: DeviceRole::Main, name: "USB".into() };
        assert_eq!(lost(DeviceRole::Main), notice_key(&back));
        assert_ne!(lost(DeviceRole::Main), lost(DeviceRole::Preview));
        assert_eq!(
            notice_key(&Notice::RemoteStopped { error: "gone".into() }),
            notice_key(&Notice::RemoteListenFailed { port: 1, error: "taken".into() })
        );
        let input = |name: &str| Notice::InputBack { input: name.into() };
        let why = jq_core::InputProblem::NoSignal;
        let silent = Notice::LiveSilent { cue: cue(), others: 0, input: "Lectern".into(), why };
        assert_eq!(notice_key(&silent), notice_key(&input("Lectern")));
        assert_ne!(notice_key(&silent), notice_key(&input("Player")));
        // That it is back does not mean that it is no longer heard twice.
        let doubled = Notice::InputDoubled { input: "Lectern".into() };
        assert!(notice_text(&doubled).contains("Lectern"));
        assert_ne!(notice_key(&doubled), notice_key(&input("Lectern")));
        let same = Notice::AlreadyRunning { cue: cue() };
        assert_eq!(notice_key(&same), notice_key(&same.clone()));
        assert_ne!(notice_key(&same), notice_key(&Notice::AlreadyFading { cue: cue() }));
        let unheard = |cue, others| notice_key(&Notice::NotHeard { cue, others });
        assert_eq!(unheard(cue(), 0), unheard(CueName::default(), 3));
    }
}
