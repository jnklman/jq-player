//! What an edit or a setting is refused for, and what of a cue is brought in line with its type before it is kept.

use super::*;

/// Range of the loudness target, LUFS.
const LOUDNESS_TARGETS: std::ops::RangeInclusive<f64> = -40.0..=-6.0;
/// Longest fade a cue's effect on others takes, s.
const MAX_FADE: f64 = 600.0;

/// Whether a new show can have these settings.
pub(crate) fn check_preset(preset: &ShowPreset) -> Result<(), Error> {
    check_others(&preset.others)?;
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

pub(super) fn check_others(others: &OthersEffect) -> Result<(), Error> {
    if !others.fade.is_finite() || !(0.0..=MAX_FADE).contains(&others.fade) {
        return Err(AppError::OthersFade { max: MAX_FADE }.into());
    }
    if !others.duck_db.is_finite() || !(-60.0..=0.0).contains(&others.duck_db) {
        return Err(AppError::OthersDuck.into());
    }
    Ok(())
}

/// Output ids must be unique and not empty, names given. The main output
/// (the default of new cues) stays, and an output still used by a cue
/// cannot go.
pub(super) fn check_outputs(show: &Show, outputs: &[Output]) -> Result<(), Error> {
    let mut ids = std::collections::HashSet::new();
    for o in outputs {
        if o.id.trim().is_empty() || !ids.insert(o.id.as_str()) {
            return Err(AppError::OutputId { id: o.id.to_string() }.into());
        }
        if o.name.trim().is_empty() {
            return Err(AppError::OutputName.into());
        }
    }
    if !ids.contains(Output::MAIN) {
        return Err(AppError::MainOutput.into());
    }
    for cue in show.all() {
        let used = match &cue.kind {
            CueKind::Sound(s) => Some(&s.output),
            CueKind::Playlist(p) => Some(&p.output),
            kind => match kind.targets() {
                Some(Targets::Output { output }) => Some(output),
                _ => None,
            },
        };
        if let Some(id) = used.filter(|id| !ids.contains(id.as_str())) {
            let name = show.outputs.iter().find(|o| &o.id == id).map_or(id.as_str(), |o| o.name.as_str());
            return Err(AppError::OutputInUse { output: name.to_string(), cue: CueName::of(cue) }.into());
        }
    }
    Ok(())
}

/// Each `(label, zero-based first channel)` pair must fit the set channel
/// count, or else what the device takes.
pub(super) fn check_pairs(
    device: &DeviceProbe,
    channels: Option<u16>,
    mut pairs: impl Iterator<Item = (Option<String>, usize)>,
) -> Result<(), Error> {
    let name = device.name.clone();
    if let (Some(channels), Some(max)) = (channels, device.max_channels)
        && channels > max
    {
        return Err(AppError::DeviceTooFewChannels { name, max, channels }.into());
    }
    let Some(limit) = channels.or(device.max_channels) else { return Ok(()) };
    match pairs.find(|&(_, first)| first + 2 > limit as usize) {
        Some((output, first)) => Err(AppError::PairMissing {
            output,
            first: first + 1,
            second: first + 2,
            name,
            limit,
            set: channels.is_some(),
        }
        .into()),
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
    cue.advance = blank.advance;
    cue.passes = blank.passes;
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
