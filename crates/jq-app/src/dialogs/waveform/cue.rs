//! The card of the cue as a whole, at the left under the waveform dialog's timeline whatever is selected: start and end
//! (each with a button that trims it to where the sound begins or stops), the fades, the end fade and the curve, and
//! what acts on all parts. A playlist item has only start, end and the fades, and no marks to split at.

use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, Stateful, Window, div, rgb};

use super::{Look, WaveformDialog, card, end_of};
use crate::assets::Icon;
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::input::round_ms;
use crate::options::curve_choices;
use crate::theme::{StyleExt, color, space, text};
use crate::waveform::Edge;
use crate::waveform::selection::Selection;
use crate::widgets::{NumberField, Tip, TipExt, checkbox, field, outline, outline_content, select};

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
        let grid = div()
            .grid()
            .grid_cols(2)
            .gap_x(space(3.5))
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

        let sound = self.item.is_none();
        let fades = sound.then(|| {
            let this = cx.entity().downgrade();
            let end_fade =
                checkbox("wf-end-fade", times.end_fade, locked, t!("wave.end_fade"), move |on, _, cx| {
                    let _ = this.update(cx, |this, cx| this.change(|times| times.end_fade = on, cx));
                });
            let this = cx.entity().downgrade();
            let curve = select(
                "wf-curve",
                curve_choices(),
                &times.curve,
                locked,
                t!("field.curve"),
                move |curve, _, cx| {
                    let _ = this.update(cx, |this, cx| this.change(|times| times.curve = curve, cx));
                },
            );
            div()
                .flex()
                .items_center()
                .gap(space(3.0))
                .child(end_fade)
                .child(
                    div()
                        .ml_auto()
                        .text(text::XS)
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(t!("field.curve")),
                )
                .child(div().w(space(38.0)).child(curve))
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

        let plays = (duration > 0.0).then(|| (end_of(&times, duration) - times.start).max(0.0));
        let note = plays.map(|secs| t!("wave.cue_plays", length = fmt_position(secs))).unwrap_or_default();
        let on = self.selection(cx) == Selection::Cue;
        let border = rgb(if on { color::PRIMARY } else { color::LINE }).into();
        card("wf-cue", t!("wave.whole_cue"), note, border, None)
            .child(grid)
            .children(fades)
            .child(div().mt_auto().flex().flex_wrap().gap(space(1.5)).children(split_marks).children(reset))
    }

    /// The button that moves the start (or end) to the first (or last) sound: of the file, with parts of the first (or
    /// last) one, where it plays the file.
    fn trim_button(&self, edge: Edge, duration: f64, locked: bool, cx: &Context<Self>) -> Stateful<Div> {
        let has_parts = !self.draft.parts.is_empty();
        let enabled =
            !locked && !self.trimming && duration > 0.0 && (!has_parts || self.trimmed_part(edge).is_some());
        let (id, label, tip) = match (edge, has_parts) {
            (Edge::Start, false) => ("wave-trim-start", t!("wave.first_sound"), t!("wave.trim_start_tip")),
            (Edge::Start, true) => {
                ("wave-trim-start", t!("wave.first_sound"), t!("wave.trim_part_start_tip"))
            }
            (Edge::End, false) => ("wave-trim-end", t!("wave.last_sound"), t!("wave.trim_end_tip")),
            (Edge::End, true) => ("wave-trim-end", t!("wave.last_sound"), t!("wave.trim_part_end_tip")),
        };
        div().id((id, 0usize)).flex().flex_none().with_tip(Tip::new(tip)).child(
            outline(id, enabled)
                .px(space(2.0))
                .accessibility_label(label.clone())
                .on_click(Self::on_press(move |this, cx| this.trim(edge, cx), cx))
                .child(outline_content().text(text::XS).child(label)),
        )
    }
}
