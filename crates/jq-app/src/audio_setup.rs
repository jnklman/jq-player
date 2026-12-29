//! The audio settings as the audio menu and the settings dialog use them: the devices of the chosen host and the
//! choices for host, device and buffer, read from a draft of the settings (which host and device changes write) and the
//! open device from the view; whether the draft's channels and channel pairs fit them.

use std::collections::BTreeMap;
use std::time::Duration;

use gpui_kit::{Context, Entity, Task};
use jq_audio::{DeviceInfo, ListWatch};
use jq_core::LocalSettings;

use crate::format::{device_name, number};
use crate::i18n::t;
use crate::model::View;
use crate::store::Store;
use crate::widgets::{Choice, with_missing};

/// Buffer sizes the backend takes (powers of two).
const BUFFER_SIZES: [u32; 8] = [32, 64, 128, 256, 512, 1024, 2048, 4096];

/// `AudioDevices`: the hosts, the listed one (the system default if none was asked for) and its devices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioDevices {
    pub hosts: Vec<String>,
    pub host: String,
    pub devices: Vec<DeviceInfo>,
}

/// Lists the devices of `host`; slow, so off the UI thread.
fn list_devices(host: Option<String>) -> Result<AudioDevices, jq_core::error::Error> {
    let devices =
        jq_audio::list_devices(host.as_deref()).map_err(|e| jq_core::error::Error::from(e.detail()))?;
    let host = host.unwrap_or_else(jq_audio::default_host_name);
    Ok(AudioDevices { hosts: jq_audio::host_names(), host, devices })
}

/// A device id from the audio host (`wasapi:{0.0.0.00000000}.{…}`), not a name typed into the settings file.
fn is_host_id(device: &str) -> bool {
    device.split_once(':').is_some_and(|(prefix, _)| {
        !prefix.is_empty() && prefix.chars().all(|character| character.is_ascii_lowercase())
    })
}

/// The name of a stored device that is not listed, from `names` as it was when last open.
pub fn known_name(names: &BTreeMap<String, String>, device: &str) -> String {
    match names.get(device) {
        Some(known) => device_name(known),
        None if is_host_id(device) => t!("device.unknown"),
        None => device.to_owned(),
    }
}

/// The devices listed for the draft's host (the menu loads them).
#[derive(Clone, Debug, Default)]
pub struct AudioSetup {
    pub devices: Option<AudioDevices>,
    pub loading: bool,
    /// Counts the listings, so only the latest one's answer is kept.
    loads: u64,
    /// The host whose devices are listed (or being loaded).
    listed: Option<Option<String>>,
    seen: Seen,
}

/// How often the lists shown are compared with what [`ListWatch`] has counted.
const LOOK: Duration = Duration::from_millis(500);

/// Up to which change a list has been read.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen {
    read: u64,
    /// The count at the last look.
    last: u64,
}

impl Seen {
    /// Whether to read the list again now that `count` changes have been counted: if there are new ones and none has come
    /// since the last look, as one device that is plugged in makes several. While `free` is false it is put off.
    pub fn is_due(&mut self, count: u64, free: bool) -> bool {
        let calm = count == self.last;
        self.last = count;
        let due = free && calm && count != self.read;
        if due {
            self.read = count;
        }
        due
    }
}

/// Has `refresh` look, for as long as the view is there, whether its lists are to be read again. What it starts is
/// waited for before the next look, so a slow list is never asked for twice at a time.
pub fn follow_lists<V: 'static>(
    cx: &mut Context<V>,
    refresh: impl Fn(&mut V, &ListWatch, &mut Context<V>) -> Vec<Task<()>> + 'static,
) {
    let watch = ListWatch::new();
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(LOOK).await;
            let Ok(reading) = this.update(cx, |this, cx| refresh(this, &watch, cx)) else {
                return;
            };
            for list in reading {
                list.await;
            }
        }
    })
    .detach();
}

/// A view with a draft of the settings that lists the devices of its host.
pub trait ListsDevices: Sized + 'static {
    /// The view's listing, the host in its draft, and the store for errors.
    fn listing(&mut self) -> (&mut AudioSetup, &Option<String>, &Entity<Store>);

    /// Lists the draft host's devices; only the latest listing's answer is kept. A failure is an error notice.
    fn load_devices(&mut self, cx: &mut Context<Self>) {
        let (setup, host, _) = self.listing();
        let host = host.clone();
        setup.loads += 1;
        setup.listed = Some(host.clone());
        setup.loading = true;
        let mine = setup.loads;
        cx.notify();
        let listing = cx.background_executor().spawn(async move { list_devices(host) });
        cx.spawn(async move |this, cx| {
            let listed = listing.await;
            let _ = this.update(cx, |this, cx| {
                let (setup, _, store) = this.listing();
                if mine != setup.loads {
                    return;
                }
                setup.loading = false;
                match listed {
                    Ok(devices) => setup.devices = Some(devices),
                    Err(e) => {
                        setup.devices = None;
                        store.update(cx, |store, cx| store.fail(e, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Lists the devices again if they have changed and their host tells. Nothing shows of it but the new list: a failure
    /// leaves the one there is.
    fn refresh_devices(&mut self, watch: &ListWatch, cx: &mut Context<Self>) -> Option<Task<()>> {
        let (setup, host, _) = self.listing();
        let name = host.as_deref().or(setup.devices.as_ref().map(|devices| devices.host.as_str()))?;
        if !setup.seen.is_due(watch.devices(name)?, !setup.loading) {
            return None;
        }
        setup.loads += 1;
        let (mine, host) = (setup.loads, host.clone());
        let listing = cx.background_executor().spawn(async move { list_devices(host) });
        Some(cx.spawn(async move |this, cx| {
            let Ok(devices) = listing.await else { return };
            let _ = this.update(cx, |this, cx| {
                let (setup, ..) = this.listing();
                if mine == setup.loads && setup.devices.as_ref() != Some(&devices) {
                    setup.devices = Some(devices);
                    cx.notify();
                }
            });
        }))
    }

    /// Lists the draft host's devices if another host's are listed (after the draft was set back).
    fn follow_host(&mut self, cx: &mut Context<Self>) {
        let (setup, host, _) = self.listing();
        if setup.listed.as_ref() != Some(host) {
            self.load_devices(cx);
        }
    }
}

impl AudioSetup {
    pub fn selected_device(&self, draft: &LocalSettings) -> Option<&DeviceInfo> {
        let device = draft.device.as_deref()?;
        self.devices.as_ref()?.devices.iter().find(|info| info.id == device)
    }

    /// A stored device the list lacks (unplugged), by the name it had when last open.
    pub fn missing_label(view: &View, device: &str) -> String {
        t!("device.not_found", name = known_name(&view.settings.device_names, device))
    }

    /// The device will be opened again on applying the draft.
    pub fn audio_changed(draft: &LocalSettings, view: &View) -> bool {
        let current = &view.settings;
        draft.host != current.host
            || draft.device != current.device
            || draft.channels != current.channels
            || draft.buffer_frames != current.buffer_frames
    }

    /// The host sets the buffer size itself (JACK: the server); the setting is ignored.
    pub fn host_sets_buffer(&self, draft: &LocalSettings) -> bool {
        draft.host.as_deref().or(self.devices.as_ref().map(|devices| devices.host.as_str())) == Some("JACK")
    }

    fn buffer_sizes(&self, draft: &LocalSettings) -> Vec<u32> {
        let (min, max) =
            self.selected_device(draft).and_then(|device| device.buffer_range).unwrap_or((32, 4096));
        BUFFER_SIZES.into_iter().filter(|frames| (min..=max).contains(frames)).collect()
    }

    /// The size the device runs at with "Default", while the draft keeps the open device and it runs its own
    /// default; `None` while unknown.
    fn default_frames(&self, draft: &LocalSettings, view: &View) -> Option<u32> {
        let current = &view.settings;
        let same = draft.host == current.host
            && draft.device == current.device
            && (current.buffer_frames.is_none() || self.host_sets_buffer(draft))
            && view.audio_error.is_none();
        if same { view.audio_frames } else { None }
    }

    /// `frames` with their latency, which is known only while a device is open.
    fn samples(frames: u32, view: &View) -> String {
        if view.audio.sample_rate == 0 {
            return t!("device.samples", frames = frames);
        }
        t!("device.frames", frames = frames, latency = Self::latency(frames, view))
    }

    /// Milliseconds `frames` last at the open device's rate, e.g. "5,3 ms".
    pub fn latency(frames: u32, view: &View) -> String {
        let rate = f64::from(view.audio.sample_rate.max(1));
        format!("{} ms", number(f64::from(frames) / rate * 1000.0, Some(1)))
    }

    /// The hosts to choose from ("" is the system's default); one stored but no longer offered stays.
    pub fn host_choices(&self, draft: &LocalSettings) -> Vec<Choice<String>> {
        let mut choices = vec![Choice::new(String::new(), t!("device.system_default"))];
        if let Some(devices) = &self.devices {
            choices.extend(devices.hosts.iter().map(|host| Choice::new(host.clone(), host.clone())));
        }
        let host = draft.host.clone().filter(|_| self.devices.is_some());
        let label = t!("device.not_available", name = draft.host.clone().unwrap_or_default());
        with_missing(choices, host.as_ref(), label)
    }

    /// The devices of the chosen host ("" is the default device); a stored one the list lacks stays.
    pub fn device_choices(&self, draft: &LocalSettings, view: &View) -> Vec<Choice<String>> {
        let default = if self.loading { t!("device.searching") } else { t!("audio.default_device") };
        let mut choices = vec![Choice::new(String::new(), default)];
        if let Some(devices) = &self.devices {
            choices.extend(
                devices.devices.iter().map(|info| Choice::new(info.id.clone(), device_name(&info.name))),
            );
        }
        if let Some(device) = draft.device.as_deref()
            && self.devices.is_some()
            && self.selected_device(draft).is_none()
        {
            choices.push(Choice::new(device.to_owned(), Self::missing_label(view, device)));
        }
        choices
    }

    /// The buffer sizes the device takes, with their latency ("" is the default); an unsupported stored one stays.
    pub fn buffer_choices(&self, draft: &LocalSettings, view: &View) -> Vec<Choice<String>> {
        let default = match self.default_frames(draft, view) {
            Some(frames) => {
                t!("device.default_frames", frames = frames, latency = Self::latency(frames, view))
            }
            None => t!("device.default"),
        };
        let mut choices = vec![Choice::new(String::new(), default)];
        choices.extend(
            self.buffer_sizes(draft)
                .into_iter()
                .map(|size| Choice::new(size.to_string(), Self::samples(size, view))),
        );
        let frames = draft.buffer_frames.map(|frames| frames.to_string());
        let label = t!("device.unsupported", frames = draft.buffer_frames.unwrap_or(0));
        with_missing(choices, frames.as_ref(), label)
    }

    /// The buffer select's value: none while the host sets the size.
    pub fn buffer_value(&self, draft: &LocalSettings) -> String {
        match draft.buffer_frames {
            Some(frames) if !self.host_sets_buffer(draft) => frames.to_string(),
            _ => String::new(),
        }
    }

    /// Another host: its default device, and no set channel count (it was meant for the device before).
    pub fn set_host(draft: &mut LocalSettings, host: &str) {
        draft.host = Some(host.to_owned()).filter(|host| !host.is_empty());
        draft.device = None;
        draft.channels = None;
    }

    /// Another device ("" = the default); a set channel count stays only if the device is known to have it.
    pub fn set_device(&self, draft: &mut LocalSettings, device: &str) {
        draft.device = Some(device.to_owned()).filter(|device| !device.is_empty());
        let max = self.selected_device(draft).and_then(|info| info.max_channels);
        if draft.channels.is_some_and(|channels| max.is_none_or(|max| channels > max)) {
            draft.channels = None;
        }
    }

    /// Where the preview plays: off clears both; a pair of the main device starts at channel 3 unless one is set; a
    /// device of its own is the stored one, else the first listed that is not the main device, else the first listed,
    /// starting at its channel 1 unless one is set.
    pub fn set_preview_mode(&self, draft: &mut LocalSettings, mode: PreviewMode) {
        match mode {
            PreviewMode::Off => {
                draft.preview_device = None;
                draft.preview_channel = None;
            }
            PreviewMode::Main => {
                draft.preview_device = None;
                draft.preview_channel = Some(draft.preview_channel.unwrap_or(3));
            }
            PreviewMode::Device => {
                let listed =
                    self.devices.as_ref().map(|devices| devices.devices.as_slice()).unwrap_or_default();
                let other =
                    listed.iter().find(|info| Some(&info.id) != draft.device.as_ref()).or(listed.first());
                if draft.preview_device.is_none() {
                    draft.preview_device = other.map(|info| info.id.clone());
                }
                draft.preview_channel = Some(draft.preview_channel.unwrap_or(1));
            }
        }
    }

    pub fn set_buffer(draft: &mut LocalSettings, frames: &str) {
        draft.buffer_frames = frames.parse().ok();
    }

    /// Most channels the chosen device takes; `None` while unknown. The open device knows it for the default device
    /// too, the list only for named ones.
    pub fn main_max(&self, draft: &LocalSettings, view: &View) -> Option<u16> {
        if draft.device.is_some() {
            return self.selected_device(draft).and_then(|device| device.max_channels);
        }
        let current = &view.settings;
        if draft.host == current.host && current.device.is_none() { view.audio.max_channels } else { None }
    }

    pub fn too_many_channels(&self, draft: &LocalSettings, view: &View) -> bool {
        draft.channels.zip(self.main_max(draft, view)).is_some_and(|(channels, max)| channels > max)
    }

    /// Channel pairs must fit the set channel count, or else the device.
    pub fn main_limit(&self, draft: &LocalSettings, view: &View) -> Option<u16> {
        draft.channels.or_else(|| self.main_max(draft, view))
    }

    /// The preview pair's limit: the preview device's channels, or the main one's.
    pub fn preview_limit(&self, draft: &LocalSettings, view: &View) -> Option<u16> {
        match PreviewMode::of(draft) {
            PreviewMode::Device => self.devices.as_ref().and_then(|devices| {
                let device = draft.preview_device.as_deref()?;
                devices.devices.iter().find(|info| info.id == device)?.max_channels
            }),
            _ => self.main_limit(draft, view),
        }
    }

    /// Every channel the busses play on fits the main device.
    pub fn busses_fit(&self, draft: &LocalSettings, view: &View) -> bool {
        let limit = self.main_limit(draft, view);
        view.show.busses.iter().all(|bus| routes_fit(draft, &bus.id, limit))
    }

    /// The preview pair fits its device, or there is no preview.
    pub fn preview_fits(&self, draft: &LocalSettings, view: &View) -> bool {
        PreviewMode::of(draft) == PreviewMode::Off
            || fits(draft.preview_channel.unwrap_or(1), self.preview_limit(draft, view))
    }

    /// The pairs must exist when the routing is set; on a device picked under routing set before, pairs it lacks stay
    /// silent (the backend warns), as the backend's check.
    pub fn channels_valid(&self, draft: &LocalSettings, view: &View) -> bool {
        !self.too_many_channels(draft, view)
            && (!routing_changed(draft, view)
                || (self.busses_fit(draft, view) && self.preview_fits(draft, view)))
    }
}

/// Where the preview plays: nowhere, on a pair of the main device or on a device of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewMode {
    Off,
    Main,
    Device,
}

impl PreviewMode {
    pub fn of(draft: &LocalSettings) -> Self {
        if draft.preview_device.is_some() {
            Self::Device
        } else if draft.preview_channel.is_some() {
            Self::Main
        } else {
            Self::Off
        }
    }
}

/// The channels (from 1) a bus is heard on.
pub fn bus_channels(draft: &LocalSettings, bus: &str) -> impl Iterator<Item = usize> {
    draft.routes(bus).iter().filter(|route| !route.is_silent()).map(|route| route.channel)
}

/// Every channel the bus plays on exists within `limit`.
fn routes_fit(draft: &LocalSettings, bus: &str, limit: Option<u16>) -> bool {
    limit.is_none_or(|limit| bus_channels(draft, bus).all(|channel| channel <= usize::from(limit)))
}

/// `fits`: whether the pair starting at `first` (1-based) exists within `limit`.
pub fn fits(first: usize, limit: Option<u16>) -> bool {
    limit.is_none_or(|limit| first < usize::from(limit))
}

/// The busses and the preview pair differ from the ones in use.
pub fn routing_changed(draft: &LocalSettings, view: &View) -> bool {
    let current = &view.settings;
    draft.output_routing != current.output_routing
        || draft.preview_device != current.preview_device
        || draft.preview_channel != current.preview_channel
}

/// A preview pair overlapping a bus would be heard in the hall.
pub fn preview_overlaps(draft: &LocalSettings, view: &View) -> bool {
    let preview = draft.preview_channel.unwrap_or(1);
    PreviewMode::of(draft) == PreviewMode::Main
        && (view.show.busses.iter())
            .flat_map(|bus| bus_channels(draft, &bus.id))
            .any(|channel| channel == preview || channel == preview.saturating_add(1))
}

/// Fewest channels that can be set: busses are stereo, and the backend refuses less.
pub const MIN_CHANNELS: u16 = 2;

/// The device's channels typed into a field, at least [`MIN_CHANNELS`]; none is the device's default.
pub fn typed_channels(text: &str) -> Option<u16> {
    positive_or_none(text).map(|channels| channels.max(MIN_CHANNELS))
}

/// What a field for the device's channels shows: empty for the device's default.
pub fn channels_text(channels: Option<u16>) -> String {
    channels.map(|channels| channels.to_string()).unwrap_or_default()
}

/// A whole number above 0 typed into a field; anything else is none.
pub fn positive_or_none(text: &str) -> Option<u16> {
    let text = text.trim();
    if text.is_empty() || !text.chars().all(|character| character.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|number| *number > 0)
}

#[cfg(test)]
mod tests {
    use jq_core::{BusSide, Route};

    use super::*;

    fn device(id: &str, max_channels: Option<u16>, buffer_range: Option<(u32, u32)>) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            default_config: None,
            max_channels,
            buffer_range,
        }
    }

    fn setup() -> AudioSetup {
        AudioSetup {
            devices: Some(AudioDevices {
                hosts: vec!["ALSA".into(), "JACK".into()],
                host: "ALSA".into(),
                devices: vec![device("alsa:usb", Some(8), Some((64, 1024)))],
            }),
            loading: false,
            ..AudioSetup::default()
        }
    }

    fn view() -> View {
        let mut view = View::default();
        view.audio.sample_rate = 48000;
        view.audio.max_channels = Some(2);
        view.audio_frames = Some(256);
        view
    }

    #[test]
    fn the_preview_moves_between_the_main_device_and_its_own() {
        let mut setup = setup();
        if let Some(devices) = setup.devices.as_mut() {
            devices.devices.push(device("alsa:phones", Some(2), None));
        }
        let mut draft = LocalSettings { device: Some("alsa:usb".into()), ..LocalSettings::default() };
        setup.set_preview_mode(&mut draft, PreviewMode::Main);
        assert_eq!((draft.preview_device.as_deref(), draft.preview_channel), (None, Some(3)));
        assert_eq!(PreviewMode::of(&draft), PreviewMode::Main);
        setup.set_preview_mode(&mut draft, PreviewMode::Device);
        // Not the main device; the channel already set stays.
        assert_eq!((draft.preview_device.as_deref(), draft.preview_channel), (Some("alsa:phones"), Some(3)));
        setup.set_preview_mode(&mut draft, PreviewMode::Off);
        assert_eq!((draft.preview_device.as_deref(), draft.preview_channel), (None, None));
        setup.set_preview_mode(&mut draft, PreviewMode::Device);
        assert_eq!(draft.preview_channel, Some(1));
    }

    #[test]
    fn a_stored_host_or_device_that_is_gone_stays_a_choice() {
        let setup = setup();
        let view = view();
        let mut draft = LocalSettings { host: Some("ASIO".into()), ..LocalSettings::default() };
        let hosts = setup.host_choices(&draft);
        assert_eq!(hosts.len(), 4);
        assert_eq!(hosts[3].value, "ASIO");
        draft.device = Some("wasapi:{gone}".into());
        let devices = setup.device_choices(&draft, &view);
        assert_eq!(devices.last().map(|choice| choice.value.as_str()), Some("wasapi:{gone}"));
        assert!(devices.last().unwrap().label.contains(&t!("device.unknown")));
    }

    #[test]
    fn buffers_fit_the_device_and_the_default_says_what_runs() {
        let setup = setup();
        let view = view();
        let mut draft = LocalSettings::default();
        let buffers = setup.buffer_choices(&draft, &view);
        // The open device runs its default: its size is known.
        assert!(buffers[0].label.contains("256"), "{}", buffers[0].label);
        assert_eq!(buffers.len(), 1 + BUFFER_SIZES.len());
        draft.device = Some("alsa:usb".into());
        let values: Vec<_> =
            setup.buffer_choices(&draft, &view).into_iter().map(|choice| choice.value).collect();
        assert_eq!(values, ["", "64", "128", "256", "512", "1024"]);
        draft.host = Some("JACK".into());
        draft.buffer_frames = Some(128);
        assert!(setup.host_sets_buffer(&draft));
        assert_eq!(setup.buffer_value(&draft), "");
    }

    #[test]
    fn channels_must_fit_the_device() {
        let setup = setup();
        let view = view();
        let mut draft = LocalSettings { channels: Some(4), ..LocalSettings::default() };
        // The open default device has 2.
        assert!(setup.too_many_channels(&draft, &view));
        setup.set_device(&mut draft, "alsa:usb");
        assert_eq!(draft.channels, Some(4), "the USB device has 8");
        assert!(!setup.too_many_channels(&draft, &view));
        draft.channels = Some(10);
        setup.set_device(&mut draft, "alsa:usb");
        assert_eq!(draft.channels, None);
        draft.channels = Some(2);
        AudioSetup::set_host(&mut draft, "JACK");
        assert_eq!(
            (draft.host.as_deref(), draft.device.as_deref(), draft.channels),
            (Some("JACK"), None, None)
        );
        assert_eq!(positive_or_none(" 6 "), Some(6));
        assert_eq!(positive_or_none("0"), None);
        assert_eq!(positive_or_none("-2"), None);
        assert_eq!(positive_or_none(""), None);
        // Too few channels become the fewest, so nothing the backend refuses is ever sent.
        let typed = ["", "0", "1", "2", "16"].map(typed_channels);
        assert_eq!(typed, [None, None, Some(2), Some(2), Some(16)]);
    }

    #[test]
    fn pairs_must_fit_once_the_routing_changes() {
        let setup = setup();
        let mut view = view();
        view.show.busses = vec![jq_show::Bus::new("main", "Main")];
        let mut draft = LocalSettings::default();
        assert!(fits(1, Some(2)) && !fits(2, Some(2)) && fits(7, None));
        draft.set_pair("main", 3);
        // The open default device has 2 channels: the pair 3/4 is not there.
        assert!(!setup.busses_fit(&draft, &view));
        assert!(!setup.channels_valid(&draft, &view));
        view.settings.output_routing = draft.output_routing.clone();
        assert!(setup.channels_valid(&draft, &view), "unchanged routing stays as it is");
        draft.preview_channel = Some(4);
        assert_eq!(PreviewMode::of(&draft), PreviewMode::Main);
        assert!(preview_overlaps(&draft, &view));
        assert!(!setup.preview_fits(&draft, &view));
        draft.preview_channel = Some(5);
        assert!(!preview_overlaps(&draft, &view));
        // Crosspoints one by one: a silent one plays nowhere.
        let route = |channel, db| Route { side: BusSide::Left, channel, level_db: db };
        draft.output_routing.insert("main".into(), vec![route(1, -6.0), route(6, jq_show::SILENCE_DB)]);
        assert!(setup.busses_fit(&draft, &view) && !preview_overlaps(&draft, &view));
        draft.output_routing.insert("main".into(), vec![route(1, 0.0), route(6, -6.0)]);
        assert!(!setup.busses_fit(&draft, &view) && preview_overlaps(&draft, &view));
        draft.output_routing.insert("main".into(), Vec::new());
        assert!(setup.busses_fit(&draft, &view) && !preview_overlaps(&draft, &view));
    }
}
