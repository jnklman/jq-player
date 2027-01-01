//! The top row of the waveform dialog: Play/Stop from the cursor, from the start, the last seconds; the clock; at the
//! right what the ruler shows (of a cue with timecode), the source file's lane and the zoom.

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, TestSupportExt, div, px, rgb};

use super::{END_LEAD, WaveformDialog};
use crate::assets::Icon;
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{Button, Tip, TipExt, ghost, ghost_with, icon, outline, primary};

impl WaveformDialog {
    pub(super) fn transport(&self, duration: f64, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let audible = self.preview_set(cx);
        let preview = self.preview(cx);
        let small = |glyph: Icon| icon(glyph, px(14.0));
        let (glyph, label) = if preview.is_some() {
            (Icon::StopFill, t!("type.stop"))
        } else {
            (Icon::PlayFill, t!("wave.play"))
        };
        let play_tip = if audible {
            Tip::new(t!("wave.play_tip")).keys(t!("key.space"))
        } else {
            Tip::new(t!("runner.no_preview_output"))
        };
        let play = div().id("wave-play-tip").flex().with_tip(play_tip).child(
            primary("wave-play")
                .labelled_with(small(glyph), label)
                .px(space(3.5))
                .toggled(preview.is_some())
                .disabled(!audible)
                .on_click(Self::on_press(Self::toggle_play, cx)),
        );
        let tipped =
            |id: &'static str, tip: Tip, button: Button| div().id(id).flex().with_tip(tip).child(button);
        let quiet = |id: &'static str, enabled: bool, glyph: Icon, label: String| {
            ghost_with(id, enabled, color::FG_2).labelled_with(small(glyph), label)
        };
        let from_start = tipped(
            "wave-from-start-tip",
            Tip::new(t!("wave.from_start_tip")),
            quiet("wave-from-start", audible, Icon::SkipBackFill, t!("wave.from_start"))
                .on_click(Self::on_press(|this, cx| this.play_from(this.shown(cx).start, cx), cx)),
        );
        let last = tipped(
            "wave-before-end-tip",
            Tip::new(t!("wave.before_end_tip", secs = END_LEAD)),
            quiet(
                "wave-before-end",
                audible && duration > 0.0,
                Icon::SkipForwardFill,
                t!("wave.last_secs", secs = END_LEAD),
            )
            .on_click(Self::on_press(|this, cx| this.play_from(this.end(cx) - END_LEAD, cx), cx)),
        );

        // Where it plays, else the cursor; without one, where Play starts.
        let playing = preview.is_some_and(|preview| preview.playing);
        let at = self.here(cx).unwrap_or(self.shown(cx).start);
        let clock = div()
            .id("wave-status")
            .ml(space(3.0))
            .flex()
            .items_baseline()
            .gap(space(2.0))
            .font_family(font::MONO)
            .whitespace_nowrap()
            .child(
                div()
                    .text(text::arbitrary(18.0))
                    .text_color(rgb(if playing { color::GO } else { color::FG }))
                    .child(fmt_position(at)),
            )
            .child(
                div()
                    .text(text::arbitrary(13.0))
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(format!("/ {}", fmt_position(duration))),
            )
            .test_support();

        let timeline = self.timeline.read(cx);
        let (zoom, max_zoom, file_lane) = (timeline.zoom(), timeline.max_zoom(cx), timeline.file_lane());
        let can_zoom = timeline.can_zoom_to_selection(cx);
        let toggle = {
            let timeline = self.timeline.clone();
            tipped(
                "wave-file-lane-tip",
                Tip::new(t!("wave.file_lane_tip")),
                outline("wave-file-lane", duration > 0.0)
                    .labelled(t!("wave.file_lane"))
                    .toggled(file_lane)
                    .when(file_lane, |this| this.bg(rgb(color::SELECTED)).border_color(rgb(color::PRIMARY)))
                    .on_click(Self::on_press(
                        move |_, cx| {
                            timeline.update(cx, |timeline, cx| timeline.show_file_lane(!file_lane, cx))
                        },
                        cx,
                    )),
            )
            .mr(space(2.0))
        };
        let addresses = timeline.addresses().map(|on| {
            let timeline = self.timeline.clone();
            tipped(
                "wave-timecode-tip",
                Tip::new(t!("wave.timecode_tip")),
                outline("wave-timecode", duration > 0.0)
                    .labelled(t!("timecode.title"))
                    .toggled(on)
                    .when(on, |this| this.bg(rgb(color::SELECTED)).border_color(rgb(color::PRIMARY)))
                    .on_click(Self::on_press(
                        move |_, cx| timeline.update(cx, |timeline, cx| timeline.show_addresses(!on, cx)),
                        cx,
                    )),
            )
            .mr(space(1.0))
        });
        let zoom_button = |id: &'static str, glyph: Icon, tip: Tip, label: String, enabled: bool| {
            let timeline = self.timeline.clone();
            tipped(
                id,
                tip,
                ghost(SharedString::from(format!("{id}-button")), enabled)
                    .size(space(8.0))
                    .rounded(radius::MD)
                    .accessibility_label(label)
                    .on_click(move |_, _, cx| {
                        timeline.update(cx, |timeline, cx| match id {
                            "wave-zoom-out" => timeline.zoom_by(0.5, cx),
                            "wave-zoom-in" => timeline.zoom_by(2.0, cx),
                            "wave-zoom-selection" => timeline.zoom_to_selection(cx),
                            _ => timeline.set_zoom(1.0, None, cx),
                        })
                    })
                    .child(div().flex().child(icon(glyph, px(18.0)))),
            )
        };
        let wheel = |label: String| Tip::new(label).keys(t!("wave.zoom_keys"));
        let whole = zoom <= 1.0;
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(space(1.0))
            .child(play)
            .child(from_start)
            .child(last)
            .child(clock)
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(space(0.5))
                    .children(addresses)
                    .child(toggle)
                    .child(zoom_button(
                        "wave-zoom-out",
                        Icon::MagnifyingGlassMinus,
                        wheel(t!("wave.zoom_out")),
                        t!("wave.zoom_out"),
                        !whole,
                    ))
                    .child(zoom_button(
                        "wave-zoom-in",
                        Icon::MagnifyingGlassPlus,
                        wheel(t!("wave.zoom_in")),
                        t!("wave.zoom_in"),
                        zoom < max_zoom,
                    ))
                    .child(zoom_button(
                        "wave-zoom-selection",
                        Icon::SelectionPlus,
                        Tip::new(t!("wave.zoom_selection")),
                        t!("wave.zoom_selection"),
                        can_zoom,
                    ))
                    .child(zoom_button(
                        "wave-zoom-all",
                        Icon::ArrowsOutLineHorizontal,
                        Tip::new(t!("wave.zoom_all")),
                        t!("wave.zoom_all"),
                        !whole,
                    )),
            )
    }
}
