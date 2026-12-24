//! What an input can be patched to on this computer, from the devices and programs that are listed: the choices of the tab's
//! selects and what choosing one makes of the patch.

use jq_audio::{InputDeviceInfo, ProgramInfo};
use jq_core::{InputPatch, InputPatches, InputSource, LocalSettings};

use crate::audio_setup::known_name;
use crate::format::device_name;
use crate::i18n::t;
use crate::live_inputs::{program_name, source_channels};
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
    /// A program, by its executable.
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

/// What the source select offers: not patched, the devices, and the programs, those that play first. What is stored
/// stays a choice; `listed`: all devices of the host, `None` while they are not known; `not_running`: that is known of
/// the program that is chosen (one that is not listed may run and only have no audio stream).
pub fn source_choices(
    current: &SourceChoice,
    listed: Option<&[InputDeviceInfo]>,
    usable: &[&InputDeviceInfo],
    programs: &[ProgramInfo],
    not_running: bool,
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
    let names = &view.settings.input_names;
    let stored = match current {
        SourceChoice::Device(None) => Some(t!("audio.default_device")),
        SourceChoice::Device(Some(device)) => {
            let name = known_name(names, device);
            Some(match listed {
                // Not said of a device that is only not known yet.
                None => name,
                Some(listed) => match listed.iter().find(|info| info.id == *device) {
                    Some(info) => device_name(&info.name),
                    None => t!("device.not_found", name = name),
                },
            })
        }
        SourceChoice::NotPatched | SourceChoice::Program(_) => None,
    };
    keep(&mut choices, current, stored, heading);

    let heading = |playing| if playing { t!("inputs.programs_playing") } else { t!("inputs.programs") };
    choices.extend(programs.iter().map(|program| {
        // The stored spelling, so that it is the one chosen.
        let value = match current {
            SourceChoice::Program(name) if is_same_program(name, &program.name) => current.clone(),
            _ => SourceChoice::Program(program.name.clone()),
        };
        let namesakes = programs.iter().filter(|other| other.title == program.title).count();
        let label = if namesakes > 1 {
            format!("{} ({})", program.title, program.name)
        } else {
            program.title.clone()
        };
        Choice::new(value, label).under(heading(program.playing))
    }));
    let stored = match current {
        SourceChoice::Program(name) => {
            let name = program_name(names, name);
            Some(if not_running { t!("inputs.program_not_running", name = name) } else { name })
        }
        _ => None,
    };
    keep(&mut choices, current, stored, heading(false));
    choices
}

/// Puts what is stored under `heading` where it is not among the choices.
fn keep(
    choices: &mut Vec<Choice<SourceChoice>>,
    current: &SourceChoice,
    label: Option<String>,
    heading: String,
) {
    if let Some(label) = label
        && !choices.iter().any(|choice| choice.value == *current)
    {
        choices.push(Choice::new(current.clone(), label).under(heading));
    }
}

/// Whether two names are of the same executable.
pub fn is_same_program(name: &str, other: &str) -> bool {
    name.trim().to_lowercase() == other.trim().to_lowercase()
}

/// The patch to the program `name`. Whether it is taken over belongs to the program, so it is as in one of `patches`
/// that has the same; else it stays as `before`.
pub fn to_program<'a>(
    before: Option<&InputPatch>,
    patches: impl IntoIterator<Item = &'a InputPatch>,
    name: String,
    gain_db: f64,
) -> InputPatch {
    let of = |patch: &InputPatch| match &patch.source {
        InputSource::Program { name, take_over } => Some((name.clone(), *take_over)),
        InputSource::Device { .. } => None,
    };
    let same = patches.into_iter().filter_map(of).find(|(other, _)| is_same_program(other, &name));
    let take_over = same.or_else(|| before.and_then(of)).is_some_and(|(_, take_over)| take_over);
    InputPatch { source: InputSource::Program { name, take_over }, gain_db }
}

/// Has a program be taken over or copied for all inputs patched to it.
pub fn set_take_over(patches: &mut InputPatches, program: &str, to: bool) {
    for patch in patches.values_mut() {
        if let InputSource::Program { name, take_over } = &mut patch.source
            && is_same_program(name, program)
        {
            *take_over = to;
        }
    }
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

/// The channels as mono or stereo, near those they were: a new pair begins at an odd channel and is within the `count`
/// the device has. Each side can be set to any channel then.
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

/// The channels to choose from for one side, of a device with `count`; the one chosen stays, marked if the device lacks
/// it.
pub fn channel_choices(channel: u16, count: Option<u16>) -> Vec<Choice<u16>> {
    let label = |channel: u16| source_channels(&[channel]);
    let choices = (1..=count.unwrap_or(UNKNOWN_CHANNELS)).map(|channel| Choice::new(channel, label(channel)));
    let own = if count.is_some_and(|count| channel > count) {
        format!("{} ({})", label(channel), t!("routing.is_missing"))
    } else {
        label(channel)
    };
    with_missing(choices.collect(), Some(&channel), own)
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
        assert_eq!(channel_choices(1, Some(64)).len(), 64);
        // One the device lacks is marked.
        let gone = channel_choices(9, Some(2));
        assert_eq!(gone.len(), 3);
        assert!(gone[2].label.contains(&t!("routing.is_missing")));
        assert_eq!(channel_choices(40, None).last().map(|choice| choice.value), Some(40));
    }

    #[test]
    fn mono_and_stereo_stay_near_each_other() {
        assert_eq!(as_stereo(&[4], true, Some(8)), [3, 4]);
        assert_eq!(as_stereo(&[5], true, None), [5, 6]);
        assert_eq!(as_stereo(&[5], true, Some(5)), [3, 4], "the last pair there is");
        assert_eq!(as_stereo(&[3, 2], true, Some(4)), [3, 2]);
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

    /// Another program is taken over as the last one was, but one that is patched already as it is there.
    #[test]
    fn taking_over_belongs_to_the_program() {
        let program =
            |name: &str, take_over| InputPatch::new(InputSource::Program { name: name.into(), take_over });
        let taken = program("a", true);
        let to = |before: Option<&InputPatch>, patches: &[InputPatch], name: &str| {
            to_program(before, patches, name.into(), 0.0)
        };
        assert_eq!(to(None, &[], "b"), program("b", false));
        assert_eq!(to(Some(&taken), std::slice::from_ref(&taken), "b"), program("b", true));
        assert_eq!(to(Some(&taken), &[taken.clone(), program("B", false)], "b"), program("b", false));
        assert_eq!(to(None, std::slice::from_ref(&taken), "A"), program("A", true));
        let device = to_device(None, None, "desk".into(), None, 0.0);
        assert_eq!(to(Some(&device), &[], "b"), program("b", false));

        let mut patches: InputPatches = [
            ("1", program("a", false)),
            ("2", program("A ", false)),
            ("3", program("b", false)),
            ("4", device),
        ]
        .map(|(id, patch)| (id.to_owned(), patch))
        .into();
        let before = patches.clone();
        set_take_over(&mut patches, "a", true);
        assert_eq!((&patches["1"], &patches["2"]), (&program("a", true), &program("A ", true)));
        assert_eq!((&patches["3"], &patches["4"]), (&before["3"], &before["4"]));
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
        let choices = source_choices(&other, Some(&listed), &offered, &[], false, false, &view);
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
            source_choices(&gone, listed, &[], &[], false, false, &view).last().unwrap().label.clone()
        };
        assert_eq!(label(None).as_ref(), "Lectern");
        assert_eq!(label(Some(&[])).as_ref(), t!("device.not_found", name = "Lectern"));
    }

    /// The programs come after the devices, also after a stored one that is missing; a stored program that is not listed
    /// stays, by its last known name.
    #[test]
    fn programs_are_offered_beneath_the_devices() {
        let program = |name: &str, title: &str, playing| ProgramInfo {
            name: name.into(),
            title: title.into(),
            playing,
        };
        let programs = [
            program("browser.exe", "Browser", true),
            program("player.exe", "Player", false),
            program("old.exe", "Player", false),
        ];
        let listed = [device("desk", "Desk")];
        let mut view = View::default();
        view.settings.input_names = [("program:gone.exe".to_owned(), "Gone".to_owned())].into();
        let offered = |current: &SourceChoice, not_running| {
            let choices =
                source_choices(current, Some(&listed), &[&listed[0]], &programs, not_running, false, &view);
            assert!(*current == SourceChoice::NotPatched || choices.iter().any(|c| c.value == *current));
            let line = |c: &Choice<SourceChoice>| {
                (c.heading.as_ref().map(ToString::to_string).unwrap_or_default(), c.label.to_string())
            };
            choices.iter().skip(1).map(line).collect::<Vec<_>>()
        };
        let line = |heading: String, label: &str| (heading, label.to_owned());
        let devices = || t!("inputs.audio_devices");
        let mut all = vec![
            line(devices(), "Desk"),
            line(t!("inputs.programs_playing"), "Browser"),
            line(t!("inputs.programs"), "Player (player.exe)"),
            line(t!("inputs.programs"), "Player (old.exe)"),
        ];
        assert_eq!(offered(&SourceChoice::NotPatched, false), all);
        assert_eq!(offered(&SourceChoice::Program("Browser.EXE".into()), false), all, "in any spelling");
        let gone = SourceChoice::Program("gone.exe".into());
        all.push(line(t!("inputs.programs"), "Gone"));
        assert_eq!(offered(&gone, false), all);
        let label = t!("inputs.program_not_running", name = "Gone");
        *all.last_mut().unwrap() = line(t!("inputs.programs"), &label);
        assert_eq!(offered(&gone, true), all);
        all.pop();
        all.insert(1, line(devices(), &t!("device.not_found", name = "box")));
        assert_eq!(offered(&SourceChoice::Device(Some("box".into())), false), all);
    }
}
