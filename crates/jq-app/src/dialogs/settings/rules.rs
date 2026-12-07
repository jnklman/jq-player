//! Rules of the machine settings as the settings dialog edits them (`lib/settings.ts`): which fields each tab edits,
//! what is changed, what is sent and which tabs have a problem.

use jq_backend::remote::RemoteStatus;
use jq_core::LocalSettings;
use serde_json::{Map, Value};

use super::search::SettingsTab;
use crate::audio_setup::{AudioSetup, preview_overlaps};
use crate::model::View;

/// The draft fields each tab edits (`TAB_FIELDS`; the peak cache applies at once and is not among them).
fn tab_fields(tab: SettingsTab) -> &'static [&'static str] {
    match tab {
        SettingsTab::Device => &[
            "host",
            "device",
            "channels",
            "buffer_frames",
            "underrun_warning",
            "keep_alive_signal",
            "keep_alive_level",
        ],
        SettingsTab::Routing => &["outputs", "preview_device", "preview_channel"],
        SettingsTab::Show => &["fade_all", "panic_fade", "go_lockout", "end_warning"],
        SettingsTab::Keys => {
            &["keys", "jump_back", "jump_forward", "jump_end", "volume_step", "pan_step", "rate_step"]
        }
        SettingsTab::Midi => &["midi_port", "msc_device", "midi_out"],
        SettingsTab::Osc => &["osc_listen", "osc_hosts"],
        SettingsTab::Remote => &["remote"],
        // Applies at once, apart from the draft.
        SettingsTab::Library => &[],
        SettingsTab::Ui => &["language", "open_last", "wheel", "escape", "focus_warning", "check_updates"],
        SettingsTab::Media => &["media_watch"],
    }
}

/// The settings as their JSON fields (as the web UI compares and copies them).
fn fields(settings: &LocalSettings) -> Map<String, Value> {
    match serde_json::to_value(settings) {
        Ok(Value::Object(fields)) => fields,
        _ => Map::new(),
    }
}

/// `withEdits`: the settings to send, `current` (as the backend has them) with the fields the dialog edits taken
/// from `draft`.
pub fn with_edits(current: &LocalSettings, draft: &LocalSettings) -> LocalSettings {
    let mut next = fields(current);
    let edited = fields(draft);
    for key in SettingsTab::all().flat_map(tab_fields) {
        if let Some(value) = edited.get(*key) {
            next.insert((*key).to_owned(), value.clone());
        }
    }
    serde_json::from_value(Value::Object(next)).unwrap_or_else(|_| current.clone())
}

/// `changedFields`: how many fields of `draft` differ from `initial`, by tab (tabs without changes left out).
pub fn changed_fields(draft: &LocalSettings, initial: &LocalSettings) -> Vec<(SettingsTab, usize)> {
    let (draft, initial) = (fields(draft), fields(initial));
    SettingsTab::all()
        .map(|tab| (tab, tab_fields(tab).iter().filter(|key| draft.get(**key) != initial.get(**key)).count()))
        .filter(|(_, count)| *count > 0)
        .collect()
}

/// `tabProblems`: tabs with a problem to show in the tab list: a device that failed, channels that do not fit, a
/// port that could not be opened, a web remote that does not listen although it should.
pub fn tab_problems(
    view: &View,
    draft: &LocalSettings,
    setup: &AudioSetup,
    remote: &RemoteStatus,
) -> Vec<SettingsTab> {
    let mut problems = Vec::new();
    if view.audio_error.is_some() || setup.too_many_channels(draft, view) {
        problems.push(SettingsTab::Device);
    }
    if !setup.outputs_fit(draft, view)
        || !setup.preview_fits(draft, view)
        || preview_overlaps(draft, view)
        || view.preview.error.is_some()
    {
        problems.push(SettingsTab::Routing);
    }
    if view.midi.error.is_some() || view.midi.out_error.is_some() {
        problems.push(SettingsTab::Midi);
    }
    if view.osc.error.is_some() {
        problems.push(SettingsTab::Osc);
    }
    if remote.error.is_some() {
        problems.push(SettingsTab::Remote);
    }
    problems
}

#[cfg(test)]
mod tests {
    use jq_core::WheelMode;

    use super::*;

    #[test]
    fn changes_are_counted_by_tab() {
        let initial = LocalSettings::default();
        let mut draft = initial.clone();
        assert!(changed_fields(&draft, &initial).is_empty());
        draft.fade_all += 1.0;
        draft.end_warning += 1.0;
        draft.wheel = WheelMode::Playhead;
        // Not a field of the dialog.
        draft.keep_awake = !draft.keep_awake;
        assert_eq!(changed_fields(&draft, &initial), [(SettingsTab::Show, 2), (SettingsTab::Ui, 1)]);
    }

    #[test]
    fn only_the_dialogs_fields_are_sent_from_the_draft() {
        let current = LocalSettings { keep_awake: true, ..LocalSettings::default() };
        let draft = LocalSettings { fade_all: 9.0, language: "de".into(), ..LocalSettings::default() };
        let sent = with_edits(&current, &draft);
        assert!(sent.keep_awake, "kept as the backend has it");
        assert_eq!((sent.fade_all, sent.language.as_str()), (9.0, "de"));
    }

    #[test]
    fn a_failed_device_or_port_marks_its_tab() {
        let mut view = View::default();
        let draft = LocalSettings::default();
        let setup = AudioSetup::default();
        assert!(tab_problems(&view, &draft, &setup, &RemoteStatus::default()).is_empty());
        view.audio_error = Some(Value::String("gone".into()));
        view.midi.out_error = Some(Value::String("busy".into()));
        assert_eq!(
            tab_problems(&view, &draft, &setup, &RemoteStatus::default()),
            [SettingsTab::Device, SettingsTab::Midi]
        );
    }
}
