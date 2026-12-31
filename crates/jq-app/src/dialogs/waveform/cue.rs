//! The card of the cue as a whole, at the left under the waveform dialog's timeline whatever is selected: start and end
//! (each with a button that trims it to where the sound begins or stops), the fades with their curves and the end fade, and
//! what acts on all parts. A playlist item has only start, end and the fades, and no splitting at its marks.

use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Div, Entity, Stateful, Window, div, rgb};
use jq_show::{FadeCurve, FadeCurves, round_ms};

use super::{Look, WaveformDialog, card};
use crate::assets::Icon;
use crate::curve::button::{CurveHooks, CurveSpec, Listen, curve_button, play};
use crate::curve::{Way, floor_of};
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::theme::{StyleExt, color, space, text};
use crate::waveform::selection::Selection;
use crate::waveform::{Edge, Times};
use crate::widgets::{NumberField, Tip, TipExt, field, outline, outline_content, switch_field};

impl WaveformDialog {
    pub(super) fn cue_card(
        &self,
        duration: f64,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let times = self.shown(cx);
        // Start and end lie within the file, once its length is known.
        let length = (duration > 0.0).then_some(duration);
        let start = self.seconds(
            "wf-start",
            t!("wave.start_s"),
            t!("overrides.file_start"),
            Some(times.start),
            length,
            locked,
            |this, v, cx| this.change(|t| t.start = round_ms(v.unwrap_or(0.0)), cx),
            window,
            cx,
        );
        let end = self.seconds(
            "wf-end",
            t!("wave.end_s"),
            t!("overrides.file_end"),
            times.end,
            length,
            locked,
            |this, v, cx| this.change(|t| t.end = v.map(round_ms), cx),
            window,
            cx,
        );
        let fade_in = self.seconds(
            "wf-fade-in",
            t!("wave.fade_in_s"),
            String::new(),
            Some(times.fade_in),
            None,
            locked,
            |this, v, cx| this.change(|t| t.fade_in = round_ms(v.unwrap_or(0.0)), cx),
            window,
            cx,
        );
        let fade_out = self.seconds(
            "wf-fade-out",
            t!("wave.fade_out_s"),
            String::new(),
            Some(times.fade_out),
            None,
            locked,
            |this, v, cx| this.change(|t| t.fade_out = round_ms(v.unwrap_or(0.0)), cx),
            window,
            cx,
        );
        let row = |control: Entity<NumberField>, button: Stateful<Div>| {
            div().flex().gap(space(1.5)).child(div().flex_1().min_w_0().child(control)).child(button)
        };
        let label = |text_: String| div().child(text_);
        let sound = self.item.is_none();
        let with_curve = |control: Entity<NumberField>, way: Way, cx: &Context<Self>| {
            let button = sound.then(|| self.fade_curve(&times, way, locked, cx));
            div().flex().gap(space(1.5)).child(div().flex_1().min_w_0().child(control)).children(button)
        };
        let fade_in = with_curve(fade_in, Way::In, cx);
        let fade_out = with_curve(fade_out, Way::Out, cx);
        let grid = div()
            .grid()
            .grid_cols(2)
            .gap_x(space(2.5))
            .gap_y(space(2.0))
            .child(field(
                label(t!("wave.start_s")),
                row(start, self.trim_button(Edge::Start, duration, locked, cx)),
            ))
            .child(field(
                label(t!("wave.end_s")),
                row(end, self.trim_button(Edge::End, duration, locked, cx)),
            ))
            .child(field(label(t!("wave.fade_in_s")), fade_in))
            .child(field(label(t!("wave.fade_out_s")), fade_out));

        let end_fade = sound.then(|| {
            let this = cx.entity().downgrade();
            switch_field(
                "wf-end-fade",
                times.end_fade,
                locked,
                t!("wave.end_fade"),
                move |on, _, cx| {
                    let _ = this.update(cx, |this, cx| this.change(|times| times.end_fade = on, cx));
                },
                window,
                cx,
            )
        });

        let can = !locked && self.file_secs(cx) > 0.0;
        let split_marks = sound.then(|| {
            self.action(
                "wf-split-marks",
                Look::Plain,
                Some(Icon::ArrowsSplit),
                t!("wave.split_marks"),
                Tip::new(t!("wave.split_marks_tip")),
                can && !self.draft.marks.is_empty(),
                Self::split_at_marks,
                cx,
            )
        });
        let reset = (!times.parts.is_empty()).then(|| {
            self.action(
                "wf-reset-parts",
                Look::Plain,
                Some(Icon::ArrowCounterClockwise),
                t!("wave.reset_parts"),
                Tip::new(t!("wave.reset_parts_tip")),
                can,
                Self::reset_parts,
                cx,
            )
        });

        let plays = (duration > 0.0).then(|| (times.end_in(duration) - times.start).max(0.0));
        let note = plays.map(|secs| t!("wave.cue_plays", length = fmt_position(secs))).unwrap_or_default();
        let on = self.selection(cx) == Selection::Cue;
        let border = rgb(if on { color::PRIMARY } else { color::LINE }).into();
        card("wf-cue", t!("wave.whole_cue"), note, border, None)
            .child(grid)
            .children(end_fade)
            .child(div().mt_auto().flex().flex_wrap().gap(space(1.5)).children(split_marks).children(reset))
    }

    /// The button of the fade-in's or the fade-out's curve.
    fn fade_curve(
        &self,
        times: &Times,
        way: Way,
        locked: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        fn slot(curves: &mut FadeCurves, way: Way) -> &mut FadeCurve {
            if way == Way::In { &mut curves.fade_in } else { &mut curves.fade_out }
        }
        let (id, name, secs, default) = if way == Way::In {
            ("wf-fade-in-curve", t!("curve.fade_in"), times.fade_in, FadeCurve::FADE_IN)
        } else {
            ("wf-fade-out-curve", t!("curve.fade_out"), times.fade_out, FadeCurve::FADE_OUT)
        };
        let spec = CurveSpec {
            way,
            name: name.into(),
            secs: Some(secs),
            floor_db: floor_of(&self.store, cx),
            default,
            compact: true,
        };
        let this = cx.entity().downgrade();
        let writer = |way: Way| {
            let this = this.clone();
            move |curve: FadeCurve, cx: &mut App| {
                let _ = this
                    .update(cx, |this, cx| this.change(|times| *slot(&mut times.curves, way) = curve, cx));
            }
        };
        let (reads, plays) = (this.clone(), this.clone());
        let listen: Listen = Rc::new(move |cx: &App| {
            let Some(this) = plays.upgrade() else { return };
            let this = this.read(cx);
            if let Some(sound) = this.sound_with(&this.draft, cx) {
                play(&this.store, this.cue, &sound, way, cx);
            }
        });
        let hooks = CurveHooks::new(writer(way), move |cx| {
            Some(slot(&mut reads.upgrade()?.read(cx).draft.curves.clone(), way).clone())
        })
        .mirror(writer(if way == Way::In { Way::Out } else { Way::In }))
        .listen(Some(listen));
        let curve = slot(&mut times.curves.clone(), way).clone();
        curve_button(id, spec, Some(curve), locked, hooks, &self.store)
    }

    /// The button that moves the start (or end) to the first (or last) sound: of the file, with parts of the first (or
    /// last) one, where it plays the file.
    fn trim_button(&self, edge: Edge, duration: f64, locked: bool, cx: &Context<Self>) -> Stateful<Div> {
        let has_parts = !self.draft.parts.is_empty();
        let enabled =
            !locked && !self.trimming && duration > 0.0 && (!has_parts || self.trimmed_part(edge).is_some());
        let (id, tip) = match (edge, has_parts) {
            (Edge::Start, false) => ("wave-trim-start", t!("wave.trim_start_tip")),
            (Edge::Start, true) => ("wave-trim-start", t!("wave.trim_part_start_tip")),
            (Edge::End, false) => ("wave-trim-end", t!("wave.trim_end_tip")),
            (Edge::End, true) => ("wave-trim-end", t!("wave.trim_part_end_tip")),
        };
        // Both read the same beside their fields; by name they are told apart.
        div().id((id, 0usize)).flex().flex_none().with_tip(Tip::new(tip.clone())).child(
            outline(id, enabled)
                .px(space(1.5))
                .accessibility_label(tip)
                .on_click(Self::on_press(move |this, cx| this.trim(edge, cx), cx))
                .child(outline_content().text(text::XS).child(t!("wave.trim_silence"))),
        )
    }
}
