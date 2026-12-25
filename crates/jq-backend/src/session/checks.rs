//! What an edit or a setting is refused for, and what of a cue is brought in line with its type before it is kept.

use std::collections::BTreeSet;

use jq_audio::DeviceProbe;
use jq_core::error::{AppError, Error};
use jq_core::{CueName, InputPatch, InputPatches, InputSource, LocalSettings, Notice};
use jq_show::{
    Bus, Cue, CueKind, Exclusive, GoToCue, Input, LevelLimits, MAX_BUSSES, MAX_INPUTS, OthersEffect,
    SILENCE_DB, SceneCue, SecondTrigger, Show, ShowPreset, Targets,
};

use super::board;

/// Range of the loudness target, LUFS.
const LOUDNESS_TARGETS: std::ops::RangeInclusive<f64> = -40.0..=-6.0;
/// Longest fade a cue's effect on others takes, s.
const MAX_FADE: f64 = 600.0;

/// Whether a new show can have these settings.
pub(crate) fn check_preset(preset: &ShowPreset) -> Result<(), Error> {
    check_exclusive(&preset.exclusive)?;
    check_limits(preset.level_limits)?;
    check_loudness_target(preset.loudness_target)
}

pub(super) fn check_loudness_target(target: f64) -> Result<(), Error> {
    if LOUDNESS_TARGETS.contains(&target) {
        return Ok(());
    }
    let (min, max) = LOUDNESS_TARGETS.into_inner();
    Err(AppError::LoudnessRange { min, max }.into())
}

/// Level limits must lie in the range offered and leave room between them.
pub(super) fn check_limits(LevelLimits { max_db, min_db }: LevelLimits) -> Result<(), Error> {
    let (min, max) = LevelLimits::RANGE.into_inner();
    if !(max_db.is_finite() && min_db.is_finite()) || max_db > max || min_db < min {
        return Err(AppError::LevelLimits { min, max }.into());
    }
    if min_db > max_db - LevelLimits::MIN_GAP {
        return Err(AppError::LevelGap.into());
    }
    Ok(())
}

/// Brings level limits only a show file edited by hand can have into the
/// range offered; says so if they were outside.
pub(super) fn limits_in_range(show: &mut Show, notices: &mut Vec<Notice>) {
    let limits = show.level_limits.in_range();
    if limits != show.level_limits {
        show.level_limits = limits;
        notices.push(Notice::LevelLimitsCorrected { min_db: limits.min_db, max_db: limits.max_db });
    }
}

fn check_fade(fade: f64) -> Result<(), Error> {
    if !fade.is_finite() || !(0.0..=MAX_FADE).contains(&fade) {
        return Err(AppError::OthersFade { max: MAX_FADE }.into());
    }
    Ok(())
}

pub(super) fn check_exclusive(exclusive: &Exclusive) -> Result<(), Error> {
    check_fade(exclusive.fade)
}

pub(super) fn check_others(others: &OthersEffect) -> Result<(), Error> {
    check_fade(others.fade)?;
    if !others.duck_db.is_finite() || !(-60.0..=0.0).contains(&others.duck_db) {
        return Err(AppError::OthersDuck.into());
    }
    // (NaN is in no range.)
    if others.key.is_some_and(|key| key.clamped() != key) {
        return Err(AppError::OthersKey.into());
    }
    Ok(())
}

/// Bus ids must be unique and not empty, names given, levels within their
/// limits. The main bus (the default of new cues) stays, and a bus that a
/// cue still goes to, fades sends to or acts on cannot go. What a show file edited by hand
/// has beyond the limits (too many busses, a level) stays as it is until it
/// is changed.
pub(super) fn check_busses(show: &Show, busses: &[Bus]) -> Result<(), Error> {
    if busses.len() > MAX_BUSSES.max(show.busses.len()) {
        return Err(AppError::TooManyBusses { max: MAX_BUSSES }.into());
    }
    let mut ids = std::collections::HashSet::new();
    for bus in busses {
        if bus.id.trim().is_empty() || !ids.insert(bus.id.as_str()) {
            return Err(AppError::BusId { id: bus.id.clone() }.into());
        }
        if bus.name.trim().is_empty() {
            return Err(AppError::BusName.into());
        }
        check_bus_level(show, bus)?;
    }
    if !ids.contains(Bus::MAIN) {
        return Err(AppError::MainBus.into());
    }
    for cue in show.all() {
        // For its cues or its fader.
        let target = cue.kind.targets().and_then(Targets::bus);
        let sends = match &cue.kind {
            CueKind::Volume(volume) => volume.faded_sends(),
            kind => kind.busses().unwrap_or_default(),
        };
        let sends = sends.iter().map(|send| send.bus.as_str());
        if let Some(id) = sends.chain(target).find(|id| !ids.contains(id)) {
            let bus = show.bus_name(id).to_owned();
            return Err(AppError::BusInUse { bus, cue: CueName::of(cue) }.into());
        }
    }
    Ok(())
}

/// Input ids must be unique and not empty and names given. An input that a cue plays cannot go; one that a cue names but
/// the show never had is no obstacle. As with the busses, a show edited by hand may have too many until it is changed.
pub(super) fn check_inputs(show: &Show, inputs: &[Input]) -> Result<(), Error> {
    if inputs.len() > MAX_INPUTS.max(show.inputs.len()) {
        return Err(AppError::TooManyInputs { max: MAX_INPUTS }.into());
    }
    let mut ids = std::collections::HashSet::new();
    for input in inputs {
        if input.id.trim().is_empty() || !ids.insert(input.id.as_str()) {
            return Err(AppError::InputId { id: input.id.clone() }.into());
        }
        if input.name.trim().is_empty() {
            return Err(AppError::InputName.into());
        }
    }
    for cue in show.all() {
        if let CueKind::Live(live) = &cue.kind
            && !ids.contains(live.input.as_str())
            && let Some(input) = show.input(&live.input)
        {
            return Err(AppError::InputInUse { input: input.name.clone(), cue: CueName::of(cue) }.into());
        }
    }
    Ok(())
}

/// What the inputs are patched to: one or two channels from 1 or a program with a name, at a gain within its range.
pub(super) fn check_patches(show: &Show, patches: &InputPatches) -> Result<(), Error> {
    for (id, patch) in patches {
        let input = || show.input_name(id).to_owned();
        match &patch.source {
            InputSource::Device { channels, .. } => {
                if !(1..=2).contains(&channels.len()) {
                    return Err(AppError::InputChannels { input: input() }.into());
                }
                if channels.contains(&0) {
                    return Err(AppError::ChannelsFromOne.into());
                }
            }
            InputSource::Program { name, .. } => {
                if name.trim().is_empty() {
                    return Err(AppError::InputProgram { input: input() }.into());
                }
            }
        }
        if !InputPatch::GAIN_RANGE.contains(&patch.gain_db) {
            let (min, max) = InputPatch::GAIN_RANGE.into_inner();
            return Err(AppError::InputGain { input: input(), min, max }.into());
        }
    }
    Ok(())
}

/// A bus's level must be within the limits of busses, unless the show has it as it is.
pub(super) fn check_bus_level(show: &Show, bus: &Bus) -> Result<(), Error> {
    let max = show.level_limits.of_busses().max_db;
    let kept = show.bus(&bus.id).is_some_and(|before| before.level_db == bus.level_db);
    if !kept && !(SILENCE_DB..=max).contains(&bus.level_db) {
        let bus = bus.name.clone();
        return Err(AppError::BusLevel { bus, min: SILENCE_DB, max }.into());
    }
    Ok(())
}

/// The channels (from 1, each once) that a bus (its name) or the preview (`None`) is heard on.
pub(super) type UsedChannels = (Option<String>, Vec<usize>);

/// What of the main device the show's busses and a preview on it use.
pub(super) fn used_channels(show: &Show, settings: &LocalSettings) -> Vec<UsedChannels> {
    let of_bus = |bus: &Bus| {
        let routes = settings.routes(&bus.id).iter().filter(|route| !route.is_silent());
        let channels: BTreeSet<usize> = routes.map(|route| route.channel).collect();
        (Some(bus.name.clone()), channels.into_iter().collect())
    };
    let previews = settings.preview_device.is_none() && settings.preview_channel.is_some();
    let preview = previews.then(|| (None, preview_channels(settings)));
    show.busses.iter().map(of_bus).chain(preview).collect()
}

/// The pair the preview plays on, from 1.
pub(super) fn preview_channels(settings: &LocalSettings) -> Vec<usize> {
    let first = settings.preview_first_channel();
    vec![first.saturating_add(1), first.saturating_add(2)]
}

/// Those of `used` a device with `channels` lacks.
pub(super) fn beyond(used: Vec<usize>, channels: usize) -> Vec<usize> {
    used.into_iter().filter(|channel| *channel > channels).collect()
}

/// What is used must fit the set channel count, or else what the device takes.
pub(super) fn check_used(
    device: &DeviceProbe,
    channels: Option<u16>,
    used: Vec<UsedChannels>,
) -> Result<(), Error> {
    let name = device.name.clone();
    if let (Some(channels), Some(max)) = (channels, device.max_channels)
        && channels > max
    {
        return Err(AppError::DeviceTooFewChannels { name, max, channels }.into());
    }
    let Some(limit) = channels.or(device.max_channels) else { return Ok(()) };
    let missing = used.into_iter().map(|(bus, used)| (bus, beyond(used, usize::from(limit))));
    match missing.into_iter().find(|(_, missing)| !missing.is_empty()) {
        Some((bus, missing)) => {
            Err(AppError::ChannelsMissing { bus, missing, name, limit, set: channels.is_some() }.into())
        }
        None => Ok(()),
    }
}

/// Refuses a hotkey or MIDI trigger on a cue inside a group or on what the
/// app or a global shortcut uses; an empty hotkey becomes none.
pub(super) fn check_triggers(show: &Show, settings: &LocalSettings, cue: &mut Cue) -> Result<(), Error> {
    if cue.second_trigger == SecondTrigger::NextItem && !matches!(cue.kind, CueKind::Playlist(_)) {
        return Err(AppError::NextItemPlaylistOnly.into());
    }
    let root = show.is_root(cue.id);
    if cue.hotkey.as_ref().is_some_and(|k| !k.code.trim().is_empty()) && !root {
        return Err(AppError::HotkeyMainOnly.into());
    }
    if cue.midi_trigger.is_some() && !root {
        return Err(AppError::MidiMainOnly.into());
    }
    board::check_trigger(settings, &mut cue.hotkey, cue.midi_trigger)
}

/// A scene marker stays in the main list and has nothing that plays: what
/// a cue does when started or what starts it is dropped (it never runs).
pub(super) fn check_scene(show: &Show, cue: &mut Cue) -> Result<(), Error> {
    if !cue.is_scene() {
        return Ok(());
    }
    if show.parent(cue.id).is_some() {
        return Err(AppError::SceneMainOnly.into());
    }
    let blank = Cue::new(CueKind::Scene(SceneCue {}));
    cue.follow = blank.follow;
    cue.repeat = blank.repeat;
    cue.pre_wait = blank.pre_wait;
    cue.hotkey = None;
    cue.midi_trigger = None;
    cue.second_trigger = blank.second_trigger;
    cue.release_trigger = false;
    cue.keep_loaded = false;
    cue.disarmed = false;
    cue.others = None;
    cue.link = None;
    Ok(())
}

/// A go-to cue's target is a top-level cue; one deleted meanwhile is left
/// as it is (it counts as missing).
pub(super) fn check_go_to(show: &Show, cue: &Cue) -> Result<(), Error> {
    if let CueKind::GoTo(GoToCue { target: Some(t), .. }) = &cue.kind
        && show.cue(*t).is_some()
        && show.index_of(*t).is_none()
    {
        return Err(AppError::GotoTopLevel.into());
    }
    Ok(())
}
