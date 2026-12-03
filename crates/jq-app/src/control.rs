//! Control cues and cue types as `app/src/lib/control.ts` names them: the short type name and its colour (the cue
//! list's type column, the transport's next cue) and what a control cue acts on and does (`controlStatus`: "→ 3
//! Musik", "to −10,0 dB in 3,0 s").

use jq_show::{
    ControlKind, Cue, CueKind, DevampMode, LoopLevel, PauseAction, PositionTo, Show, StartStopAction,
    StopwatchAction, Targets, VolumeAction,
};

use crate::cue::{rate_label, transpose_label};
use crate::format::{db, secs, time};

use crate::i18n::t;
use crate::model::ShowModel;
use crate::theme::color;

/// Whether the cue is a control cue (`isControl`): it acts on other cues or a stopwatch.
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

/// The short type name of the list's type column (`typeLabel`).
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

/// The control types in the web UI's order (`controlLabels`), for the inspector's type select.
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

/// A control type's name (`controlLabels`).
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

/// A cue type's full name, the inspector's type badge (`typeTitles`).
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

/// The colour of a cue type's name (`typeColors`), `0xrrggbb`.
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

/// Whether a control cue can act on the cue: sound and playlist cues, groups with one of them inside
/// (`acceptsControlChanges`).
fn accepts_control_changes(cue: &Cue) -> bool {
    match &cue.kind {
        CueKind::Sound(_) | CueKind::Playlist(_) => true,
        CueKind::Group(group) => group.cues.iter().any(accepts_control_changes),
        _ => false,
    }
}

/// The nearest previous cue in the same list that control cues can act on (`previousOf`), which a control cue
/// targeting "previous" acts on.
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

/// What the cue list shows of a control cue that is not running (`controlStatus`).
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
            };
            (&control.targets, Some(info))
        }
        CueKind::Pan(control) => {
            (&control.targets, Some(format!("{}{}", pan_label(control.pan), within(control.duration))))
        }
        CueKind::Rate(control) => {
            let parts: Vec<String> = [control.rate.map(rate_label), control.transpose.map(transpose_label)]
                .into_iter()
                .flatten()
                .collect();
            let what = if parts.is_empty() { t!("control.no_change") } else { parts.join(", ") };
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

/// "L 50 %", "Center", "R 100 %" (`panLabel`).
pub fn pan_label(pan: f64) -> String {
    if pan.abs() < 0.005 {
        return t!("pan.center");
    }
    format!("{} {} %", if pan < 0.0 { "L" } else { "R" }, (pan.abs() * 100.0).round())
}

/// `positionInfo`.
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

/// `targetsText`: the text and whether it has no target.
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
                [one] => (format!("→ {} {}", one.number, one.title).trim_end().to_owned(), false),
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
}
