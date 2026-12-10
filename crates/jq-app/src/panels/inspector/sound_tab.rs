//! The "Sound" tab of sound and playlist cues: level and pan, normalization, rate and pitch. One cue gets sliders that
//! running cues follow while dragged; several cues get number fields.

use gpui_kit::base::ValueMapping;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, SharedString, Window};
use jq_show::{Cue, CueKind, LevelLimits, RATE_MAX, RATE_MIN, SILENCE_DB, Speed, TRANSPOSE_MAX};

use super::edit::{CueEdit, Patch, patch};
use super::normalization::normalization;
use super::rows::{FieldGroup, FieldRow, NumberRow, Rows, number_row, switch_row, warning};
use crate::control::pan_label;
use crate::cue::{rate_label, transpose_label};
use crate::fader::{FADER_STEP_DB, db_to_fader, fader_to_db, round_fader_db};
use crate::format::db;
use crate::i18n::t;
use crate::input::clamp;
use crate::model::CueInfo;
use crate::store::Store;
use crate::widgets::{NumberSpec, SliderField, SliderSpec, hint};

/// Level, pan and speed of a sound or playlist cue.
fn audio(cue: &Cue) -> Option<(f64, f64, Speed)> {
    match &cue.kind {
        CueKind::Sound(sound) => Some((sound.volume_db, sound.pan, sound.speed)),
        CueKind::Playlist(playlist) => Some((playlist.volume_db, playlist.pan, playlist.speed)),
        _ => None,
    }
}

/// Writes into the level, pan and speed of a sound or playlist cue.
fn audio_patch(change: impl Fn(&mut f64, &mut f64, &mut Speed) + 'static) -> Patch {
    patch(move |cue| match &mut cue.kind {
        CueKind::Sound(sound) => change(&mut sound.volume_db, &mut sound.pan, &mut sound.speed),
        CueKind::Playlist(playlist) => {
            change(&mut playlist.volume_db, &mut playlist.pan, &mut playlist.speed)
        }
        _ => {}
    })
}

/// The tab's groups; `info` is the one cue's (none for several).
pub fn sound_tab(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    info: Option<&CueInfo>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldGroup> {
    let Some(show) = store.read(cx).show.as_ref() else {
        return Vec::new();
    };
    let limits = show.view.show.level_limits;
    let target = show.view.show.loudness_target;
    let single = edit.single().filter(|cue| audio(cue).is_some()).cloned();
    let mut groups = vec![level_group(edit, rows, single.as_ref(), limits, info, window, cx)];
    if let Some(cue) = &single {
        let group = FieldGroup::new(t!("showmenu.normalization"));
        groups.push(group.row(normalization(cue, info, target, rows, store)));
    }
    groups.push(speed_group(edit, rows, single.is_some(), window, cx));
    groups
}

/// Level and pan: sliders for one cue (the level on the fader's taper, the warnings below it), numbers for several.
fn level_group(
    edit: &CueEdit,
    rows: &Rows,
    single: Option<&Cue>,
    limits: LevelLimits,
    info: Option<&CueInfo>,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let group = FieldGroup::new(t!("sound_tab.level_pan"));
    let Some((volume_db, pan, _)) = single.and_then(audio) else {
        let volume = NumberRow {
            unit: Some("dB".into()),
            step: 0.5,
            max: Some(limits.max_db),
            ..NumberRow::new("volume_db", t!("control.volume"))
        };
        let volume = number_row(
            rows,
            volume,
            edit.value(|cue| audio(cue).map(|(volume, _, _)| volume)),
            |cue, volume| {
                if let Some(volume) = volume {
                    audio_patch(move |level, _, _| *level = volume)(cue);
                }
            },
            window,
            cx,
        );
        let pan = NumberRow {
            min: Some(-1.0),
            max: Some(1.0),
            placeholder: "\u{2212}1 \u{2026} +1".into(),
            ..NumberRow::new("pan", t!("control.pan"))
        };
        let pan = number_row(
            rows,
            pan,
            edit.value(|cue| audio(cue).map(|(_, pan, _)| pan)),
            |cue, pan| {
                if let Some(pan) = pan {
                    audio_patch(move |_, own, _| *own = pan)(cue);
                }
            },
            window,
            cx,
        );
        return group.row(volume).row(pan);
    };

    let label: SharedString = t!("control.volume").into();
    let slider = volume_slider(label.clone(), limits, window, cx);
    let setter = &rows.setter;
    let (live, commit, typed) = (setter.clone(), setter.clone(), setter.clone());
    let level = move |db: f64| if db <= limits.min_db { SILENCE_DB } else { round_fader_db(db) };
    let write = |volume: f64| audio_patch(move |level, _, _| *level = volume);
    slider.update(cx, |slider, cx| {
        slider.on_change(move |db, _, cx| live.set(write(level(db)), true, cx));
        slider.on_commit(move |db, _, cx| commit.set(write(level(db)), false, cx));
        slider.on_number(move |db, _, cx| typed.set(write(db), false, cx), cx);
        let number =
            NumberSpec { min: None, max: Some(limits.max_db), step: 0.5, integer: false, optional: false };
        slider.number(number, Some("dB".into()), window, cx);
        slider.format(move |value| db(Some(level(value))));
        slider.show(volume_db.clamp(limits.min_db, limits.max_db), volume_db, rows.locked, window, cx);
    });
    let silenced = info.is_some_and(|info| info.level_silenced).then(|| warning(t!("sound_tab.silenced")));
    let capped = info
        .is_some_and(|info| info.level_capped)
        .then(|| warning(t!("sound_tab.capped", level = db(Some(limits.max_db)))));
    let volume = FieldRow::new(label).field("volume").child(slider).children(silenced).children(capped);

    let label: SharedString = t!("control.pan").into();
    let slider = keyed_slider("sound-pan-slider", label.clone(), (-1.0, 1.0, 0.01, 0.0), window, cx);
    let (live, commit, typed) = (setter.clone(), setter.clone(), setter.clone());
    let write = |pan: f64| audio_patch(move |_, own, _| *own = clamp(pan, Some(-1.0), Some(1.0)));
    slider.update(cx, |slider, cx| {
        slider.on_change(move |pan, _, cx| live.set(write(pan), true, cx));
        slider.on_commit(move |pan, _, cx| commit.set(write(pan), false, cx));
        slider.on_number(move |pan, _, cx| typed.set(write(pan), false, cx), cx);
        slider.format(pan_label);
        slider.show(pan, pan, rows.locked, window, cx);
    });
    group.row(volume).row(FieldRow::new(label).child(slider))
}

/// Rate and transposition (sliders for one cue, numbers for several or where they differ), preserving the pitch,
/// and the hint while the rate is changed.
fn speed_group(edit: &CueEdit, rows: &Rows, single: bool, window: &mut Window, cx: &mut App) -> FieldGroup {
    let setter = &rows.setter;
    let rate = edit.value(|cue| audio(cue).map(|(_, _, speed)| speed.rate));
    let transpose = edit.value(|cue| audio(cue).map(|(_, _, speed)| speed.transpose));
    let write_rate = |rate: f64| audio_patch(move |_, _, speed| speed.rate = rate);
    let write_transpose = |semitones: f64| audio_patch(move |_, _, speed| speed.transpose = semitones);

    let rate_row = match rate.clone().shown().flatten().filter(|_| single) {
        Some(value) => {
            let label: SharedString = t!("control.rate").into();
            let slider =
                keyed_slider("rate-slider", label.clone(), (RATE_MIN, RATE_MAX, 1.0, 100.0), window, cx);
            let (live, commit, typed) = (setter.clone(), setter.clone(), setter.clone());
            let clamped = move |rate: f64| write_rate(rate.round().clamp(RATE_MIN, RATE_MAX));
            slider.update(cx, |slider, cx| {
                slider.on_change(move |rate, _, cx| live.set(clamped(rate), true, cx));
                slider.on_commit(move |rate, _, cx| commit.set(clamped(rate), false, cx));
                slider.on_number(move |rate, _, cx| typed.set(write_rate(rate), false, cx), cx);
                let number = NumberSpec {
                    min: Some(RATE_MIN),
                    max: Some(RATE_MAX),
                    step: 1.0,
                    integer: true,
                    optional: false,
                };
                slider.number(number, Some("%".into()), window, cx);
                slider.format(rate_label);
                slider.show(value, value, rows.locked, window, cx);
            });
            FieldRow::new(label).child(slider)
        }
        None => {
            let row = NumberRow {
                unit: Some("%".into()),
                step: 1.0,
                min: Some(RATE_MIN),
                max: Some(RATE_MAX),
                ..NumberRow::new("rate", t!("control.rate"))
            };
            number_row(
                rows,
                row,
                rate.clone(),
                move |cue, rate| {
                    if let Some(rate) = rate {
                        write_rate(rate)(cue);
                    }
                },
                window,
                cx,
            )
        }
    };

    let semitones: SharedString = t!("speed.semitones").into();
    let transpose_row = match transpose.shown().flatten().filter(|_| single) {
        Some(value) => {
            let label: SharedString = t!("effect.transposition").into();
            let range = (-TRANSPOSE_MAX, TRANSPOSE_MAX, 0.5, 0.0);
            let slider = keyed_slider("transpose-slider", label.clone(), range, window, cx);
            let (live, commit, typed) = (setter.clone(), setter.clone(), setter.clone());
            let clamped =
                move |semitones: f64| write_transpose(semitones.clamp(-TRANSPOSE_MAX, TRANSPOSE_MAX));
            slider.update(cx, |slider, cx| {
                slider.on_change(move |value, _, cx| live.set(clamped(value), true, cx));
                slider.on_commit(move |value, _, cx| commit.set(clamped(value), false, cx));
                slider.on_number(move |value, _, cx| typed.set(write_transpose(value), false, cx), cx);
                let number = NumberSpec {
                    min: Some(-TRANSPOSE_MAX),
                    max: Some(TRANSPOSE_MAX),
                    step: 0.5,
                    integer: false,
                    optional: false,
                };
                slider.number(number, Some(semitones.clone()), window, cx);
                slider.format(transpose_label);
                slider.show(value, value, rows.locked, window, cx);
            });
            FieldRow::new(label).child(slider)
        }
        None => {
            let row = NumberRow {
                unit: Some(semitones),
                step: 0.5,
                min: Some(-TRANSPOSE_MAX),
                max: Some(TRANSPOSE_MAX),
                ..NumberRow::new("transpose", t!("effect.transposition"))
            };
            number_row(
                rows,
                row,
                edit.value(|cue| audio(cue).map(|(_, _, speed)| speed.transpose)),
                move |cue, semitones| {
                    if let Some(semitones) = semitones {
                        write_transpose(semitones)(cue);
                    }
                },
                window,
                cx,
            )
        }
    };

    let preserve = edit.value(|cue| audio(cue).is_some_and(|(_, _, speed)| speed.preserve_pitch));
    let preserve = switch_row(
        rows,
        "preserve_pitch",
        t!("sound_tab.pitch"),
        t!("sound_tab.preserve_pitch"),
        preserve,
        setter.write(|cue, on: &bool| {
            let on = *on;
            audio_patch(move |_, _, speed| speed.preserve_pitch = on)(cue);
        }),
        window,
        cx,
    );
    let mut group =
        FieldGroup::new(t!("sound_tab.tempo_pitch")).row(rate_row).row(transpose_row).row(preserve);
    if let Some(rate) = rate.shown().flatten().filter(|rate| *rate != 100.0) {
        group = group.row(FieldRow::bare().child(hint(t!("sound_tab.rate_hint", rate = rate_label(rate)))));
    }
    group
}

/// The level slider: dB on the fader's taper between the show's limits in tenths of a dB, the bottom silence, back to
/// 0 dB on a double click. Made anew when the limits change; the choice of the number field is remembered whatever the
/// limits.
fn volume_slider(
    label: SharedString,
    limits: LevelLimits,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SliderField> {
    let key = format!("volume-slider-{}-{}", limits.min_db, limits.max_db);
    let slider = window.use_keyed_state(gpui_kit::ElementId::Name(key.into()), cx, |window, cx| {
        let spec =
            SliderSpec { min: limits.min_db, max: limits.max_db, step: FADER_STEP_DB, reset: Some(0.0) };
        let mapping = ValueMapping::custom(
            move |db| db_to_fader(f64::from(db), limits) as f32,
            move |position| fader_to_db(f64::from(position), limits).max(limits.min_db) as f32,
        );
        let number =
            NumberSpec { min: None, max: Some(limits.max_db), step: 0.5, integer: false, optional: false };
        SliderField::mapped(label.clone(), spec, Some(mapping), number, window, cx)
            .remembered("volume-slider", cx)
    });
    slider.update(cx, |slider, cx| slider.set_name(label, cx));
    slider
}

/// A slider over `(min, max, step, reset)`, kept with the element tree under `key`, its choice of the number field
/// remembered under it.
fn keyed_slider(
    key: &'static str,
    label: SharedString,
    (min, max, step, reset): (f64, f64, f64, f64),
    window: &mut Window,
    cx: &mut App,
) -> Entity<SliderField> {
    let slider = window.use_keyed_state(key, cx, |window, cx| {
        let spec = SliderSpec { min, max, step, reset: Some(reset) };
        let number = NumberSpec { min: Some(min), max: Some(max), step, integer: false, optional: false };
        SliderField::new(label.clone(), spec, number, window, cx).remembered(key, cx)
    });
    slider.update(cx, |slider, cx| slider.set_name(label, cx));
    slider
}
