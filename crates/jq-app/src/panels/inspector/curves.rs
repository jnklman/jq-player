//! The curve of a fade of the edited cues as a button that opens its editor.

use std::rc::Rc;

use gpui_kit::{App, IntoElement};
use jq_show::{Cue, CueKind, FadeCurve};

use super::edit::CueEdit;
use super::edit::patch;
use super::rows::{Rows, Setter};
use crate::curve::button::{CurveHooks, CurveSpec, Listen, curve_button, play};
use crate::curve::{Way, floor_of};

/// Which curve, and how the cues have it.
pub struct CurveField {
    pub id: &'static str,
    pub way: Way,
    /// The editor's title and the button's name.
    pub name: String,
    pub default: FadeCurve,
    /// How long the fade takes; `None`: unknown.
    pub secs: fn(&Cue) -> Option<f64>,
    pub read: fn(&Cue) -> Option<FadeCurve>,
    pub write: fn(&mut Cue, FadeCurve),
    /// Writes the curve of the same cues' fade the other way.
    pub mirror: Option<fn(&mut Cue, FadeCurve)>,
}

impl CurveField {
    pub fn button(self, edit: &CueEdit, rows: &Rows, cx: &App) -> impl IntoElement + use<> {
        let Self { id, way, name, default, secs, read, write, mirror } = self;
        let spec = CurveSpec {
            way,
            name: name.into(),
            secs: edit.value(secs).shown().flatten(),
            floor_db: floor_of(&rows.store, cx),
            default,
            compact: false,
        };
        let writer = |setter: &Setter, write: fn(&mut Cue, FadeCurve)| {
            let setter = setter.clone();
            move |curve: FadeCurve, cx: &mut App| {
                setter.set(patch(move |cue| write(cue, curve.clone())), false, cx)
            }
        };
        let reader = rows.setter.clone();
        let mut hooks =
            CurveHooks::new(writer(&rows.setter, write), move |cx| reader.shared(read, cx).flatten());
        if let Some(mirror) = mirror {
            hooks = hooks.mirror(writer(&rows.setter, mirror)).listen(listen(edit, rows, way));
        }
        let curve = edit.value(read).shown().flatten();
        curve_button(id, spec, curve, rows.locked, hooks, &rows.store)
    }
}

/// Plays the fade of the one edited sound cue.
fn listen(edit: &CueEdit, rows: &Rows, way: Way) -> Option<Listen> {
    let sound = |cue: &Cue| matches!(&cue.kind, CueKind::Sound(sound) if !sound.is_placeholder());
    edit.single().filter(|cue| sound(cue))?;
    let (setter, store) = (rows.setter.clone(), rows.store.clone());
    Some(Rc::new(move |cx: &App| {
        if let Some(Cue { id, kind: CueKind::Sound(sound), .. }) = setter.current(cx) {
            play(&store, id, &sound, way, cx);
        }
    }))
}
