//! How control cues are named: what a control cue acts on and does ("→ 3 Musik", "to −10,0 dB in 3,0 s").

use jq_show::{
    AllKeyword, Bus, BusSend, ControlKind, Cue, CueKind, ExitMode, LoopLevel, PauseAction, PositionTo,
    PreviousKeyword, Show, StartStopAction, StopwatchAction, Targets, VolumeAction, VolumeCue, sends_to,
    with_inner,
};

use crate::cue::{rate_label, rate_step_label, transpose_label};
use crate::format::{db, secs, time};

use crate::i18n::t;
use crate::model::ShowModel;
use crate::widgets::Choice;

/// The control types in the order the inspector's type select offers them.
pub const CONTROL_KINDS: [ControlKind; 9] = [
    ControlKind::StartStop,
    ControlKind::Pause,
    ControlKind::Volume,
    ControlKind::Pan,
    ControlKind::Rate,
    ControlKind::Position,
    ControlKind::ExitLoop,
    ControlKind::Reset,
    ControlKind::Stopwatch,
];

/// A control type's name.
pub fn control_label(kind: ControlKind) -> String {
    match kind {
        ControlKind::StartStop => t!("control.start_stop"),
        ControlKind::Pause => t!("control.pause"),
        ControlKind::Volume => t!("control.volume"),
        ControlKind::Pan => t!("control.pan"),
        ControlKind::Rate => t!("control.rate"),
        ControlKind::Position => t!("control.position"),
        ControlKind::ExitLoop => t!("control.exit_loop"),
        ControlKind::Reset => t!("control.reset"),
        ControlKind::Stopwatch => t!("control.stopwatch"),
    }
}

/// How a control cue picks its targets (the kinds of [`Targets`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetMode {
    Previous,
    Cues,
    All,
    /// The cues that go to a bus.
    Bus,
    /// The fader of a bus itself.
    BusFader,
}

/// The ways a control cue can pick its targets: a start cue (a start/stop cue that starts) only the previous cue
/// with sound or chosen cues, which it can start; every other one also all running cues or those of a bus. Only a fade
/// to a level or by a step also moves the fader of a bus.
/// `on_button`: it stands on a button of the soundboard, where no cue comes before it; only one that has that target
/// all the same (linked with a cue of the list) still shows it.
pub fn target_modes(kind: &CueKind, on_button: bool) -> Vec<TargetMode> {
    let mut modes = vec![TargetMode::Previous, TargetMode::Cues];
    if !starts(kind) {
        modes.extend([TargetMode::All, TargetMode::Bus]);
    }
    if matches!(kind, CueKind::Volume(control) if control.action != VolumeAction::FadeOut) {
        modes.push(TargetMode::BusFader);
    }
    if on_button && !matches!(kind.targets(), Some(Targets::Previous(_))) {
        modes.retain(|mode| *mode != TargetMode::Previous);
    }
    modes
}

/// Whether `kind` is a start/stop cue that starts its targets.
pub fn starts(kind: &CueKind) -> bool {
    matches!(kind, CueKind::StartStop(control) if control.action == StartStopAction::Start)
}

/// A [`TargetMode`]'s name.
pub fn target_mode_label(mode: TargetMode) -> String {
    match mode {
        TargetMode::Previous => t!("target_mode.previous"),
        TargetMode::Cues => t!("target_mode.cues"),
        TargetMode::All => t!("target_mode.all"),
        TargetMode::Bus => t!("target_mode.bus"),
        TargetMode::BusFader => t!("target_mode.bus_fader"),
    }
}

/// How `targets` picks.
pub fn target_mode(targets: &Targets) -> TargetMode {
    match targets {
        Targets::Previous(_) => TargetMode::Previous,
        Targets::All(_) => TargetMode::All,
        Targets::Cues(_) => TargetMode::Cues,
        Targets::Bus { .. } => TargetMode::Bus,
        Targets::BusFader { .. } => TargetMode::BusFader,
    }
}

/// How long a cue takes to fade a bus until told otherwise, in seconds.
const BUS_FADE: f64 = 3.0;

/// Lets a control cue pick its targets in another way: it starts with no cues yet, or the bus it had, else the first
/// ("main" without one). A fade of a bus gets a time: a bus has none of its own that would stand in; and it has no
/// sends to fade.
pub fn pick_by(kind: &mut CueKind, mode: TargetMode, first_bus: Option<&str>) {
    let Some(targets) = kind.targets_mut() else { return };
    let bus = targets.bus().or(first_bus).unwrap_or(Bus::MAIN).to_owned();
    *targets = targets_for(mode, bus);
    if let (TargetMode::BusFader, CueKind::Volume(control)) = (mode, kind) {
        control.duration.get_or_insert(BUS_FADE);
        control.settle_sends();
    }
}

fn targets_for(mode: TargetMode, bus: String) -> Targets {
    match mode {
        TargetMode::Previous => Targets::Previous(PreviousKeyword::Previous),
        TargetMode::All => Targets::All(AllKeyword::All),
        TargetMode::Cues => Targets::Cues(Vec::new()),
        TargetMode::Bus => Targets::Bus { bus },
        TargetMode::BusFader => Targets::BusFader { bus_fader: bus },
    }
}

/// Where a position cue jumps, by kind (the kinds of `PositionTo`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PositionKind {
    Absolute,
    Relative,
    Mark,
    NextMark,
    PreviousMark,
}

/// Every [`PositionKind`] with its name.
pub fn position_choices() -> Vec<Choice<PositionKind>> {
    vec![
        Choice::new(PositionKind::Absolute, t!("position.absolute")),
        Choice::new(PositionKind::Relative, t!("position.relative")),
        Choice::new(PositionKind::Mark, t!("position.mark")),
        Choice::new(PositionKind::NextMark, t!("position.next_mark")),
        Choice::new(PositionKind::PreviousMark, t!("position.previous_mark")),
    ]
}

/// The kind of a jump.
pub fn position_kind(to: PositionTo) -> PositionKind {
    match to {
        PositionTo::Absolute { .. } => PositionKind::Absolute,
        PositionTo::Relative { .. } => PositionKind::Relative,
        PositionTo::Mark { .. } => PositionKind::Mark,
        PositionTo::NextMark => PositionKind::NextMark,
        PositionTo::PreviousMark => PositionKind::PreviousMark,
    }
}

/// The jump a newly chosen kind makes: seconds are kept between a point and a step, a mark starts at 1.
pub fn position_of(kind: PositionKind, current: PositionTo) -> PositionTo {
    let secs = match current {
        PositionTo::Absolute { secs } | PositionTo::Relative { secs } => secs,
        _ => 0.0,
    };
    match kind {
        PositionKind::Absolute => PositionTo::Absolute { secs },
        PositionKind::Relative => PositionTo::Relative { secs },
        PositionKind::Mark => PositionTo::Mark { index: 1 },
        PositionKind::NextMark => PositionTo::NextMark,
        PositionKind::PreviousMark => PositionTo::PreviousMark,
    }
}

/// The nearest previous cue in the same list that control cues can act on, which a control cue targeting "previous"
/// acts on.
pub fn previous_of<'a>(show: &'a ShowModel, cue: &Cue) -> Option<&'a Cue> {
    show.view.show.previous_control_target_before(cue.id).and_then(|id| show.cue(id))
}

/// What a control cue acts on (`controlStatus(…).text`): "→ 3 Musik", "→ 3, 5", "→ all", "→ Main" (the cues on that
/// bus), "→ fader: Main", the stopwatch's name; "no target" and the like when it has none. `None` for a cue that is no control cue.
pub fn control_target(show: &ShowModel, cue: &Cue) -> Option<String> {
    control_status(show, cue, false).map(|status| status.text)
}

/// What the cue list shows of a control cue that is not running.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControlStatus {
    /// What it acts on.
    pub text: String,
    /// What it does: "to −10,0 dB in 3,0 s", "Pause", …
    pub info: Option<String>,
    /// It acts on nothing.
    pub bad: bool,
}

/// [`ControlStatus`] of a control cue, `None` for another cue; `target_missing` from its `CueInfo`.
pub fn control_status(show: &ShowModel, cue: &Cue, target_missing: bool) -> Option<ControlStatus> {
    let (targets, info) = match &cue.kind {
        CueKind::Stopwatch(stopwatch) => {
            let action = match stopwatch.action {
                StopwatchAction::Start => t!("stopwatch_action.start"),
                StopwatchAction::Stop => t!("stopwatch_action.stop"),
                StopwatchAction::Reset => t!("stopwatch_action.reset"),
                StopwatchAction::Restart => t!("stopwatch_action.restart"),
            };
            let Some(watch) = &stopwatch.stopwatch else {
                return Some(ControlStatus { text: t!("status.no_stopwatch"), info: None, bad: true });
            };
            let found = show.view.show.stopwatches.iter().find(|other| &other.id == watch);
            return Some(match found {
                Some(found) => ControlStatus { text: found.name.clone(), info: Some(action), bad: false },
                None => ControlStatus { text: t!("status.stopwatch_missing"), info: None, bad: true },
            });
        }
        CueKind::StartStop(control) => {
            let from = match (control.action, control.from) {
                (StartStopAction::Start, Some(from)) => Some(t!("control.from", time = time(Some(from)))),
                _ => None,
            };
            (&control.targets, from)
        }
        CueKind::Pause(control) => {
            let action = match control.action {
                PauseAction::Pause => t!("pause_action.pause"),
                PauseAction::Resume => t!("pause_action.resume"),
                PauseAction::Toggle => t!("pause_action.toggle"),
            };
            (&control.targets, Some(action))
        }
        CueKind::Volume(control) => (&control.targets, Some(volume_info(control, &show.view.show))),
        CueKind::Pan(control) => {
            let what = match (control.relative, control.pan.abs() < 0.005) {
                (false, _) => pan_label(control.pan),
                (true, true) => t!("control.no_change"),
                (true, false) => t!("control.by", step = pan_label(control.pan)),
            };
            (&control.targets, Some(format!("{what}{}", within(control.duration))))
        }
        CueKind::Rate(control) => {
            let rate = if control.relative { rate_step_label } else { rate_label };
            let parts: Vec<String> = [control.rate.map(rate), control.transpose.map(transpose_label)]
                .into_iter()
                .flatten()
                .collect();
            let what = match (parts.is_empty(), control.relative) {
                (true, _) => t!("control.no_change"),
                (false, false) => parts.join(", "),
                (false, true) => t!("control.by", step = parts.join(", ")),
            };
            (&control.targets, Some(format!("{what}{}", within(control.duration))))
        }
        CueKind::Position(control) => (&control.targets, Some(position_info(control.to))),
        CueKind::ExitLoop(control) => {
            let mode = match control.exit.mode {
                ExitMode::LoopEnd => t!("exit.loop_end"),
                ExitMode::NextMark => t!("exit.next_mark"),
                ExitMode::Immediate => t!("exit.immediate"),
            };
            let all =
                if control.exit.level == LoopLevel::All { t!("control.exit_all") } else { String::new() };
            (&control.targets, Some(format!("{mode}{all}")))
        }
        CueKind::Reset(control) => {
            let info = if control.duration > 0.0 {
                t!("control.in", time = secs(control.duration))
            } else {
                t!("control.at_once")
            };
            (&control.targets, Some(info))
        }
        _ => return None,
    };
    let (text, bad) = targets_text(targets, previous_of(show, cue), show, &show.view.show);
    Some(ControlStatus { text, info, bad: bad || target_missing })
}

/// What a volume cue does: "to −6,0 dB, Foyer to −∞ dB in 3,0 s", the level of its targets (or a bus's fader) before
/// the sends; only how many levels where there are more than two.
fn volume_info(control: &VolumeCue, show: &Show) -> String {
    let by_step = match (control.action, control.duration) {
        (VolumeAction::FadeOut, Some(duration)) => return t!("control.fade_out_in", time = secs(duration)),
        (VolumeAction::FadeOut, None) => return t!("control.target_fade"),
        (action, _) => action == VolumeAction::FadeBy,
    };
    let level = (control.fades_level() || control.fades_bus().is_some()).then(|| {
        if by_step {
            t!("control.by", step = db(Some(control.volume_db.unwrap_or(0.0))))
        } else {
            t!("control.to_level", level = db(control.volume_db))
        }
    });
    let sends = control.faded_sends().iter().map(|send| {
        let (bus, level) = (show.bus_name(&send.bus), db(Some(send.level_db)));
        if by_step {
            t!("control.send_by", bus = bus, step = level)
        } else {
            t!("control.send_to", bus = bus, level = level)
        }
    });
    let parts: Vec<String> = level.into_iter().chain(sends).collect();
    let what = match parts.len() {
        0 => return t!("control.no_change"),
        1 | 2 => parts.join(", "),
        count => t!("control.levels", count = count),
    };
    match control.duration {
        // A step is done at once unless it has a time.
        Some(duration) if by_step => format!("{what}{}", within(duration)),
        Some(duration) => format!("{what} {}", t!("control.in", time = secs(duration))),
        None => what,
    }
}

/// What a volume cue can fade of a cue with sound.
#[derive(Clone, Debug, PartialEq)]
pub struct Sounding {
    pub volume_db: f64,
    /// Where it is heard ([`Show::heard_sends`]).
    pub sends: Vec<BusSend>,
}

/// The sound and playlist cues that the control cue `cue` can act on by its targets, as the show has them saved: the
/// chosen ones with what is in groups, the previous one, those of a bus, or all; none for the fader of a bus.
pub fn sounding_targets(show: &ShowModel, cue: &Cue) -> Vec<Sounding> {
    let model = &show.view.show;
    let Some(targets) = cue.kind.targets() else { return Vec::new() };
    let (found, bus) = match targets {
        Targets::BusFader { .. } => return Vec::new(),
        Targets::All(_) => (model.all(), None),
        Targets::Bus { bus } => (model.all(), Some(bus)),
        Targets::Previous(_) | Targets::Cues(_) => {
            let chosen = model.chosen_targets(cue.id, targets);
            (with_inner(chosen.into_iter().filter_map(|id| show.cue(id))), None)
        }
    };
    let sounding = found.into_iter().filter_map(|cue| {
        let volume_db = match &cue.kind {
            CueKind::Sound(sound) => sound.volume_db,
            CueKind::Live(live) => live.volume_db,
            CueKind::Playlist(playlist) => playlist.volume_db,
            _ => return None,
        };
        Some(Sounding { volume_db, sends: model.heard_sends(cue.kind.busses()?) })
    });
    sounding.filter(|cue| bus.is_none_or(|bus| sends_to(&cue.sends, bus))).collect()
}

/// " in 2,0 s" after a pan or rate change that takes time.
fn within(duration: f64) -> String {
    if duration > 0.0 { format!(" {}", t!("control.in", time = secs(duration))) } else { String::new() }
}

/// "L 50 %", "Center", "R 100 %".
pub fn pan_label(pan: f64) -> String {
    if pan.abs() < 0.005 {
        return t!("pan.center");
    }
    format!("{} {} %", if pan < 0.0 { "L" } else { "R" }, (pan.abs() * 100.0).round())
}

/// Where a position cue jumps, as the cue list shows it.
fn position_info(to: PositionTo) -> String {
    match to {
        PositionTo::Absolute { secs: at } => t!("position.info_absolute", time = time(Some(at))),
        PositionTo::Relative { secs: by } => {
            format!("{}{}", if by < 0.0 { "\u{2212}" } else { "+" }, secs(by.abs()))
        }
        PositionTo::Mark { index } => t!("position.info_mark", index = index),
        PositionTo::NextMark => t!("position.info_next_mark"),
        PositionTo::PreviousMark => t!("position.info_previous_mark"),
    }
}

/// What a control cue acts on as a text, and whether it has no target.
fn targets_text(targets: &Targets, previous: Option<&Cue>, model: &ShowModel, show: &Show) -> (String, bool) {
    let none = || (t!("status.no_target"), true);
    match targets {
        Targets::All(_) => (t!("target.all"), false),
        Targets::Previous(_) => match previous {
            Some(previous) => {
                let name = if previous.number.is_empty() { &previous.title } else { &previous.number };
                (format!("→ {name}"), false)
            }
            None => none(),
        },
        Targets::Bus { bus } => (format!("→ {}", show.bus_name(bus)), false),
        Targets::BusFader { bus_fader } => (t!("target.bus_fader", bus = show.bus_name(bus_fader)), false),
        Targets::Cues(ids) => {
            let named: Vec<&Cue> = ids.iter().filter_map(|&id| model.cue(id)).collect();
            match named.as_slice() {
                [] => none(),
                [one] => (format!("→ {}", format!("{} {}", one.number, one.title).trim()), false),
                many => {
                    let numbers: Vec<&str> = many
                        .iter()
                        .map(|cue| if cue.number.is_empty() { "?" } else { cue.number.as_str() })
                        .collect();
                    (format!("→ {}", numbers.join(", ")), false)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use jq_show::{AllKeyword, PreviousKeyword};

    use super::*;
    use crate::cue::{type_color, type_label};
    use crate::model::View;
    use crate::theme::color;

    fn cue(number: &str, title: &str, kind: CueKind) -> Cue {
        let mut cue = Cue::new(kind);
        cue.number = number.to_owned();
        cue.title = title.to_owned();
        cue
    }

    fn sound(number: &str, title: &str) -> Cue {
        cue(
            number,
            title,
            CueKind::Sound(serde_json::from_value(serde_json::json!({ "file": "a.wav" })).unwrap()),
        )
    }

    fn fade(targets: serde_json::Value) -> Cue {
        let volume = serde_json::json!({ "targets": targets, "action": "fade_to" });
        cue("2", "", CueKind::Volume(serde_json::from_value(volume).unwrap()))
    }

    fn model(cues: Vec<Cue>) -> ShowModel {
        let mut view = View::default();
        view.show.cues = cues;
        ShowModel::new(view)
    }

    #[test]
    fn names_and_colours() {
        let fade = fade(serde_json::json!("previous"));
        assert!(fade.kind.control_kind().is_some());
        assert_eq!(type_color(&fade.kind), color::FADE);
        assert!(sound("1", "Music").kind.control_kind().is_none());
        assert!(!type_label(&fade).contains('.'));
    }

    #[test]
    fn targets_are_named() {
        let music = sound("1", "Music");
        let other = sound("", "Untitled number");
        let ids = serde_json::json!([music.id, other.id]);
        let one = serde_json::json!([music.id]);
        let show = model(vec![music, other, fade(one), fade(ids), fade(serde_json::json!("previous"))]);
        let cues = &show.view.show.cues;
        assert_eq!(control_target(&show, &cues[2]).unwrap(), "→ 1 Music");
        assert_eq!(control_target(&show, &cues[3]).unwrap(), "→ 1, ?");
        // The previous cue it can act on: the sound before, not the fade.
        assert_eq!(control_target(&show, &cues[4]).unwrap(), "→ Untitled number");
        assert_eq!(control_target(&show, &cues[0]), None);
        assert_eq!(
            targets_text(&Targets::All(AllKeyword::All), None, &show, &show.view.show),
            (t!("target.all"), false)
        );
        assert_eq!(
            targets_text(&Targets::Previous(PreviousKeyword::Previous), None, &show, &show.view.show),
            (t!("status.no_target"), true)
        );
        let status = control_status(&show, &cues[2], false).unwrap();
        assert!(status.info.unwrap().contains("dB") && !status.bad);
        assert!(control_status(&show, &cues[2], true).unwrap().bad, "its target is gone");
    }

    #[test]
    fn steps_are_told_from_values() {
        let info = |fields: serde_json::Value| {
            let cue = cue("2", "", serde_json::from_value(fields).unwrap());
            control_status(&model(vec![cue.clone()]), &cue, false).unwrap().info.unwrap()
        };
        let by = |step: String| t!("control.by", step = step);
        let volume = |step: f64, duration: f64| {
            let fields = serde_json::json!({ "type": "volume", "targets": "all", "action": "fade_by",
                "volume_db": step, "duration": duration });
            info(fields)
        };
        assert_eq!(volume(3.0, 0.0), by(db(Some(3.0))));
        assert_eq!(
            volume(-3.0, 2.0),
            format!("{} {}", by(db(Some(-3.0))), t!("control.in", time = secs(2.0)))
        );
        let pan = |pan: f64| {
            info(serde_json::json!({ "type": "pan", "targets": "all", "pan": pan, "relative": true }))
        };
        assert_eq!(pan(-0.1), by("L 10 %".into()));
        assert_eq!(pan(0.0), t!("control.no_change"));
        let rate = serde_json::json!({ "type": "rate", "targets": "all", "rate": -5.0, "relative": true });
        assert_eq!(info(rate), by("\u{2212}5 %".into()));
    }

    #[test]
    fn fades_name_the_level_and_the_sends() {
        use jq_i18n::Lang;
        let info = |fields: serde_json::Value| {
            let mut fade = fade(serde_json::json!("all"));
            let mut kind = serde_json::to_value(&fade.kind).unwrap();
            kind.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
            fade.kind = serde_json::from_value(kind).unwrap();
            let mut show = model(vec![fade.clone()]);
            show.view.show.busses = vec![Bus::new("main", "Main"), Bus::new("foyer", "Foyer")];
            control_status(&show, &fade, false).unwrap().info.unwrap()
        };
        let foyer = |level_db: f64| serde_json::json!({ "bus": "foyer", "level_db": level_db });
        let main = serde_json::json!({ "bus": "main" });
        crate::i18n::testing::speak(Lang::En);
        let both = serde_json::json!({ "volume_db": -6.0, "duration": 3.0, "sends": [foyer(-120.0)] });
        assert_eq!(info(both.clone()), "to \u{2212}6.0 dB, Foyer to \u{2212}∞ dB in 3.0 s");
        let step = serde_json::json!({ "action": "fade_by", "volume_db": 3.0, "duration": 0.0,
            "sends": [foyer(-2.0)] });
        assert_eq!(info(step), "by +3.0 dB, Foyer by \u{2212}2.0 dB");
        // The level it leaves alone is not told, not even as the silence it has none for.
        let only = serde_json::json!({ "keep_level": true, "sends": [foyer(-10.0)] });
        assert_eq!(info(only), "Foyer to \u{2212}10.0 dB");
        let two = serde_json::json!({ "keep_level": true, "duration": 3.0, "sends": [main, foyer(0.0)] });
        assert_eq!(info(two), "Main to 0.0 dB, Foyer to 0.0 dB in 3.0 s");
        let three = serde_json::json!({ "duration": 3.0, "sends": [main, foyer(0.0)] });
        assert_eq!(info(three.clone()), "3 levels in 3.0 s");
        assert_eq!(info(serde_json::json!({ "keep_level": true })), "no change");
        crate::i18n::testing::speak(Lang::De);
        assert_eq!(info(both), "auf \u{2212}6,0 dB, Foyer auf \u{2212}∞ dB in 3,0 s");
        assert_eq!(info(three), "3 Pegel in 3,0 s");
    }

    #[test]
    fn sounding_targets_are_found_in_groups_and_by_bus() {
        let on = |number: &str, bus: &str, level_db: f64| {
            let mut cue = sound(number, "");
            *cue.kind.busses_mut().unwrap() = vec![BusSend { bus: bus.into(), level_db }];
            cue
        };
        let (one, two, gone) = (on("1", "main", -1.0), on("2", "foyer", -2.0), on("3", "gone", -3.0));
        let group = jq_show::GroupCue { cues: vec![two, gone], ..Default::default() };
        let group = cue("4", "", CueKind::Group(group));
        let chosen = serde_json::json!([group.id]);
        let mut show = model(vec![group, one]);
        show.view.show.busses = vec![Bus::new("main", "Main"), Bus::new("foyer", "Foyer")];
        let mut levels = |targets: serde_json::Value| -> Vec<f64> {
            let fade = fade(targets);
            show.view.show.cues.truncate(2);
            show.view.show.cues.push(fade.clone());
            show = ShowModel::new(show.view.clone());
            sounding_targets(&show, &fade).iter().map(|cue| cue.sends[0].level_db).collect()
        };
        assert_eq!(levels(chosen), [-2.0, -3.0]);
        assert_eq!(levels(serde_json::json!("previous")), [-1.0]);
        assert_eq!(levels(serde_json::json!("all")), [-2.0, -3.0, -1.0]);
        // What goes to a bus that is gone is heard on the main one.
        assert_eq!(levels(serde_json::json!({ "bus": "main" })), [-3.0, -1.0]);
        assert!(levels(serde_json::json!({ "bus_fader": "main" })).is_empty());
    }

    /// A start cue can only start the previous cue or chosen cues; a stop cue also stops all or those of a bus.
    #[test]
    fn only_a_start_needs_chosen_cues() {
        let start_stop = |action| {
            CueKind::StartStop(jq_show::StartStopCue::new(
                Targets::Previous(PreviousKeyword::Previous),
                action,
            ))
        };
        assert_eq!(
            target_modes(&start_stop(StartStopAction::Start), false),
            [TargetMode::Previous, TargetMode::Cues]
        );
        let all = [TargetMode::Previous, TargetMode::Cues, TargetMode::All, TargetMode::Bus];
        assert_eq!(target_modes(&start_stop(StartStopAction::Stop), false), all);
    }

    #[test]
    fn only_fades_to_a_level_or_by_a_step_offer_the_fader_of_a_bus() {
        let offers = |kind: &CueKind| target_modes(kind, false).contains(&TargetMode::BusFader);
        for kind in CONTROL_KINDS.into_iter().filter(|kind| *kind != ControlKind::Volume) {
            assert!(!offers(&CueKind::control(kind, Targets::All(AllKeyword::All))), "{kind:?}");
        }
        for (action, offered) in
            [(VolumeAction::FadeOut, false), (VolumeAction::FadeTo, true), (VolumeAction::FadeBy, true)]
        {
            let mut kind = CueKind::control(ControlKind::Volume, Targets::All(AllKeyword::All));
            let CueKind::Volume(control) = &mut kind else { panic!() };
            control.action = action;
            assert_eq!(offers(&kind), offered, "{action:?}");
        }
    }

    #[test]
    fn a_fade_of_a_bus_keeps_the_bus_and_gets_a_time() {
        let mut fade = fade(serde_json::json!({ "bus": "foyer" })).kind;
        let duration = |kind: &CueKind| match kind {
            CueKind::Volume(control) => control.duration,
            _ => panic!(),
        };
        pick_by(&mut fade, TargetMode::BusFader, Some("main"));
        assert_eq!(fade.targets(), Some(&Targets::BusFader { bus_fader: "foyer".into() }));
        assert_eq!(duration(&fade), Some(3.0));
        if let CueKind::Volume(control) = &mut fade {
            control.duration = Some(0.5);
        }
        pick_by(&mut fade, TargetMode::Bus, Some("main"));
        assert_eq!(fade.targets(), Some(&Targets::Bus { bus: "foyer".into() }));
        pick_by(&mut fade, TargetMode::All, Some("main"));
        pick_by(&mut fade, TargetMode::BusFader, Some("main"));
        assert_eq!(fade.targets(), Some(&Targets::BusFader { bus_fader: "main".into() }));
        assert_eq!(duration(&fade), Some(0.5));

        // Told apart from one that acts on the cues of the bus.
        let mut one = cue("2", "", fade.clone());
        let show = model(vec![one.clone()]);
        let name = show.view.show.bus_name("main").to_owned();
        let status = control_status(&show, &one, false).unwrap();
        assert_eq!((status.text, status.bad), (t!("target.bus_fader", bus = name), false));
        pick_by(&mut one.kind, TargetMode::Bus, None);
        assert_eq!(control_target(&show, &one).unwrap(), format!("→ {name}"));
    }

    #[test]
    fn a_fade_of_a_bus_drops_the_sends() {
        let mut fade = fade(serde_json::json!("all")).kind;
        if let CueKind::Volume(control) = &mut fade {
            control.set_action(VolumeAction::FadeTo);
            (control.sends, control.keep_level) = (vec![jq_show::BusSend::new("foyer")], true);
        }
        let left = |kind: &CueKind| match kind {
            CueKind::Volume(control) => (control.sends.len(), control.keep_level),
            _ => panic!(),
        };
        pick_by(&mut fade, TargetMode::Bus, Some("main"));
        assert_eq!(left(&fade), (1, true));
        pick_by(&mut fade, TargetMode::BusFader, Some("main"));
        assert_eq!(left(&fade), (0, false));
    }

    #[test]
    fn a_button_offers_no_previous_cue() {
        let pause = |targets| CueKind::control(ControlKind::Pause, targets);
        let on_button = |targets| target_modes(&pause(targets), true);
        let some = [TargetMode::Cues, TargetMode::All, TargetMode::Bus];
        assert_eq!(on_button(Targets::All(AllKeyword::All)), some);
        let previous = on_button(Targets::Previous(PreviousKeyword::Previous));
        assert_eq!(previous[0], TargetMode::Previous, "what it has is shown");
    }
}
