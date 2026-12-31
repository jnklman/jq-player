//! How control cues are named: what a control cue acts on and does ("→ 3 Musik", "to −10,0 dB in 3,0 s").

use jq_show::{
    BusSend, ControlKind, Cue, CueKind, EffectCue, EffectRef, EffectType, ExitMode, LoopLevel, PauseAction,
    PositionTo, Show, StartStopAction, StopwatchAction, TargetMode, Targets, VolumeAction, VolumeCue,
    sends_to, with_inner,
};

use crate::cue::{rate_label, rate_step_label, transpose_label};
use crate::format::{db, secs, time};

use crate::i18n::t;
use crate::model::ShowModel;
use crate::widgets::Choice;

/// The control types in the order the inspector's type select offers them.
pub const CONTROL_KINDS: [ControlKind; 10] = [
    ControlKind::StartStop,
    ControlKind::Pause,
    ControlKind::Volume,
    ControlKind::Pan,
    ControlKind::Rate,
    ControlKind::Effect,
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
        ControlKind::Effect => t!("control.effect"),
        ControlKind::Position => t!("control.position"),
        ControlKind::ExitLoop => t!("control.exit_loop"),
        ControlKind::Reset => t!("control.reset"),
        ControlKind::Stopwatch => t!("control.stopwatch"),
    }
}

/// A [`TargetMode`]'s name.
pub fn target_mode_label(mode: TargetMode) -> String {
    match mode {
        TargetMode::Previous => t!("target_mode.previous"),
        TargetMode::Trigger => t!("target_mode.trigger"),
        TargetMode::Cues => t!("target_mode.cues"),
        TargetMode::All => t!("target_mode.all"),
        TargetMode::Bus => t!("target_mode.bus"),
        TargetMode::BusFader => t!("target_mode.bus_fader"),
        TargetMode::BusEffects => t!("target_mode.bus_effects"),
    }
}

/// The name of a kind of effect.
pub fn effect_label(kind: EffectType) -> String {
    match kind {
        EffectType::Eq => t!("fx.eq"),
        EffectType::Delay => t!("fx.delay"),
        EffectType::Reverb => t!("fx.reverb"),
        EffectType::Compressor => t!("fx.compressor"),
        EffectType::Gate => t!("fx.gate"),
        EffectType::Limiter => t!("fx.limiter"),
        EffectType::Lofi => t!("fx.lofi"),
        EffectType::Stereo => t!("fx.stereo"),
    }
}

/// An effect by its place in a chain: "Reverb", "Reverb 2".
pub fn effect_name(effect: EffectRef) -> String {
    let label = effect_label(effect.kind);
    if effect.number > 1 { format!("{label} {}", effect.number) } else { label }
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

/// The one cue that a control cue acts on without naming it: the previous one or that with its trigger.
pub fn implied_target<'a>(show: &'a ShowModel, cue: &Cue) -> Option<&'a Cue> {
    let targets = cue.kind.targets()?;
    let implied = matches!(targets, Targets::Previous(_) | Targets::Trigger(_));
    let found = implied.then(|| show.view.show.chosen_targets(cue.id, targets))?;
    found.first().and_then(|&id| show.cue(id))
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
            let found = show.view.show.stopwatch(watch);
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
        CueKind::Effect(control) => (&control.targets, Some(effects_info(control))),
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
    let (text, bad) = targets_text(targets, implied_target(show, cue), show, &show.view.show);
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

/// What an effect cue does: "Reverb, EQ 2 in 3,0 s", the effects it changes; only how many where there are more than two.
fn effects_info(control: &EffectCue) -> String {
    let names: Vec<String> = control.included().iter().map(|(named, _)| effect_name(*named)).collect();
    let what = match names.len() {
        0 => return t!("control.no_change"),
        1 | 2 => names.join(", "),
        count => t!("control.effects", count = count),
    };
    format!("{what}{}", within(control.duration))
}

/// What a volume cue can fade of a cue with sound.
#[derive(Clone, Debug, PartialEq)]
pub struct Sounding {
    pub volume_db: f64,
    /// Where it is heard ([`Show::heard_sends`]).
    pub sends: Vec<BusSend>,
}

/// The sound and playlist cues that the control cue `cue` can act on by its targets, as the show has them saved: the
/// chosen ones with what is in groups, the previous one, the one with the trigger, those of a bus, or all; none for the
/// fader or the effects of a bus.
pub fn sounding_targets(show: &ShowModel, cue: &Cue) -> Vec<Sounding> {
    let model = &show.view.show;
    let Some(targets) = cue.kind.targets() else { return Vec::new() };
    let (found, bus) = match targets {
        Targets::BusFader { .. } | Targets::BusEffects { .. } => return Vec::new(),
        Targets::All(_) => (model.all(), None),
        Targets::Bus { bus } => (model.all(), Some(bus)),
        Targets::Previous(_) | Targets::Trigger(_) | Targets::Cues(_) => {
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
            let step = format!("{}{}", if by < 0.0 { "\u{2212}" } else { "+" }, secs(by.abs()));
            t!("position.info_relative", step = step)
        }
        PositionTo::Mark { index } => t!("position.info_mark", index = index),
        PositionTo::NextMark => t!("position.info_next_mark"),
        PositionTo::PreviousMark => t!("position.info_previous_mark"),
    }
}

/// What a control cue acts on as a text (`implied`: its [`implied_target`]), and whether it has no target.
fn targets_text(targets: &Targets, implied: Option<&Cue>, model: &ShowModel, show: &Show) -> (String, bool) {
    let none = || (t!("status.no_target"), true);
    match targets {
        Targets::All(_) => (t!("target.all"), false),
        Targets::Previous(_) | Targets::Trigger(_) => match implied {
            Some(cue) => {
                let name = if cue.number.is_empty() { &cue.title } else { &cue.number };
                (format!("→ {name}"), false)
            }
            None => none(),
        },
        Targets::Bus { bus } => (format!("→ {}", show.bus_name(bus)), false),
        Targets::BusFader { bus_fader } => (t!("target.bus_fader", bus = show.bus_name(bus_fader)), false),
        Targets::BusEffects { bus_effects } => {
            (t!("target.bus_effects", bus = show.bus_name(bus_effects)), false)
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
    use jq_show::{AllKeyword, Bus, PreviousKeyword};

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

    /// An own cue of a trigger names the cue that starts it, which is its implied target.
    #[test]
    fn the_triggering_cue_is_named() {
        let own = fade(serde_json::json!("trigger"));
        let start = jq_show::CueStart::Own(Box::new(own.clone()));
        let mut music = sound("7", "Music");
        if let CueKind::Sound(sound) = &mut music.kind {
            sound.marks = vec![jq_show::Mark::trigger(1.0, Some(start))];
        }
        let show = model(vec![sound("1", "Rain"), music]);
        assert_eq!(control_target(&show, &own).unwrap(), "→ 7");
        assert_eq!(sounding_targets(&show, &own).len(), 1);
        let listed = fade(serde_json::json!("trigger"));
        assert!(control_status(&show, &listed, false).unwrap().bad, "nothing triggers it");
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
    fn an_effect_cue_names_what_it_changes() {
        crate::i18n::testing::speak(jq_i18n::Lang::En);
        let info = |effects: &[(&str, bool)], duration: f64| {
            let held = effects.iter().enumerate().map(|(i, (kind, _))| {
                serde_json::json!({ "id": format!("00000000-0000-0000-0000-00000000000{i}"), "kind": kind })
            });
            let held: Vec<_> = held.collect();
            let alone = held.iter().zip(effects).filter(|(_, (_, included))| !included);
            let alone: Vec<_> = alone.map(|(effect, _)| effect["id"].clone()).collect();
            let cue = serde_json::json!({ "id": jq_show::CueId::new(), "type": "effect",
                "targets": { "bus_effects": "main" }, "effects": held, "left_alone": alone,
                "duration": duration });
            let cue: Cue = serde_json::from_value(cue).unwrap();
            let show = model(vec![cue.clone()]);
            let status = control_status(&show, &cue, false).unwrap();
            let bus = show.view.show.bus_name("main");
            assert_eq!((status.text, status.bad), (format!("→ effects: {bus}"), false));
            status.info.unwrap()
        };
        let two = [("eq", true), ("reverb", false), ("reverb", true), ("delay", false)];
        assert_eq!(info(&two, 0.0), "EQ, Reverb 2");
        assert_eq!(info(&two, 3.0), "EQ, Reverb 2 in 3.0 s");
        assert_eq!(info(&[("eq", true), ("reverb", true), ("limiter", true)], 0.0), "3 effects");
        assert_eq!(info(&[], 3.0), "no change");
        assert_eq!(info(&[("eq", false)], 3.0), "no change");
    }

    /// Told apart from one that acts on the cues of the bus.
    #[test]
    fn a_fade_of_a_bus_is_named() {
        let one = fade(serde_json::json!({ "bus_fader": "main" }));
        let show = model(vec![one.clone()]);
        let name = show.view.show.bus_name("main").to_owned();
        let status = control_status(&show, &one, false).unwrap();
        assert_eq!((status.text, status.bad), (t!("target.bus_fader", bus = name), false));
        let cues = fade(serde_json::json!({ "bus": "main" }));
        assert_eq!(control_target(&show, &cues).unwrap(), format!("→ {name}"));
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
}
