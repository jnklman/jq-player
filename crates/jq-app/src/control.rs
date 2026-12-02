//! Control cues and cue types as `app/src/lib/control.ts` names them: the short type name and its colour (the cue
//! list's type column, the transport's next cue) and what a control cue acts on ("→ 3 Musik"). Only what a ported
//! region shows; the cue list adds the rest (`controlStatus`'s `info`) when it is ported.

use jq_show::{Cue, CueKind, Show, StartStopAction, Targets};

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
    let targets = match &cue.kind {
        CueKind::Stopwatch(stopwatch) => {
            let Some(watch) = &stopwatch.watch else {
                return Some(t!("status.no_stopwatch"));
            };
            let found = show.view.show.stopwatches.iter().find(|other| &other.id == watch);
            return Some(found.map_or_else(|| t!("status.stopwatch_missing"), |found| found.name.clone()));
        }
        CueKind::StartStop(control) => &control.targets,
        CueKind::Pause(control) => &control.targets,
        CueKind::Volume(control) => &control.targets,
        CueKind::Pan(control) => &control.targets,
        CueKind::Rate(control) => &control.targets,
        CueKind::Position(control) => &control.targets,
        CueKind::ExitLoop(control) => &control.targets,
        CueKind::Reset(control) => &control.targets,
        _ => return None,
    };
    Some(targets_text(targets, previous_of(show, cue), show, &show.view.show))
}

/// `targetsText`.
fn targets_text(targets: &Targets, previous: Option<&Cue>, model: &ShowModel, show: &Show) -> String {
    match targets {
        Targets::All(_) => t!("target.all"),
        Targets::Previous(_) => match previous {
            Some(previous) => {
                let name = if previous.number.is_empty() { &previous.title } else { &previous.number };
                format!("→ {name}")
            }
            None => t!("status.no_target"),
        },
        Targets::Output { output } => {
            let name =
                show.outputs.iter().find(|other| &other.id == output).map_or(output, |found| &found.name);
            format!("→ {name}")
        }
        Targets::Cues(ids) => {
            let named: Vec<&Cue> = ids.iter().filter_map(|&id| model.cue(id)).collect();
            match named.as_slice() {
                [] => t!("status.no_target"),
                [one] => format!("→ {} {}", one.number, one.title).trim_end().to_owned(),
                many => {
                    let numbers: Vec<&str> = many
                        .iter()
                        .map(|cue| if cue.number.is_empty() { "?" } else { cue.number.as_str() })
                        .collect();
                    format!("→ {}", numbers.join(", "))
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
            t!("target.all")
        );
        assert_eq!(
            targets_text(&Targets::Previous(PreviousKeyword::Previous), None, &show, &show.view.show),
            t!("status.no_target")
        );
    }
}
