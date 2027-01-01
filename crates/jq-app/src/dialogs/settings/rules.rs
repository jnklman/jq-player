//! Rules of the machine settings as the settings dialog edits them: which fields each tab edits, what is changed, what
//! is sent and which tabs have a problem.

use jq_backend::remote::RemoteStatus;
use jq_backend::session::{InputState, InputStates};
use jq_core::{InputStatus, LocalSettings};

use super::search::SettingsTab;
use crate::audio_setup::{AudioSetup, preview_overlaps};
use crate::model::View;

/// A field of the settings as the dialog handles it: compared and copied apart from the others.
struct Field {
    differs: fn(&LocalSettings, &LocalSettings) -> bool,
    /// Takes the field from the second into the first.
    take: fn(&mut LocalSettings, &LocalSettings),
}

/// The [`Field`]s of these names.
macro_rules! fields {
    ($($name:ident),*) => {
        &[$(Field { differs: |a, b| a.$name != b.$name, take: |to, from| to.$name.clone_from(&from.$name) }),*]
    };
}

/// How the two computers find each other.
fn connection(settings: &LocalSettings) -> (u16, &Option<String>, u16) {
    let settings = &settings.redundancy;
    (settings.port, &settings.address, settings.address_port)
}

/// The draft fields each tab edits (the peak cache applies at once and is not among them).
fn tab_fields(tab: SettingsTab) -> &'static [Field] {
    match tab {
        SettingsTab::Device => fields![
            host,
            device,
            channels,
            buffer_frames,
            underrun_warning,
            keep_alive_signal,
            keep_alive_level_db
        ],
        SettingsTab::Inputs => fields![input_routing],
        SettingsTab::Timecode => fields![ltc],
        SettingsTab::Routing => {
            fields![output_routing, output_levels, preview_device, preview_channel, preview_level_db]
        }
        SettingsTab::Show => {
            fields![
                fade_all,
                fade_all_curve,
                panic_fade,
                panic_curve,
                go_lockout,
                end_warning,
                go_resets_at_end
            ]
        }
        SettingsTab::Keys => {
            fields![keys, jump_back, jump_forward, jump_end, volume_step_db, pan_step, rate_step]
        }
        SettingsTab::Redundancy => {
            // (Counted as the others are, but sent apart from them: `redundancy_tab.rs`.)
            &[
                Field { differs: |a, b| a.redundancy.role != b.redundancy.role, take: |_, _| {} },
                Field { differs: |a, b| connection(a) != connection(b), take: |_, _| {} },
                Field { differs: |a, b| a.redundancy.takeover != b.redundancy.takeover, take: |_, _| {} },
                Field { differs: |a, b| a.redundancy.tone != b.redundancy.tone, take: |_, _| {} },
            ]
        }
        SettingsTab::Midi => fields![midi_in, msc_device, midi_out],
        SettingsTab::Osc => fields![osc_listen, osc_text_listen, osc_allow_only, osc_allowed, osc_hosts],
        SettingsTab::Remote => fields![remote],
        // Applies at once, apart from the draft.
        SettingsTab::Library => fields![],
        SettingsTab::Ui => fields![language, open_last, wheel, escape, focus_warning, check_updates],
        SettingsTab::Media => fields![media_watch, preload_memory_mb],
    }
}

/// The settings to send: `current` (as the backend has them) with the fields the dialog edits taken from `draft`.
pub fn with_edits(current: &LocalSettings, draft: &LocalSettings) -> LocalSettings {
    let mut next = current.clone();
    for field in SettingsTab::all().flat_map(tab_fields) {
        (field.take)(&mut next, draft);
    }
    next
}

/// Takes the fields that differ between `edited` and `before` from `edited` into `draft`.
pub fn take_changes(draft: &mut LocalSettings, edited: &LocalSettings, before: &LocalSettings) {
    for field in SettingsTab::all().flat_map(tab_fields).filter(|field| (field.differs)(edited, before)) {
        (field.take)(draft, edited);
    }
}

/// How many fields of `draft` differ from `initial`, by tab (tabs without changes left out).
pub fn changed_fields(draft: &LocalSettings, initial: &LocalSettings) -> Vec<(SettingsTab, usize)> {
    SettingsTab::all()
        .map(|tab| (tab, tab_fields(tab).iter().filter(|field| (field.differs)(draft, initial)).count()))
        .filter(|(_, count)| *count > 0)
        .collect()
}

/// The tabs with a problem to show in the tab list: a device that failed, an input in use (`inputs`) that is not there or
/// failed, channels that do not fit, timecode without an output that is there, a port that could not be opened, a web remote that does not listen although it
/// should.
pub fn tab_problems(
    view: &View,
    draft: &LocalSettings,
    setup: &AudioSetup,
    remote: &RemoteStatus,
    inputs: &InputStates,
) -> Vec<SettingsTab> {
    let mut problems = Vec::new();
    if view.audio_error.is_some() || setup.too_many_channels(draft, view) {
        problems.push(SettingsTab::Device);
    }
    let is_down =
        |state: &InputState| matches!(state.status, InputStatus::NotFound(_) | InputStatus::Failed(_));
    if inputs.values().any(is_down) {
        problems.push(SettingsTab::Inputs);
    }
    if !setup.busses_fit(draft, view)
        || !setup.preview_fits(draft, view)
        || preview_overlaps(draft, view)
        || view.preview.error.is_some()
    {
        problems.push(SettingsTab::Routing);
    }
    let lost = match draft.ltc.channel {
        Some(channel) => setup.main_limit(draft, view).is_some_and(|limit| channel > usize::from(limit)),
        None => view.show.sends_timecode(),
    };
    if lost {
        problems.push(SettingsTab::Timecode);
    }
    if view.midi.error.is_some() || view.midi.out_error.is_some() {
        problems.push(SettingsTab::Midi);
    }
    if view.osc.packets.error.is_some() || view.osc.text.error.is_some() {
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
    fn timecode_without_an_output_marks_its_tab() {
        let mut view = View::default();
        let mut draft = LocalSettings::default();
        let problems = |view: &View, draft: &LocalSettings| {
            tab_problems(view, draft, &AudioSetup::default(), &RemoteStatus::default(), &InputStates::new())
        };
        assert!(problems(&view, &draft).is_empty(), "nothing sends any");
        let cue = jq_show::CueKind::Timecode(jq_show::TimecodeCue::default());
        view.show.cues.push(jq_show::Cue::new(cue));
        assert_eq!(problems(&view, &draft), [SettingsTab::Timecode]);
        draft.ltc.channel = Some(3);
        assert!(!problems(&view, &draft).contains(&SettingsTab::Timecode), "how many there are is not known");
    }

    #[test]
    fn a_failed_device_or_port_marks_its_tab() {
        let mut view = View::default();
        let draft = LocalSettings::default();
        let setup = AudioSetup::default();
        let mut inputs = InputStates::from([("mic".to_owned(), InputState::default())]);
        assert!(tab_problems(&view, &draft, &setup, &RemoteStatus::default(), &inputs).is_empty());
        view.audio_error = Some("gone".into());
        view.midi.out_error = Some("busy".into());
        view.osc.text.error = Some((53535, "busy".into()));
        let down = InputState { status: InputStatus::Failed("busy".into()), ..InputState::default() };
        inputs.insert("line".into(), down);
        assert_eq!(
            tab_problems(&view, &draft, &setup, &RemoteStatus::default(), &inputs),
            [SettingsTab::Device, SettingsTab::Inputs, SettingsTab::Midi, SettingsTab::Osc]
        );
    }
}
