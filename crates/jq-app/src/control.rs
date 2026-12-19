//! How control cues and cue types are named: the short type name and its colour (the cue list's type column, the
//! transport's next cue) and what a control cue acts on and does ("→ 3 Musik", "to −10,0 dB in 3,0 s").

use jq_show::{
    AllKeyword, ControlKind, Cue, CueKind, DevampMode, LoopLevel, PanCurve, PauseAction, PositionTo,
    PreviousKeyword, Show, StartStopAction, StopwatchAction, Targets, VolumeAction,
};

use crate::cue::{rate_label, rate_step_label, transpose_label};
use crate::format::{db, secs, time};

use crate::i18n::t;
use crate::model::ShowModel;
use crate::theme::color;
use crate::widgets::Choice;

/// Whether the cue is a control cue: it acts on other cues or a stopwatch.
pub fn is_control(cue: &Cue) -> bool {
    matches!(
        cue.kind,
        CueKind::StartStop(_)
            | CueKind::Pause(_)
            | CueKind::Volume(_)
            | CueKind::Pan(_)
            | CueKind::Rate(_)
            | CueKind::Position(_)
            | CueKind::ExitLoop(_)
            | CueKind::Reset(_)
            | CueKind::Stopwatch(_)
    )
}

/// The short type name of the list's type column.
pub fn type_label(cue: &Cue) -> String {
    match &cue.kind {
        CueKind::StartStop(start_stop) => match start_stop.action {
            StartStopAction::Start => t!("type.start"),
            StartStopAction::Stop => t!("type.stop"),
        },
        CueKind::Volume(_) => t!("type.fade"),
        CueKind::ExitLoop(_) => t!("type.exit_loop"),
        CueKind::Reset(_) => t!("type.reset"),
        CueKind::Stopwatch(_) => t!("type.stopwatch"),
        CueKind::Sound(_) => t!("type.sound"),
        CueKind::Playlist(_) => t!("type.playlist"),
        CueKind::Wait(_) => t!("type.wait"),
        CueKind::Osc(_) => t!("type.osc"),
        CueKind::Midi(_) => t!("type.midi"),
        CueKind::Group(_) => t!("type.group"),
        CueKind::GoTo(_) => t!("type.goto"),
        CueKind::Scene(_) => t!("type.scene"),
        CueKind::Pause(_) => t!("type.pause"),
        CueKind::Pan(_) => t!("type.pan"),
        CueKind::Rate(_) => t!("type.rate"),
        CueKind::Position(_) => t!("type.position"),
    }
}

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

/// The control type of a control cue (its `type`), `None` for another cue.
pub fn control_kind(kind: &CueKind) -> Option<ControlKind> {
    Some(match kind {
        CueKind::StartStop(_) => ControlKind::StartStop,
        CueKind::Pause(_) => ControlKind::Pause,
        CueKind::Volume(_) => ControlKind::Volume,
        CueKind::Pan(_) => ControlKind::Pan,
        CueKind::Rate(_) => ControlKind::Rate,
        CueKind::Position(_) => ControlKind::Position,
        CueKind::ExitLoop(_) => ControlKind::ExitLoop,
        CueKind::Reset(_) => ControlKind::Reset,
        CueKind::Stopwatch(_) => ControlKind::Stopwatch,
        _ => return None,
    })
}

/// What a control cue acts on (its `targets`); `None` for a stopwatch cue and other cues.
pub fn targets_of(kind: &CueKind) -> Option<&Targets> {
    match kind {
        CueKind::StartStop(control) => Some(&control.targets),
        CueKind::Pause(control) => Some(&control.targets),
        CueKind::Volume(control) => Some(&control.targets),
        CueKind::Pan(control) => Some(&control.targets),
        CueKind::Rate(control) => Some(&control.targets),
        CueKind::Position(control) => Some(&control.targets),
        CueKind::ExitLoop(control) => Some(&control.targets),
        CueKind::Reset(control) => Some(&control.targets),
        _ => None,
    }
}

/// [`targets_of`] to change.
pub fn targets_mut(kind: &mut CueKind) -> Option<&mut Targets> {
    match kind {
        CueKind::StartStop(control) => Some(&mut control.targets),
        CueKind::Pause(control) => Some(&mut control.targets),
        CueKind::Volume(control) => Some(&mut control.targets),
        CueKind::Pan(control) => Some(&mut control.targets),
        CueKind::Rate(control) => Some(&mut control.targets),
        CueKind::Position(control) => Some(&mut control.targets),
        CueKind::ExitLoop(control) => Some(&mut control.targets),
        CueKind::Reset(control) => Some(&mut control.targets),
        _ => None,
    }
}

/// Whether a control cue of `kind` can act on `cue`: start/stop and pause on any cue, loop exits on
/// sound cues and groups, the others on sound, playlist and group cues.
pub fn targetable(kind: ControlKind, cue: &Cue) -> bool {
    match kind {
        ControlKind::StartStop | ControlKind::Pause => true,
        ControlKind::ExitLoop => matches!(cue.kind, CueKind::Sound(_) | CueKind::Group(_)),
        _ => matches!(cue.kind, CueKind::Sound(_) | CueKind::Playlist(_) | CueKind::Group(_)),
    }
}

/// How a control cue picks its targets (the kinds of [`Targets`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetMode {
    Previous,
    Cues,
    All,
    Output,
}

/// The ways a control cue can pick its targets: a start cue (a start/stop cue that starts) only the previous cue
/// with sound or chosen cues, which it can start; every other one also all running cues or those on an output.
/// `on_button`: it stands on a button of the soundboard, where no cue comes before it; only one that has that target
/// all the same (linked with a cue of the list) still shows it.
pub fn target_modes(kind: &CueKind, on_button: bool) -> Vec<TargetMode> {
    let mut modes = vec![TargetMode::Previous, TargetMode::Cues];
    if !starts(kind) {
        modes.extend([TargetMode::All, TargetMode::Output]);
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
        TargetMode::Output => t!("target_mode.output"),
    }
}

/// How `targets` picks.
pub fn target_mode(targets: &Targets) -> TargetMode {
    match targets {
        Targets::Previous(_) => TargetMode::Previous,
        Targets::All(_) => TargetMode::All,
        Targets::Cues(_) => TargetMode::Cues,
        Targets::Output { .. } => TargetMode::Output,
    }
}

/// The targets a newly chosen mode starts with: no cues yet, or the first output ("main" without one).
pub fn targets_for(mode: TargetMode, first_output: Option<&str>) -> Targets {
    match mode {
        TargetMode::Previous => Targets::Previous(PreviousKeyword::Previous),
        TargetMode::All => Targets::All(AllKeyword::All),
        TargetMode::Cues => Targets::Cues(Vec::new()),
        TargetMode::Output => Targets::Output { output: first_output.unwrap_or("main").to_owned() },
    }
}

/// The curves of a pan or rate change.
pub fn pan_curve_choices() -> Vec<Choice<PanCurve>> {
    vec![
        Choice::new(PanCurve::SCurve, t!("pan_curve.s_curve")),
        Choice::new(PanCurve::Linear, t!("pan_curve.linear")),
    ]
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

/// A cue type's full name, the inspector's type badge.
pub fn type_title(kind: &CueKind) -> String {
    match kind {
        CueKind::Sound(_) => t!("type_title.sound"),
        CueKind::Playlist(_) => t!("type_title.playlist"),
        CueKind::Group(_) => t!("type_title.group"),
        CueKind::Wait(_) => t!("type_title.wait"),
        CueKind::Osc(_) => t!("type_title.osc"),
        CueKind::Midi(_) => t!("type_title.midi"),
        CueKind::GoTo(_) => t!("type_title.goto"),
        CueKind::Scene(_) => t!("type_title.scene"),
        CueKind::StartStop(_) => t!("type_title.start_stop"),
        CueKind::Pause(_) => t!("type_title.pause"),
        CueKind::Volume(_) => t!("type_title.volume"),
        CueKind::Pan(_) => t!("type_title.pan"),
        CueKind::Rate(_) => t!("type_title.rate"),
        CueKind::Position(_) => t!("type_title.position"),
        CueKind::ExitLoop(_) => t!("type_title.exit_loop"),
        CueKind::Reset(_) => t!("type_title.reset"),
        CueKind::Stopwatch(_) => t!("type_title.stopwatch"),
    }
}

/// The colour of a cue type's name, `0xrrggbb`.
pub fn type_color(kind: &CueKind) -> u32 {
    match kind {
        CueKind::Sound(_) | CueKind::Playlist(_) => color::PRIMARY,
        CueKind::Wait(_) | CueKind::GoTo(_) | CueKind::Stopwatch(_) => color::FG_2,
        CueKind::Osc(_) | CueKind::Midi(_) | CueKind::StartStop(_) => color::GO,
        CueKind::Group(_) | CueKind::Scene(_) => color::FG,
        CueKind::Pause(_) => color::PAUSE,
        CueKind::Volume(_) | CueKind::Pan(_) | CueKind::Rate(_) | CueKind::Reset(_) => color::FADE,
        CueKind::Position(_) => color::PROGRESS,
        CueKind::ExitLoop(_) => color::VAMP,
    }
}

/// Whether a control cue can act on the cue: sound and playlist cues, groups with one of them inside.
fn accepts_control_changes(cue: &Cue) -> bool {
    match &cue.kind {
        CueKind::Sound(_) | CueKind::Playlist(_) => true,
        CueKind::Group(group) => group.cues.iter().any(accepts_control_changes),
        _ => false,
    }
}

/// The nearest previous cue in the same list that control cues can act on, which a control cue targeting "previous"
/// acts on.
pub fn previous_of<'a>(show: &'a ShowModel, cue: &Cue) -> Option<&'a Cue> {
    let siblings = show.siblings_of(cue.id);
    let at = siblings.iter().position(|other| other.id == cue.id)?;
    siblings[..at].iter().rev().find(|other| accepts_control_changes(other))
}

/// What a control cue acts on (`controlStatus(…).text`): "→ 3 Musik", "→ 3, 5", "→ all", "→ Main", the stopwatch's
/// name; "no target" and the like when it has none. `None` for a cue that is no control cue.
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
            let Some(watch) = &stopwatch.watch else {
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
        CueKind::Volume(control) => {
            let info = match (control.action, control.duration) {
                (VolumeAction::FadeStop, Some(duration)) => t!("control.fade_out_in", time = secs(duration)),
                (VolumeAction::FadeStop, None) => t!("control.target_fade"),
                (VolumeAction::FadeTo, Some(duration)) => {
                    t!("control.to_level_in", level = db(control.volume_db), time = secs(duration))
                }
                (VolumeAction::FadeTo, None) => t!("control.to_level", level = db(control.volume_db)),
                (VolumeAction::FadeBy, duration) => {
                    let step = t!("control.by", step = db(Some(control.volume_db.unwrap_or(0.0))));
                    format!("{step}{}", within(duration.unwrap_or(0.0)))
                }
            };
            (&control.targets, Some(info))
        }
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
                DevampMode::LoopEnd => t!("exit.loop_end"),
                DevampMode::NextMark => t!("exit.next_mark"),
                DevampMode::Immediate => t!("exit.immediate"),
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
        Targets::Output { output } => {
            let name =
                show.outputs.iter().find(|other| &other.id == output).map_or(output, |found| &found.name);
            (format!("→ {name}"), false)
        }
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
    use crate::model::View;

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
        assert!(is_control(&fade));
        assert_eq!(type_color(&fade.kind), color::FADE);
        assert!(!is_control(&sound("1", "Music")));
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

    /// A start cue can only start the previous cue or chosen cues; a stop cue also stops all or those on an output.
    #[test]
    fn only_a_start_needs_chosen_cues() {
        let start_stop = |action| {
            CueKind::StartStop(jq_show::StartStopCue {
                targets: Targets::Previous(PreviousKeyword::Previous),
                action,
                from: None,
            })
        };
        assert_eq!(
            target_modes(&start_stop(StartStopAction::Start), false),
            [TargetMode::Previous, TargetMode::Cues]
        );
        let all = [TargetMode::Previous, TargetMode::Cues, TargetMode::All, TargetMode::Output];
        assert_eq!(target_modes(&start_stop(StartStopAction::Stop), false), all);
    }

    #[test]
    fn a_button_offers_no_previous_cue() {
        let pause = |targets| CueKind::control(ControlKind::Pause, targets);
        let on_button = |targets| target_modes(&pause(targets), true);
        let some = [TargetMode::Cues, TargetMode::All, TargetMode::Output];
        assert_eq!(on_button(Targets::All(AllKeyword::All)), some);
        let previous = on_button(Targets::Previous(PreviousKeyword::Previous));
        assert_eq!(previous[0], TargetMode::Previous, "what it has is shown");
    }
}
