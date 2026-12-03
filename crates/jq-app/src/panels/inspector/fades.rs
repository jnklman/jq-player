//! Fade-in, fade-out (with the end fade of sound cues) and curve of sound and playlist cues (`FadeRows.svelte`).

use gpui_kit::prelude::*;
use gpui_kit::{App, SharedString, Window, div};
use jq_show::{Cue, CueKind, FadeCurve};

use super::edit::{CueEdit, Shared, patch};
use super::rows::{FieldRow, NumberRow, Rows, number_field, number_row, select_row, switch_line};
use crate::i18n::t;
use crate::options::curve_choices;
use crate::theme::space;
use crate::widgets::{NumberSpec, hint};

/// Fade-in, fade-out and curve of a sound or playlist cue.
fn fades(cue: &Cue) -> Option<(f64, f64, FadeCurve)> {
    match &cue.kind {
        CueKind::Sound(sound) => Some((sound.fade_in, sound.fade_out, sound.curve)),
        CueKind::Playlist(playlist) => Some((playlist.fade_in, playlist.fade_out, playlist.curve)),
        _ => None,
    }
}

fn set_fade_in(cue: &mut Cue, secs: f64) {
    match &mut cue.kind {
        CueKind::Sound(sound) => sound.fade_in = secs,
        CueKind::Playlist(playlist) => playlist.fade_in = secs,
        _ => {}
    }
}

fn set_fade_out(cue: &mut Cue, secs: f64) {
    match &mut cue.kind {
        CueKind::Sound(sound) => sound.fade_out = secs,
        CueKind::Playlist(playlist) => playlist.fade_out = secs,
        _ => {}
    }
}

fn set_curve(cue: &mut Cue, curve: FadeCurve) {
    match &mut cue.kind {
        CueKind::Sound(sound) => sound.curve = curve,
        CueKind::Playlist(playlist) => playlist.curve = curve,
        _ => {}
    }
}

/// The rows; `fade_in_hint` goes under the fade-in (a playlist's "of every item").
pub fn fade_rows(
    edit: &CueEdit,
    rows: &Rows,
    fade_in_hint: Option<String>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldRow> {
    let fade_in = NumberRow {
        unit: Some("s".into()),
        min: Some(0.0),
        ..NumberRow::new("fade_in", t!("check.field.fade_in"))
    };
    let value = edit.value(|cue| fades(cue).map(|(fade_in, _, _)| fade_in));
    let fade_in = number_row(
        rows,
        fade_in,
        value,
        |cue, secs| {
            if let Some(secs) = secs {
                set_fade_in(cue, secs);
            }
        },
        window,
        cx,
    )
    .children(fade_in_hint.map(hint));

    // The fade-out field and, for sound cues, the end fade beside it (`flex flex-wrap items-center gap-x-3
    // gap-y-1.5`).
    let label: SharedString = t!("check.field.fade_out").into();
    let fade_out = edit.value(|cue| fades(cue).map(|(_, fade_out, _)| fade_out));
    let mixed = fade_out.is_mixed();
    let field = number_field("number-fade_out", label.clone(), window, cx);
    let setter = rows.setter.clone();
    field.update(cx, |field, cx| {
        field.on_change(move |secs, _, cx| {
            if let Some(secs) = secs {
                setter.set(patch(move |cue| set_fade_out(cue, secs)), false, cx);
            }
        });
        let spec = NumberSpec { min: Some(0.0), max: None, step: 0.1, integer: false, optional: mixed };
        let placeholder: SharedString =
            if mixed { t!("field.mixed").into() } else { SharedString::default() };
        field.configure(spec, Some("s".into()), placeholder, window, cx);
        field.show(fade_out.shown().flatten(), rows.locked, window, cx);
    });
    let all_sound = edit.cues().iter().all(|cue| matches!(cue.kind, CueKind::Sound(_)));
    let end_fade = all_sound.then(|| {
        let value = edit.value(|cue| matches!(&cue.kind, CueKind::Sound(sound) if sound.end_fade));
        let setter = rows.setter.clone();
        switch_line(
            rows,
            "end_fade",
            t!("fade.end_fade"),
            t!("fade.fade_before_end"),
            value,
            move |on, _, cx| {
                setter.set(
                    patch(move |cue| {
                        if let CueKind::Sound(sound) = &mut cue.kind {
                            sound.end_fade = on;
                        }
                    }),
                    false,
                    cx,
                )
            },
            window,
            cx,
        )
    });
    let fade_out = FieldRow::new(label).child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(space(3.0))
            .gap_y(space(1.5))
            .child(div().w(space(28.0)).child(field))
            .children(end_fade),
    );

    let curve = edit.value(|cue| fades(cue).map(|(_, _, curve)| curve));
    let curve = match curve {
        Shared::Same(Some(curve)) => Shared::Same(curve),
        _ => Shared::Mixed,
    };
    let curve = select_row(
        rows,
        "curve",
        t!("field.curve"),
        curve_choices(),
        curve,
        rows.setter.write(|cue, curve: &FadeCurve| set_curve(cue, *curve)),
        cx,
    );
    vec![fade_in, fade_out, curve]
}
