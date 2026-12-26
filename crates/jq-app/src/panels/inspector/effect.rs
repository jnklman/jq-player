//! What a control, wait or group cue does, for one cue or several of the same type, and how a loop is left (shared with
//! the second trigger "Exit loop").

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, SharedString, Window};
use jq_show::{
    Cue, CueKind, ExitLoop, FadeCurve, LoopLevel, PAN_RANGE, PositionTo, RATE_MAX, RATE_MIN, RATE_STEP_MAX,
    StartFade, StartStopAction, StartStopCue, TRANSPOSE_MAX, VolumeAction, VolumeCue,
};

use super::curves::CurveField;
use super::edit::{CueEdit, Shared, patch, shared};
use super::fade_levels::FadeLevels;
use super::rows::{
    FieldRow, NumberRow, Rows, number_control, number_row, select_row, switch_line, toggle_row,
};
use crate::control::{PositionKind, pan_label, position_choices, position_kind, position_of};
use crate::curve::Way;
use crate::format::db;
use crate::i18n::t;
use crate::options::{
    exit_level_choices, exit_mode_choices, group_mode_choices, pause_action_choices, relative_choices,
    volume_action_choices,
};
use crate::widgets::{NumberSpec, SliderField, SliderSpec, Toggle, hint, select};

/// How a start cue's targets fade in where it starts them: from there (over their own fade-in time or the start
/// cue's) or as their file has it.
fn start_fade_rows(
    edit: &CueEdit,
    control: &StartStopCue,
    rows: &Rows,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldRow> {
    let items = vec![
        Toggle { value: StartFade::Here, label: t!("effect.start_fade.here").into() },
        Toggle { value: StartFade::File, label: t!("effect.start_fade.file").into() },
    ];
    let fade = toggle_row(
        rows,
        "start-fade",
        t!("effect.start_fade").into(),
        t!("effect.start_fade").into(),
        items,
        Some(control.start_fade),
        rows.setter.write(|cue, fade: &StartFade| {
            if let CueKind::StartStop(control) = &mut cue.kind {
                control.start_fade = *fade;
            }
        }),
        window,
        cx,
    );
    let told = match control.start_fade {
        StartFade::Here => t!("effect.start_fade.here_hint"),
        StartFade::File => t!("effect.start_fade.file_hint"),
    };
    let mut out = vec![fade.child(hint(told)).sub()];
    if control.start_fade == StartFade::Here {
        let time = NumberRow {
            unit: Some("s".into()),
            min: Some(0.0),
            optional: true,
            placeholder: t!("effect.start_fade_own").into(),
            ..NumberRow::new("start-fade-time", t!("effect.start_fade_time"))
        };
        let value = edit.value(|cue| match &cue.kind {
            CueKind::StartStop(control) => control.fade_in,
            _ => None,
        });
        let time = number_row(
            rows,
            time,
            value,
            |cue, secs| {
                if let CueKind::StartStop(control) = &mut cue.kind {
                    control.fade_in = secs;
                }
            },
            window,
            cx,
        );
        out.push(time.sub());
    }
    out
}

/// The rows of the edited cues' effect; nothing for several cues of a type whose effect is edited one at a time.
pub fn effect_rows(edit: &CueEdit, rows: &Rows, window: &mut Window, cx: &mut App) -> Vec<FieldRow> {
    let Some(first) = edit.cues().first() else {
        return Vec::new();
    };
    let single = edit.single();
    let setter = &rows.setter;
    let duration = || NumberRow {
        unit: Some("s".into()),
        min: Some(0.0),
        ..NumberRow::new("duration", t!("field.duration"))
    };
    match (&first.kind, single.map(|cue| &cue.kind)) {
        (CueKind::StartStop(_), Some(CueKind::StartStop(control))) => {
            let items = vec![
                Toggle { value: StartStopAction::Start, label: t!("effect.start").into() },
                Toggle { value: StartStopAction::Stop, label: t!("effect.stop").into() },
            ];
            let action = toggle_row(
                rows,
                "action",
                t!("field.action").into(),
                t!("field.action").into(),
                items,
                Some(control.action),
                setter.write(|cue, action: &StartStopAction| {
                    if let CueKind::StartStop(control) = &mut cue.kind {
                        control.set_action(*action);
                    }
                }),
                window,
                cx,
            );
            if control.action != StartStopAction::Start {
                return vec![action];
            }
            let from = NumberRow {
                unit: Some("s".into()),
                min: Some(0.0),
                optional: true,
                placeholder: t!("effect.start_point").into(),
                ..NumberRow::new("from", t!("effect.start_from"))
            };
            let value = edit.value(|cue| match &cue.kind {
                CueKind::StartStop(control) => control.from,
                _ => None,
            });
            let from = number_row(
                rows,
                from,
                value,
                |cue, from| {
                    if let CueKind::StartStop(control) = &mut cue.kind {
                        control.from = from;
                    }
                },
                window,
                cx,
            );
            let mut out = vec![action.child(hint(t!("effect.paused_resume"))), from.sub()];
            if control.from.is_some() {
                out.extend(start_fade_rows(edit, control, rows, window, cx));
            }
            out
        }
        (CueKind::Pause(_), _) => {
            let value = edit.value(|cue| match &cue.kind {
                CueKind::Pause(control) => Some(control.action),
                _ => None,
            });
            vec![select_row(
                rows,
                "action",
                t!("field.action"),
                pause_action_choices(),
                lift(value),
                setter.write(|cue, action| {
                    if let CueKind::Pause(control) = &mut cue.kind {
                        control.action = *action;
                    }
                }),
            )]
        }
        (CueKind::Volume(_), _) => volume_rows(edit, rows, duration(), window, cx),
        (CueKind::Pan(_), _) => pan_rows(edit, rows, duration(), window, cx),
        (CueKind::Rate(_), _) => rate_rows(edit, rows, duration(), window, cx),
        (CueKind::Effect(_), Some(_)) => effect_fade_rows(edit, rows, duration(), window, cx),
        (CueKind::Position(_), Some(CueKind::Position(control))) => {
            position_rows(edit, rows, control.to, window, cx)
        }
        (CueKind::ExitLoop(_), Some(CueKind::ExitLoop(control))) => {
            let setter = setter.clone();
            exit_loop_fields(
                rows,
                "exit",
                control.exit,
                false,
                move |exit, _, cx| {
                    setter.set(
                        patch(move |cue| {
                            if let CueKind::ExitLoop(control) = &mut cue.kind {
                                control.exit = exit;
                            }
                        }),
                        false,
                        cx,
                    )
                },
                window,
                cx,
            )
        }
        (CueKind::ExitLoop(_), _) => {
            let mode = edit.value(|cue| match &cue.kind {
                CueKind::ExitLoop(control) => Some(control.exit.mode),
                _ => None,
            });
            let level = edit.value(|cue| match &cue.kind {
                CueKind::ExitLoop(control) => Some(control.exit.level),
                _ => None,
            });
            vec![
                select_row(
                    rows,
                    "mode",
                    t!("exitloop.exit"),
                    exit_mode_choices(),
                    lift(mode),
                    setter.write(|cue, mode| {
                        if let CueKind::ExitLoop(control) = &mut cue.kind {
                            control.exit.mode = *mode;
                        }
                    }),
                ),
                select_row(
                    rows,
                    "level",
                    t!("exitloop.level"),
                    exit_level_choices(),
                    lift(level),
                    setter.write(|cue, level| {
                        if let CueKind::ExitLoop(control) = &mut cue.kind {
                            control.exit.level = *level;
                        }
                    }),
                ),
            ]
        }
        (CueKind::Reset(_), _) => {
            let value = edit.value(|cue| match &cue.kind {
                CueKind::Reset(control) => Some(control.duration),
                _ => None,
            });
            let row = number_row(
                rows,
                duration(),
                value,
                |cue, duration| {
                    if let (CueKind::Reset(control), Some(duration)) = (&mut cue.kind, duration) {
                        control.duration = duration;
                    }
                },
                window,
                cx,
            );
            vec![row.child(hint(t!("effect.reset_hint")))]
        }
        (CueKind::Wait(_), _) => {
            let value = edit.value(|cue| match &cue.kind {
                CueKind::Wait(wait) => Some(wait.duration),
                _ => None,
            });
            let row = number_row(
                rows,
                duration(),
                value,
                |cue, duration| {
                    if let (CueKind::Wait(wait), Some(duration)) = (&mut cue.kind, duration) {
                        wait.duration = duration;
                    }
                },
                window,
                cx,
            );
            vec![row.child(hint(t!("effect.wait_hint")))]
        }
        (CueKind::Group(_), _) => {
            let value = edit.value(|cue| match &cue.kind {
                CueKind::Group(group) => Some(group.mode),
                _ => None,
            });
            vec![select_row(
                rows,
                "mode",
                t!("type.start"),
                group_mode_choices(),
                lift(value),
                setter.write(|cue, mode| {
                    if let CueKind::Group(group) = &mut cue.kind {
                        group.mode = *mode;
                    }
                }),
            )]
        }
        _ => Vec::new(),
    }
}

/// Duration and curve of an effect cue; what it changes has a group of its own ([`super::effect_state`]).
fn effect_fade_rows(
    edit: &CueEdit,
    rows: &Rows,
    duration: NumberRow,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldRow> {
    let read = |cue: &Cue| match &cue.kind {
        CueKind::Effect(control) => Some(control.duration),
        _ => None,
    };
    let write = |cue: &mut Cue, secs: Option<f64>| {
        if let (CueKind::Effect(control), Some(secs)) = (&mut cue.kind, secs) {
            control.duration = secs;
        }
    };
    let duration = number_row(rows, duration, edit.value(read), write, window, cx);
    let curve = CurveField {
        id: "curve-effect",
        way: Way::Value,
        name: t!("field.curve"),
        default: FadeCurve::S_CURVE,
        secs: read,
        read: |cue| match &cue.kind {
            CueKind::Effect(control) => Some(control.curve.clone()),
            _ => None,
        },
        write: |cue, curve| {
            if let CueKind::Effect(control) = &mut cue.kind {
                control.curve = curve;
            }
        },
        mirror: None,
    };
    vec![duration, FieldRow::new(t!("field.curve")).child(curve.button(edit, rows, cx))]
}

/// A shared `Option` read from cues that all have it (the rows are only shown for cues of one type) as the value.
fn lift<T>(value: Shared<Option<T>>) -> Shared<T> {
    match value {
        Shared::Same(Some(value)) => Shared::Same(value),
        _ => Shared::Mixed,
    }
}

/// Action, target level (all "fade to") or step (all "by a step"), duration (empty: the targets' own fade time) and
/// curve of fade cues. Fades of cues can also fade sends ([`super::fade_levels`]): once one does, a line for each level
/// takes the place of the one number. If all of them fade a bus, the level is that of a fader, within the limits of
/// busses, and one without a duration moves it at once.
fn volume_rows(
    edit: &CueEdit,
    rows: &Rows,
    duration: NumberRow,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldRow> {
    let setter = &rows.setter;
    let volume = |cue: &Cue| match &cue.kind {
        CueKind::Volume(control) => Some(control.clone()),
        _ => None,
    };
    let action = edit.value(|cue| volume(cue).map(|control| control.action));
    let shared_action = lift(action.clone()).shown();
    let mut found = vec![select_row(
        rows,
        "action",
        t!("field.action"),
        volume_action_choices(),
        lift(action),
        setter.write(|cue, action| {
            if let CueKind::Volume(control) = &mut cue.kind {
                control.set_action(*action);
            }
        }),
    )];
    let on_busses =
        edit.cues().iter().all(|cue| volume(cue).is_some_and(|control| control.fades_bus().is_some()));
    let limits = rows.store.read(cx).show.as_ref().map(|show| show.view.show.level_limits.of_busses());
    let limits = limits.filter(|_| on_busses);
    let level = match shared_action {
        Some(VolumeAction::FadeTo) if on_busses => Some(("volume_db", t!("effect.fader_level"))),
        Some(VolumeAction::FadeTo) => Some(("volume_db", t!("effect.target_level"))),
        Some(VolumeAction::FadeBy) => Some(("volume_step", t!("effect.step"))),
        _ => None,
    };
    let sends = shared_action.filter(|_| {
        edit.cues().iter().all(|cue| volume(cue).is_some_and(|control| control.can_fade_sends()))
    });
    let sends = sends.map(|action| FadeLevels::new(edit, rows, action == VolumeAction::FadeBy, cx));
    if let Some(levels) = sends.as_ref().filter(|levels| !levels.only_cue_level()) {
        found.push(levels.row(window, cx).sub());
    } else if let Some((key, label)) = level {
        let to_level = limits.filter(|_| shared_action == Some(VolumeAction::FadeTo));
        let target = NumberRow {
            unit: Some("dB".into()),
            step: 0.5,
            max: to_level.map(|limits| limits.max_db),
            ..NumberRow::new(key, label)
        };
        // Among fades of cues and busses there may be some that leave the level as it is.
        let fades = |control: &VolumeCue| control.fades_level() || control.fades_bus().is_some();
        let own: Vec<Cue> =
            edit.cues().iter().filter(|cue| volume(cue).is_some_and(|c| fades(&c))).cloned().collect();
        let value = shared(&own, |cue| volume(cue).and_then(|control| control.volume_db));
        let value = value.unwrap_or(Shared::Mixed);
        let row = number_row(
            rows,
            target,
            value,
            move |cue, level| {
                if let (CueKind::Volume(control), Some(level)) = (&mut cue.kind, level)
                    && fades(control)
                {
                    control.volume_db = Some(level);
                }
            },
            window,
            cx,
        );
        let range = to_level.map(|limits| {
            hint(t!("effect.fader_range", min = db(Some(limits.min_db)), max = db(Some(limits.max_db))))
        });
        let add = sends.as_ref().map(|levels| levels.add_buttons());
        found.push(row.children(range).children(add).sub());
    }
    let without = if on_busses { t!("control.at_once") } else { t!("control.target_fade") };
    let duration = NumberRow { optional: true, placeholder: without.into(), ..duration };
    let value = edit.value(|cue| volume(cue).and_then(|control| control.duration));
    found.push(number_row(
        rows,
        duration,
        value,
        |cue, duration| {
            if let CueKind::Volume(control) = &mut cue.kind {
                control.duration = duration;
            }
        },
        window,
        cx,
    ));
    let stops = |cue: &Cue| volume(cue).is_some_and(|control| control.action == VolumeAction::FadeOut);
    let curve = CurveField {
        id: "curve-effect",
        // Fades to a level may go up as well.
        way: if edit.cues().iter().all(stops) { Way::Out } else { Way::Level },
        name: t!("field.curve"),
        default: FadeCurve::SLOW_TOP,
        secs: |cue| match &cue.kind {
            CueKind::Volume(control) => control.duration,
            _ => None,
        },
        read: |cue| match &cue.kind {
            CueKind::Volume(control) => Some(control.curve.clone()),
            _ => None,
        },
        write: |cue, curve| {
            if let CueKind::Volume(control) = &mut cue.kind {
                // Slow at the top whichever way it goes, should the cue fade up one day.
                control.curve = if curve == FadeCurve::FADE_OUT { FadeCurve::SLOW_TOP } else { curve };
            }
        },
        mirror: None,
    };
    found.push(FieldRow::new(t!("field.curve")).child(curve.button(edit, rows, cx)));
    found
}

/// Whether it goes to a value or by a step; the pan of one cue as a slider, of several as a number, or the step in
/// percent; duration and curve.
fn pan_rows(
    edit: &CueEdit,
    rows: &Rows,
    duration: NumberRow,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldRow> {
    let setter = &rows.setter;
    let read = |cue: &Cue| match &cue.kind {
        CueKind::Pan(control) => Some(control.clone()),
        _ => None,
    };
    let write_pan = |pan: f64| {
        patch(move |cue| {
            if let CueKind::Pan(control) = &mut cue.kind {
                control.pan = pan.clamp(*PAN_RANGE.start(), *PAN_RANGE.end());
            }
        })
    };
    let relative = lift(edit.value(|cue| read(cue).map(|control| control.relative)));
    let action = select_row(
        rows,
        "action",
        t!("field.action"),
        relative_choices(),
        relative.clone(),
        setter.write(|cue, relative| {
            if let CueKind::Pan(control) = &mut cue.kind {
                control.set_relative(*relative);
            }
        }),
    );
    let pan_row = match (relative.shown(), edit.single().and_then(read)) {
        (None, _) => None,
        (Some(true), _) => {
            let row = NumberRow {
                unit: Some("%".into()),
                step: 1.0,
                min: Some(-100.0),
                max: Some(100.0),
                ..NumberRow::new("pan_step", t!("effect.step"))
            };
            // Without the noise of the fraction it is kept as.
            let percent = |pan: f64| (pan * 10_000.0).round() / 100.0;
            let value = edit.value(|cue| read(cue).map(|control| percent(control.pan)));
            let row = number_row(
                rows,
                row,
                value,
                |cue, step| {
                    if let (CueKind::Pan(control), Some(step)) = (&mut cue.kind, step) {
                        control.pan = step / 100.0;
                    }
                },
                window,
                cx,
            );
            Some(row.child(hint(t!("effect.negative_left"))))
        }
        (Some(false), Some(control)) => {
            let pan = control.pan;
            let label: SharedString = t!("control.pan").into();
            let slider = pan_slider(label.clone(), window, cx);
            let (commit, typed) = (setter.clone(), setter.clone());
            // Sent where the drag ends, not while it goes: the cue's pan is where it goes to when it runs, nothing that
            // sounds now.
            slider.update(cx, |slider, cx| {
                slider.on_commit(move |pan, _, cx| commit.set(write_pan(pan), false, cx));
                slider.on_number(move |pan, _, cx| typed.set(write_pan(pan), false, cx), cx);
                slider.format(pan_label);
                slider.show(pan, pan, rows.locked, window, cx);
            });
            Some(FieldRow::new(label).child(slider))
        }
        (Some(false), None) => {
            let row = NumberRow::new("pan", t!("control.pan")).within(PAN_RANGE);
            let value = edit.value(|cue| read(cue).map(|control| control.pan));
            Some(number_row(
                rows,
                row,
                value,
                |cue, pan| {
                    if let (CueKind::Pan(control), Some(pan)) = (&mut cue.kind, pan) {
                        control.pan = pan;
                    }
                },
                window,
                cx,
            ))
        }
    };
    let value = edit.value(|cue| read(cue).map(|control| control.duration));
    let duration = number_row(
        rows,
        duration,
        value,
        |cue, duration| {
            if let (CueKind::Pan(control), Some(duration)) = (&mut cue.kind, duration) {
                control.duration = duration;
            }
        },
        window,
        cx,
    );
    let curve = CurveField {
        id: "curve-effect",
        way: Way::Value,
        name: t!("field.curve"),
        default: FadeCurve::S_CURVE,
        secs: |cue| match &cue.kind {
            CueKind::Pan(control) => Some(control.duration),
            _ => None,
        },
        read: |cue| match &cue.kind {
            CueKind::Pan(control) => Some(control.curve.clone()),
            _ => None,
        },
        write: |cue, curve| {
            if let CueKind::Pan(control) = &mut cue.kind {
                control.curve = curve;
            }
        },
        mirror: None,
    };
    let curve = FieldRow::new(t!("field.curve")).child(curve.button(edit, rows, cx));
    [Some(action), pan_row.map(FieldRow::sub), Some(duration), Some(curve)].into_iter().flatten().collect()
}

/// The pan slider (−1 … +1 in hundredths, back to the middle on a double click), kept with the element tree.
fn pan_slider(label: SharedString, window: &mut Window, cx: &mut App) -> Entity<SliderField> {
    let slider = window.use_keyed_state("pan-slider", cx, |window, cx| {
        let spec = SliderSpec { min: -1.0, max: 1.0, step: 0.01, reset: Some(0.0) };
        let number =
            NumberSpec { min: Some(-1.0), max: Some(1.0), step: 0.01, integer: false, optional: false };
        SliderField::new(label.clone(), spec, number, window, cx).remembered("pan-slider", cx)
    });
    slider.update(cx, |slider, cx| slider.set_name(label, cx));
    slider
}

/// Whether they go to values or by steps, rate and transposition (empty: unchanged), duration, curve and the
/// hint of rate cues.
fn rate_rows(
    edit: &CueEdit,
    rows: &Rows,
    duration: NumberRow,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldRow> {
    let read = |cue: &Cue| match &cue.kind {
        CueKind::Rate(control) => Some(control.clone()),
        _ => None,
    };
    let relative = lift(edit.value(|cue| read(cue).map(|control| control.relative)));
    let action = select_row(
        rows,
        "action",
        t!("field.action"),
        relative_choices(),
        relative.clone(),
        rows.setter.write(|cue, relative| {
            if let CueKind::Rate(control) = &mut cue.kind {
                control.set_relative(*relative);
            }
        }),
    );
    let relative = relative.shown();
    let (key, min, max) = match relative {
        Some(true) => ("rate_step", -RATE_STEP_MAX, RATE_STEP_MAX),
        _ => ("rate", RATE_MIN, RATE_MAX),
    };
    let rate = NumberRow {
        unit: Some("%".into()),
        step: 1.0,
        min: Some(min),
        max: Some(max),
        optional: true,
        placeholder: t!("effect.unchanged").into(),
        ..NumberRow::new(key, t!("control.rate"))
    };
    let rate = number_row(
        rows,
        rate,
        edit.value(|cue| read(cue).and_then(|control| control.rate)),
        |cue, rate| {
            if let CueKind::Rate(control) = &mut cue.kind {
                control.rate = rate;
            }
        },
        window,
        cx,
    );
    let transpose = NumberRow {
        unit: Some(t!("speed.semitones").into()),
        step: 0.5,
        min: Some(-TRANSPOSE_MAX),
        max: Some(TRANSPOSE_MAX),
        optional: true,
        placeholder: t!("effect.unchanged").into(),
        ..NumberRow::new("transpose", t!("effect.transposition"))
    };
    let transpose = number_row(
        rows,
        transpose,
        edit.value(|cue| read(cue).and_then(|control| control.transpose)),
        |cue, transpose| {
            if let CueKind::Rate(control) = &mut cue.kind {
                control.transpose = transpose;
            }
        },
        window,
        cx,
    );
    let duration = number_row(
        rows,
        duration,
        edit.value(|cue| read(cue).map(|control| control.duration)),
        |cue, duration| {
            if let (CueKind::Rate(control), Some(duration)) = (&mut cue.kind, duration) {
                control.duration = duration;
            }
        },
        window,
        cx,
    );
    let curve = CurveField {
        id: "curve-effect",
        way: Way::Value,
        name: t!("field.curve"),
        default: FadeCurve::S_CURVE,
        secs: |cue| match &cue.kind {
            CueKind::Rate(control) => Some(control.duration),
            _ => None,
        },
        read: |cue| match &cue.kind {
            CueKind::Rate(control) => Some(control.curve.clone()),
            _ => None,
        },
        write: |cue, curve| {
            if let CueKind::Rate(control) = &mut cue.kind {
                control.curve = curve;
            }
        },
        mirror: None,
    };
    let curve = FieldRow::new(t!("field.curve")).child(curve.button(edit, rows, cx));
    let hint = FieldRow::bare().child(hint(t!("effect.rate_hint")));
    // Where some go by a step and some do not, the same number would mean two things.
    let values = relative.map(|_| [rate.sub(), transpose.sub()]);
    std::iter::once(action).chain(values.into_iter().flatten()).chain([duration, curve, hint]).collect()
}

/// Where one position cue jumps, its seconds or mark, and the crossfade.
fn position_rows(
    edit: &CueEdit,
    rows: &Rows,
    to: PositionTo,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldRow> {
    let setter = rows.setter.clone();
    let write_to = move |to: PositionTo| {
        patch(move |cue| {
            if let CueKind::Position(control) = &mut cue.kind {
                control.to = to;
            }
        })
    };
    let label: SharedString = t!("effect.jump").into();
    let choose = {
        let setter = setter.clone();
        move |kind: PositionKind, _: &mut Window, cx: &mut App| {
            setter.set(write_to(position_of(kind, to)), false, cx)
        }
    };
    let kind = position_kind(to);
    let jump = select("select-jump", position_choices(), &kind, rows.locked, label.clone(), choose);
    let mut found = vec![FieldRow::new(label).child(jump).child(hint(t!("effect.jump_playlists")))];
    match to {
        PositionTo::Absolute { secs } | PositionTo::Relative { secs } => {
            let absolute = kind == PositionKind::Absolute;
            let (key, name, label) = if absolute {
                ("position-at", t!("effect.secs_in_file"), t!("effect.at"))
            } else {
                ("position-by", t!("effect.secs_negative"), t!("effect.by"))
            };
            let number = NumberRow {
                unit: Some("s".into()),
                min: absolute.then_some(0.0),
                ..NumberRow::new(key, name)
            };
            let write = move |cue: &mut Cue, secs: Option<f64>| {
                if let (CueKind::Position(control), Some(secs)) = (&mut cue.kind, secs) {
                    control.to =
                        if absolute { PositionTo::Absolute { secs } } else { PositionTo::Relative { secs } };
                }
            };
            let field = number_control(rows, number, Shared::Same(Some(secs)), write, window, cx);
            let row = FieldRow::new(label).sub().child(field);
            found.push(if absolute { row } else { row.child(hint(t!("effect.negative_back"))) });
        }
        PositionTo::Mark { index } => {
            let number = NumberRow {
                step: 1.0,
                min: Some(1.0),
                integer: true,
                ..NumberRow::new("position-mark", t!("effect.mark_no"))
            };
            let write = |cue: &mut Cue, index: Option<f64>| {
                if let (CueKind::Position(control), Some(index)) = (&mut cue.kind, index) {
                    control.to = PositionTo::Mark { index: index.max(1.0) as usize };
                }
            };
            let index = Shared::Same(Some(index as f64));
            found.push(number_row(rows, number, index, write, window, cx).sub());
        }
        PositionTo::NextMark | PositionTo::PreviousMark => {}
    }
    let crossfade = NumberRow {
        unit: Some("ms".into()),
        step: 5.0,
        min: Some(0.0),
        ..NumberRow::new("crossfade_ms", t!("check.field.crossfade"))
    };
    found.push(number_row(
        rows,
        crossfade,
        edit.value(|cue| match &cue.kind {
            CueKind::Position(control) => Some(control.crossfade_ms),
            _ => None,
        }),
        |cue, crossfade| {
            if let (CueKind::Position(control), Some(crossfade)) = (&mut cue.kind, crossfade) {
                control.crossfade_ms = crossfade;
            }
        },
        window,
        cx,
    ));
    found
}

/// How a loop is left, in three rows: when (a select), which loops (segments) and whether the cue ends there (a switch
/// below them). `key` tells the controls apart; `sub` indents the rows.
pub fn exit_loop_fields(
    rows: &Rows,
    key: &'static str,
    exit: ExitLoop,
    sub: bool,
    on_change: impl Fn(ExitLoop, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldRow> {
    let on_change = Rc::new(on_change);
    let indent = |row: FieldRow| if sub { row.sub() } else { row };
    let label: SharedString = t!("exitloop.exit").into();
    let change = on_change.clone();
    let mode = select(
        format!("select-{key}-mode"),
        exit_mode_choices(),
        &exit.mode,
        rows.locked,
        label.clone(),
        move |mode, window, cx| change(ExitLoop { mode, ..exit }, window, cx),
    );
    let items = vec![
        Toggle { value: LoopLevel::Innermost, label: t!("options.exit_level.innermost").into() },
        Toggle { value: LoopLevel::All, label: t!("exitloop.all").into() },
    ];
    let change = on_change.clone();
    let level = toggle_row(
        rows,
        &format!("{key}-level"),
        t!("exitloop.level").into(),
        t!("exitloop.level").into(),
        items,
        Some(exit.level),
        move |level, window, cx| change(ExitLoop { level, ..exit }, window, cx),
        window,
        cx,
    );
    let switch_key: &'static str = if sub { "exit-stop-sub" } else { "exit-stop" };
    let stop = switch_line(
        rows,
        switch_key,
        t!("exitloop.stop_at_exit"),
        t!("exitloop.stop_at_exit"),
        Shared::Same(exit.stop),
        move |stop, window, cx| on_change(ExitLoop { stop, ..exit }, window, cx),
        window,
        cx,
    );
    vec![
        indent(FieldRow::new(label).child(mode)),
        indent(level),
        indent(FieldRow::new(t!("exitloop.then")).child(stop)),
    ]
}
