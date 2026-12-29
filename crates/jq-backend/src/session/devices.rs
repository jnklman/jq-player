//! The audio devices: opening the main and the preview output, what happens when one is lost or comes back, and what the live
//! inputs need of them (their captures are [`super::inputs`]).

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jq_audio::{AudioError, AudioOutput, DeviceProbe, OutputSpec};
use jq_core::error::{AppError, Error};
use jq_core::{DeviceRole, FileLoader, InputSource, LocalSettings, Notice, Runner};
use jq_engine::Controller;
use jq_i18n::Detail;

use super::control::attach_osc_out;
use super::inputs::{InputStates, needs_asio_inputs, wanted_sources};
use super::{Session, is_new};

const MAX_VOICES: usize = 64;
/// One preview at a time, plus room for one that is still stopping.
const PREVIEW_VOICES: usize = 2;

/// How long nothing has played before the output is opened again for an ASIO driver's inputs.
const ASIO_QUIET: Duration = Duration::from_secs(2);

/// How long the output has at most to fade out what is stopped before it is closed.
const HEARD_OUT: Duration = Duration::from_millis(200);

/// How the main output does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputNow {
    /// It has a device, whose driver has asked for sound so often.
    Open { callbacks: u32 },
    /// The device that is set is not there.
    Gone,
}

impl Session {
    /// The main output's host and device as they are set, and how it does.
    pub fn output_now(&self) -> ((Option<String>, Option<String>), OutputNow) {
        let now = match self.has_audio() {
            true => OutputNow::Open { callbacks: self.output.callbacks() },
            false => OutputNow::Gone,
        };
        ((self.settings.host.clone(), self.settings.device.clone()), now)
    }

    /// Reports stream errors, a device lost or back again and a changed
    /// callback size. Returns true if the show view changed.
    pub fn audio_tick(&mut self, notices: &mut Vec<Notice>) -> bool {
        notices.extend(
            self.output
                .take_errors()
                .into_iter()
                .map(|e| Notice::StreamError { device: DeviceRole::Main, error: e }),
        );
        if let Some(preview) = &self.preview_output {
            notices.extend(
                preview
                    .take_errors()
                    .into_iter()
                    .map(|e| Notice::StreamError { device: DeviceRole::Preview, error: e }),
            );
        }
        // A device opened again may be another one: the default device follows the system's.
        let switched =
            (self.output.refresh(), self.preview_output.as_mut().is_some_and(AudioOutput::refresh));
        self.runner.set_output_latency(self.output.latency(), Instant::now());
        let frames = self.output.callback_frames();
        let frames_changed = frames != self.frames_seen;
        self.frames_seen = frames;
        let lost = (self.output.lost(), self.preview_output.as_ref().and_then(AudioOutput::lost));
        if lost == self.lost_seen && switched == (false, false) {
            return frames_changed;
        }
        let preview = self.preview_output.as_ref().map_or("", |o| o.info().device.as_str());
        for (device, name, before, now, switched) in [
            (DeviceRole::Main, self.output.info().device.as_str(), &self.lost_seen.0, &lost.0, switched.0),
            (DeviceRole::Preview, preview, &self.lost_seen.1, &lost.1, switched.1),
        ] {
            let name = name.to_string();
            match (before, now) {
                (None, Some(reason)) => {
                    notices.push(Notice::DeviceLost { device, name, reason: reason.clone() })
                }
                (Some(_), None) => notices.push(Notice::DeviceBack { device, name }),
                (None, None) if switched => notices.push(Notice::DeviceSwitched { device, name }),
                _ => {}
            }
        }
        self.lost_seen = lost;
        true
    }

    /// Has the devices follow what the runner needs of the live inputs. For every tick, after the runner's. Returns true
    /// if the show view changed.
    pub fn input_tick(&mut self, now: Instant, notices: &mut Vec<Notice>) -> bool {
        let synced = self.captures.sync(&mut self.runner, self.output.info(), now);
        if synced.names {
            self.remember_input_names();
        }
        synced.problems | self.open_asio_inputs(now, notices)
    }

    /// Opens the output again if a live input needs its ASIO driver's inputs, once nothing has played for a while. Only
    /// once, should it fail, and never in show mode, where a GO might have to wait for the driver: applying the
    /// settings does it there.
    fn open_asio_inputs(&mut self, now: Instant, notices: &mut Vec<Notice>) -> bool {
        let due = !self.asio_inputs
            && !self.settings.show_mode
            && self.runner.is_quiet()
            // (Not a device that has gone: it is looked for already.)
            && self.audio_error.is_none()
            && self.output.lost().is_none()
            && needs_asio_inputs(&main_spec(&self.settings), self.captures.sources());
        self.asio_due = if due { self.asio_due.or(Some(now)) } else { None };
        if self.asio_due.is_none_or(|since| now.saturating_duration_since(since) < ASIO_QUIET) {
            return false;
        }
        self.reopen_audio(notices);
        self.open_preview(notices);
        true
    }

    /// How the live inputs in use, and those tried, are doing.
    pub fn input_states(&self) -> &Arc<InputStates> {
        self.captures.states()
    }

    /// Whether a live input is being opened.
    pub fn is_opening_inputs(&self) -> bool {
        self.captures.is_opening()
    }

    /// Notes the names of the inputs' devices and programs, as [`Session::remember_device_names`] does for the outputs.
    pub(super) fn remember_input_names(&mut self) {
        let tone = self.settings.tone_source();
        let sources = self.settings.input_routing.values().map(|patch| &patch.source).chain(&tone);
        let set: HashSet<String> = sources.filter_map(InputSource::name_key).collect();
        let mut names = self.captures.names().clone();
        names.retain(|key, _| set.contains(key));
        if names != self.settings.input_names {
            self.settings.input_names = names;
            self.save_settings();
        }
    }

    /// Opens the separate preview device, at the main output's sample rate
    /// so decoded buffers fit both.
    pub(super) fn open_preview(&mut self, notices: &mut Vec<Notice>) {
        self.runner.set_preview_engine(None);
        self.preview_output = None;
        let previous = self.preview_error.take();
        let Some(spec) = preview_spec(&self.settings, self.output.info().sample_rate) else { return };
        match AudioOutput::open(&spec, PREVIEW_VOICES) {
            Ok((output, controller)) => {
                output.set_keep_alive(self.settings.keep_alive());
                self.preview_output = Some(output);
                self.runner.set_preview_engine(Some(controller));
            }
            Err(e) => {
                let error = e.detail();
                if is_new(previous.as_ref(), &error) {
                    notices.push(Notice::PreviewUnavailable { error: error.clone() });
                }
                self.preview_error = Some(error);
            }
        }
        self.remember_device_names();
    }

    /// Notes the names of the set devices that are open, keeping the last
    /// known one of a device that is not, and forgets devices no longer set.
    pub(super) fn remember_device_names(&mut self) {
        let main = self.audio_error.is_none().then_some(&self.output);
        let set =
            [(&self.settings.device, main), (&self.settings.preview_device, self.preview_output.as_ref())];
        let names: BTreeMap<String, String> = set
            .into_iter()
            .filter_map(|(id, output)| {
                let id = id.as_ref()?;
                let name = match output {
                    Some(output) => output.info().device.clone(),
                    None => self.settings.device_names.get(id)?.clone(),
                };
                Some((id.clone(), name))
            })
            .collect();
        if names != self.settings.device_names {
            self.settings.device_names = names;
            self.save_settings();
        }
    }

    /// Stops all cues and waits until their short fades have left the device, which would click if it were closed before.
    /// The show thread waits for the driver right after this anyway. As one step, so that nothing starts in between.
    pub(super) fn stop_and_hear_out(&mut self) {
        let start = Instant::now();
        self.act(jq_core::Action::StopAll, start);
        while !self.runner.is_idle() && start.elapsed() < HEARD_OUT {
            std::thread::sleep(Duration::from_millis(2));
            self.runner.tick(Instant::now());
        }
        // What is mixed is still on its way.
        let left = HEARD_OUT.saturating_sub(start.elapsed());
        std::thread::sleep(self.output.latency().unwrap_or_default().min(left));
    }

    /// Opens the output from the current settings and starts a new runner
    /// on it; the playhead stays on its cue, and what outlives the device
    /// (stopwatches, GO lockout, …, see [`Runner::carry_over`]) goes with
    /// it. Only call while idle.
    pub(super) fn reopen_audio(&mut self, notices: &mut Vec<Notice>) {
        let playhead = self.runner.playhead_cue();
        let asio_inputs = self.needs_asio_inputs(&self.settings);
        self.captures.leave_devices();
        if asio_inputs {
            // The driver gets its inputs only while no output runs on it.
            self.runner.set_preview_engine(None);
            self.preview_output = None;
        }
        // Release the old device first; some drivers allow only one stream.
        self.output = AudioOutput::null(48_000, 2, 1).0;
        let previous = self.audio_error.as_ref().map(AudioError::detail);
        let (output, controller, audio_error) =
            open_output(&self.settings, asio_inputs, previous.as_ref(), notices);
        (self.output, self.audio_error, self.asio_inputs) = (output, audio_error, asio_inputs);
        // The view sent now may precede the first callback; the next tick
        // publishes the size once it is known.
        self.frames_seen = None;
        let mut runner = self.new_runner(controller);
        if let Some(id) = playhead {
            runner.handle(jq_core::Action::SetPlayhead(id), Instant::now());
        }
        self.runner.carry_over(&mut runner);
        self.runner = runner;
        attach_osc_out(&mut self.runner, notices);
        self.connect_midi_out();
        self.remember_device_names();
    }

    /// Whether the main output has to be opened with its ASIO driver's inputs, going by `settings`.
    pub(super) fn needs_asio_inputs(&self, settings: &LocalSettings) -> bool {
        let output = main_spec(settings);
        // (What the runner has now is among it, so that [`Session::open_asio_inputs`] never asks twice.)
        let tone = settings.tone_source();
        needs_asio_inputs(
            &output,
            wanted_sources(self.editor.show(), settings, self.captures.tried.as_ref())
                .chain(&tone)
                .chain(self.captures.sources()),
        )
    }

    pub(super) fn new_runner(&self, controller: Controller) -> Runner {
        Runner::new(
            self.editor.show().clone(),
            self.file.media_place(),
            self.settings.clone(),
            controller,
            Arc::new(FileLoader),
        )
    }
}

/// Whether applying settings opens the audio output again: always when the
/// audio settings `changed` (refused while cues run, `idle` false), and to
/// try a `failed` or lost device again only while nothing runs. Otherwise a
/// device that drops mid-show would block every other setting (show mode,
/// keep awake) until all cues are stopped; a lost one comes back by itself.
pub(super) fn audio_reopen(changed: bool, failed: bool, idle: bool) -> Result<bool, Error> {
    if changed && !idle {
        return Err(AppError::AudioDeviceBusy.into());
    }
    Ok(changed || (failed && idle))
}

/// Opens the configured device, on ASIO with the driver's inputs if
/// `asio_inputs`; on failure a silent output takes its place and the error is
/// returned for display (and told unless it is `previous`, see [`is_new`]).
pub(super) fn open_output(
    settings: &LocalSettings,
    asio_inputs: bool,
    previous: Option<&Detail>,
    notices: &mut Vec<Notice>,
) -> (AudioOutput, Controller, Option<AudioError>) {
    let spec = OutputSpec { asio_inputs, ..main_spec(settings) };
    #[cfg(test)]
    let opened =
        super::tests::sinks::open(&spec, MAX_VOICES).unwrap_or_else(|| AudioOutput::open(&spec, MAX_VOICES));
    #[cfg(not(test))]
    let opened = AudioOutput::open(&spec, MAX_VOICES);
    match opened {
        Ok((output, controller)) => {
            output.set_keep_alive(settings.keep_alive());
            (output, controller, None)
        }
        Err(e) => {
            if is_new(previous, &e.detail()) {
                notices.push(Notice::AudioUnavailable { error: e.detail() });
            }
            let (output, controller) = AudioOutput::null(48_000, 2, MAX_VOICES);
            (output, controller, Some(e))
        }
    }
}

pub(super) fn main_spec(settings: &LocalSettings) -> OutputSpec {
    OutputSpec {
        host: settings.host.clone(),
        device: settings.device.clone(),
        channels: settings.channels,
        min_channels: settings.wanted_channels(),
        buffer_frames: settings.buffer_frames,
        ..Default::default()
    }
}

/// The separate preview device, if one is set.
pub(super) fn preview_spec(settings: &LocalSettings, sample_rate: u32) -> Option<OutputSpec> {
    Some(OutputSpec {
        host: settings.host.clone(),
        device: Some(settings.preview_device.clone()?),
        sample_rate: Some(sample_rate),
        min_channels: u16::try_from(settings.preview_first_channel().saturating_add(2)).unwrap_or(u16::MAX),
        buffer_frames: settings.buffer_frames,
        ..Default::default()
    })
}

pub(super) fn probe_of(output: &AudioOutput) -> DeviceProbe {
    DeviceProbe { name: output.info().device.clone(), max_channels: output.info().max_channels }
}
