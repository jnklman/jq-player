//! The button of a curve: the curve small, its name beside it; it opens the [`CurveEditor`].

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{Anchor, App, Bounds, Entity, IntoElement, SharedString, canvas, div, point, px, rgb, size};
use jq_backend::backend::Request;
use jq_show::{CueId, FadeCurve, FadeShape, Repeat, SoundCue};

use super::editor::{CurveEditor, WIDTH};
use super::plot::{Frame, paint_line};
use super::{Way, curve_text};
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{PopoverExt, Tip, TipExt, outline};

/// What an editor is told of the curve it edits.
#[derive(Clone)]
pub struct CurveSpec {
    pub way: Way,
    /// The curve's name, the editor's title.
    pub name: SharedString,
    /// How long the fade takes, seconds; unknown or none: times are shown in percent.
    pub secs: Option<f64>,
    /// The show's minimum level, from which fades in dB leave silence.
    pub floor_db: f64,
    pub default: FadeCurve,
    /// The button shows the curve only, not its name.
    pub compact: bool,
}

/// Writes a curve; safe from any listener of the editor.
pub type Write = Rc<dyn Fn(FadeCurve, &mut App)>;
/// Reads the curve as it is now, `None` if several differ.
pub type Read = Rc<dyn Fn(&App) -> Option<FadeCurve>>;
/// Lets the fade be heard.
pub type Listen = Rc<dyn Fn(&App)>;

/// What an editor calls.
#[derive(Clone)]
pub struct CurveHooks {
    pub write: Write,
    pub read: Read,
    /// Writes the curve of the fade the other way, for one that has both.
    pub mirror: Option<Write>,
    pub listen: Option<Listen>,
}

impl CurveHooks {
    pub fn new(
        write: impl Fn(FadeCurve, &mut App) + 'static,
        read: impl Fn(&App) -> Option<FadeCurve> + 'static,
    ) -> Self {
        Self { write: Rc::new(write), read: Rc::new(read), mirror: None, listen: None }
    }

    pub fn mirror(mut self, write: impl Fn(FadeCurve, &mut App) + 'static) -> Self {
        self.mirror = Some(Rc::new(write));
        self
    }

    pub fn listen(mut self, listen: Option<Listen>) -> Self {
        self.listen = listen;
        self
    }
}

/// `sound` so that its fade the `way` is heard, with from and until when (its cue time): the fade-in with a second of what follows,
/// the fade-out with a second before it, wherever the cue ends.
pub fn heard(sound: &SoundCue, way: Way) -> (SoundCue, f64, f64) {
    let mut sound = SoundCue { vamps: Vec::new(), loop_mode: Repeat::Off, ..sound.clone() };
    let start = sound.start;
    if way == Way::In {
        let until = start + sound.fade_in + 1.0;
        return (sound, start, until);
    }
    let end = start + 1.0 + sound.fade_out;
    let end = sound.end.map_or(end, |own| own.min(end));
    (sound.end, sound.end_fade, sound.fade_in) = (Some(end), true, 0.0);
    (sound, start, end)
}

/// Lets the fade the `way` of `sound` (cue `cue`, or a draft of it) be heard on the preview device.
pub fn play(store: &Entity<Store>, cue: CueId, sound: &SoundCue, way: Way, cx: &App) {
    let (sound, from, until) = heard(sound, way);
    store.read(cx).post(Request::PreviewDraft(cue, Box::new(sound), from, Some(until)));
}

/// `shape` small, in amber.
pub fn thumbnail(shape: FadeShape, way: Way, width: f32, height: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            // The line's own width stays inside.
            let inner = Bounds::new(
                point(bounds.origin.x + px(1.0), bounds.origin.y + px(1.5)),
                size(bounds.size.width - px(2.0), bounds.size.height - px(3.0)),
            );
            paint_line(&Frame { bounds: inner, way }.line(&shape), 1.5, rgb(color::FADE), window);
        },
    )
    .flex_none()
    .w(px(width))
    .h(px(height))
}

/// The button of `curve` (`None`: several that differ), which edits it through `hooks`.
pub fn curve_button(
    id: &'static str,
    spec: CurveSpec,
    curve: Option<FadeCurve>,
    disabled: bool,
    hooks: CurveHooks,
    store: &Entity<Store>,
) -> impl IntoElement + use<> {
    let curve = curve.map(|curve| spec.way.fitted(curve));
    let shown: SharedString = curve
        .as_ref()
        .map_or_else(|| t!("field.mixed"), |curve| curve_text(curve, spec.way != Way::Value))
        .into();
    let name: SharedString = t!("curve.button", name = spec.name.as_ref(), curve = shown.as_ref()).into();
    let muted = curve.is_none();
    let compact = spec.compact && !muted;
    let content = div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(space(1.5))
        .text(text::XS)
        .children(curve.map(|curve| thumbnail(curve.shape, spec.way, 24.0, 16.0)))
        .children((!compact).then(|| {
            div()
                .min_w_0()
                .truncate()
                .when(muted, |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
                .child(shown)
        }));
    let store = store.clone();
    outline(id, !disabled)
        .min_w_0()
        .max_w_full()
        .px(space(2.0))
        .accessibility_label(name.clone())
        .child(content)
        .with_tip(Tip::new(name))
        // By its left edge, which stays where it is as the button's text changes.
        .popover(Anchor::TopLeft, move |window, cx| {
            let (spec, hooks, store) = (spec.clone(), hooks.clone(), store.clone());
            cx.new(|cx| CurveEditor::new(spec, hooks, store, window, cx))
        })
        .fitting(size(px(WIDTH), px(super::editor::HEIGHT)))
}
