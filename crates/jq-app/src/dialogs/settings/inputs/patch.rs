//! What an input can be patched to on this computer, from the devices that are listed: the choices of the tab's
//! selects and what choosing one makes of the patch.

use jq_audio::InputDeviceInfo;
use jq_core::{InputPatch, InputSource, LocalSettings};

use crate::audio_setup::known_name;
use crate::format::device_name;
use crate::i18n::t;
use crate::model::View;
use crate::widgets::{Choice, with_missing};

/// Channels offered of a device that does not tell how many it has.
const UNKNOWN_CHANNELS: u16 = 32;

/// Where an input comes from, as its select has it. A further kind of source is a variant, with a heading of its own in
/// [`source_choices`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceChoice {
    NotPatched,
    /// An audio device of the row's host; `None`: the system's default one.
    Device(Option<String>),
    /// A program, by its executable. Not offered, only kept where one is stored.
    Program(String),
}

impl SourceChoice {
    pub fn of(patch: Option<&InputPatch>) -> Self {
        match patch.map(|patch| &patch.source) {
            None => Self::NotPatched,
            Some(InputSource::Device { device, .. }) => Self::Device(device.clone()),
            Some(InputSource::Program { name, .. }) => Self::Program(name.clone()),
        }
    }
}

/// The ASIO driver the audio output is set to, by its id or a part of its name; one set without a device by the name
/// of the one that runs.
pub fn asio_output(draft: &LocalSettings, view: &View) -> Option<String> {
    let on_asio = match (&draft.host, &draft.device) {
        (Some(host), _) => is_asio(host),
        (None, device) => device.as_ref().is_some_and(|device| device.starts_with("asio:")),
    };
    if !on_asio {
        return None;
    }
    draft.device.clone().or_else(|| is_asio(&view.audio.host).then(|| view.audio.device.clone()))
}

pub fn is_asio(host: &str) -> bool {
    host.eq_ignore_ascii_case("ASIO")
}

/// The devices of `host` that can be captured: with the output on an ASIO driver no other one of them can be loaded.
pub fn usable<'a>(
    listed: &'a [InputDeviceInfo],
    host: Option<&str>,
    asio_output: Option<&str>,
) -> Vec<&'a InputDeviceInfo> {
    let driver = asio_output.filter(|_| host.is_some_and(is_asio)).map(str::to_lowercase);
    let fits = |info: &&InputDeviceInfo| {
        driver.as_ref().is_none_or(|driver| {
            info.id.to_lowercase() == *driver || info.name.to_lowercase().contains(driver.as_str())
        })
    };
    listed.iter().filter(fits).collect()
}

/// What the source select offers: not patched, and the devices. What is stored stays a choice; `listed`: all devices of
/// the host, `None` while they are not known.
pub fn source_choices(
    current: &SourceChoice,
    listed: Option<&[InputDeviceInfo]>,
    usable: &[&InputDeviceInfo],
    loading: bool,
    view: &View,
) -> Vec<Choice<SourceChoice>> {
    let none = if loading { t!("device.searching") } else { t!("inputs.not_patched") };
    let mut choices = vec![Choice::new(SourceChoice::NotPatched, none)];
    let heading = t!("inputs.audio_devices");
    choices.extend(usable.iter().map(|info| {
        Choice::new(SourceChoice::Device(Some(info.id.clone())), device_name(&info.name))
            .under(heading.clone())
    }));
    let label = match current {
        SourceChoice::NotPatched => return choices,
        SourceChoice::Device(None) => t!("audio.default_device"),
        SourceChoice::Device(Some(device)) => {
            let name = known_name(&view.settings.input_names, device);
            match listed {
                // Not said of a device that is only not known yet.
                None => name,
                Some(listed) => match listed.iter().find(|info| info.id == *device) {
                    Some(info) => device_name(&info.name),
                    None => t!("device.not_found", name = name),
                },
            }
        }
        SourceChoice::Program(name) => name.clone(),
    };
    with_missing(choices, Some(current), label)
}

/// The patch to `device` of `host`, both by the names they are listed under, so that inputs of one device share it. Of
/// `before` it keeps the channels where the device has them (`count`), else it is the first one, mono.
pub fn to_device(
    before: Option<&InputPatch>,
    host: Option<String>,
    device: String,
    count: Option<u16>,
    gain_db: f64,
) -> InputPatch {
    let kept = match before.map(|patch| &patch.source) {
        Some(InputSource::Device { channels, .. }) => {
            let fits = |channel: &u16| count.is_none_or(|count| *channel <= count);
            Some(channels.clone()).filter(|channels| !channels.is_empty() && channels.iter().all(fits))
        }
        _ => None,
    };
    let source =
        InputSource::Device { host, device: Some(device), channels: kept.unwrap_or_else(|| vec![1]) };
    InputPatch { source, gain_db }
}

/// The channels as mono or stereo, near those they were: a pair begins at an odd channel and is within the `count` the
/// device has.
pub fn as_stereo(channels: &[u16], stereo: bool, count: Option<u16>) -> Vec<u16> {
    let first = channels.first().copied().unwrap_or(1).max(1);
    match (stereo, channels.len()) {
        (true, 2) => channels.to_vec(),
        (true, _) => {
            let first = count.map_or(first, |count| first.min(count.saturating_sub(1)).max(1));
            let left = if first.is_multiple_of(2) { first - 1 } else { first };
            vec![left, left.saturating_add(1)]
        }
        (false, _) => vec![first],
    }
}

/// The channels to choose from, single ones or pairs, of a device with `count`; those chosen stay, marked if the device
/// lacks them.
pub fn channel_choices(channels: &[u16], count: Option<u16>) -> Vec<Choice<Vec<u16>>> {
    let label = |channels: &[u16]| match channels {
        [left, right] => t!("routing.pair", first = left, second = right),
        channels => t!("routing.channel", channel = channels.first().copied().unwrap_or(1)),
    };
    let last = count.unwrap_or(UNKNOWN_CHANNELS);
    let choices = if channels.len() == 2 {
        (1..last).step_by(2).map(|left| vec![left, left + 1]).collect::<Vec<_>>()
    } else {
        (1..=last).map(|channel| vec![channel]).collect()
    };
    let choices =
        choices.into_iter().map(|channels| Choice::new(channels.clone(), label(&channels))).collect();
    let lacks = count.is_some_and(|count| channels.iter().any(|channel| *channel > count));
    let own =
        if lacks { format!("{} ({})", label(channels), t!("routing.is_missing")) } else { label(channels) };
    with_missing(choices, Some(&channels.to_vec()), own)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str) -> InputDeviceInfo {
        InputDeviceInfo {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            channels: Some(8),
            sample_rate: Some(48_000),
            is_default: false,
        }
    }

    fn labels<T>(choices: &[Choice<T>]) -> Vec<&str> {
        choices.iter().map(|choice| choice.label.as_ref()).collect()
    }

    #[test]
    fn the_channels_are_those_of_the_device() {
        assert_eq!(channel_choices(&[1], Some(64)).len(), 64);
        let pairs: Vec<_> =
            channel_choices(&[1, 2], Some(5)).into_iter().map(|choice| choice.value).collect();
        assert_eq!(pairs, [vec![1, 2], vec![3, 4]]);
        // A pair across two others is kept, channels the device lacks are marked.
        let across = channel_choices(&[2, 3], Some(4));
        assert_eq!(labels(&across).last(), Some(&t!("routing.pair", first = 2, second = 3).as_str()));
        let gone = channel_choices(&[9], Some(2));
        assert_eq!(gone.len(), 3);
        assert!(gone[2].label.contains(&t!("routing.is_missing")));
        assert_eq!(channel_choices(&[40], None).last().map(|choice| choice.value.clone()), Some(vec![40]));
    }

    #[test]
    fn mono_and_stereo_stay_near_each_other() {
        assert_eq!(as_stereo(&[4], true, Some(8)), [3, 4]);
        assert_eq!(as_stereo(&[5], true, None), [5, 6]);
        assert_eq!(as_stereo(&[5], true, Some(5)), [3, 4], "the last pair there is");
        assert_eq!(as_stereo(&[2, 3], true, Some(4)), [2, 3]);
        assert_eq!(as_stereo(&[3, 4], false, Some(4)), [3]);
    }

    #[test]
    fn another_device_keeps_the_channels_it_has() {
        let before = to_device(None, Some("WASAPI".into()), "a".into(), Some(2), 6.0);
        let source = |device: &str, channels: &[u16]| InputSource::Device {
            host: Some("WASAPI".into()),
            device: Some(device.into()),
            channels: channels.to_vec(),
        };
        assert_eq!(before, InputPatch { source: source("a", &[1]), gain_db: 6.0 });
        let before = InputPatch::new(source("a", &[3, 4]));
        let patched = |count| to_device(Some(&before), Some("WASAPI".into()), "b".into(), count, 0.0).source;
        assert_eq!(patched(Some(4)), source("b", &[3, 4]));
        assert_eq!(patched(None), source("b", &[3, 4]));
        assert_eq!(patched(Some(2)), source("b", &[1]));
    }

    /// With the output on ASIO only its driver is offered; a stored other one stays, by its name.
    #[test]
    fn on_asio_only_the_driver_of_the_output_is_offered() {
        let listed = [device("asio:Desk", "Desk"), device("asio:Box", "Box")];
        let mut draft = LocalSettings { host: Some("ASIO".into()), ..LocalSettings::default() };
        let mut view = View::default();
        assert_eq!(asio_output(&draft, &view), None, "not known which one it is");
        (view.audio.host, view.audio.device) = ("ASIO".into(), "Box".into());
        assert_eq!(asio_output(&draft, &view).as_deref(), Some("Box"));
        draft.device = Some("asio:Desk".into());
        let driver = asio_output(&draft, &view);
        let offered = usable(&listed, Some("ASIO"), driver.as_deref());
        assert_eq!(offered, [&listed[0]]);
        assert_eq!(usable(&listed, Some("WASAPI"), driver.as_deref()).len(), 2);
        let other = SourceChoice::Device(Some("asio:Box".into()));
        let choices = source_choices(&other, Some(&listed), &offered, false, &view);
        assert_eq!(labels(&choices), [t!("inputs.not_patched").as_str(), "Desk", "Box"]);
        draft.host = Some("WASAPI".into());
        assert_eq!(asio_output(&draft, &view), None);
    }

    /// A device that is not there is marked so only once the list is known, under its last known name.
    #[test]
    fn a_missing_device_stays_with_its_name() {
        let mut view = View::default();
        view.settings.input_names = [("wasapi:{gone}".to_owned(), "Lectern".to_owned())].into();
        let gone = SourceChoice::Device(Some("wasapi:{gone}".into()));
        let label = |listed: Option<&[InputDeviceInfo]>| {
            source_choices(&gone, listed, &[], false, &view).last().unwrap().label.clone()
        };
        assert_eq!(label(None).as_ref(), "Lectern");
        assert_eq!(label(Some(&[])).as_ref(), t!("device.not_found", name = "Lectern"));
    }
}
