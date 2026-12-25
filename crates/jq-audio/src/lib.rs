//! Audio devices. An [`AudioOutput`] opens a cpal stream and runs the engine's mixer in it; a [`Capture`] takes in what
//! an input delivers, for the engine's live inputs.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, DeviceDirection, DeviceId, FromSample, Host, HostId, I24, SampleFormat, SizedSample,
    StreamConfig, SupportedBufferSize,
};
use jq_engine::{Controller, EngineConfig, Mixer};
use jq_i18n::Detail;
use serde::Serialize;

mod asio;
mod capture;
mod com;
#[cfg(target_os = "linux")]
mod pipewire_default;
mod realtime;

pub use capture::{
    Capture, CaptureInfo, CaptureSource, CaptureSpec, CaptureState, CaptureStatus, Channels, DirectSound,
    InputDevice, InputDeviceInfo, ProgramInfo, ProgramOutput, RouteId, list_input_devices, list_programs,
    release_programs,
};

/// Largest callback buffer the scratch space is sized for (frames).
const MAX_CALLBACK_FRAMES: usize = 8192;
/// Channels the engine runs with at least (previews play on a stereo pair, and so does a bus unless routed otherwise).
const MIN_ENGINE_CHANNELS: u16 = 2;
/// Stream errors kept for display.
const MAX_ERRORS: usize = 32;
/// Callback buffer for ALSA and PulseAudio when none is set (frames, ~21 ms
/// at 48 kHz; cpal double-buffers it). Left to them, PulseAudio queues about
/// 2 s, and ALSA takes the card's largest buffer, which some cannot allocate
/// ("Out of memory" from `snd_pcm_hw_params`, e.g. 4 MB on a CA0132).
const DEFAULT_BUFFER_FRAMES: u32 = 1024;
/// How often the supervisor looks at the stream.
const CHECK_INTERVAL: Duration = Duration::from_millis(50);
/// A stream whose callback has not run for this long counts as lost (the
/// largest callback buffer lasts under 200 ms).
const STALL: Duration = Duration::from_secs(1);
/// A stream that has not called back at all after this long never will.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// Pause between attempts to open a lost device again.
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// The contents of `mutex`, also after a thread has panicked with it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
pub enum AudioError {
    HostUnavailable {
        name: String,
        available: String,
    },
    NoDefaultDevice,
    DeviceNotFound(String),
    UnsupportedFormat(String),
    Cpal(cpal::Error),
    Stopped,
    Channels,
    NoDefaultInput,
    InputNotFound(String),
    /// The system lets the program have no audio inputs.
    InputDenied,
    /// The output's ASIO driver runs without its inputs, see [`OutputSpec::asio_inputs`].
    AsioInputsClosed,
    /// Another ASIO driver is loaded; there can be only one.
    AsioOtherDriver(String),
    /// The output's ASIO driver is not running, and has precedence.
    AsioOutputDown,
    /// What programs play cannot be captured on this system.
    NoProgramCapture,
    /// This Windows is too old for it.
    ProgramCaptureTooOld,
    ProgramNotRunning(String),
    /// It is this program itself.
    ProgramOwn,
    /// It has started this program, which would be captured with it.
    ProgramParent(String),
    /// The system refuses, and why.
    ProgramCapture(String),
}

impl AudioError {
    /// For the UI, which words it.
    pub fn detail(&self) -> Detail {
        match self {
            Self::HostUnavailable { name, available } => {
                Detail::AudioHostUnavailable { name: name.clone(), available: available.clone() }
            }
            Self::NoDefaultDevice => Detail::AudioNoDefaultDevice,
            Self::DeviceNotFound(name) => Detail::AudioDeviceNotFound { name: name.clone() },
            Self::UnsupportedFormat(format) => Detail::AudioUnsupportedFormat { format: format.clone() },
            Self::Cpal(e) => Detail::AudioCpal { error: e.to_string() },
            Self::Stopped => Detail::AudioStopped,
            Self::Channels => Detail::AudioChannels,
            Self::NoDefaultInput => Detail::AudioNoDefaultInput,
            Self::InputNotFound(name) => Detail::AudioInputNotFound { name: name.clone() },
            Self::InputDenied => Detail::AudioInputDenied,
            Self::AsioInputsClosed => Detail::AudioAsioInputsClosed,
            Self::AsioOtherDriver(name) => Detail::AudioAsioOtherDriver { name: name.clone() },
            Self::AsioOutputDown => Detail::AudioAsioOutputDown,
            Self::NoProgramCapture => Detail::AudioNoProgramCapture,
            Self::ProgramCaptureTooOld => Detail::AudioProgramCaptureTooOld,
            Self::ProgramNotRunning(name) => Detail::AudioProgramNotRunning { name: name.clone() },
            Self::ProgramOwn => Detail::AudioProgramOwn,
            Self::ProgramParent(name) => Detail::AudioProgramParent { name: name.clone() },
            Self::ProgramCapture(error) => Detail::AudioProgramCapture { error: error.clone() },
        }
    }
}

/// For logs; the UI words [`AudioError::detail`].
impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.detail())
    }
}

impl std::error::Error for AudioError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cpal(e) => Some(e),
            _ => None,
        }
    }
}

impl From<cpal::Error> for AudioError {
    fn from(e: cpal::Error) -> Self {
        Self::Cpal(e)
    }
}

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
    /// Runs an ASIO driver with its inputs, so that a [`Capture`] can join it: later that would interrupt the output.
    /// Not without need, as some drivers then open the system's microphone.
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
    /// The device's id ([`DeviceInfo::id`]); empty for the silent output.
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

/// The name (and description) of a device the program names itself; the UI
/// words it. The silent output stands in when no device can be opened.
pub const SILENT_DEVICE: &str = "@silent";
/// PipeWire's default output, which follows the system setting.
pub const DEFAULT_DEVICE: &str = "@default";

#[derive(Clone, Debug, PartialEq)]
pub struct DefaultConfig {
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    /// Short name for display.
    pub name: String,
    /// Full description (manufacturer, type, connection).
    pub description: String,
    /// Default config, if the device can be opened for output.
    pub default_config: Option<DefaultConfig>,
    /// Most channels the device takes; `None` if it cannot tell.
    pub max_channels: Option<u16>,
    /// Smallest and largest callback buffer in frames, if the host tells.
    pub buffer_range: Option<(u32, u32)>,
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
    /// [`MAX_ERRORS`] are formatted (which allocates) and listed.
    error_count: AtomicU32,
    /// Why the device is lost, while it is.
    lost: Mutex<Option<Detail>>,
    /// The device as last opened again, until [`AudioOutput::refresh`]
    /// takes it: the system default may now be another one.
    reopened: Mutex<Option<OutputInfo>>,
    /// Frames of the last callback; 0 before the first.
    callback_frames: AtomicU32,
    /// Peak of the keep-alive noise, linear, as `f32` bits; 0 = off (see
    /// [`AudioOutput::set_keep_alive`]).
    keep_alive: AtomicU32,
}

/// White noise for the keep-alive signal: xorshift, no allocation, cheap
/// enough for every sample of the audio thread.
struct Noise(u32);

impl Default for Noise {
    fn default() -> Self {
        Self(0x9E37_79B9)
    }
}

impl Noise {
    /// Uniform in ±1.
    fn sample(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        // The top 24 bits as a fraction in [0, 1), then centred.
        (x >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
    }
}

/// The mixer, wherever it runs: a stream callback or the null thread lends
/// it, and dropping them (with the stream or thread) puts it back home.
type Home = Arc<Mutex<Option<Mixer>>>;

struct Lent {
    mixer: Option<Mixer>,
    home: Home,
}

impl Lent {
    fn take(home: &Home) -> Option<Self> {
        let mixer = lock(home).take()?;
        Some(Self { mixer: Some(mixer), home: home.clone() })
    }

    fn process(&mut self, out: &mut [f32]) {
        if let Some(mixer) = &mut self.mixer {
            mixer.process(out);
        }
    }
}

impl Drop for Lent {
    // Runs when the stream is torn down, never inside a callback.
    fn drop(&mut self) {
        if let Some(mixer) = self.mixer.take() {
            *lock(&self.home) = Some(mixer);
        }
    }
}

/// What a stream's callbacks tell the supervisor; atomics only.
#[derive(Default)]
struct Pulse {
    /// Data callbacks so far.
    beats: AtomicU64,
    /// Fatal error seen, see [`failure_code`]; 0 while fine.
    failure: AtomicU8,
}

/// Codes beyond those of [`failure_code`]: the system's default device is another one now, ...
const DEFAULT_CHANGED: u8 = 4;
/// ... the system denies access to an input (see [`is_denied`]), ...
const INPUT_DENIED: u8 = 5;
/// ... an output needs the ASIO driver a capture is on.
const TAKEN_BACK: u8 = 6;

/// Errors after which a stream plays no more and must be built again.
fn failure_code(kind: cpal::ErrorKind) -> u8 {
    match kind {
        cpal::ErrorKind::DeviceNotAvailable => 1,
        cpal::ErrorKind::StreamInvalidated => 2,
        cpal::ErrorKind::HostUnavailable => 3,
        _ => 0,
    }
}

/// Whether the system denies access, as with the microphone switched off in the privacy settings. For WASAPI cpal has no
/// kind for that, but its text ends with the system's code (E_ACCESSDENIED).
fn is_denied(err: &cpal::Error) -> bool {
    err.kind() == cpal::ErrorKind::PermissionDenied
        || (cfg!(windows) && err.to_string().contains("(os error -2147024891)"))
}

fn failure_detail(code: u8) -> Detail {
    match code {
        1 => Detail::AudioDeviceGone,
        2 => Detail::AudioStreamInvalidated,
        3 => Detail::AudioHostLost,
        DEFAULT_CHANGED => Detail::AudioDefaultChanged,
        INPUT_DENIED => Detail::AudioInputDenied,
        _ => Detail::AudioNoData,
    }
}

/// Handle of the supervisor thread; dropping it stops the thread and the
/// stream with it.
struct Supervisor {
    stop: Option<Sender<()>>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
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

/// A device that is open, as the lists show it.
#[derive(Clone, Debug, Default)]
struct HeldDevice {
    output: Option<DeviceInfo>,
    input: Option<InputDeviceInfo>,
}

impl HeldDevice {
    /// Both sides, for a host that may leave it out of its lists.
    fn of(host: &Host, device: &Device) -> Self {
        let output = device_info(device, capacity(host, device));
        Self {
            output: output.default_config.is_some().then_some(output),
            input: capture::held_input(host, device),
        }
    }
}

/// Devices our streams have open. ASIO loads one driver at a time, so while
/// a stream holds one, cpal cannot list it reliably (it stops at the first
/// other driver it fails to load); [`list_devices`] and [`list_input_devices`]
/// add them from here.
static HELD: Mutex<Vec<(u64, HeldDevice)>> = Mutex::new(Vec::new());

/// Keeps a device in [`HELD`] while its stream lives.
struct Held(u64);

impl Held {
    fn new(device: HeldDevice) -> Self {
        static KEYS: AtomicU64 = AtomicU64::new(0);
        let key = KEYS.fetch_add(1, Ordering::Relaxed);
        lock(&HELD).push((key, device));
        Self(key)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        lock(&HELD).retain(|(key, _)| *key != self.0);
    }
}

/// What the supervisor last saw of a stream.
struct Watch {
    pulse: Arc<Pulse>,
    beats: u64,
    since: Instant,
}

impl Watch {
    fn new(pulse: Arc<Pulse>, now: Instant) -> Self {
        Self { pulse, beats: 0, since: now }
    }

    /// Why the stream no longer plays, if it does not. Stalled callbacks
    /// count once it has played; before that, as some devices take long to
    /// start, only after [`START_TIMEOUT`]. The answer is a [`failure_code`].
    fn failure(&mut self, now: Instant) -> Option<u8> {
        let code = self.pulse.failure.load(Ordering::Relaxed);
        if code != 0 {
            return Some(code);
        }
        let beats = self.pulse.beats.load(Ordering::Relaxed);
        let limit = if beats > 0 { STALL } else { START_TIMEOUT };
        if beats != self.beats {
            (self.beats, self.since) = (beats, now);
        } else if now.duration_since(self.since) > limit {
            return Some(0);
        }
        None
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

/// Longest the null output may fall behind before it gives up catching up.
const MAX_LAG: Duration = Duration::from_millis(100);

/// The deadline after the block that was due at `next`. Short delays are
/// made up for; after a stall (suspend/resume, a stopped process) the clock
/// restarts at `now`, so cues do not race through the time that was lost.
fn pace(next: Instant, now: Instant, block: Duration) -> Instant {
    let next = next + block;
    if now.saturating_duration_since(next) > MAX_LAG { now + block } else { next }
}

/// Runs the mixer at real-time pace into nowhere.
struct NullThread {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl NullThread {
    fn start(mut lent: Lent, sample_rate: u32, channels: u16) -> Self {
        const BLOCK: usize = 480;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::Builder::new()
            .name("jq-null-output".into())
            .spawn(move || {
                let mut buf = vec![0.0f32; BLOCK * channels as usize];
                let block = Duration::from_secs_f64(BLOCK as f64 / sample_rate as f64);
                let mut next = Instant::now();
                while !flag.load(Ordering::Relaxed) {
                    lent.process(&mut buf);
                    next = pace(next, Instant::now(), block);
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                }
            })
            .expect("spawn null output thread");
        Self { stop, handle: Some(handle) }
    }
}

impl Drop for NullThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl AudioOutput {
    /// Opens the device and starts the stream with a fresh engine; returns
    /// the output and the engine's controller.
    pub fn open(spec: &OutputSpec, max_voices: usize) -> Result<(Self, Controller), AudioError> {
        realtime::keep_full_speed();
        com::ready();
        let shared = Arc::new(Shared::default());
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (stop_tx, stop_rx) = mpsc::channel();
        let (spec_owned, thread_shared) = (spec.clone(), shared.clone());
        let handle = std::thread::Builder::new()
            .name("jq-audio-output".into())
            .spawn(move || supervise(spec_owned, max_voices, thread_shared, ready_tx, stop_rx))
            .expect("spawn audio output thread");
        let supervisor = Supervisor { stop: Some(stop_tx), handle: Some(handle) };
        let (info, controller) = ready_rx.recv().unwrap_or(Err(AudioError::Stopped))?;
        let fixed_channels = spec.channels.is_some();
        Ok((Self { _backend: Backend::Device(supervisor), info, shared, fixed_channels }, controller))
    }

    /// The device `open` would use and how many channels it takes. Slow on
    /// ALSA (lists the cards), so only call when the device changes.
    pub fn probe(spec: &OutputSpec) -> Result<DeviceProbe, AudioError> {
        com::ready();
        let _gate = asio_gate(spec);
        let (host, device) = resolve(spec)?;
        Ok(DeviceProbe { name: describe(&device).0, max_channels: capacity(&host, &device) })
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

    pub fn info(&self) -> &OutputInfo {
        &self.info
    }

    /// Frames per callback as the device runs it; `None` before the first
    /// callback (and for the null output).
    pub fn callback_frames(&self) -> Option<u32> {
        Some(self.shared.callback_frames.load(Ordering::Relaxed)).filter(|&f| f > 0)
    }

    /// Mixes inaudible noise with a peak of `level_db` dBFS into the stream
    /// from now on; `None` stops it. Some devices, notebook speakers above
    /// all, power down after a few seconds of near silence and cut off the
    /// start of the next sound while they wake up; the noise keeps them on.
    pub fn set_keep_alive(&self, level_db: Option<f64>) {
        let peak = level_db.map_or(0.0, |db| 10f64.powf(db / 20.0).min(1.0) as f32);
        self.shared.keep_alive.store(peak.to_bits(), Ordering::Relaxed);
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
    let pro_audio = prepared.info.host == "WASAPI";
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

pub fn host_names() -> Vec<String> {
    hosts().iter().map(|h| h.name().to_string()).collect()
}

pub fn default_host_name() -> String {
    cpal::default_host().id().name().to_string()
}

/// cpal's available hosts, without
/// - JACK when no server answers: cpal always reports it, and choosing it
///   then only leads to an empty device list;
/// - PulseAudio next to PipeWire: it is pipewire-pulse then, and cpal gives
///   its streams a fixed surround channel map, so on a card with `aux`
///   channels (pro profiles) the server mixes everything down to 1/2.
fn hosts() -> Vec<HostId> {
    let available = cpal::available_hosts();
    let pipewire = available.iter().any(|h| h.name() == "PipeWire");
    available
        .into_iter()
        .filter(|&id| match id.name() {
            "JACK" => cpal::host_from_id(id).is_ok_and(|h| h.devices().is_ok_and(|mut d| d.next().is_some())),
            "PulseAudio" => !pipewire,
            _ => true,
        })
        .collect()
}

pub fn list_devices(host: Option<&str>) -> Result<Vec<DeviceInfo>, AudioError> {
    com::ready();
    let host = pick_host(host)?;
    let mut devices: Vec<DeviceInfo> = listed_devices(&host)?
        .into_iter()
        .filter(DeviceTrait::supports_output)
        .map(|d| {
            let max_channels = capacity(&host, &d);
            device_info(&d, max_channels)
        })
        .collect();
    add_held(&host, &mut devices, |held| held.output.as_ref(), |info| &info.id);
    Ok(devices)
}

/// Adds the devices of `host` in [`HELD`] that its own list, `listed`, leaves out: those with the `side` listed.
fn add_held<T: Clone>(
    host: &Host,
    listed: &mut Vec<T>,
    side: impl Fn(&HeldDevice) -> Option<&T>,
    id_of: impl Fn(&T) -> &str,
) {
    let held = lock(&HELD);
    for info in held.iter().filter_map(|(_, device)| side(device)) {
        let id = id_of(info);
        let ours = id.parse::<DeviceId>().is_ok_and(|id| id.host() == host.id());
        if ours && !listed.iter().any(|other| id_of(other) == id) {
            listed.push(info.clone());
        }
    }
}

fn device_info(device: &Device, max_channels: Option<u16>) -> DeviceInfo {
    let (name, description) = describe(device);
    let default = device.default_output_config().ok();
    DeviceInfo {
        id: device_id(device),
        name,
        description,
        default_config: default.as_ref().map(|c| DefaultConfig {
            sample_rate: c.sample_rate(),
            channels: c.channels(),
            sample_format: format!("{:?}", c.sample_format()),
        }),
        max_channels,
        buffer_range: default.as_ref().and_then(|c| match *c.buffer_size() {
            SupportedBufferSize::Range { min, max } => Some((min, max)),
            SupportedBufferSize::Unknown => None,
        }),
    }
}

/// The host's devices worth offering, before any of them is opened: probing
/// every ALSA PCM is slow, and alsa-lib prints to stderr for each one that
/// fails (OSS emulation, dmix on a card PipeWire holds, …).
fn listed_devices(host: &Host) -> Result<Vec<Device>, AudioError> {
    let devices: Vec<Device> = host.devices()?.collect();
    if host.id().name() != "ALSA" {
        // Inputs ("JACK Input") claim output configs too. PipeWire lists other
        // apps' playback streams (ours included) as outputs; its sinks are
        // the `Duplex` nodes. Its `*_default` nodes repeat the default device;
        // one that takes a program over would feed the show back in.
        let wanted = if host.id().name() == "PipeWire" {
            |direction| direction == DeviceDirection::Duplex
        } else {
            |direction| direction != DeviceDirection::Input
        };
        return Ok(devices
            .into_iter()
            .filter(|d| d.description().is_ok_and(|desc| wanted(desc.direction())))
            .filter(|d| !device_id(d).ends_with("_default") && !is_program_sink(&device_id(d)))
            .collect());
    }
    Ok(alsa_listed(devices))
}

/// The ALSA PCMs worth offering, see [`alsa_card`].
fn alsa_listed(devices: Vec<Device>) -> Vec<Device> {
    let ids: Vec<String> = devices.iter().map(device_id).collect();
    let named: Vec<String> = devices
        .iter()
        .zip(&ids)
        .filter(|(_, id)| alsa_card(id) == Some(true))
        .map(|(d, _)| describe(d).1)
        .collect();
    devices
        .into_iter()
        .zip(ids)
        .filter(|(d, id)| match alsa_card(id) {
            Some(true) => true,
            // cpal adds `hw:CARD=0,…` next to the hinted `hw:CARD=Name,…`.
            Some(false) => !named.contains(&describe(d).1),
            None => false,
        })
        .map(|(d, _)| d)
        .collect()
}

/// Which ALSA PCMs are listed: each card's devices as `hw:`; `Some(named)`,
/// true if addressed by card id rather than index. `default` is what the UI
/// offers as the default device already; `plughw:`, `dmix:`, `front:`, `surround*:` … only
/// repeat the same hardware through plugins; `pipewire`/`pulse` are better
/// served by their own hosts (through ALSA they mix multichannel streams down
/// and underrun); the rest (rate converters, upmix, OSS, usbstream) are no
/// outputs of their own.
fn alsa_card(id: &str) -> Option<bool> {
    let card = id.strip_prefix("alsa:hw:CARD=")?.split(',').next()?;
    Some(!card.chars().all(|c| c.is_ascii_digit()))
}

/// Whether an id is of the sink that a program taken over plays into.
fn is_program_sink(id: &str) -> bool {
    id.strip_prefix("pipewire:").is_some_and(|name| name.starts_with(capture::OWN_NODES))
}

fn device_id(device: &Device) -> String {
    device.id().map_or_else(|_| "?".into(), |i| i.to_string())
}

/// Short name and full description. cpal's `Display` appends manufacturer,
/// type and connection ("… \[Speaker\] via S/PDIF"), too much for a label.
fn describe(device: &Device) -> (String, String) {
    // PipeWire's default node follows the system default sink.
    if device_id(device) == "pipewire:output_default" {
        return (DEFAULT_DEVICE.into(), DEFAULT_DEVICE.into());
    }
    match device.description() {
        Ok(desc) => (desc.name().to_string(), desc.to_string()),
        Err(_) => ("?".into(), "?".into()),
    }
}

/// A mixed sample in the device's format. Full scale is one step too high
/// for an integer: cpal's I24 would wrap around to the most negative value (a
/// loud click at every clipped peak), so integers stop just below it.
fn device_sample<T: SizedSample + FromSample<f32>>(s: f32) -> T {
    const INT_MAX: f32 = 1.0 - 1.0 / (1 << 23) as f32;
    T::from_sample(if T::FORMAT.is_float() { s } else { s.min(INT_MAX) })
}

fn build_stream<T>(
    device: &Device,
    config: &StreamConfig,
    mut lent: Lent,
    shared: Arc<Shared>,
    pulse: Arc<Pulse>,
    pro_audio: bool,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    // The mixer's channels; more than the stream's only for a mono device,
    // which gets the mean of the first pair.
    let engine_channels = channels.max(MIN_ENGINE_CHANNELS as usize);
    let mut scratch = vec![0.0f32; MAX_CALLBACK_FRAMES * engine_channels];
    let beat = pulse.clone();
    let frames = shared.clone();
    // The callback thread joins MMCSS in its first callback (one system call
    // per stream, before any audio of it is due).
    let mut join_pro_audio = pro_audio;
    let mut noise = Noise::default();
    let stream = device.build_output_stream(
        *config,
        move |data: &mut [T], _| {
            if std::mem::take(&mut join_pro_audio) {
                realtime::join_pro_audio();
            }
            beat.beats.fetch_add(1, Ordering::Relaxed);
            frames.callback_frames.store((data.len() / channels) as u32, Ordering::Relaxed);
            let keep_alive = f32::from_bits(frames.keep_alive.load(Ordering::Relaxed));
            let mut out_sample = |s: f32| {
                let s = if keep_alive > 0.0 { (s + noise.sample() * keep_alive).clamp(-1.0, 1.0) } else { s };
                device_sample(s)
            };
            if engine_channels == channels {
                for out in data.chunks_mut(scratch.len()) {
                    let buf = &mut scratch[..out.len()];
                    lent.process(buf);
                    for (o, s) in out.iter_mut().zip(buf.iter()) {
                        *o = out_sample(*s);
                    }
                }
            } else {
                for out in data.chunks_mut(MAX_CALLBACK_FRAMES) {
                    let buf = &mut scratch[..out.len() * engine_channels];
                    lent.process(buf);
                    for (o, frame) in out.iter_mut().zip(buf.chunks_exact(engine_channels)) {
                        *o = out_sample((frame[0] + frame[1]) * 0.5);
                    }
                }
            }
        },
        move |err: cpal::Error| stream_error(&err, &pulse, &shared),
        None,
    )?;
    Ok(stream)
}

/// A stream's error callback. Never blocks: if the list is busy, the error is
/// dropped. Some hosts call it on the audio thread: xruns (the storm case)
/// are only counted, of the rare other errors the first few between two
/// `take_errors` are formatted. An error that ends the stream is only
/// marked: the device is then reported lost, which would say it twice.
fn stream_error(err: &cpal::Error, pulse: &Pulse, shared: &Shared) {
    let kind = err.kind();
    let code = failure_code(kind);
    if code != 0 {
        pulse.failure.store(code, Ordering::Relaxed);
        return;
    }
    if matches!(kind, cpal::ErrorKind::Xrun) {
        shared.xruns.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if shared.error_count.fetch_add(1, Ordering::Relaxed) >= MAX_ERRORS as u32 {
        return;
    }
    if let Ok(mut e) = shared.errors.try_lock() {
        e.push(Detail::text(err.to_string()));
    }
}

fn pick_host(name: Option<&str>) -> Result<Host, AudioError> {
    let Some(name) = name else { return Ok(cpal::default_host()) };
    let id = hosts().into_iter().find(|h| h.name().eq_ignore_ascii_case(name)).ok_or_else(|| {
        AudioError::HostUnavailable { name: name.into(), available: host_names().join(", ") }
    })?;
    Ok(cpal::host_from_id(id)?)
}

/// Host and device as the spec names them; a device id ("jack:…") brings its
/// host along when none is set.
fn resolve(spec: &OutputSpec) -> Result<(Host, Device), AudioError> {
    let host = host_for(spec.host.as_deref(), spec.device.as_deref())?;
    let device = pick_device(&host, spec.device.as_deref())?;
    Ok((host, device))
}

fn host_for(host: Option<&str>, device: Option<&str>) -> Result<Host, AudioError> {
    match (host, device) {
        (None, Some(device)) => Ok(host_of(device).unwrap_or_else(cpal::default_host)),
        (host, _) => pick_host(host),
    }
}

/// Most channels the device takes, if it tells. PipeWire's default output
/// claims stereo, so the sink it points at is asked instead.
fn capacity(host: &Host, device: &Device) -> Option<u16> {
    #[cfg(not(target_os = "linux"))]
    let _ = host;
    #[cfg(target_os = "linux")]
    if device_id(device) == "pipewire:output_default" {
        let sink = format!("pipewire:{}", pipewire_default::graph().sink?);
        let sink = host.devices().ok()?.find(|d| device_id(d) == sink)?;
        return capacity(host, &sink);
    }
    device.supported_output_configs().ok()?.map(|c| c.channels()).max()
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

/// The host a device id belongs to ("jack:…"), so a device chosen on another
/// host still opens when the host setting is left at the default.
fn host_of(device: &str) -> Option<Host> {
    let id: DeviceId = device.parse().ok()?;
    cpal::host_from_id(id.host()).ok()
}

fn pick_device(host: &Host, wanted: Option<&str>) -> Result<Device, AudioError> {
    let Some(wanted) = wanted else { return default_device(host) };
    if let Some(device) = asio::in_use(wanted) {
        return Ok(device);
    }
    // Any PCM by exact id, so a hand-written one in local.settings still works;
    // a description only among the listed ones, without opening the rest.
    if let Some(device) = host.devices()?.find(|d| device_id(d) == wanted) {
        return Ok(device);
    }
    described(listed_devices(host)?, wanted).ok_or_else(|| AudioError::DeviceNotFound(wanted.into()))
}

/// The first of `devices` whose description contains `wanted`, in any case.
fn described(devices: Vec<Device>, wanted: &str) -> Option<Device> {
    let needle = wanted.to_lowercase();
    devices.into_iter().find(|d| describe(d).1.to_lowercase().contains(&needle))
}

fn default_device(host: &Host) -> Result<Device, AudioError> {
    concrete_default(host, host.default_output_device().ok_or(AudioError::NoDefaultDevice)?)
}

/// The device to open for `default`, the host's default output or input. WASAPI's is the device it is now, not cpal's
/// virtual one: cpal's notification callbacks for that one put threads of
/// Windows' pool into an STA, and once the default has changed, activating
/// it fails with RPC_E_CHANGED_MODE until restart (cpal issue #1402, open in
/// 0.18.2; a process with an MTA, as with the webview, is affected). The
/// concrete device opens the way a chosen one does, and the supervisor
/// follows the default itself (`com::default_changes`, `com::default_input_changes`).
///
/// Workaround: once a cpal release fixes #1402, open the virtual default
/// instead, drop the following in `supervise` and the notification client in
/// `com`, and reopen a default output on `StreamInvalidated` at once.
fn concrete_default(host: &Host, default: Device) -> Result<Device, AudioError> {
    if host.id().name() == "WASAPI" {
        let id = device_id(&default);
        if let Some(device) = host.devices()?.find(|d| device_id(d) == id) {
            return Ok(device);
        }
    }
    Ok(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_device_is_marked_not_listed_as_an_error() {
        let (pulse, shared) = (Pulse::default(), Shared::default());
        stream_error(&cpal::ErrorKind::DeviceNotAvailable.into(), &pulse, &shared);
        assert_eq!(pulse.failure.load(Ordering::Relaxed), 1);
        assert!(shared.errors.lock().unwrap().is_empty());
        // Other errors are listed and end nothing.
        let pulse = Pulse::default();
        stream_error(&cpal::ErrorKind::BackendError.into(), &pulse, &shared);
        assert_eq!(pulse.failure.load(Ordering::Relaxed), 0);
        assert_eq!(shared.errors.lock().unwrap().len(), 1);
    }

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
    fn mixer_comes_home_from_the_null_thread() {
        let (_controller, mixer) = jq_engine::engine(EngineConfig::new(48_000, 2));
        let home = Home::new(Mutex::new(Some(mixer)));
        for _ in 0..2 {
            let lent = Lent::take(&home).expect("mixer at home");
            assert!(Lent::take(&home).is_none());
            drop(NullThread::start(lent, 48_000, 2));
            assert!(home.lock().unwrap().is_some());
        }
    }

    #[test]
    fn null_output_pace_resyncs_after_a_stall() {
        let block = Duration::from_millis(10);
        let t0 = Instant::now();
        // On time and slightly late: the deadline just advances.
        assert_eq!(pace(t0, t0, block), t0 + block);
        assert_eq!(pace(t0, t0 + MAX_LAG / 2, block), t0 + block);
        // After a long stall the clock restarts instead of catching up.
        let now = t0 + Duration::from_secs(30);
        assert_eq!(pace(t0, now, block), now + block);
    }

    #[test]
    fn watch_reports_errors_and_stalls() {
        let t0 = Instant::now();
        let pulse = Arc::new(Pulse::default());
        let mut watch = Watch::new(pulse.clone(), t0);
        // Not started yet: no stall until the start timeout.
        assert_eq!(watch.failure(t0 + STALL * 5), None);
        assert_eq!(Watch::new(pulse.clone(), t0).failure(t0 + START_TIMEOUT * 2), Some(0));
        pulse.beats.store(1, Ordering::Relaxed);
        assert_eq!(watch.failure(t0 + STALL * 5), None);
        assert_eq!(watch.failure(t0 + STALL * 5 + STALL / 2), None);
        assert_eq!(watch.failure(t0 + STALL * 7), Some(0));
        pulse.beats.store(2, Ordering::Relaxed);
        assert_eq!(watch.failure(t0 + STALL * 7), None);

        assert_eq!(failure_code(cpal::ErrorKind::Xrun), 0);
        let code = failure_code(cpal::ErrorKind::StreamInvalidated);
        pulse.failure.store(code, Ordering::Relaxed);
        assert_eq!(watch.failure(t0 + STALL * 7), Some(code));
    }

    #[test]
    fn alsa_listing() {
        assert_eq!(alsa_card("alsa:hw:CARD=AG08,DEV=0"), Some(true));
        assert_eq!(alsa_card("alsa:hw:CARD=0,DEV=3"), Some(false));
        for id in [
            "alsa:default",
            "alsa:pipewire",
            "alsa:pulse",
            "alsa:oss",
            "alsa:lavrate",
            "alsa:jack",
            "alsa:plughw:CARD=AG08,DEV=0",
            "alsa:dmix:CARD=AG08,DEV=0",
            "alsa:front:CARD=Creative,DEV=0",
            "alsa:surround51:CARD=Creative,DEV=0",
            "alsa:usbstream:CARD=AG08",
            "wasapi:hw:CARD=0,DEV=0",
        ] {
            assert_eq!(alsa_card(id), None, "{id}");
        }
    }

    #[test]
    fn keep_alive_noise_is_centred_white_and_never_digital_zero() {
        let mut noise = Noise::default();
        let samples: Vec<f32> = (0..48_000).map(|_| noise.sample()).collect();
        assert!(samples.iter().all(|s| s.abs() <= 1.0));
        let mean = samples.iter().sum::<f32>() / samples.len() as f32;
        assert!(mean.abs() < 0.02, "mean {mean}");
        // Even at −84 dBFS (two steps of 16 bits) it survives a 16-bit
        // output: most samples are not 0, no long stretch of zeros.
        let peak = 2.0 / 32768.0;
        let ints: Vec<i16> =
            samples.iter().map(|&s| <i16 as FromSample<f32>>::from_sample_(s * peak)).collect();
        assert!(ints.iter().filter(|&&i| i != 0).count() > samples.len() / 3);
        assert!(ints.split(|&i| i != 0).map(<[i16]>::len).max().unwrap_or(0) < 20);
        assert!(ints.iter().all(|i| i.abs() <= 2));
    }

    #[test]
    fn full_scale_does_not_wrap_around_in_any_format() {
        assert_eq!((device_sample::<f32>(1.0), device_sample::<f32>(-1.0)), (1.0, -1.0));
        assert_eq!((device_sample::<i16>(1.0), device_sample::<i16>(-1.0)), (i16::MAX, i16::MIN));
        assert_eq!((device_sample::<u16>(1.0), device_sample::<u16>(-1.0)), (u16::MAX, u16::MIN));
        assert!(device_sample::<i32>(1.0) > i32::MAX - 512);
        let i24 = |s| device_sample::<I24>(s).inner();
        assert_eq!((i24(1.0), i24(0.5), i24(-1.0)), ((1 << 23) - 1, 1 << 22, -(1 << 23)));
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
