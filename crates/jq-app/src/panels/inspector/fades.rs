//! Fade-in and fade-out of sound, live and playlist cues, each with its curve, and the end fade of cues that have one.

use gpui_kit::prelude::*;
use gpui_kit::{App, SharedString, Window, div};
use jq_show::{Cue, CueKind, FadeCurve, FadeCurves};

use super::curves::CurveField;
use super::edit::{CueEdit, patch};
use super::rows::{FieldRow, NumberRow, Rows, number_field, number_row, switch_line};
use crate::curve::Way;
use crate::i18n::t;
use crate::theme::space;
use crate::widgets::{NumberSpec, hint};

/// Fade-in, fade-out and their curves of a sound, live or playlist cue.
fn fades(cue: &Cue) -> Option<(f64, f64, &FadeCurves)> {
    match &cue.kind {
        CueKind::Sound(sound) => Some((sound.fade_in, sound.fade_out, &sound.curves)),
        CueKind::Live(live) => Some((live.fade_in, live.fade_out, &live.curves)),
        CueKind::Playlist(playlist) => Some((playlist.fade_in, playlist.fade_out, &playlist.curves)),
        _ => None,
    }
}

fn curves_mut(cue: &mut Cue) -> Option<&mut FadeCurves> {
    match &mut cue.kind {
        CueKind::Sound(sound) => Some(&mut sound.curves),
        CueKind::Live(live) => Some(&mut live.curves),
        CueKind::Playlist(playlist) => Some(&mut playlist.curves),
        _ => None,
    }
}

fn set_fade_in_curve(cue: &mut Cue, curve: FadeCurve) {
    if let Some(curves) = curves_mut(cue) {
        curves.fade_in = curve;
    }
}

fn set_fade_out_curve(cue: &mut Cue, curve: FadeCurve) {
    if let Some(curves) = curves_mut(cue) {
        curves.fade_out = curve;
    }
}

/// The curves' buttons, of the fade-in and the fade-out.
fn fade_in_curve() -> CurveField {
    CurveField {
        id: "curve-fade-in",
        way: Way::In,
        name: t!("curve.fade_in"),
        default: FadeCurve::FADE_IN,
        secs: |cue| fades(cue).map(|(secs, ..)| secs),
        read: |cue| fades(cue).map(|(.., curves)| curves.fade_in.clone()),
        write: set_fade_in_curve,
        mirror: Some(set_fade_out_curve),
    }
}

fn fade_out_curve() -> CurveField {
    CurveField {
        id: "curve-fade-out",
        way: Way::Out,
        name: t!("curve.fade_out"),
        default: FadeCurve::FADE_OUT,
        secs: |cue| fades(cue).map(|(_, secs, _)| secs),
        read: |cue| fades(cue).map(|(.., curves)| curves.fade_out.clone()),
        write: set_fade_out_curve,
        mirror: Some(set_fade_in_curve),
    }
}

fn set_fade_in(cue: &mut Cue, secs: f64) {
    match &mut cue.kind {
        CueKind::Sound(sound) => sound.fade_in = secs,
        CueKind::Live(live) => live.fade_in = secs,
        CueKind::Playlist(playlist) => playlist.fade_in = secs,
        _ => {}
    }
}

fn set_fade_out(cue: &mut Cue, secs: f64) {
    match &mut cue.kind {
        CueKind::Sound(sound) => sound.fade_out = secs,
        CueKind::Live(live) => live.fade_out = secs,
        CueKind::Playlist(playlist) => playlist.fade_out = secs,
        _ => {}
    }
}

/// Whether the cue fades out before its end; `None` for one that has no such fade (a playlist) or no end (a live cue
/// without a duration).
fn end_fade(cue: &Cue) -> Option<bool> {
    match &cue.kind {
        CueKind::Sound(sound) => Some(sound.end_fade),
        CueKind::Live(live) => live.length().map(|_| live.end_fade),
        _ => None,
    }
}

fn set_end_fade(cue: &mut Cue, on: bool) {
    match &mut cue.kind {
        CueKind::Sound(sound) => sound.end_fade = on,
        CueKind::Live(live) => live.end_fade = on,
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
    .beside(fade_in_curve().button(edit, rows, cx))
    .children(fade_in_hint.map(hint));

    // The fade-out field and, where the cues have one, the end fade beside it, wrapping under it where it is narrow.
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
    let ends = edit.cues().iter().all(|cue| end_fade(cue).is_some());
    let end_fade = ends.then(|| {
        let setter = rows.setter.clone();
        switch_line(
            rows,
            "end_fade",
            t!("fade.end_fade"),
            t!("fade.fade_before_end"),
            edit.value(|cue| end_fade(cue) == Some(true)),
            move |on, _, cx| setter.set(patch(move |cue| set_end_fade(cue, on)), false, cx),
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
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space(2.0))
                    .child(div().w(space(28.0)).flex_none().child(field))
                    .child(fade_out_curve().button(edit, rows, cx)),
            )
            .children(end_fade),
    );
    vec![fade_in, fade_out]
}
