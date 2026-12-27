//! The output: a supervisor thread that keeps the engine's mixer playing on a device.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{BufferSize, Device, Host, I24, SampleFormat, StreamConfig, SupportedBufferSize};
use jq_engine::{Controller, EngineConfig};
use jq_i18n::Detail;
use serde::Serialize;

use self::null::{Home, Lent, NullThread};
use self::patience::{Supervisor, Waits};
pub use self::pilot::ToneOut;
use self::stream::build_stream;
use crate::capture::ProgramOutput;
use crate::devices::{
    DEFAULT_BUFFER_FRAMES, Held, HeldDevice, SILENT_DEVICE, capacity, describe, device_id, device_info,
    host_for, host_of, pick_device,
};
use crate::error::AudioError;
use crate::watch::{CHECK_INTERVAL, DEFAULT_CHANGED, Pulse, RETRY_INTERVAL, Watch, failure_detail};
use crate::{asio, com, realtime};

mod null;
pub(crate) mod patience;
mod pilot;
mod stream;

/// Channels the engine runs with at least (previews play on a stereo pair, and so does a bus unless routed otherwise).
const MIN_ENGINE_CHANNELS: u16 = 2;

/// A show thread that has not moved for so long hangs, if it does not say what it waits for, ...
pub const HANGS: Duration = Duration::from_secs(2);
/// ... and in any case after this: a driver is waited for up to 10 s, and to change the output more than one may be.
pub const HANGS_WAITING: Duration = Duration::from_secs(30);

/// Which output to open; every field falls back to the system default.
#[derive(Clone, Debug, Default)]
pub struct OutputSpec {
    /// Host name, e.g. "ALSA", "JACK", "WASAPI", "ASIO".
    pub host: Option<String>,
    /// Part of the device's description, or its exact id.
    pub device: Option<String>,
    pub channels: Option<u16>,
    /// Sample rate to run at instead of the device default (e.g. to match
    /// another output whose buffers are shared).
    pub sample_rate: Option<u32>,
    /// Fixed callback buffer size in frames.
    pub buffer_frames: Option<u32>,
    /// Channels the show's routing uses. With `channels` unset, the stream gets at
    /// least that many if the device takes them (the default is often 2).
    pub min_channels: u16,
    /// Runs an ASIO driver with its inputs, so that a [`Capture`](crate::Capture) can join it: later that would
    /// interrupt the output. Not without need, as some drivers then open the system's microphone.
    pub asio_inputs: bool,
}

impl OutputSpec {
    /// Whether it is to run on ASIO.
    pub fn is_asio(&self) -> bool {
        asio::is_meant(self.host.as_deref(), self.device.as_deref())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct OutputInfo {
    pub host: String,
    /// Short device name for display.
    pub device: String,
    /// The device's id ([`DeviceInfo::id`](crate::DeviceInfo::id)); empty for the silent output.
    pub device_id: String,
    /// Full description (manufacturer, type, connection) for tooltips.
    pub device_detail: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// Most channels the device takes; `None` if it cannot tell.
    pub max_channels: Option<u16>,
    pub sample_format: String,
    /// Fixed callback buffer in frames; `None` = the host's default.
    pub buffer_frames: Option<u32>,
}

impl OutputInfo {
    /// Whether it plays on `output`. Not told of ASIO, whose drivers do not say which of the system's outputs are the
    /// same hardware, nor of JACK.
    pub fn is_on(&self, output: &ProgramOutput) -> bool {
        match self.device_id.as_str() {
            // What follows the system's default output.
            "pipewire:output_default"
            | "pipewire:sink_default"
            | "alsa:default"
            | "alsa:pipewire"
            | "alsa:pulse" => output.is_default,
            // PulseAudio's names are PipeWire's, which translates between them.
            id => match id.strip_prefix("pulseaudio:") {
                Some(name) => output.id.strip_prefix("pipewire:") == Some(name),
                None => id == output.id,
            },
        }
    }
}

/// A device as [`AudioOutput::open`] would pick it, without opening it.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceProbe {
    /// Short name for messages.
    pub name: String,
    /// Most channels the device takes; `None` if it cannot tell.
    pub max_channels: Option<u16>,
}

/// A running output. Dropping it stops the audio.
///
/// A device output is run by a supervisor thread that owns the cpal stream.
/// If the stream fails (device unplugged, driver reset, sample rate or
/// buffer size changed, callbacks stalled), the mixer moves to a silent
/// stand-in, so cues go on and commands are taken, and the device is opened
/// again with the same sample rate and channels as soon as it can be; the
/// mixer then moves back.
pub struct AudioOutput {
    _backend: Backend,
    info: OutputInfo,
    shared: Arc<Shared>,
    /// Opened with a set channel count rather than one fitted to the routing.
    fixed_channels: bool,
}

/// Held only to keep the supervisor or thread alive.
#[allow(dead_code)]
enum Backend {
    Device(Supervisor),
    Null(NullThread),
}

/// What the supervisor shares with the [`AudioOutput`] handle.
#[derive(Default)]
struct Shared {
    errors: Mutex<Vec<Detail>>,
    /// Xruns reported by the stream since the last `take_errors`. The error
    /// callback may run on the audio thread, so it only counts.
    xruns: AtomicU32,
    /// Other errors since the last `take_errors`; only the first
    /// [`MAX_ERRORS`](stream::MAX_ERRORS) are formatted (which allocates) and listed.
    error_count: AtomicU32,
    /// Why the device is lost, while it is.
    lost: Mutex<Option<Detail>>,
    /// The device as last opened again, until [`AudioOutput::refresh`]
    /// takes it: the system default may now be another one.
    reopened: Mutex<Option<OutputInfo>>,
    /// Frames of the last callback; 0 before the first.
    callback_frames: AtomicU32,
    /// Counts the device's callbacks, from 0 again after the last number.
    callbacks: AtomicU32,
    /// How long after its callback the last frame of it is heard, in microseconds, by what the device says; 0 = not known.
    latency: AtomicU32,
    /// Peak of the keep-alive noise, linear, as `f32` bits; 0 = off (see
    /// [`AudioOutput::set_keep_alive`]).
    keep_alive: AtomicU32,
    pilot: pilot::Told,
    /// Channels of the stream; 0 before there is one.
    stream_channels: AtomicU32,
}

/// A device resolved and its stream config chosen, not opened yet.
struct Prepared {
    device: Device,
    config: StreamConfig,
    format: SampleFormat,
    info: OutputInfo,
    listing: HeldDevice,
    /// Id of the device.
    id: String,
}

/// A playing stream.
struct Up {
    /// Held only to keep it playing.
    stream: Option<cpal::Stream>,
    /// Its place on the ASIO driver.
    asio: Option<u64>,
    watch: Watch,
    _held: Held,
    /// Id of the device it plays on.
    device: String,
}

impl Drop for Up {
    fn drop(&mut self) {
        let gate = self.asio.map(|key| {
            let gate = asio::Gate::for_closing();
            gate.remove_output(key);
            gate
        });
        self.stream.take();
        drop(gate);
    }
}

enum Link {
    Up(Up),
    /// The mixer runs silently; the device is tried again at `retry`.
    Down {
        null: NullThread,
        reason: u8,
        retry: Instant,
    },
    /// The mixer has not come back from a stream yet: some hosts drop the
    /// callback (and the mixer with it) only after the stream is gone.
    Gone {
        reason: u8,
    },
}

impl AudioOutput {
    /// Opens the device and starts the stream with a fresh engine; returns
    /// the output and the engine's controller. Waits for a driver that hangs
    /// only so long, and then no more until it is back (module `patience`).
    pub fn open(spec: &OutputSpec, max_voices: usize) -> Result<(Self, Controller), AudioError> {
        realtime::keep_full_speed();
        com::ready();
        let pilot = pilot::Told::of(Waits::of_this_thread());
        let shared = Arc::new(Shared { pilot, ..Shared::default() });
        let thread_shared = shared.clone();
        let (supervisor, (info, controller)) =
            Supervisor::start(spec, patience::LIMIT, move |spec, ready, stop| {
                supervise(spec, max_voices, thread_shared, ready, stop);
            })?;
        let fixed_channels = spec.channels.is_some();
        Ok((Self { _backend: Backend::Device(supervisor), info, shared, fixed_channels }, controller))
    }

    /// The device `open` would use and how many channels it takes. Slow on
    /// ALSA (lists the cards), so only call when the device changes.
    pub fn probe(spec: &OutputSpec) -> Result<DeviceProbe, AudioError> {
        com::ready();
        patience::ask(spec, patience::LIMIT, |spec| {
            let _gate = asio_gate(spec);
            let (host, device) = resolve(spec)?;
            Ok(DeviceProbe { name: describe(&device).0, max_channels: capacity(&host, &device) })
        })
    }

    /// A silent output that consumes audio in real time, so cues run and end
    /// as usual. Used when no device can be opened.
    pub fn null(sample_rate: u32, channels: u16, max_voices: usize) -> (Self, Controller) {
        let (controller, mixer) = jq_engine::engine(EngineConfig {
            max_voices,
            ..EngineConfig::measured(sample_rate, channels as usize)
        });
        let lent = Lent { mixer: Some(mixer), home: Home::default() };
        let info = OutputInfo {
            host: "-".into(),
            device: SILENT_DEVICE.into(),
            device_id: String::new(),
            device_detail: SILENT_DEVICE.into(),
            sample_rate,
            channels,
            max_channels: None,
            sample_format: "F32".into(),
            buffer_frames: None,
        };
        let backend = Backend::Null(NullThread::start(lent, sample_rate, channels));
        (Self { _backend: backend, info, shared: Arc::default(), fixed_channels: true }, controller)
    }

    /// Plays into `sink`, which gets the interleaved samples of each callback, as fast as a device would take them, which
    /// could be opened with `max_channels`. For tests, which then need no device; the callback is that of a device.
    #[cfg(any(test, feature = "sim"))]
    pub fn into_sink(
        sample_rate: u32,
        channels: u16,
        max_channels: u16,
        max_voices: usize,
        sink: impl FnMut(&[f32]) + Send + 'static,
    ) -> (Self, Controller) {
        let (controller, mixer) = jq_engine::engine(EngineConfig {
            max_voices,
            ..EngineConfig::measured(sample_rate, channels as usize)
        });
        let lent = Lent { mixer: Some(mixer), home: Home::default() };
        let info = OutputInfo {
            host: "sink".into(),
            device: "sink".into(),
            sample_rate,
            channels,
            max_channels: Some(max_channels),
            ..OutputInfo::default()
        };
        let pilot = pilot::Told::of(Waits::of_this_thread());
        let shared = Arc::new(Shared { pilot, ..Shared::default() });
        let player = stream::Player::new(lent, shared.clone(), channels, sample_rate);
        let backend = Backend::Null(NullThread::start_into(player, sample_rate, channels, sink));
        (Self { _backend: backend, info, shared, fixed_channels: false }, controller)
    }

    pub fn info(&self) -> &OutputInfo {
        &self.info
    }

    /// Frames per callback as the device runs it; `None` before the first
    /// callback (and for the null output).
    pub fn callback_frames(&self) -> Option<u32> {
        Some(self.shared.callback_frames.load(Ordering::Relaxed)).filter(|&f| f > 0)
    }

    /// Counts up with every callback of the device: it stands still while that does, or none is open. Of the silent
    /// output always 0.
    pub fn callbacks(&self) -> u32 {
        self.shared.callbacks.load(Ordering::Relaxed)
    }

    /// How long after a callback its last frame is heard; `None` if the device does not say, or there is none.
    pub fn latency(&self) -> Option<Duration> {
        let micros = self.shared.latency.load(Ordering::Relaxed);
        (micros > 0).then(|| Duration::from_micros(micros.into()))
    }

    /// Mixes inaudible noise with a peak of `level_db` dBFS into the stream
    /// from now on; `None` stops it. Some devices, notebook speakers above
    /// all, power down after a few seconds of near silence and cut off the
    /// start of the next sound while they wake up; the noise keeps them on.
    pub fn set_keep_alive(&self, level_db: Option<f64>) {
        let peak = level_db.map_or(0.0, |db| 10f64.powf(db / 20.0).min(1.0) as f32);
        self.shared.keep_alive.store(peak.to_bits(), Ordering::Relaxed);
    }

    /// Plays this pilot tone from now on, fading over to it; `None`: none. Nothing else is heard on its channel.
    pub fn set_tone(&self, tone: Option<ToneOut>) {
        self.shared.pilot.set(tone);
    }

    /// The show thread moves. Without this for [`HANGS`] ([`HANGS_WAITING`] while that waits for a driver) the pilot tone
    /// stops until it does again.
    pub fn give_sign(&self) {
        self.shared.pilot.give_sign();
    }

    /// Whether the pilot tone goes out by the last callback.
    pub fn plays_tone(&self) -> bool {
        self.shared.pilot.sounds()
    }

    /// Whether the callback has stopped the pilot tone because no sign came for too long, until one does.
    pub fn tone_hangs(&self) -> bool {
        self.shared.pilot.hangs()
    }

    /// Channels the device is open with, which may be fewer than the engine's; `None` before it is.
    pub fn stream_channels(&self) -> Option<usize> {
        Some(self.shared.stream_channels.load(Ordering::Relaxed) as usize).filter(|&channels| channels > 0)
    }

    /// Takes the device the output opened again since the last call (the
    /// system default may have changed meanwhile); returns whether `info`
    /// changed. Call before [`Self::lost`], so a device back is named right.
    pub fn refresh(&mut self) -> bool {
        let reopened = self.shared.reopened.lock().ok().and_then(|mut r| r.take());
        match reopened {
            Some(info) if info != self.info => {
                self.info = info;
                true
            }
            _ => false,
        }
    }

    /// Why the device is lost while the output runs silently and tries to
    /// open it again; `None` while it plays.
    pub fn lost(&self) -> Option<Detail> {
        self.shared.lost.lock().ok()?.clone()
    }

    /// True if the routing now needs more channels than the stream has and
    /// opening it again would provide them.
    pub fn needs_channels(&self, min_channels: u16) -> bool {
        !self.fixed_channels
            && min_channels > self.info.channels
            && self.info.max_channels.is_none_or(|max| min_channels <= max)
    }

    /// Stream errors (xruns, device lost) since the last call.
    pub fn take_errors(&self) -> Vec<Detail> {
        let mut errors = self.shared.errors.lock().map(|mut e| std::mem::take(&mut *e)).unwrap_or_default();
        self.shared.error_count.store(0, Ordering::Relaxed);
        let xruns = self.shared.xruns.swap(0, Ordering::Relaxed);
        if xruns > 0 {
            errors.push(Detail::AudioXruns { count: xruns });
        }
        errors
    }
}

/// The supervisor thread: opens the stream, reports back through `ready`,
/// then watches it until `stop` is dropped.
fn supervise(
    spec: OutputSpec,
    max_voices: usize,
    shared: Arc<Shared>,
    ready: SyncSender<Result<(OutputInfo, Controller), AudioError>>,
    stop: Receiver<()>,
) {
    // Before the device is resolved, so a change meanwhile is followed.
    let changes_at_open = com::default_changes();
    let _claim = spec.is_asio().then(asio::Claim::new);
    let gate = asio_gate(&spec);
    let opened = prepare(&spec).and_then(|prepared| {
        let config = &prepared.config;
        let (controller, mixer) = jq_engine::engine(EngineConfig {
            max_voices,
            ..EngineConfig::measured(config.sample_rate, prepared.info.channels as usize)
        });
        let home = Home::default();
        let lent = Lent { mixer: Some(mixer), home: home.clone() };
        let up = start(&prepared, lent, &shared, spec.asio_inputs, gate.as_ref())?;
        Ok((prepared.info, config.channels, controller, home, up))
    });
    drop(gate);
    let (info, stream_channels, home, up) = match opened {
        Ok((info, stream_channels, controller, home, up)) => {
            if ready.send(Ok((info.clone(), controller))).is_err() {
                return;
            }
            (info, stream_channels, home, up)
        }
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    // Without a device set, WASAPI opens the system default as the device it
    // is (see `concrete_default`), so the output follows the default itself.
    let follow = spec.device.is_none() && info.host == "WASAPI";
    // Default changes taken so far; one seen is followed until it worked,
    // tried again at `next_follow` if the new device does not open yet.
    let mut changes_seen = changes_at_open;
    let mut next_follow = Instant::now();
    // The engine keeps its sample rate and channels, so the stream must too.
    // So does the host, unless the device's id brings it along (also one that
    // `hosts` leaves out, and that could then not be picked by its name).
    let host_by_id = spec.device.as_deref().and_then(host_of).is_some();
    let pinned = OutputSpec {
        host: spec.host.clone().or_else(|| (!host_by_id).then(|| info.host.clone())),
        channels: Some(stream_channels),
        sample_rate: Some(info.sample_rate),
        ..spec
    };
    // The mixer goes to the null thread; with a failed attempt to open the
    // device again, the reason says why.
    let fall_back = |reason: u8, attempt: Option<AudioError>| {
        let text = failure_detail(reason);
        let Some(lent) = Lent::take(&home) else {
            set_lost(&shared, Some(Detail::AudioLostRecovering { reason: Box::new(text) }));
            return Link::Gone { reason };
        };
        set_lost(
            &shared,
            Some(match attempt {
                Some(e) => {
                    Detail::AudioLostLastAttempt { reason: Box::new(text), error: Box::new(e.detail()) }
                }
                None => text,
            }),
        );
        let null = NullThread::start(lent, info.sample_rate, info.channels);
        Link::Down { null, reason, retry: Instant::now() + RETRY_INTERVAL }
    };
    // Plays the mixer on the prepared device; `reason` says why if it fails.
    let reopen = |prepared: Prepared, reason: u8, gate: Option<&asio::Gate>| match Lent::take(&home)
        .map(|lent| start(&prepared, lent, &shared, pinned.asio_inputs, gate))
    {
        Some(Ok(up)) => {
            // Before the device counts as back, so whoever sees it back
            // also sees which device that is.
            if let Ok(mut reopened) = shared.reopened.lock() {
                *reopened = Some(prepared.info);
            }
            set_lost(&shared, None);
            Link::Up(up)
        }
        // A failed start drops the lent mixer, so it is home again.
        Some(Err(e)) => fall_back(reason, Some(e)),
        None => fall_back(reason, None),
    };
    let mut link = Link::Up(up);
    while let Err(RecvTimeoutError::Timeout) = stop.recv_timeout(CHECK_INTERVAL) {
        let now = Instant::now();
        link = match link {
            Link::Up(mut up) => match up.watch.failure(now) {
                // The system default moved to another device: over to it,
                // prepared first, so the old one plays until then.
                None if follow && com::default_changes() != changes_seen && now >= next_follow => {
                    let changes = com::default_changes();
                    match prepare(&pinned) {
                        Ok(prepared) if prepared.id != up.device => {
                            changes_seen = changes;
                            drop(up);
                            reopen(prepared, DEFAULT_CHANGED, None)
                        }
                        // Back on the device it plays on.
                        Ok(_) => {
                            changes_seen = changes;
                            Link::Up(up)
                        }
                        Err(_) => {
                            next_follow = now + RETRY_INTERVAL;
                            Link::Up(up)
                        }
                    }
                }
                None => Link::Up(up),
                Some(reason) => {
                    drop(up);
                    fall_back(reason, None)
                }
            },
            // Resolve first, so the mixer stays on the null thread while the
            // device is absent.
            Link::Down { null, reason, retry } if now >= retry => {
                let gate = asio_gate(&pinned);
                match prepare(&pinned) {
                    Err(_) => Link::Down { null, reason, retry: now + RETRY_INTERVAL },
                    Ok(prepared) => {
                        drop(null);
                        reopen(prepared, reason, gate.as_ref())
                    }
                }
            }
            Link::Gone { reason } => fall_back(reason, None),
            link => link,
        };
    }
}

fn set_lost(shared: &Shared, reason: Option<Detail>) {
    if reason.is_some() {
        shared.latency.store(0, Ordering::Relaxed);
        shared.pilot.over();
    }
    if let Ok(mut lost) = shared.lost.lock() {
        *lost = reason;
    }
}

/// Resolves the device and chooses the stream config.
fn prepare(spec: &OutputSpec) -> Result<Prepared, AudioError> {
    let (host, device) = resolve(spec)?;
    let default = device.default_output_config()?;
    let format = default.sample_format();
    if !matches!(
        format,
        SampleFormat::F32 | SampleFormat::I16 | SampleFormat::I24 | SampleFormat::I32 | SampleFormat::U16
    ) {
        return Err(AudioError::UnsupportedFormat(format!("{format:?}")));
    }
    let max_channels = capacity(&host, &device);
    let is_alsa = host.id().name() == "ALSA";
    let config = StreamConfig {
        channels: spec.channels.unwrap_or_else(|| {
            stream_channels(&host, &device, default.channels(), spec.min_channels, max_channels)
        }),
        sample_rate: spec.sample_rate.unwrap_or(default.sample_rate()),
        buffer_size: match spec.buffer_frames {
            // The JACK server sets the size for all clients; cpal refuses
            // any other, which would leave the show without a device.
            Some(_) if host.id().name() == "JACK" => BufferSize::Default,
            frames if is_alsa => BufferSize::Fixed(possible_frames(
                frames.unwrap_or(DEFAULT_BUFFER_FRAMES),
                default.buffer_size(),
            )),
            Some(frames) => BufferSize::Fixed(frames),
            None if host.id().name() == "PulseAudio" => BufferSize::Fixed(DEFAULT_BUFFER_FRAMES),
            None => BufferSize::Default,
        },
    };
    // The callback splits the device buffer into frames of this many channels.
    if config.channels == 0 {
        return Err(AudioError::Channels);
    }
    // The engine needs a stereo pair at least; a mono device gets the mix of both.
    let engine_channels = config.channels.max(MIN_ENGINE_CHANNELS);
    let (name, description) = describe(&device);
    let id = device_id(&device);
    let info = OutputInfo {
        host: host.id().name().to_string(),
        device: name,
        device_id: id.clone(),
        device_detail: description,
        sample_rate: config.sample_rate,
        channels: engine_channels,
        max_channels,
        sample_format: format!("{format:?}"),
        buffer_frames: match config.buffer_size {
            BufferSize::Fixed(frames) => Some(frames),
            BufferSize::Default => None,
        },
    };
    let listing = if info.host == "ASIO" {
        HeldDevice::of(&host, &device)
    } else {
        HeldDevice { output: Some(device_info(&device, max_channels)), input: None }
    };
    Ok(Prepared { device, config, format, info, listing, id })
}

/// The nearest to `frames` that the device can do now. On some cards (USB interfaces) all streams have the same size, so
/// one that an input already runs at is the only one, and any other would leave the show without its output.
fn possible_frames(frames: u32, supported: &SupportedBufferSize) -> u32 {
    match *supported {
        SupportedBufferSize::Range { min, max } if min <= max => frames.clamp(min, max),
        _ => frames,
    }
}

/// To be held from before an output's device is looked for until it runs: with a capture's driver loaded, neither would
/// work.
fn asio_gate(spec: &OutputSpec) -> Option<asio::Gate> {
    spec.is_asio().then(asio::Gate::for_output)
}

/// Has the ASIO driver run with its inputs. The stream is only needed until the output is built: cpal keeps the inputs
/// of a closed one for as long as the driver is loaded, and a capture then finds them there.
fn open_asio_inputs(prepared: &Prepared) -> Option<cpal::Stream> {
    let inputs = prepared.device.default_input_config().ok()?;
    let config = StreamConfig { channels: inputs.channels(), ..prepared.config };
    let unused = |_: &cpal::Data, _: &cpal::InputCallbackInfo| {};
    prepared.device.build_input_stream_raw(config, inputs.sample_format(), unused, |_| {}, None).ok()
}

/// Builds and plays the stream with the lent mixer, on ASIO with the driver's
/// inputs if they are wanted, work and interrupt no other output. On failure the mixer is home again.
fn start(
    prepared: &Prepared,
    lent: Lent,
    shared: &Arc<Shared>,
    asio_inputs: bool,
    gate: Option<&asio::Gate>,
) -> Result<Up, AudioError> {
    let inputs = gate.filter(|gate| asio_inputs && gate.is_first()).and_then(|_| open_asio_inputs(prepared));
    if inputs.is_some() {
        let home = lent.home.clone();
        match play(prepared, lent, shared) {
            Ok((stream, watch)) => return Ok(up(prepared, stream, watch, gate, true)),
            Err(e) => {
                // Better without inputs than not at all.
                drop(inputs);
                let lent = Lent::take(&home).ok_or(e)?;
                let (stream, watch) = play(prepared, lent, shared)?;
                return Ok(up(prepared, stream, watch, gate, false));
            }
        }
    }
    let (stream, watch) = play(prepared, lent, shared)?;
    Ok(up(prepared, stream, watch, gate, false))
}

fn up(
    prepared: &Prepared,
    stream: cpal::Stream,
    watch: Watch,
    gate: Option<&asio::Gate>,
    inputs: bool,
) -> Up {
    let asio = gate.map(|gate| gate.add_output(&prepared.device, prepared.config.sample_rate, inputs));
    let held = Held::new(prepared.listing.clone());
    Up { stream: Some(stream), asio, watch, _held: held, device: prepared.id.clone() }
}

fn play(prepared: &Prepared, lent: Lent, shared: &Arc<Shared>) -> Result<(cpal::Stream, Watch), AudioError> {
    let Prepared { device, config, .. } = prepared;
    let pulse = Arc::new(Pulse::default());
    let (shared, p) = (shared.clone(), pulse.clone());
    // ASIO drivers run their callback threads themselves.
    let pro_audio = prepared.info.host == "WASAPI" || cfg!(target_os = "linux");
    let stream = match prepared.format {
        SampleFormat::F32 => build_stream::<f32>(device, config, lent, shared, p, pro_audio)?,
        SampleFormat::I16 => build_stream::<i16>(device, config, lent, shared, p, pro_audio)?,
        SampleFormat::I24 => build_stream::<I24>(device, config, lent, shared, p, pro_audio)?,
        SampleFormat::I32 => build_stream::<i32>(device, config, lent, shared, p, pro_audio)?,
        SampleFormat::U16 => build_stream::<u16>(device, config, lent, shared, p, pro_audio)?,
        f => return Err(AudioError::UnsupportedFormat(format!("{f:?}"))),
    };
    stream.play()?;
    Ok((stream, Watch::new(pulse, Instant::now())))
}

/// Host and device as the spec names them; a device id ("jack:…") brings its
/// host along when none is set.
fn resolve(spec: &OutputSpec) -> Result<(Host, Device), AudioError> {
    let host = host_for(spec.host.as_deref(), spec.device.as_deref())?;
    let device = pick_device(&host, spec.device.as_deref())?;
    Ok((host, device))
}

/// Channels to open when none are set: the default, or enough for the
/// routing if the device takes that many. PipeWire maps any count onto the
/// sink; elsewhere the smallest supported count that fits is used.
fn stream_channels(host: &Host, device: &Device, default: u16, needed: u16, max: Option<u16>) -> u16 {
    if needed <= default || max.is_some_and(|max| needed > max) {
        return default;
    }
    if host.id().name() == "PipeWire" {
        return needed;
    }
    device
        .supported_output_configs()
        .ok()
        .and_then(|configs| configs.map(|c| c.channels()).filter(|&c| c >= needed).min())
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_buffer_is_one_the_device_can_do_now() {
        let range = |min, max| SupportedBufferSize::Range { min, max };
        assert_eq!(possible_frames(1024, &range(16, 4096)), 1024);
        assert_eq!(possible_frames(8192, &range(16, 4096)), 4096);
        // An input runs on the card.
        assert_eq!(possible_frames(1024, &range(480, 480)), 480);
        assert_eq!(possible_frames(128, &range(480, 480)), 480);
        assert_eq!(possible_frames(256, &range(2, 1)), 256);
        assert_eq!(possible_frames(256, &SupportedBufferSize::Unknown), 256);
    }

    #[test]
    fn refresh_takes_the_device_opened_again() {
        let (mut output, _controller) = AudioOutput::null(48_000, 2, 4);
        assert!(!output.refresh());
        let other = OutputInfo { device: "Headset".into(), ..output.info().clone() };
        *output.shared.reopened.lock().unwrap() = Some(other.clone());
        assert!(output.refresh());
        assert_eq!(output.info(), &other);
        // Taken once; the same device again changes nothing.
        assert!(!output.refresh());
        *output.shared.reopened.lock().unwrap() = Some(other);
        assert!(!output.refresh());
    }

    #[test]
    fn an_output_is_known_by_its_id() {
        let is_on = |own: &str, of_program: &str, is_default| {
            let info = OutputInfo { device_id: own.into(), ..OutputInfo::default() };
            info.is_on(&ProgramOutput { name: String::new(), id: of_program.into(), is_default })
        };
        assert!(is_on("wasapi:{a}", "wasapi:{a}", false) && !is_on("wasapi:{a}", "wasapi:{b}", true));
        assert!(!is_on("asio:Desk", "wasapi:{a}", false) && !is_on("", "wasapi:{a}", true));
        assert!(is_on("pipewire:output_default", "pipewire:desk", true));
        assert!(!is_on("pipewire:output_default", "pipewire:desk", false));
        assert!(is_on("pulseaudio:desk", "pipewire:desk", false));
        assert!(!is_on("pulseaudio:desk", "pipewire:headset", true));
        assert_eq!(AudioOutput::null(48_000, 2, 1).0.info().device_id, "");
    }

    #[test]
    fn keep_alive_level_is_set_in_dbfs() {
        let shared = Arc::new(Shared::default());
        let output = AudioOutput {
            _backend: Backend::Null(NullThread { stop: Arc::default(), handle: None }),
            info: AudioOutput::null(48_000, 2, 1).0.info,
            shared: shared.clone(),
            fixed_channels: true,
        };
        let peak = || f32::from_bits(shared.keep_alive.load(Ordering::Relaxed));
        assert_eq!(peak(), 0.0);
        output.set_keep_alive(Some(-80.0));
        assert!((peak() - 1e-4).abs() < 1e-9, "{}", peak());
        output.set_keep_alive(None);
        assert_eq!(peak(), 0.0);
    }
}
