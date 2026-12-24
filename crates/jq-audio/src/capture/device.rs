//! Audio inputs through cpal.
//!
//! **Packet size**, which decides over the delay, by host:
//! - WASAPI delivers what the device's period is, 10 ms as a rule, whatever is asked for; the size only sets how much the
//!   system keeps for a late thread. That costs no delay, so more is asked for than its default of two periods.
//! - ASIO, JACK, PipeWire: the size belongs to the driver, the server or the graph, shared with the outputs (cpal puts
//!   its PipeWire streams into one group, so a short input would make the output's buffers as short). It stays as it is.
//! - ALSA, PulseAudio: 10 ms are asked for. Left to it, PulseAudio sends seconds at once.
//!
//! **Rate**: the engine's where it is offered, else the device's; WASAPI only offers the one set in the system. An ASIO
//! driver keeps the rate it has, as everyone else would have to follow.

use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, DeviceDirection, FromSample, Host, I24, SampleFormat, SizedSample, StreamConfig,
    SupportedStreamConfig, SupportedStreamConfigRange,
};

use super::{CaptureInfo, Feed, InputDevice, Opened, Source, Wiring};
use crate::{
    AudioError, DEFAULT_BUFFER_FRAMES, HELD, Held, HeldDevice, alsa_listed, asio, com, describe, device_id,
    host_for, pick_host, realtime,
};

/// What WASAPI keeps for a late capture thread.
const KEPT: Duration = Duration::from_millis(100);
/// The packets asked for where the size is ours to choose.
const PACKET: Duration = Duration::from_millis(10);
/// More channels than this are not offered; some plugins of ALSA claim thousands.
const MAX_CHANNELS: u16 = 128;

/// An audio input for the settings.
#[derive(Clone, Debug, PartialEq)]
pub struct InputDeviceInfo {
    pub id: String,
    /// Short name for display.
    pub name: String,
    /// Full description (manufacturer, type, connection).
    pub description: String,
    /// Most channels it can be opened with; `None` if it cannot tell.
    pub channels: Option<u16>,
    /// The rate it is set to; `None` if it cannot tell.
    pub sample_rate: Option<u32>,
    /// The system's default input.
    pub is_default: bool,
}

/// The inputs of a host. None is opened for capturing. Slow on ALSA and ASIO, so not for the show thread.
pub fn list_input_devices(host: Option<&str>) -> Result<Vec<InputDeviceInfo>, AudioError> {
    com::ready();
    let host = pick_host(host)?;
    let default = default_id(&host);
    let mut devices: Vec<InputDeviceInfo> =
        listed_inputs(&host)?.iter().map(|d| input_info(&host, d, default.as_deref())).collect();
    let held = HELD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for info in held.iter().filter_map(|(_, device)| device.input.as_ref()) {
        let ours = info.id.parse::<cpal::DeviceId>().is_ok_and(|id| id.host() == host.id());
        if ours && !devices.iter().any(|d| d.id == info.id) {
            devices.push(info.clone());
        }
    }
    Ok(devices)
}

fn input_info(host: &Host, device: &Device, default: Option<&str>) -> InputDeviceInfo {
    let (name, description) = describe(device);
    let id = device_id(device);
    let config = device.default_input_config().ok();
    InputDeviceInfo {
        is_default: default == Some(id.as_str()),
        id,
        name,
        description,
        channels: config.as_ref().map(|c| max_channels(host.id().name(), device, c.channels())),
        // (Some ASIO drivers only know it once they run.)
        sample_rate: config.map(|c| c.sample_rate()).filter(|&rate| rate > 0),
    }
}

/// What [`Held`] keeps of a device whose driver may hide it from the lists while it is open.
pub(crate) fn held_input(host: &Host, device: &Device) -> Option<InputDeviceInfo> {
    let info = input_info(host, device, None);
    info.channels.is_some().then_some(info)
}

/// Most channels to open. Where the default is less than all there are, the supported ones tell; PulseAudio converts to
/// any count, so there the default is what the source has.
fn max_channels(host: &str, device: &Device, default: u16) -> u16 {
    if !matches!(host, "ALSA" | "JACK") {
        return default;
    }
    let supported = device.supported_input_configs().ok().and_then(|c| c.map(|c| c.channels()).max());
    supported.unwrap_or(default).min(MAX_CHANNELS).max(default)
}

/// The inputs worth offering: no outputs whose sound could be captured as well (monitors), and no other program's
/// streams.
fn listed_inputs(host: &Host) -> Result<Vec<Device>, AudioError> {
    let devices: Vec<Device> = host.devices()?.filter(takes_in).collect();
    Ok(match host.id().name() {
        "ALSA" => alsa_listed(devices),
        "PulseAudio" => devices.into_iter().filter(|d| !device_id(d).ends_with(".monitor")).collect(),
        #[cfg(target_os = "linux")]
        "PipeWire" => {
            let sources = crate::pipewire_default::graph().sources;
            let listed = |d: &Device| {
                device_id(d).strip_prefix("pipewire:").is_some_and(|n| sources.iter().any(|s| s == n))
            };
            devices.into_iter().filter(listed).collect()
        }
        _ => devices,
    })
}

/// Not `supports_input`: cpal's JACK output claims that too, and for some hosts it asks the device.
fn takes_in(device: &Device) -> bool {
    device
        .description()
        .is_ok_and(|d| matches!(d.direction(), DeviceDirection::Input | DeviceDirection::Duplex))
}

/// Id of the system's default input, where the host has one.
fn default_id(host: &Host) -> Option<String> {
    match host.id().name() {
        "WASAPI" | "PulseAudio" => host.default_input_device().as_ref().map(device_id),
        #[cfg(target_os = "linux")]
        "PipeWire" => Some(format!("pipewire:{}", crate::pipewire_default::graph().source?)),
        _ => None,
    }
}

/// The default input. WASAPI's is the device it is now, for the reason given at the outputs' `default_device`; the
/// supervisor follows the default itself. PipeWire's is there for cpal even if no source is.
fn default_input(host: &Host) -> Result<Device, AudioError> {
    #[cfg(target_os = "linux")]
    if host.id().name() == "PipeWire" && crate::pipewire_default::graph().has_no_source() {
        return Err(AudioError::NoDefaultInput);
    }
    let default = host.default_input_device().ok_or(AudioError::NoDefaultInput)?;
    if host.id().name() == "WASAPI" {
        let id = device_id(&default);
        if let Some(device) = host.devices()?.find(|d| device_id(d) == id) {
            return Ok(device);
        }
    }
    Ok(default)
}

fn pick_input(host: &Host, wanted: Option<&str>) -> Result<Device, AudioError> {
    let Some(wanted) = wanted else { return default_input(host) };
    if let Some(device) = host.devices()?.find(|d| device_id(d) == wanted && takes_in(d)) {
        return Ok(device);
    }
    let needle = wanted.to_lowercase();
    listed_inputs(host)?
        .into_iter()
        .find(|d| describe(d).1.to_lowercase().contains(&needle))
        .ok_or_else(|| AudioError::InputNotFound(wanted.into()))
}

/// An input device as a source of a capture.
pub(super) struct DeviceSource {
    spec: InputDevice,
    engine_rate: u32,
    /// The default input that is open and is to be followed (WASAPI; PipeWire moves the stream itself and says so).
    followed: Option<String>,
    /// Changes of the default input seen so far.
    changes: u64,
}

impl DeviceSource {
    pub(super) fn new(spec: InputDevice, engine_rate: u32) -> Self {
        Self { spec, engine_rate, followed: None, changes: 0 }
    }
}

/// An open input.
pub(super) struct InputStream {
    // In this order: the capture has left the ASIO driver once its stream is gone.
    _stream: cpal::Stream,
    _joined: Option<asio::Joined>,
    _held: Option<Held>,
}

impl Source for DeviceSource {
    type Stream = InputStream;

    fn open(&mut self, channels: u16, wiring: &mut Wiring) -> Result<Opened<InputStream>, AudioError> {
        com::ready();
        // Before the default is asked for, so a change meanwhile is followed.
        self.changes = com::default_input_changes();
        self.followed = None;
        let wanted = self.spec.device.as_deref();
        let on_asio = asio::is_meant(self.spec.host.as_deref(), wanted);
        // Held until the stream runs.
        let (gate, running) = match on_asio.then(|| asio::Gate::for_capture(wanted)).transpose()? {
            Some((gate, running)) => (Some(gate), running),
            None => (None, None),
        };
        let host = host_for(self.spec.host.as_deref(), wanted)?;
        let name = host.id().name();
        let (device, fixed_rate) = match running {
            Some((device, rate)) => (device, Some(rate)),
            None => (pick_input(&host, wanted)?, None),
        };
        let shape = shape(&host, &device)?;
        let max_channels = max_channels(name, &device, shape.default.channels());
        let ranges: Vec<_> = device.supported_input_configs().map(Iterator::collect).unwrap_or_default();
        let config = StreamConfig {
            channels: channels_to_open(shape.default.channels(), channels, max_channels, &ranges),
            sample_rate: fixed_rate.unwrap_or_else(|| {
                let own = shape.default.sample_rate();
                // (Unknown until it runs, with some drivers.)
                if name == "ASIO" && own > 0 {
                    own
                } else {
                    rate_to_open(own, self.engine_rate, &shape.default, &ranges)
                }
            }),
            buffer_size: BufferSize::Default,
        };
        let format = shape.default.sample_format();
        let stream = try_sizes(buffer_sizes(name, config.sample_rate), |buffer_size| {
            build(&device, StreamConfig { buffer_size, ..config }, format, wiring.feed(), name == "WASAPI")
        })?;
        stream.play().map_err(input_error)?;
        let pulse = wiring.lines.as_ref().map(|lines| lines.pulse.pulse.clone()).unwrap_or_default();
        if name == "WASAPI" && wanted.is_none() {
            self.followed = Some(device_id(&device));
        }
        Ok(Opened {
            stream: InputStream {
                _stream: stream,
                _joined: gate.as_ref().map(|gate| gate.add_capture(&device, config.sample_rate, pulse)),
                _held: gate.is_some().then(|| Held::new(HeldDevice::of(&host, &device))),
            },
            info: CaptureInfo {
                host: name.to_string(),
                device: shape.name,
                device_detail: shape.description,
                sample_rate: config.sample_rate,
                channels: config.channels,
                packet: 0,
            },
            max_channels,
        })
    }

    fn moved(&mut self) -> bool {
        let Some(open) = &self.followed else { return false };
        let changes = com::default_input_changes();
        if changes == self.changes {
            return false;
        }
        // Without any default the open device goes on for as long as it delivers.
        let default = cpal::default_host().default_input_device().as_ref().map(device_id);
        self.changes = changes;
        default.is_some_and(|id| id != *open)
    }
}

/// How a device wants to be opened, and what it is called.
struct Shape {
    default: SupportedStreamConfig,
    name: String,
    description: String,
}

fn shape(host: &Host, device: &Device) -> Result<Shape, AudioError> {
    let (name, description) = describe(device);
    let default = device.default_input_config().map_err(input_error);
    // PipeWire's default node claims stereo and has no name of its own; the source it stands for has both.
    #[cfg(target_os = "linux")]
    if device_id(device) == "pipewire:input_default"
        && let Some(id) = default_id(host)
        && let Some(source) = host.devices()?.find(|d| device_id(d) == id)
        && let Ok(own) = source.default_input_config()
    {
        let (name, description) = describe(&source);
        return Ok(Shape { default: own, name, description });
    }
    let default = match default {
        // PulseAudio converts for us, also from formats cpal does not know (24 bits in three bytes).
        Err(_) if host.id().name() == "PulseAudio" => {
            SupportedStreamConfig::new(2, 48_000, cpal::SupportedBufferSize::Unknown, SampleFormat::F32)
        }
        default => default?,
    };
    Ok(Shape { default, name, description })
}

/// The default count, or the smallest that has all the channels needed.
fn channels_to_open(default: u16, needed: u16, max: u16, ranges: &[SupportedStreamConfigRange]) -> u16 {
    if needed <= default || max <= default {
        return default;
    }
    let supported = || ranges.iter().map(SupportedStreamConfigRange::channels).filter(|&c| c <= max);
    // With too few for a route, the others get theirs.
    supported().filter(|&c| c >= needed).min().or_else(|| supported().max()).unwrap_or(default)
}

fn rate_to_open(
    own: u32,
    engine: u32,
    default: &SupportedStreamConfig,
    ranges: &[SupportedStreamConfigRange],
) -> u32 {
    let offered = ranges.iter().any(|r| {
        r.sample_format() == default.sample_format()
            && (r.min_sample_rate()..=r.max_sample_rate()).contains(&engine)
    });
    if offered || own == 0 { engine } else { own }
}

/// What to ask for, in turn.
fn buffer_sizes(host: &str, sample_rate: u32) -> Vec<BufferSize> {
    let frames = |d: Duration| BufferSize::Fixed((d.as_secs_f64() * f64::from(sample_rate)).round() as u32);
    match host {
        "WASAPI" => vec![frames(KEPT), BufferSize::Default],
        "ALSA" => vec![frames(PACKET), BufferSize::Fixed(DEFAULT_BUFFER_FRAMES), BufferSize::Default],
        "PulseAudio" => vec![frames(PACKET), BufferSize::Fixed(DEFAULT_BUFFER_FRAMES)],
        _ => vec![BufferSize::Default],
    }
}

/// The first that works; the last one's error.
fn try_sizes<T>(
    sizes: Vec<BufferSize>,
    mut open: impl FnMut(BufferSize) -> Result<T, AudioError>,
) -> Result<T, AudioError> {
    let mut failed = AudioError::Stopped;
    for size in sizes {
        match open(size) {
            Ok(opened) => return Ok(opened),
            // Not a matter of the size.
            Err(AudioError::InputDenied) => return Err(AudioError::InputDenied),
            Err(e) => failed = e,
        }
    }
    Err(failed)
}

fn input_error(e: cpal::Error) -> AudioError {
    if crate::is_denied(&e) { AudioError::InputDenied } else { e.into() }
}

fn build(
    device: &Device,
    config: StreamConfig,
    format: SampleFormat,
    feed: Feed,
    pro_audio: bool,
) -> Result<cpal::Stream, AudioError> {
    match format {
        SampleFormat::F32 => build_as::<f32>(device, config, feed, pro_audio),
        SampleFormat::F64 => build_as::<f64>(device, config, feed, pro_audio),
        SampleFormat::I8 => build_as::<i8>(device, config, feed, pro_audio),
        SampleFormat::I16 => build_as::<i16>(device, config, feed, pro_audio),
        SampleFormat::I24 => build_as::<I24>(device, config, feed, pro_audio),
        SampleFormat::I32 => build_as::<i32>(device, config, feed, pro_audio),
        SampleFormat::U8 => build_as::<u8>(device, config, feed, pro_audio),
        SampleFormat::U16 => build_as::<u16>(device, config, feed, pro_audio),
        f => Err(AudioError::UnsupportedFormat(format!("{f:?}"))),
    }
}

fn build_as<T>(
    device: &Device,
    config: StreamConfig,
    mut feed: Feed,
    mut join_pro_audio: bool,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let pulse = feed.pulse();
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                // As for the outputs, in the first callback.
                if std::mem::take(&mut join_pro_audio) {
                    realtime::join_pro_audio();
                }
                feed.push(data, channels);
            },
            move |err: cpal::Error| pulse.error(&err),
            None,
        )
        .map_err(input_error)
}

#[cfg(test)]
mod tests {
    use cpal::SupportedBufferSize::Unknown;

    use super::*;

    fn range(channels: u16, rates: std::ops::RangeInclusive<u32>) -> SupportedStreamConfigRange {
        SupportedStreamConfigRange::new(channels, *rates.start(), *rates.end(), Unknown, SampleFormat::I32)
    }

    #[test]
    fn as_many_channels_are_opened_as_the_routes_need() {
        let ranges = [range(1, 48_000..=48_000), range(2, 48_000..=48_000), range(8, 48_000..=48_000)];
        assert_eq!(channels_to_open(2, 1, 8, &ranges), 2);
        assert_eq!(channels_to_open(2, 5, 8, &ranges), 8);
        assert_eq!(channels_to_open(2, 12, 8, &ranges), 8);
        // A device that is only open with all it has.
        assert_eq!(channels_to_open(2, 5, 2, &ranges), 2);
    }

    #[test]
    fn the_engines_rate_is_taken_where_it_is_offered() {
        let default = |rate| SupportedStreamConfig::new(2, rate, Unknown, SampleFormat::I32);
        let ranges = [range(2, 44_100..=44_100), range(2, 88_200..=96_000)];
        assert_eq!(rate_to_open(44_100, 96_000, &default(44_100), &ranges), 96_000);
        assert_eq!(rate_to_open(44_100, 48_000, &default(44_100), &ranges), 44_100);
        assert_eq!(rate_to_open(0, 48_000, &default(0), &[]), 48_000);
        // Offered in another format only.
        let float = SupportedStreamConfig::new(2, 44_100, Unknown, SampleFormat::F32);
        assert_eq!(rate_to_open(44_100, 96_000, &float, &ranges), 44_100);
    }

    #[test]
    fn a_size_that_is_refused_falls_back() {
        let sizes = || buffer_sizes("ALSA", 48_000);
        assert_eq!(sizes()[0], BufferSize::Fixed(480));
        let refused = || Err(AudioError::UnsupportedFormat("size".into()));
        let mut tried = Vec::new();
        let opened = try_sizes(sizes(), |size| {
            tried.push(size);
            if size == BufferSize::Default { Ok(()) } else { refused() }
        });
        assert!(opened.is_ok());
        assert_eq!(tried, sizes());
        // Shared sizes are left alone.
        for host in ["ASIO", "JACK", "PipeWire"] {
            assert_eq!(buffer_sizes(host, 48_000), [BufferSize::Default]);
        }
        let mut tries = 0;
        let denied = try_sizes::<()>(sizes(), |_| {
            tries += 1;
            Err(AudioError::InputDenied)
        });
        assert!(matches!(denied, Err(AudioError::InputDenied)));
        assert_eq!(tries, 1);
    }

    /// What WASAPI answers with the microphone switched off in the privacy settings; cpal has no kind for it.
    #[cfg(windows)]
    #[test]
    fn denied_access_is_told_from_other_errors() {
        use windows::Win32::Foundation::{E_ACCESSDENIED, E_INVALIDARG};
        let of = |code: windows::core::HRESULT| {
            let error = cpal::Error::from(windows::core::Error::from(code));
            // (With what cpal was doing before it, as its `context` does.)
            let text = format!("Failed to initialize audio client: {error}");
            input_error(cpal::Error::with_message(error.kind(), text))
        };
        assert!(matches!(of(E_ACCESSDENIED), AudioError::InputDenied));
        assert!(matches!(of(E_INVALIDARG), AudioError::Cpal(_)));
    }
}
