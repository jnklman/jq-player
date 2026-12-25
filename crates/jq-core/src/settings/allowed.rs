//! What can be set: one walk over the settings that brings each value to what is allowed. A file is read through it
//! ([`super::SettingsFile::mend`]), and a change of the settings that it would alter is refused
//! ([`LocalSettings::check`]), so what was read can always be set again.

use std::ops::RangeInclusive;

use jq_show::{SILENCE_DB, Show};

use super::{
    InputPatch, InputPatches, InputSource, KEEP_ALIVE_RANGE, LocalSettings, OutputLevels, PRELOAD_RANGE,
    RemoteSettings, Route, Routing,
};
use crate::error::{AppError, Error, Setting};
use crate::keys::check_key;
use crate::osc::SenderRange;

/// Callback buffer sizes offered (frames, powers of two).
const BUFFER_FRAMES_RANGE: RangeInclusive<u32> = 32..=4096;

/// MIDI Show Control device ids; the one above calls all.
const MSC_DEVICES: RangeInclusive<u8> = 0..=126;

/// The first value found that cannot be set.
#[derive(Default)]
pub(super) struct Refused(Option<Error>);

impl Refused {
    fn note(&mut self, error: impl Into<Error>) {
        self.0.get_or_insert_with(|| error.into());
    }

    /// Takes `value` away unless it is `allowed`.
    fn keep<T>(&mut self, value: &mut Option<T>, allowed: impl Fn(&T) -> bool, error: AppError) {
        if value.as_ref().is_some_and(|value| !allowed(value)) {
            *value = None;
            self.note(error);
        }
    }

    /// Brings the level of a matrix or of the preview into its range.
    fn level(&mut self, db: &mut f64) {
        let range = SILENCE_DB..=Route::MAX_DB;
        if !range.contains(db) {
            *db = if db.is_nan() { 0.0 } else { db.clamp(SILENCE_DB, Route::MAX_DB) };
            self.note(AppError::RouteLevel { min: SILENCE_DB, max: Route::MAX_DB });
        }
    }
}

impl LocalSettings {
    /// Whether they can be set for `show`; the error is the first value that cannot.
    pub fn check(&self, show: &Show) -> Result<(), Error> {
        let mut mended = self.clone();
        let mut refused = Refused::default();
        mended.mend_general(&mut refused);
        mend_matrix(&mut mended.output_routing, &mut mended.output_levels, &mut refused);
        mend_inputs(&mut mended.input_routing, &|id| show.input_name(id).to_owned(), &mut refused);
        refused.0.map_or(Ok(()), Err)
    }

    /// Brings to what can be set all that does not belong to one show.
    pub(super) fn mend_general(&mut self, refused: &mut Refused) {
        let default = Self::default();
        let times = [
            (&mut self.fade_all, default.fade_all, Setting::FadeAll),
            (&mut self.end_warning, default.end_warning, Setting::EndWarning),
            (&mut self.panic_fade, default.panic_fade, Setting::PanicFade),
            (&mut self.go_lockout, default.go_lockout, Setting::GoLockout),
        ];
        for (secs, default, setting) in times {
            if !secs.is_finite() || *secs < 0.0 {
                *secs = default;
                refused.note(AppError::SettingNegative { setting });
            }
        }
        let jumps = [
            (&mut self.jump_back, default.jump_back, AppError::JumpTimes),
            (&mut self.jump_forward, default.jump_forward, AppError::JumpTimes),
            (&mut self.jump_end, default.jump_end, AppError::JumpTimes),
        ];
        let positive = |setting| AppError::SettingPositive { setting };
        let steps = [
            (&mut self.volume_step_db, default.volume_step_db, positive(Setting::VolumeStep)),
            (&mut self.pan_step, default.pan_step, positive(Setting::PanStep)),
            (&mut self.rate_step, default.rate_step, positive(Setting::RateStep)),
        ];
        for (value, default, error) in jumps.into_iter().chain(steps) {
            if !value.is_finite() || *value <= 0.0 {
                *value = default;
                refused.note(error);
            }
        }
        let mut keys = Vec::with_capacity(self.keys.len());
        for binding in self.keys.drain(..) {
            match check_key(&keys, &binding) {
                Ok(()) => keys.push(binding),
                Err(e) => refused.note(e),
            }
        }
        self.keys = keys;
        if !KEEP_ALIVE_RANGE.contains(&self.keep_alive_level_db) {
            let (min, max) = KEEP_ALIVE_RANGE.into_inner();
            self.keep_alive_level_db = default.keep_alive_level_db;
            refused.note(AppError::KeepAliveLevel { min, max });
        }
        if !PRELOAD_RANGE.contains(&self.preload_memory_mb) {
            let (min, max) = PRELOAD_RANGE.into_inner();
            self.preload_memory_mb = default.preload_memory_mb;
            refused.note(AppError::PreloadMemory { min, max });
        }
        refused.keep(&mut self.msc_device, |id| MSC_DEVICES.contains(id), AppError::MscDevice);
        let (min, max) = BUFFER_FRAMES_RANGE.into_inner();
        refused.keep(
            &mut self.buffer_frames,
            |frames| frames.is_power_of_two() && BUFFER_FRAMES_RANGE.contains(frames),
            AppError::BufferSize { min, max },
        );
        refused.keep(&mut self.osc_listen, |port| *port != 0, AppError::OscPort);
        refused.keep(&mut self.osc_text_listen, |port| *port != 0, AppError::OscPort);
        // While anyone may send, an entry that is no address does no harm: it may be set, but is not read again.
        if let Err(entry) = self.osc_senders() {
            refused.note(AppError::OscSender { entry: entry.into() });
        }
        self.osc_allowed.retain(|entry| entry.parse::<SenderRange>().is_ok());
        if self.remote.port == 0 {
            self.remote.port = RemoteSettings::default().port;
            refused.note(AppError::RemotePort);
        }
        refused.keep(&mut self.preview_channel, |channel| *channel >= 1, AppError::ChannelsFromOne);
        refused.level(&mut self.preview_level_db);
        refused.keep(&mut self.channels, |channels| *channels >= 2, AppError::MinChannels);
    }
}

/// Brings a show's matrix to what can be set: channels from 1, levels in their range.
pub(super) fn mend_matrix(routing: &mut Routing, levels: &mut OutputLevels, refused: &mut Refused) {
    let from_one = |channel: usize, refused: &mut Refused| {
        if channel == 0 {
            refused.note(AppError::ChannelsFromOne);
        }
        channel >= 1
    };
    for routes in routing.values_mut() {
        routes.retain(|route| from_one(route.channel, refused));
        routes.iter_mut().for_each(|route| refused.level(&mut route.level_db));
    }
    refused.level(&mut levels.overall);
    levels.channels.retain(|&channel, db| {
        refused.level(db);
        from_one(channel, refused) && *db != 0.0
    });
}

/// Brings a show's inputs to what can be set: one or two channels from 1 or a program with a name, at a gain within its
/// range. One that names no source then goes. `name` gives an input's name by its id.
pub(super) fn mend_inputs(patches: &mut InputPatches, name: &dyn Fn(&str) -> String, refused: &mut Refused) {
    patches.retain(|id, patch| {
        let names_source = match &mut patch.source {
            InputSource::Device { channels, .. } => {
                if !(1..=2).contains(&channels.len()) {
                    refused.note(AppError::InputChannels { input: name(id) });
                }
                if channels.contains(&0) {
                    refused.note(AppError::ChannelsFromOne);
                }
                channels.retain(|channel| *channel >= 1);
                channels.truncate(2);
                !channels.is_empty()
            }
            InputSource::Program { name: program, .. } => {
                let named = !program.trim().is_empty();
                if !named {
                    refused.note(AppError::InputProgram { input: name(id) });
                }
                named
            }
        };
        if !InputPatch::GAIN_RANGE.contains(&patch.gain_db) {
            let (min, max) = InputPatch::GAIN_RANGE.into_inner();
            refused.note(AppError::InputGain { input: name(id), min, max });
            patch.gain_db = patch.gain();
        }
        names_source
    });
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::SettingsFile;
    use super::*;

    fn read(json: serde_json::Value) -> LocalSettings {
        let mut file: SettingsFile = serde_json::from_value(json).unwrap();
        file.mend();
        file.settings("a")
    }

    /// Each value alone, so none hides behind another: refused as it is, and mended to one that can be set. Else a value
    /// broken by hand would make every later change of the settings fail.
    #[test]
    fn what_was_read_can_be_set() {
        let show = Show::default();
        let key =
            |code: &str, action: &str| json!({ "chord": { "code": code, "label": "" }, "action": action });
        let of_show = |part: serde_json::Value| json!({ "shows": { "a": part } });
        let patch = |source: serde_json::Value, gain: f64| {
            of_show(json!({ "input_routing": { "mic": { "source": source, "gain_db": gain } } }))
        };
        let broken = [
            json!({ "fade_all": -1.0 }),
            json!({ "end_warning": -1.0 }),
            json!({ "panic_fade": -1.0 }),
            json!({ "go_lockout": -1.0 }),
            json!({ "jump_back": 0.0 }),
            json!({ "jump_forward": 0.0 }),
            json!({ "jump_end": -1.0 }),
            json!({ "volume_step_db": 0.0 }),
            json!({ "pan_step": 0.0 }),
            json!({ "rate_step": -1.0 }),
            json!({ "keys": [key("ArrowLeft", "go")] }),
            json!({ "keys": [key("", "go")] }),
            json!({ "keys": [key("KeyQ", "go"), key("KeyQ", "fade_all")] }),
            json!({ "keys": [key("KeyQ", "go"), key("KeyW", "go"), key("KeyR", "go")] }),
            json!({ "keep_alive_level_db": 0.0 }),
            json!({ "preload_memory_mb": 1 }),
            json!({ "msc_device": 127 }),
            json!({ "buffer_frames": 100 }),
            json!({ "buffer_frames": 8192 }),
            json!({ "osc_listen": 0 }),
            json!({ "osc_text_listen": 0 }),
            json!({ "osc_allow_only": true, "osc_allowed": ["desk"] }),
            json!({ "remote": { "port": 0 } }),
            json!({ "preview_channel": 0 }),
            json!({ "preview_level_db": 40.0 }),
            json!({ "channels": 1 }),
            of_show(json!({ "output_routing": { "main": [{ "side": "left", "channel": 0 }] } })),
            of_show(
                json!({ "output_routing": { "main": [{ "side": "left", "channel": 1, "level_db": 40.0 }] } }),
            ),
            of_show(json!({ "output_levels": { "overall": -500.0 } })),
            of_show(json!({ "output_levels": { "channels": { "0": 1.0 } } })),
            patch(json!({ "kind": "device", "channels": [1, 2, 3] }), 0.0),
            patch(json!({ "kind": "device", "channels": [0, 1] }), 0.0),
            patch(json!({ "kind": "device", "channels": [1] }), 90.0),
            patch(json!({ "kind": "program", "name": " " }), 0.0),
        ];
        for json in broken {
            let as_it_is = serde_json::from_value::<SettingsFile>(json.clone()).unwrap().settings("a");
            assert!(as_it_is.check(&show).is_err(), "{json}");
            assert_eq!(read(json.clone()).check(&show), Ok(()), "{json}");
        }
        assert_eq!(LocalSettings::default().check(&show), Ok(()));
    }

    #[test]
    fn a_broken_value_costs_only_itself() {
        let settings =
            read(json!({ "jump_back": -1.0, "jump_end": 3.0, "preview_channel": 0, "channels": 8 }));
        let expected = LocalSettings { jump_end: 3.0, channels: Some(8), ..LocalSettings::default() };
        assert_eq!(settings, expected);
    }
}
