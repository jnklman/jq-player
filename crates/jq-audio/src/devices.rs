//! The hosts and their output devices: listing, naming and picking them, and what of that captures need as well.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, DeviceDirection, DeviceId, Host, HostId, SupportedBufferSize};

use crate::capture::{self, InputDeviceInfo};
use crate::error::AudioError;
#[cfg(target_os = "linux")]
use crate::pipewire_default;
use crate::{asio, com, lock};

/// Callback buffer for ALSA and PulseAudio when none is set (frames, ~21 ms
/// at 48 kHz; cpal double-buffers it). Left to them, PulseAudio queues about
/// 2 s, and ALSA takes the card's largest buffer, which some cannot allocate
/// ("Out of memory" from `snd_pcm_hw_params`, e.g. 4 MB on a CA0132).
pub(crate) const DEFAULT_BUFFER_FRAMES: u32 = 1024;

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

/// A device that is open, as the lists show it.
#[derive(Clone, Debug, Default)]
pub(crate) struct HeldDevice {
    pub(crate) output: Option<DeviceInfo>,
    pub(crate) input: Option<InputDeviceInfo>,
}

impl HeldDevice {
    /// Both sides, for a host that may leave it out of its lists.
    pub(crate) fn of(host: &Host, device: &Device) -> Self {
        let output = device_info(device, capacity(host, device));
        Self {
            output: output.default_config.is_some().then_some(output),
            input: capture::held_input(host, device),
        }
    }
}

/// Devices our streams have open. ASIO loads one driver at a time, so while
/// a stream holds one, cpal cannot list it reliably (it stops at the first
/// other driver it fails to load); [`list_devices`] and [`list_input_devices`](crate::list_input_devices)
/// add them from here.
static HELD: Mutex<Vec<(u64, HeldDevice)>> = Mutex::new(Vec::new());

/// Keeps a device in [`HELD`] while its stream lives.
pub(crate) struct Held(u64);

impl Held {
    pub(crate) fn new(device: HeldDevice) -> Self {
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

pub fn host_names() -> Vec<String> {
    hosts().iter().map(|h| h.name().to_string()).collect()
}

pub fn default_host_name() -> String {
    cpal::default_host().id().name().to_string()
}

/// cpal's available hosts that are offered (see [`is_offered`]).
fn hosts() -> Vec<HostId> {
    let available = cpal::available_hosts();
    available.iter().copied().filter(|&id| is_offered(id, &available)).collect()
}

/// Not offered of the `available` hosts are
/// - JACK when no server answers: cpal always reports it, and choosing it
///   then only leads to an empty device list;
/// - PulseAudio next to PipeWire: it is pipewire-pulse then, and cpal gives
///   its streams a fixed surround channel map, so on a card with `aux`
///   channels (pro profiles) the server mixes everything down to 1/2.
fn is_offered(id: HostId, available: &[HostId]) -> bool {
    match id.name() {
        "JACK" => jack_answers(id),
        "PulseAudio" => !available.iter().any(|h| h.name() == "PipeWire"),
        _ => true,
    }
}

/// How long a JACK server may take to answer; it does within milliseconds, on a busy computer in half a second.
const JACK_TIMEOUT: Duration = Duration::from_secs(2);

/// Whether a JACK server answers.
///
/// Only a client of it can tell, and JACK's library waits for the server without a limit, while everybody else who is or
/// was to be a client waits for that. So a thread of its own asks.
fn jack_answers(id: HostId) -> bool {
    let has_devices =
        move || cpal::host_from_id(id).is_ok_and(|h| h.devices().is_ok_and(|mut d| d.next().is_some()));
    answers_in_time(has_devices, &ASKING_JACK, JACK_TIMEOUT)
}

/// The question [`jack_answers`] still waits for.
static ASKING_JACK: Mutex<Option<Receiver<bool>>> = Mutex::new(None);

/// Ends the process if a JACK server that was asked has still not answered, or a driver still hangs; called last in
/// `main`. PipeWire's library cleans up when a process ends as usual, and waits without a limit for the thread that asks.
pub fn end_despite_stuck_threads() {
    #[cfg(target_os = "linux")]
    if is_unanswered(&ASKING_JACK) || crate::output::patience::is_any_stuck() {
        // SAFETY: it takes any status, and nothing runs after it.
        unsafe { libc::_exit(0) }
    }
}

/// Whether one who asks with [`answers_in_time`] is not back yet.
#[cfg(any(target_os = "linux", test))]
fn is_unanswered(asking: &Mutex<Option<Receiver<bool>>>) -> bool {
    use std::sync::TryLockError;
    match asking.try_lock() {
        Ok(asking) => is_held_up(asking.as_ref()),
        Err(TryLockError::Poisoned(asking)) => is_held_up(asking.get_ref().as_ref()),
        Err(TryLockError::WouldBlock) => true,
    }
}

fn is_held_up(before: Option<&Receiver<bool>>) -> bool {
    before.is_some_and(|before| matches!(before.try_recv(), Err(TryRecvError::Empty)))
}

/// What `ask` says on a thread of its own, `false` if that takes longer than `limit`. As long as one that did is still not
/// back, the answer is `false` at once, so at most one thread is ever stuck. Those who ask meanwhile wait for their turn.
fn answers_in_time(
    ask: impl FnOnce() -> bool + Send + 'static,
    asking: &Mutex<Option<Receiver<bool>>>,
    limit: Duration,
) -> bool {
    let mut asking = lock(asking);
    if is_held_up(asking.as_ref()) {
        return false;
    }
    let (tell, answer) = channel();
    let asks = std::thread::Builder::new().name("jq-jack-probe".into()).spawn(move || {
        let _ = tell.send(ask());
    });
    if asks.is_err() {
        return false;
    }
    let told = answer.recv_timeout(limit);
    *asking = (told == Err(RecvTimeoutError::Timeout)).then_some(answer);
    told.unwrap_or(false)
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
pub(crate) fn add_held<T: Clone>(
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

pub(crate) fn device_info(device: &Device, max_channels: Option<u16>) -> DeviceInfo {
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
pub(crate) fn alsa_listed(devices: Vec<Device>) -> Vec<Device> {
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

pub(crate) fn device_id(device: &Device) -> String {
    device.id().map_or_else(|_| "?".into(), |i| i.to_string())
}

/// Short name and full description. cpal's `Display` appends manufacturer,
/// type and connection ("… \[Speaker\] via S/PDIF"), too much for a label.
pub(crate) fn describe(device: &Device) -> (String, String) {
    // PipeWire's default node follows the system default sink.
    if device_id(device) == "pipewire:output_default" {
        return (DEFAULT_DEVICE.into(), DEFAULT_DEVICE.into());
    }
    match device.description() {
        Ok(desc) => (desc.name().to_string(), desc.to_string()),
        Err(_) => ("?".into(), "?".into()),
    }
}

pub(crate) fn pick_host(name: Option<&str>) -> Result<Host, AudioError> {
    let Some(name) = name else { return Ok(cpal::default_host()) };
    // Only the one meant is looked at: the output is opened through here, which must not wait for a JACK server that
    // nobody has chosen.
    let available = cpal::available_hosts();
    let named = available.iter().copied().find(|h| h.name().eq_ignore_ascii_case(name));
    let id = named.filter(|&id| is_offered(id, &available)).ok_or_else(|| AudioError::HostUnavailable {
        name: name.into(),
        available: host_names().join(", "),
    })?;
    Ok(cpal::host_from_id(id)?)
}

pub(crate) fn host_for(host: Option<&str>, device: Option<&str>) -> Result<Host, AudioError> {
    match (host, device) {
        (None, Some(device)) => Ok(host_of(device).unwrap_or_else(cpal::default_host)),
        (host, _) => pick_host(host),
    }
}

/// Most channels the device takes, if it tells. PipeWire's default output
/// claims stereo, so the sink it points at is asked instead.
pub(crate) fn capacity(host: &Host, device: &Device) -> Option<u16> {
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

/// The host a device id belongs to ("jack:…"), so a device chosen on another
/// host still opens when the host setting is left at the default. `None` for JACK if no server answers.
pub(crate) fn host_of(device: &str) -> Option<Host> {
    cpal::host_from_id(host_id_of(device, jack_answers)?).ok()
}

fn host_id_of(device: &str, jack_answers: impl FnOnce(HostId) -> bool) -> Option<HostId> {
    let id = device.parse::<DeviceId>().ok()?.host();
    (id.name() != "JACK" || jack_answers(id)).then_some(id)
}

pub(crate) fn pick_device(host: &Host, wanted: Option<&str>) -> Result<Device, AudioError> {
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
pub(crate) fn described(devices: Vec<Device>, wanted: &str) -> Option<Device> {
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
/// 0.18.2; a process with an MTA is affected). The
/// concrete device opens the way a chosen one does, and the supervisor
/// follows the default itself (`com::default_changes`, `com::default_input_changes`).
///
/// Workaround: once a cpal release fixes #1402, open the virtual default
/// instead, drop the following in `supervise` and the notification client in
/// `com`, and reopen a default output on `StreamInvalidated` at once.
pub(crate) fn concrete_default(host: &Host, default: Device) -> Result<Device, AudioError> {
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
    use std::sync::Arc;
    use std::time::Instant;

    use super::*;

    #[test]
    fn who_asks_a_server_that_never_answers_goes_on() {
        let asking = Arc::new(Mutex::new(None));
        let soon = Duration::from_secs(10);
        for answer in [true, false, true, true] {
            assert_eq!(answers_in_time(move || answer, &asking, soon), answer);
        }
        // One hangs; those that ask with it and after it go on, and none asks as well.
        let (let_go, held) = channel::<()>();
        let held = Arc::new(Mutex::new(held));
        let limit = Duration::from_millis(50);
        let began = Instant::now();
        let together: Vec<_> = (0..4)
            .map(|_| {
                let (asking, held) = (asking.clone(), held.clone());
                std::thread::spawn(move || {
                    answers_in_time(move || lock(&held).recv().is_err(), &asking, limit)
                })
            })
            .collect();
        assert!(together.into_iter().all(|asks| !asks.join().unwrap()));
        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(!answers_in_time(|| unreachable!("the first is not back"), &asking, limit));
        assert!(is_unanswered(&asking));
        // Once it is back, it is asked anew.
        drop(let_go);
        let deadline = Instant::now() + soon;
        while !answers_in_time(|| true, &asking, soon) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(!is_unanswered(&asking));
    }

    /// A device chosen by its id brings its host along, which is JACK only if a server answers.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_jack_device_is_asked_for_only_where_a_server_answers() {
        let name = |device, answers| host_id_of(device, |_| answers).map(|id| id.name());
        assert_eq!(name("jack:system", true), Some("JACK"));
        assert_eq!(name("jack:system", false), None);
        let nobody_asks = |_| unreachable!("another host");
        assert_eq!(host_id_of("alsa:hw:CARD=AG08,DEV=0", nobody_asks).map(|id| id.name()), Some("ALSA"));
        assert_eq!(host_id_of("Speakers", nobody_asks), None);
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
}
