//! What is said of the show's live inputs: what each is patched to on this computer and how it is doing. The settings
//! say it where an input is patched, the inspector where a cue plays it.

use std::collections::BTreeMap;

use jq_backend::session::InputState;
use jq_core::{InputPatch, InputSource, InputStatus};

use crate::audio_setup::known_name;
use crate::errors::detail_text;
use crate::format::device_name;
use crate::i18n::t;
use crate::widgets::Status;

/// How an input patched to `patch` is doing, with what it is `on` where that says more: not of one that is missing or
/// failed, whose reason names it. A program that plays nothing is no warning: it may be started only with its cue.
pub fn state_text(patch: &InputPatch, state: &InputState, on: Vec<String>) -> (Status, String) {
    let of_program = matches!(patch.source, InputSource::Program { .. });
    let (status, text) = match &state.status {
        InputStatus::NotFound(reason) => {
            return (Status::Error, t!("inputs.not_found", reason = detail_text(reason)));
        }
        InputStatus::Failed(reason) => {
            return (Status::Error, t!("inputs.failed", reason = detail_text(reason)));
        }
        InputStatus::Opening => (Status::Off, t!("inputs.opening")),
        InputStatus::Running => (Status::Running, t!("device.running")),
        InputStatus::Silent if of_program => {
            (Status::Off, format!("{} · {}", t!("device.running"), t!("input.no_signal")))
        }
        InputStatus::Silent => (Status::Warning, t!("inputs.silent")),
    };
    let mut parts = vec![text];
    parts.extend(on);
    let drops = state.xruns > 0 && state.status != InputStatus::Opening;
    if drops {
        parts.push(t!("inputs.dropouts", count = state.xruns));
    }
    (if drops { Status::Warning } else { status }, parts.join(" · "))
}

/// The device an input runs on, as it is open: name, sample rate and channels.
pub fn running_on(state: &InputState) -> Vec<String> {
    let Some(info) = &state.device else {
        return Vec::new();
    };
    vec![
        device_name(&info.device),
        format!("{} Hz", info.sample_rate),
        t!("header.channels", count = info.channels),
    ]
}

/// The name of the program `name` (its executable) as it was when it was last captured, else the executable's.
pub fn program_name(names: &BTreeMap<String, String>, name: &str) -> String {
    let source = InputSource::Program { name: name.to_owned(), take_over: false };
    source.name_key().and_then(|key| names.get(&key)).cloned().unwrap_or_else(|| name.to_owned())
}

/// What an input is patched to: the device and its channels, or the program. `names`: those last known
/// (`LocalSettings::input_names`).
pub fn patched_to(patch: &InputPatch, names: &BTreeMap<String, String>) -> Vec<String> {
    match &patch.source {
        InputSource::Device { device, channels, .. } => {
            let device = device
                .as_ref()
                .map_or_else(|| t!("audio.default_device"), |device| known_name(names, device));
            vec![device, source_channels(channels)]
        }
        InputSource::Program { name, .. } => vec![program_name(names, name)],
    }
}

/// The channels of a device an input takes: one, or a pair.
pub fn source_channels(channels: &[u16]) -> String {
    match channels {
        [left, right] => t!("routing.pair", first = left, second = right),
        channels => t!("routing.channel", channel = channels.first().copied().unwrap_or(1)),
    }
}

/// Whether an input is heard as one channel.
pub fn is_mono(patch: &InputPatch) -> bool {
    matches!(&patch.source, InputSource::Device { channels, .. } if channels.len() != 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_is_named_by_device_and_channels() {
        let names = BTreeMap::from([("wasapi:{desk}".to_owned(), "Desk".to_owned())]);
        let device = |device: Option<&str>, channels: &[u16]| {
            InputPatch::new(InputSource::Device {
                host: None,
                device: device.map(str::to_owned),
                channels: channels.to_vec(),
            })
        };
        let mono = device(Some("wasapi:{desk}"), &[3]);
        assert_eq!(patched_to(&mono, &names), ["Desk".to_owned(), t!("routing.channel", channel = 3)]);
        let stereo = device(None, &[1, 2]);
        let pair = t!("routing.pair", first = 1, second = 2);
        assert_eq!(patched_to(&stereo, &names), [t!("audio.default_device"), pair]);
        let program = InputPatch::new(InputSource::Program { name: "player.exe".into(), take_over: false });
        assert_eq!(patched_to(&program, &names), ["player.exe"]);
        let known = BTreeMap::from([("program:player.exe".to_owned(), "A Player".to_owned())]);
        assert_eq!(patched_to(&program, &known), ["A Player"]);
        assert_eq!([&mono, &stereo, &program].map(is_mono), [true, false, false]);
    }
}
