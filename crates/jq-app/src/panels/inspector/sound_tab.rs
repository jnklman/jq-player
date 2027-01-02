//! The "Sound" tab of sound, live and playlist cues: level and pan and, of cues that play files, normalization, rate and
//! pitch. One cue gets sliders that
//! running cues follow while dragged; several cues get number fields.

use std::collections::HashMap;

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, SharedString, TestSupportExt, Window};
use jq_show::{
    Cue, CueId, CueKind, LevelLimits, PAN_RANGE, RATE_MAX, RATE_MIN, SILENCE_DB, Speed, TRANSPOSE_MAX,
};

use super::edit::{CueEdit, Patch, patch};
use super::normalization::normalization;
use super::rows::{FieldGroup, FieldRow, NumberRow, Rows, number_row, switch_row};
use crate::control::pan_label;
use crate::cue::{rate_label, transpose_label};
use crate::fader::round_fader_db;
use crate::format::db;
use crate::i18n::t;
use crate::model::CueInfo;
use crate::store::Store;
use crate::widgets::{NumberSpec, SliderField, SliderSpec, hint, warning};

/// Level and pan of a cue that sounds.
fn level_pan(cue: &Cue) -> Option<(f64, f64)> {
    match &cue.kind {
        CueKind::Sound(sound) => Some((sound.volume_db, sound.pan)),
        CueKind::Live(live) => Some((live.volume_db, live.pan)),
        CueKind::Playlist(playlist) => Some((playlist.volume_db, playlist.pan)),
        _ => None,
    }
}

/// Writes into the level and pan of a cue that sounds.
fn level_pan_patch(change: impl Fn(&mut f64, &mut f64) + 'static) -> Patch {
    patch(move |cue| match &mut cue.kind {
        CueKind::Sound(sound) => change(&mut sound.volume_db, &mut sound.pan),
        CueKind::Live(live) => change(&mut live.volume_db, &mut live.pan),
        CueKind::Playlist(playlist) => change(&mut playlist.volume_db, &mut playlist.pan),
        _ => {}
    })
}

/// The speed of a cue that plays files; a live cue has none.
fn speed_of(cue: &Cue) -> Option<Speed> {
    match &cue.kind {
        CueKind::Sound(sound) => Some(sound.speed),
        CueKind::Playlist(playlist) => Some(playlist.speed),
        _ => None,
    }
}

/// Writes into the speed of a cue that plays files.
fn speed_patch(change: impl Fn(&mut Speed) + 'static) -> Patch {
    patch(move |cue| match &mut cue.kind {
        CueKind::Sound(sound) => change(&mut sound.speed),
        CueKind::Playlist(playlist) => change(&mut playlist.speed),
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
    let single = edit.single().filter(|cue| level_pan(cue).is_some()).cloned();
    let mut groups = vec![level_group(edit, rows, single.as_ref(), limits, info, window, cx)];
    if !edit.cues().iter().all(|cue| speed_of(cue).is_some()) {
        return groups;
    }
    if let Some(cue) = &single {
        let group = FieldGroup::new(t!("showmenu.normalization"));
        groups.push(group.row(normalization(cue, info, target, rows, store)));
    }
    groups.push(speed_group(edit, rows, store, single.is_some(), window, cx));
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
    let Some((volume_db, pan)) = single.and_then(level_pan) else {
        let volume = NumberRow {
            unit: Some("dB".into()),
            step: 0.5,
            max: Some(limits.max_db),
            ..NumberRow::new("volume_db", t!("control.volume"))
        };
        let volume = number_row(
            rows,
            volume,
            edit.value(|cue| level_pan(cue).map(|(volume, _)| volume)),
            |cue, volume| {
                if let Some(volume) = volume {
                    level_pan_patch(move |level, _| *level = volume)(cue);
                }
            },
            window,
            cx,
        );
        let pan = NumberRow::new("pan", t!("control.pan")).within(PAN_RANGE);
        let pan = number_row(
            rows,
            pan,
            edit.value(|cue| level_pan(cue).map(|(_, pan)| pan)),
            |cue, pan| {
                if let Some(pan) = pan {
                    level_pan_patch(move |_, own| *own = pan)(cue);
                }
            },
            window,
            cx,
        );
        return group.row(volume).row(pan);
    };

    let label: SharedString = t!("control.volume").into();
    let slider = level_slider("volume-slider", "volume-slider", label.clone(), limits, window, cx);
    let setter = &rows.setter;
    let level = move |db: f64| if db <= limits.min_db { SILENCE_DB } else { round_fader_db(db) };
    let write = |volume: f64| level_pan_patch(move |level, _| *level = volume);
    slider.update(cx, |slider, cx| {
        setter.slide(slider, level, write, cx);
        let number =
            NumberSpec { min: None, max: Some(limits.max_db), step: 0.5, integer: false, optional: false };
        slider.number(number, Some("dB".into()), window, cx);
        slider.format(move |value| db(Some(level(value))));
        slider.show(volume_db.clamp(limits.min_db, limits.max_db), volume_db, rows.locked, window, cx);
    });
    let silenced = info.is_some_and(|info| info.level_silenced).then(|| warning(t!("sound_tab.silenced")));
    let sound = single.and_then(|cue| match &cue.kind {
        CueKind::Sound(sound) => Some(sound),
        _ => None,
    });
    let loudest = sound.map_or(0.0, jq_show::SoundCue::loudest_part_db);
    let capped = info.is_some_and(|info| info.level_capped).then(|| {
        let level = db(Some(limits.max_db));
        if loudest > 0.0 {
            warning(t!("sound_tab.capped_part", level = level, part = db(Some(loudest))))
        } else {
            warning(t!("sound_tab.capped", level = level))
        }
    });
    let parts = sound.and_then(parts_summary).map(|summary| {
        hint(summary.clone())
            .id("sound-parts")
            .role(gpui_kit::Role::Label)
            .aria_value(SharedString::from(summary))
            .test_support()
    });
    let volume = FieldRow::new(label)
        .field("volume")
        .child(slider)
        .children(parts)
        .children(silenced)
        .children(capped);

    let label: SharedString = t!("control.pan").into();
    let slider = keyed_slider("sound-pan-slider", label.clone(), (-1.0, 1.0, 0.01, 0.0), window, cx);
    let write =
        |pan: f64| level_pan_patch(move |_, own| *own = pan.clamp(*PAN_RANGE.start(), *PAN_RANGE.end()));
    slider.update(cx, |slider, cx| {
        setter.slide(slider, |pan| pan, write, cx);
        slider.format(pan_label);
        slider.show(pan, pan, rows.locked, window, cx);
    });
    group.row(volume).row(FieldRow::new(label).child(slider))
}

/// What the parts of `sound` play at beside its volume: "5 parts", and their levels where they differ from 0 dB.
fn parts_summary(sound: &jq_show::SoundCue) -> Option<String> {
    if sound.parts.is_empty() {
        return None;
    }
    let count = t!("sound_tab.parts", count = sound.parts.len());
    Some(match crate::waveform::parts::level_range(&sound.parts) {
        Some((low, high)) if (low, high) != (0.0, 0.0) => {
            let levels = if low == high {
                t!("sound_tab.part_level", level = db(Some(low)))
            } else {
                t!("sound_tab.part_levels", from = db(Some(low)), to = db(Some(high)))
            };
            format!("{count} · {levels}")
        }
        _ => count,
    })
}

/// Rate and transposition (sliders for one cue, numbers for several or where they differ), preserving the pitch,
/// and the hint while the rate is changed.
fn speed_group(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    single: bool,
    window: &mut Window,
    cx: &mut App,
) -> FieldGroup {
    let setter = &rows.setter;
    let rate = edit.value(|cue| speed_of(cue).map(|speed| speed.rate));
    let transpose = edit.value(|cue| speed_of(cue).map(|speed| speed.transpose));
    let write_rate = |rate: f64| speed_patch(move |speed| speed.rate = rate);
    let write_transpose = |semitones: f64| speed_patch(move |speed| speed.transpose = semitones);

    let rate_row = match rate.clone().shown().flatten().filter(|_| single) {
        Some(value) => {
            let label: SharedString = t!("control.rate").into();
            let slider =
                keyed_slider("rate-slider", label.clone(), (RATE_MIN, RATE_MAX, 1.0, 100.0), window, cx);
            let whole = |rate: f64| rate.round().clamp(RATE_MIN, RATE_MAX);
            slider.update(cx, |slider, cx| {
                setter.slide(slider, whole, write_rate, cx);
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
            let bounded = |semitones: f64| semitones.clamp(-TRANSPOSE_MAX, TRANSPOSE_MAX);
            slider.update(cx, |slider, cx| {
                setter.slide(slider, bounded, write_transpose, cx);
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
                edit.value(|cue| speed_of(cue).map(|speed| speed.transpose)),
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

    let preserve = edit.value(|cue| speed_of(cue).is_some_and(|speed| speed.preserve_pitch));
    let preserve = switch_row(
        rows,
        "preserve_pitch",
        t!("sound_tab.pitch"),
        t!("sound_tab.preserve_pitch"),
        preserve,
        setter.write(|cue, on: &bool| {
            let on = *on;
            speed_patch(move |speed| speed.preserve_pitch = on)(cue);
        }),
        window,
        cx,
    );
    let mut group =
        FieldGroup::new(t!("sound_tab.tempo_pitch")).row(rate_row).row(transpose_row).row(preserve);
    if let Some(rate) = rate.shown().flatten().filter(|rate| *rate != 100.0) {
        group = group.row(FieldRow::bare().child(hint(t!("sound_tab.rate_hint", rate = rate_label(rate)))));
    }
    if edit.cues().iter().all(|cue| matches!(cue.kind, CueKind::Sound(_))) {
        group = group.row(reversed_row(edit, rows, store, window, cx));
    }
    group
}

/// Whether sound cues play backwards as a whole.
fn reversed_row(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> FieldRow {
    // What goes with its material is placed from the other end of the file.
    let show = store.read(cx).show.as_ref();
    let length = |cue: &Cue| Some((cue.id, show?.info(cue.id)?.file_duration?));
    let lengths: HashMap<CueId, f64> = edit.cues().iter().filter_map(length).collect();
    switch_row(
        rows,
        "reversed",
        t!("sound_tab.direction"),
        t!("sound_tab.reversed"),
        edit.value(|cue| matches!(&cue.kind, CueKind::Sound(sound) if sound.reversed)),
        rows.setter.write(move |cue, on: &bool| {
            let file_secs = lengths.get(&cue.id).copied().unwrap_or(f64::INFINITY);
            if let CueKind::Sound(sound) = &mut cue.kind {
                sound.set_reversed(*on, file_secs);
            }
        }),
        window,
        cx,
    )
}

/// A level slider ([`SliderField::level`]). Kept with the element tree under `key` and made anew when the limits change; the choice of the number
/// field is `remembered` under a name of its own, whatever the limits.
pub(super) fn level_slider(
    key: &str,
    remembered: &'static str,
    label: SharedString,
    limits: LevelLimits,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SliderField> {
    let key = format!("{key}-{}-{}", limits.min_db, limits.max_db);
    let slider = window.use_keyed_state(gpui_kit::ElementId::Name(key.into()), cx, |window, cx| {
        SliderField::level(label.clone(), limits, window, cx).remembered(remembered, cx)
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
