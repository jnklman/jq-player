//! Two computers with the same show: what this one is, and the settings the backup takes over from the primary.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::Path;

use jq_show::FadeCurve;
use serde::{Deserialize, Serialize};

use super::{EscapeMode, InputSource, LocalSettings, SettingsFile};
use crate::error::AppError;
use crate::keys::KeyBinding;
use crate::midi::MidiBinding;

/// Port of the primary unless set otherwise.
const DEFAULT_REDUNDANCY_PORT: u16 = 47_650;

/// What this computer is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RedundancyRole {
    /// It works alone.
    #[default]
    Standalone,
    Primary,
    Backup,
}

/// What the backup does when it has lost the primary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakeoverMode {
    /// It goes on and waits for the operator.
    Manual,
    /// It asks.
    #[default]
    Ask,
    Automatic,
}

/// The part of the settings about a second computer with the same show. Whom it is paired with is kept apart from them
/// (`redundancy.json` in the config folder).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RedundancySettings {
    pub role: RedundancyRole,
    /// On which the primary listens (TCP, and UDP for the search).
    pub port: u16,
    /// Where the backup finds the primary: a name or an address, without the port.
    pub address: Option<String>,
    /// The primary's port.
    pub address_port: u16,
    pub takeover: TakeoverMode,
    pub tone: PilotTone,
}

impl Default for RedundancySettings {
    fn default() -> Self {
        Self {
            role: RedundancyRole::Standalone,
            port: DEFAULT_REDUNDANCY_PORT,
            address: None,
            address_port: DEFAULT_REDUNDANCY_PORT,
            takeover: TakeoverMode::Ask,
            tone: PilotTone::default(),
        }
    }
}

/// The pilot tones, by which a changeover unit and the other computer notice that an output is silent: this computer's own
/// goes out on a channel of the main output, which nothing else then plays on, and the other one's is listened for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PilotTone {
    pub on: bool,
    /// Channel of the main output (1-based); `None`: this computer sends none.
    pub channel: Option<usize>,
    pub level_db: f64,
    /// `None`: the other computer's is not listened for.
    pub input: Option<ToneInput>,
}

/// Where the other computer's pilot tone comes in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToneInput {
    /// Audio host, as [`LocalSettings::host`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Part of the device's name or its id; `None` = the system's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// 1-based.
    pub channel: u16,
}

impl PilotTone {
    /// Loud enough for a changeover unit, and to be heard over what crosses over from the channels beside it.
    pub const LEVEL_RANGE: RangeInclusive<f64> = -40.0..=0.0;
}

impl Default for PilotTone {
    fn default() -> Self {
        Self { on: false, channel: None, level_db: -20.0, input: None }
    }
}

impl RedundancySettings {
    /// Writes only these to the machine's settings file; the rest of it stays as it is there.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let mut file = SettingsFile::read(path)?.unwrap_or_default();
        file.general.redundancy = self.clone();
        file.write(path)
    }

    /// The pilot tones, while there is another computer for them.
    fn active_tone(&self) -> Option<&PilotTone> {
        Some(&self.tone).filter(|tone| tone.on && self.role != RedundancyRole::Standalone)
    }

    /// Brings the pilot tone to what can be set. The error is the first of what could not stay.
    pub fn mend_tone(&mut self) -> Result<(), AppError> {
        let tone = &mut self.tone;
        let from_one = tone.channel.is_none_or(|channel| channel >= 1)
            && tone.input.as_ref().is_none_or(|input| input.channel >= 1);
        tone.channel = tone.channel.filter(|channel| *channel >= 1);
        tone.input = tone.input.take().filter(|input| input.channel >= 1);
        if !tone.level_db.is_finite() {
            tone.level_db = PilotTone::default().level_db;
        }
        tone.level_db = tone.level_db.clamp(*PilotTone::LEVEL_RANGE.start(), *PilotTone::LEVEL_RANGE.end());
        if from_one { Ok(()) } else { Err(AppError::ChannelsFromOne) }
    }
}

impl LocalSettings {
    /// The channel of the main output (1-based) that is the pilot tone's, also while that is silent: no bus and no preview
    /// is heard there.
    pub fn tone_channel(&self) -> Option<usize> {
        self.redundancy.active_tone()?.channel
    }

    /// Where the other computer's pilot tone is listened for.
    pub fn tone_source(&self) -> Option<InputSource> {
        let ToneInput { host, device, channel } = self.redundancy.active_tone()?.input.clone()?;
        Some(InputSource::Device { host, device, channels: vec![channel] })
    }
}

/// The settings by which the same command does the same on both computers. On the backup those of the primary lie over
/// its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SharedSettings {
    fade_all: f64,
    fade_all_curve: FadeCurve,
    panic_fade: f64,
    panic_curve: FadeCurve,
    go_lockout: f64,
    go_resets_at_end: bool,
    escape: EscapeMode,
    jump_back: f64,
    jump_forward: f64,
    jump_end: f64,
    volume_step_db: f64,
    pan_step: f64,
    rate_step: f64,
    keys: Vec<KeyBinding>,
    midi: Vec<MidiBinding>,
    msc_device: Option<u8>,
    osc_listen: Option<u16>,
    osc_text_listen: Option<u16>,
    osc_allow_only: bool,
    osc_allowed: Vec<String>,
    osc_hosts: BTreeMap<String, String>,
}

impl SharedSettings {
    pub fn of(settings: &LocalSettings) -> Self {
        Self {
            fade_all: settings.fade_all,
            fade_all_curve: settings.fade_all_curve.clone(),
            panic_fade: settings.panic_fade,
            panic_curve: settings.panic_curve.clone(),
            go_lockout: settings.go_lockout,
            go_resets_at_end: settings.go_resets_at_end,
            escape: settings.escape,
            jump_back: settings.jump_back,
            jump_forward: settings.jump_forward,
            jump_end: settings.jump_end,
            volume_step_db: settings.volume_step_db,
            pan_step: settings.pan_step,
            rate_step: settings.rate_step,
            keys: settings.keys.clone(),
            midi: settings.midi.clone(),
            msc_device: settings.msc_device,
            osc_listen: settings.osc_listen,
            osc_text_listen: settings.osc_text_listen,
            osc_allow_only: settings.osc_allow_only,
            osc_allowed: settings.osc_allowed.clone(),
            osc_hosts: settings.osc_hosts.clone(),
        }
    }

    /// Puts them in the place of those of `settings`, brought to what can be set.
    pub fn lay_over(&self, settings: &mut LocalSettings) {
        let shared = self.clone();
        *settings = LocalSettings {
            fade_all: shared.fade_all,
            fade_all_curve: shared.fade_all_curve,
            panic_fade: shared.panic_fade,
            panic_curve: shared.panic_curve,
            go_lockout: shared.go_lockout,
            go_resets_at_end: shared.go_resets_at_end,
            escape: shared.escape,
            jump_back: shared.jump_back,
            jump_forward: shared.jump_forward,
            jump_end: shared.jump_end,
            volume_step_db: shared.volume_step_db,
            pan_step: shared.pan_step,
            rate_step: shared.rate_step,
            keys: shared.keys,
            midi: shared.midi,
            msc_device: shared.msc_device,
            osc_listen: shared.osc_listen,
            osc_text_listen: shared.osc_text_listen,
            osc_allow_only: shared.osc_allow_only,
            osc_allowed: shared.osc_allowed,
            osc_hosts: shared.osc_hosts,
            ..settings.clone()
        };
        settings.mend_general(&mut super::Refused::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_settings_replace_only_themselves() {
        let theirs = LocalSettings {
            fade_all: 8.0,
            go_lockout: 1.5,
            go_resets_at_end: true,
            keys: Vec::new(),
            osc_listen: Some(53_000),
            osc_hosts: BTreeMap::from([("desk".to_owned(), "10.0.0.2:9000".to_owned())]),
            device: Some("theirs".into()),
            language: "de".into(),
            ..LocalSettings::default()
        };
        let own = LocalSettings { device: Some("mine".into()), ..LocalSettings::default() };
        let mut both = own.clone();
        SharedSettings::of(&theirs).lay_over(&mut both);
        assert_eq!((both.fade_all, both.go_lockout, both.osc_listen), (8.0, 1.5, Some(53_000)));
        assert!(both.go_resets_at_end);
        assert_eq!((both.device.as_deref(), both.language.as_str()), (Some("mine"), "auto"));
        assert!(both.keys.is_empty() && both.osc_hosts.len() == 1);
        assert_eq!(SharedSettings::of(&both), SharedSettings::of(&theirs));
        SharedSettings::of(&own).lay_over(&mut both);
        assert_eq!(both, own);
    }

    #[test]
    fn what_comes_in_is_brought_to_what_can_be_set() {
        let theirs = LocalSettings { fade_all: -1.0, jump_back: f64::NAN, ..LocalSettings::default() };
        let mut own = LocalSettings::default();
        SharedSettings::of(&theirs).lay_over(&mut own);
        assert_eq!(own, LocalSettings::default());
    }

    #[test]
    fn the_role_is_saved_without_touching_the_rest() {
        let path = jq_testdir::folder("jq-core-redundancy").join("settings.json");
        let settings = LocalSettings { fade_all: 7.0, ..LocalSettings::default() };
        settings.save(&path, "show").unwrap();
        let redundancy = RedundancySettings {
            role: RedundancyRole::Backup,
            address: Some("10.0.0.1".into()),
            ..RedundancySettings::default()
        };
        redundancy.save(&path).unwrap();
        let read = LocalSettings::load(&path, "show").unwrap();
        assert_eq!(read, LocalSettings { redundancy, ..settings });
    }

    #[test]
    fn a_pilot_tone_counts_only_with_another_computer() {
        let input = ToneInput { host: None, device: Some("desk".into()), channel: 8 };
        let tone = PilotTone { on: true, channel: Some(7), input: Some(input), ..PilotTone::default() };
        let mut settings = LocalSettings::default();
        settings.redundancy.tone = tone;
        assert_eq!((settings.tone_channel(), settings.tone_source()), (None, None));
        settings.redundancy.role = RedundancyRole::Primary;
        assert_eq!(
            (settings.tone_channel(), settings.wanted_channels(), settings.needed_channels()),
            (Some(7), 7, 2)
        );
        assert_eq!(settings.tone_source().unwrap().name_key().as_deref(), Some("desk"));
        settings.redundancy.tone.on = false;
        assert_eq!((settings.tone_channel(), settings.wanted_channels()), (None, 2));

        let read = serde_json::from_str::<RedundancySettings>(r#"{ "role": "backup" }"#).unwrap();
        assert_eq!(read.tone, PilotTone::default(), "off where it is not set");
        let json = r#"{ "tone": { "on": true, "channel": 0, "level_db": 12.0, "input": { "channel": 0 } } }"#;
        let mut read = serde_json::from_str::<RedundancySettings>(json).unwrap();
        assert_eq!(read.mend_tone(), Err(AppError::ChannelsFromOne));
        assert_eq!(read.tone, PilotTone { on: true, level_db: 0.0, ..PilotTone::default() });
        assert_eq!(read.mend_tone(), Ok(()));
    }
}
