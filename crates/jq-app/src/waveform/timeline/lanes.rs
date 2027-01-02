//! The timeline's lanes as elements: the cue, its parts, the vamps, the marks and what lies over the waveform.

use gpui_kit::accesskit::Toggled;
use gpui_kit::prelude::*;
use gpui_kit::{
    ClickEvent, Context, CursorStyle, Div, ElementId, Hsla, MouseButton, MouseDownEvent, Role, SharedString,
    Stateful, TestSupportExt, Window, canvas, div, px, rgb,
};
use jq_show::parts::{Join, Span};
use jq_show::{Pass, SoundCue};

use super::drag::Press;
use super::paint::{LevelLine, TRIANGLE, paint_diamond, paint_diamond_in, paint_triangle};
use super::{
    BLOCK, BLOCK_TOP, FILE_LANE, GUTTER, LANE, MARKS, SectionAction, Shown, Timeline, TimelineEvent,
};
use crate::assets::Icon;
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::theme::{alpha, color, font, radius, space};
use crate::triggers::TriggerLooks;
use crate::waveform::parts::{self as part_edit, bounds, db_share, fade_window, levels};
use crate::waveform::selection::Selection;
use crate::waveform::{Edge, Handle, Times, grip};
use crate::widgets::{
    Button, Tip, TipExt, filled, focus_handle, focus_outline, focus_visible, ghost_with, icon,
};

/// Width of an edge's handle in a lane, and how much further than that it is grabbed on each side.
const EDGE: f32 = 7.0;
const EDGE_REACH: f32 = 2.5;
/// Side of a fade's square handle, and how far it keeps from the start or end (px), to be grabbed beside its handle.
const FADE_SQUARE: f32 = 10.0;
const FADE_AWAY: f32 = 15.0;
/// How near a side of the view the middle of the buttons over a section comes (px).
const CHIP_REACH: f32 = 210.0;
/// Room above and below the level lines in the waveform (px).
pub(super) const LINE_MARGIN: f32 = 6.0;
/// Height of the fade bar at the top of the waveform, and of the level line's grip.
const FADE_BAR: f32 = 8.0;
/// Width and height of the handle at an end of that bar, and how much of its width lies within the fade.
const FADE_EDGE: f32 = 12.0;
const FADE_EDGE_HEIGHT: f32 = 18.0;
const FADE_EDGE_IN: f32 = 4.0;
const LINE_GRIP: f32 = 12.0;
/// Height of a trigger's triangle, where it stands in its box (px), and the width of the box without a label.
const TRIGGER: f32 = 14.0;
const TRIGGER_IN: f32 = 2.0;
const TRIGGER_BOX: f32 = TRIGGER_IN + TRIGGER * TRIANGLE + 2.0;
/// The least room for the label of a trigger, and what is kept free after it (px).
const TRIGGER_LABEL: f32 = 28.0;
const TRIGGER_GAP: f32 = 6.0;
/// The room the label of the cue's bar takes.
const CUE_LABEL: f32 = 84.0;

/// A block in a lane: the bar of the cue, a part, a vamp.
struct Block {
    id: ElementId,
    /// Where the lane starts, and the block in it (view px).
    lane: f32,
    left: f32,
    width: f32,
    colour: Hsla,
    label: String,
    /// Its accessible name.
    name: String,
    /// What a press selects.
    selects: Selection,
}

/// What a frame draws the lanes with: the times (the dragged copy while something is dragged), where its times are in
/// the view, and what follows from them.
pub(super) struct Lanes<'a> {
    pub(super) times: &'a Times,
    pub(super) spans: &'a [Span],
    pub(super) resolved: &'a [Pass],
    pub(super) file_duration: f64,
    pub(super) end: f64,
    pub(super) locked: bool,
    /// Pixels a second, the content's width and how far it is scrolled.
    pub(super) pps: f64,
    pub(super) content: f64,
    pub(super) left: f64,
    pub(super) width: f32,
    /// The cue's time runs from right to left.
    pub(super) backwards: bool,
}

impl Lanes<'_> {
    /// How far a cue time is from the side of the view the time runs from (px, clamped to the content).
    pub(super) fn along(&self, secs: f64) -> f32 {
        ((secs * self.pps).clamp(0.0, self.content) - self.left) as f32
    }

    /// View x of a cue time.
    pub(super) fn x(&self, secs: f64) -> f32 {
        if self.backwards { self.width - self.along(secs) } else { self.along(secs) }
    }

    /// The left side (view x) and the width of the stretch between two cue times.
    pub(super) fn stretch(&self, from: f64, to: f64) -> (f32, f32) {
        let (from, to) = (self.x(from), self.x(to));
        (from.min(to), (to - from).abs())
    }

    /// Whether `edge` of a stretch is at its left.
    fn is_left(&self, edge: Edge) -> bool {
        (edge == Edge::Start) != self.backwards
    }

    /// View x of a place in the file on the file lane.
    pub(super) fn file_x(&self, secs: f64) -> f32 {
        if self.file_duration > 0.0 {
            self.width * (secs / self.file_duration).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

impl Timeline {
    /// `element` as a button named `name` that selects `selects` with Enter, and with the pointer calls `press`; a
    /// double-click with `through` goes on to what lies under it.
    #[allow(clippy::too_many_arguments)]
    fn pressable(
        &self,
        element: Stateful<Div>,
        id: &ElementId,
        name: String,
        selects: Selection,
        through: bool,
        press: impl Fn(&mut Self, &MouseDownEvent, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let focus = focus_handle(format!("{id}-focus"), window, cx).tab_stop(true);
        let ring = focus_visible(&focus, window, cx);
        element
            .track_focus(&focus)
            .role(Role::Button)
            .aria_label(SharedString::from(name))
            .aria_toggled(if self.selection == selects { Toggled::True } else { Toggled::False })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    if !(through && e.click_count > 1) {
                        // As a button's, a press takes no focus.
                        window.prevent_default();
                        cx.stop_propagation();
                        press(this, e, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                // The pointer's press did it already.
                if let ClickEvent::Keyboard(_) = e {
                    this.select(selects, cx);
                }
            }))
            .when(ring, |this| this.child(focus_outline(radius::SM, 0.0)))
    }

    /// A block (still to get its `test_support`), filled with its colour while selected; its label stays in view while the block starts left of it.
    fn block(
        &self,
        block: Block,
        press: impl Fn(&mut Self, &MouseDownEvent, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let on = self.selection == block.selects;
        let mut faint = block.colour;
        faint.a *= if on { 1.0 } else { 0.2 };
        let hidden = (-block.left).max(0.0);
        let label = div()
            .size_full()
            .overflow_hidden()
            .pl(px(12.0 + hidden))
            .pr(px(4.0))
            .text_size(px(12.0))
            .line_height(px(BLOCK - 2.0))
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .text_color(rgb(if on { color::CANVAS } else { color::FG }))
            .whitespace_nowrap()
            .child(block.label);
        let element = div()
            .id(block.id.clone())
            .absolute()
            .top(px(block.lane + BLOCK_TOP))
            .h(px(BLOCK))
            .left(px(block.left))
            .w(px(block.width.max(2.0)))
            .rounded(radius::SM)
            .border_1()
            .border_color(block.colour)
            .bg(faint)
            .cursor_pointer()
            .child(label);
        self.pressable(element, &block.id, block.name, block.selects, false, press, window, cx)
    }

    /// The handle of an edge in the lane starting at `lane`: a bar just inside the block whose `edge` is at `secs`.
    #[allow(clippy::too_many_arguments)]
    fn edge(
        &self,
        lanes: &Lanes,
        lane: f32,
        id: ElementId,
        edge: Edge,
        secs: f64,
        colour: u32,
        tip: String,
        label: String,
        grab: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let entity = cx.entity();
        let left = if lanes.is_left(edge) { -EDGE_REACH } else { -(EDGE + EDGE_REACH) };
        let place = div().absolute().top(px(lane + BLOCK_TOP)).h(px(BLOCK)).left(px(lanes.x(secs)));
        grip(place, id, tip, label, move |e, cx| {
            entity.update(cx, |this, cx| {
                grab(this, cx);
                this.keep_grip(secs, e.position.x, cx);
            });
        })
        .ml(px(left))
        .w(px(EDGE + 2.0 * EDGE_REACH))
        .child(div().ml(px(EDGE_REACH)).w(px(EDGE)).h_full().rounded(px(3.0)).bg(rgb(colour)))
        .into_any_element()
    }

    /// The lane of the cue: its bar from start to end, the handles of start and end and, as squares, of the fades.
    pub(super) fn cue_lane(
        &self,
        lanes: &Lanes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let (times, end, lane) = (lanes.times, lanes.end, self.cue_top());
        let (from, to) = (lanes.x(times.start), lanes.x(end));
        let (left, width) = lanes.stretch(times.start, end);
        let bar = Block {
            id: "timeline-cue".into(),
            lane,
            left,
            width,
            colour: rgb(color::PRIMARY).into(),
            label: t!("wave.whole_cue"),
            name: t!("wave.whole_cue"),
            selects: Selection::Cue,
        };
        let press =
            |this: &mut Self, _: &MouseDownEvent, cx: &mut Context<Self>| this.select(Selection::Cue, cx);
        let fade_in = (times.start + times.fade_in).min(end);
        let fade_out = (end - times.fade_out).max(times.start);
        let (fade_in_at, fade_out_at) = if lanes.backwards {
            (lanes.x(fade_in).min(from - FADE_AWAY), lanes.x(fade_out).max(to + FADE_AWAY))
        } else {
            (lanes.x(fade_in).max(from + FADE_AWAY), lanes.x(fade_out).min(to - FADE_AWAY))
        };
        // Its label goes behind the square of a fade at its left it would lie under.
        let square = if lanes.backwards { times.end_fade.then_some(fade_out_at) } else { Some(fade_in_at) };
        let after = square.map_or(f32::INFINITY, |at| at - left.max(0.0));
        let room = if !lanes.locked && (0.0..CUE_LABEL).contains(&after) { after } else { 0.0 };
        let mut list =
            vec![self.block(bar, press, window, cx).pl(px(room)).test_support().into_any_element()];
        if lanes.locked {
            return list;
        }
        let (start, end_label) = (t!("check.field.start"), t!("overrides.end"));
        list.push(self.edge(
            lanes,
            lane,
            "timeline-start".into(),
            Edge::Start,
            times.start,
            color::GO,
            t!("wave.drag_start"),
            start,
            |this, cx| this.grab(Handle::Start, cx),
            cx,
        ));
        list.push(self.edge(
            lanes,
            lane,
            "timeline-end".into(),
            Edge::End,
            end,
            color::STOP_SOFT,
            t!("wave.drag_end"),
            end_label,
            |this, cx| this.grab(Handle::End, cx),
            cx,
        ));
        let entity = cx.entity();
        let fade = |id: &'static str, secs: f64, x: f32, which: Handle, tip: String, label: String| {
            let entity = entity.clone();
            let place = div().absolute().top(px(lane + BLOCK_TOP)).h(px(BLOCK)).left(px(x));
            grip(place, id.into(), tip, label, move |e, cx| {
                entity.update(cx, |this, cx| {
                    this.grab(which, cx);
                    this.keep_grip(secs, e.position.x, cx);
                });
            })
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(FADE_SQUARE)).rounded(px(3.0)).bg(rgb(color::FADE)))
            .into_any_element()
        };
        list.push(fade(
            "timeline-fade-in",
            fade_in,
            fade_in_at,
            Handle::FadeIn,
            t!("wave.drag_fade_in"),
            t!("check.field.fade_in"),
        ));
        if times.end_fade {
            list.push(fade(
                "timeline-fade-out",
                fade_out,
                fade_out_at,
                Handle::FadeOut,
                t!("wave.drag_fade_out"),
                t!("check.field.fade_out"),
            ));
        }
        list
    }

    /// The lane of the parts: a block each, in the colour of its place in the file, and the edges of the selected one
    /// (of its first pass).
    pub(super) fn parts_lane(
        &self,
        lanes: &Lanes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let (parts, lane) = (&lanes.times.parts, self.parts_top());
        let mut list = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            let Some((from, to)) = bounds(parts, i, lanes.file_duration) else { continue };
            let (left, width) = lanes.stretch(from, to);
            let block = Block {
                id: ElementId::NamedInteger("timeline-part".into(), i as u64),
                lane,
                left,
                // A gap to the next one.
                width: width - 1.0,
                colour: part_edit::colour(part, 0, lanes.file_duration),
                label: part_edit::title(i, part),
                name: part_edit::label(i, part),
                selects: Selection::Part(i),
            };
            let press = move |this: &mut Self, e: &MouseDownEvent, cx: &mut Context<Self>| {
                this.grab_part(i, e.position.x, cx)
            };
            list.push(self.block(block, press, window, cx).test_support().into_any_element());
        }
        let Some(part) = self.selected().filter(|_| !lanes.locked) else { return list };
        let Some(first) = lanes.spans.iter().find(|span| span.part == part) else { return list };
        let number = part + 1;
        list.push(self.edge(
            lanes,
            lane,
            "timeline-part-start".into(),
            Edge::Start,
            first.at,
            color::FG,
            t!("wave.drag_part_start"),
            t!("wave.part_start", number = number),
            move |this, cx| this.grab_edge(part, Edge::Start, cx),
            cx,
        ));
        list.push(self.edge(
            lanes,
            lane,
            "timeline-part-end".into(),
            Edge::End,
            first.end(),
            color::FG,
            t!("wave.drag_part_end"),
            t!("wave.part_end", number = number),
            move |this, cx| this.grab_edge(part, Edge::End, cx),
            cx,
        ));
        list
    }

    /// The lane of the vamps: a block each with its edges; without any, how to make one.
    pub(super) fn vamps_lane(
        &self,
        lanes: &Lanes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let lane = self.wave_top() + self.wave_height();
        let vamps = &lanes.times.vamps;
        if vamps.is_empty() && !lanes.locked {
            return vec![
                div()
                    .absolute()
                    .top(px(lane))
                    .left(space(2.5))
                    .text_size(px(12.0))
                    .line_height(px(LANE))
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .whitespace_nowrap()
                    .child(t!("wave.vamps_empty"))
                    .into_any_element(),
            ];
        }
        let mut list = Vec::new();
        for (i, vamp) in vamps.iter().enumerate() {
            let number = i + 1;
            let (left, width) = lanes.stretch(vamp.start, vamp.end);
            let block = Block {
                id: ElementId::NamedInteger("timeline-vamp".into(), i as u64),
                lane,
                left,
                width,
                colour: rgb(color::VAMP).into(),
                label: t!("sound_main.vamp", number = number),
                name: t!("sound_main.vamp", number = number),
                selects: Selection::Vamp(i),
            };
            let press = move |this: &mut Self, _: &MouseDownEvent, cx: &mut Context<Self>| {
                this.select(Selection::Vamp(i), cx)
            };
            list.push(self.block(block, press, window, cx).test_support().into_any_element());
            if lanes.locked {
                continue;
            }
            let id = |edge: &str| ElementId::NamedInteger(format!("timeline-vamp-{edge}").into(), i as u64);
            list.push(self.edge(
                lanes,
                lane,
                id("start"),
                Edge::Start,
                vamp.start,
                color::VAMP,
                t!("wave.drag_vamp_start", number = number),
                t!("sound_main.vamp_start", number = number),
                move |this, cx| this.grab(Handle::VampStart(i), cx),
                cx,
            ));
            list.push(self.edge(
                lanes,
                lane,
                id("end"),
                Edge::End,
                vamp.end,
                color::VAMP,
                t!("wave.drag_vamp_end", number = number),
                t!("sound_main.vamp_end", number = number),
                move |this, cx| this.grab(Handle::VampEnd(i), cx),
                cx,
            ));
        }
        list
    }

    /// The triggers in the lane of the marks: a triangle each that starts at its time, so that a jump mark there can
    /// still be pressed beside it, filled while selected, and what it starts, as far as there is room up to the next
    /// mark. Those at the same time stand side by side.
    pub(super) fn triggers_in_lane(
        &self,
        lanes: &Lanes,
        looks: &TriggerLooks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let lane = self.marks_top();
        let marks = &lanes.times.marks;
        let mut list = Vec::new();
        for (i, mark) in marks.iter().enumerate() {
            let Some(trigger) = mark.as_trigger() else { continue };
            let (at, look) = (mark.at, looks.get(trigger));
            let id = ElementId::NamedInteger("timeline-trigger".into(), i as u64);
            let on = self.selection == Selection::Mark(i);
            let there = |other: &&jq_show::Mark| other.at == at && !other.is_jump();
            let before = marks[..i].iter().filter(there).count();
            let last = marks[i + 1..].iter().find(there).is_none();
            // From the side the time runs from, as all here; backwards its box ends at its time.
            let backwards = lanes.backwards;
            let side = lanes.along(at) - TRIGGER_IN + before as f32 * TRIGGER_BOX;
            // (Not in order while one is dragged.)
            let next = marks
                .iter()
                .filter(|other| other.at > at)
                .map(|other| lanes.along(other.at) - if other.is_jump() { 12.0 } else { TRIGGER_IN })
                .fold(lanes.content as f32 - lanes.left as f32, f32::min);
            let room = next - side - TRIGGER_BOX - TRIGGER_GAP;
            let colour = look.colour;
            let label = look.cue.clone().filter(|_| last && room >= TRIGGER_LABEL).map(|cue| {
                div()
                    .max_w(px(room))
                    .map(|this| if backwards { this.pr(px(3.0)) } else { this.pl(px(3.0)) })
                    .truncate()
                    .text_size(px(12.0))
                    .line_height(px(24.0))
                    .text_color(rgb(if on { color::FG } else { color::FG_2 }))
                    .child(cue)
            });
            let element =
                div()
                    .id(id.clone())
                    .absolute()
                    .top(px(lane + 2.0))
                    .map(|this| {
                        if backwards { this.right(px(side)).flex_row_reverse() } else { this.left(px(side)) }
                    })
                    .h(px(24.0))
                    .flex()
                    .map(|this| {
                        if lanes.locked {
                            this.cursor_pointer()
                        } else {
                            this.cursor(CursorStyle::ResizeLeftRight).touch_drag()
                        }
                    })
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                paint_triangle(bounds, TRIGGER_IN, TRIGGER, colour, backwards, window);
                                if !on {
                                    paint_triangle(
                                        bounds,
                                        TRIGGER_IN + 2.0,
                                        7.0,
                                        color::CANVAS,
                                        backwards,
                                        window,
                                    );
                                }
                            },
                        )
                        .flex_none()
                        .w(px(TRIGGER_BOX))
                        .h_full(),
                    )
                    .children(label);
            let press = move |this: &mut Self, e: &MouseDownEvent, cx: &mut Context<Self>| {
                this.grab(Handle::Mark(i), cx);
                this.keep_grip(at, e.position.x, cx);
            };
            let name = look.name(at);
            list.push(
                self.pressable(element, &id, name.clone(), Selection::Mark(i), false, press, window, cx)
                    .with_tip(Tip::new(name))
                    .test_support()
                    .into_any_element(),
            );
        }
        list
    }

    /// The marks to jump to in the lane of the marks: a diamond each, filled while selected; pressed twice it goes on to the lane, which
    /// removes the mark.
    pub(super) fn marks_lane(
        &self,
        lanes: &Lanes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let lane = self.marks_top();
        let mut list = Vec::new();
        for (number, (i, mark)) in lanes.times.jumps().enumerate() {
            let id = ElementId::NamedInteger("timeline-mark".into(), i as u64);
            let on = self.selection == Selection::Mark(i);
            let element = div()
                .id(id.clone())
                .absolute()
                .top(px(lane + 2.0))
                .left(px(lanes.x(mark) - 12.0))
                .size(px(24.0))
                .map(|this| {
                    if lanes.locked {
                        this.cursor_pointer()
                    } else {
                        this.cursor(CursorStyle::ResizeLeftRight).touch_drag()
                    }
                })
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            paint_diamond(bounds, 11.0, window);
                            if !on {
                                paint_diamond_in(bounds, 8.0, color::CANVAS, window);
                            }
                        },
                    )
                    .size_full(),
                );
            let press = move |this: &mut Self, e: &MouseDownEvent, cx: &mut Context<Self>| {
                this.grab(Handle::Mark(i), cx);
                this.keep_grip(mark, e.position.x, cx);
            };
            let name = t!("wave.mark", number = number + 1);
            list.push(
                self.pressable(element, &id, name, Selection::Mark(i), true, press, window, cx)
                    .with_tip(Tip::new(t!("wave.mark_at", time = fmt_position(mark))))
                    .test_support()
                    .into_any_element(),
            );
        }
        list
    }

    /// The selected section over the waveform with its edges and, while nothing is dragged, the buttons for it.
    pub(super) fn section(
        &self,
        lanes: &Lanes,
        shown: &Shown,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let Selection::Section { from, to } = self.selection else { return Vec::new() };
        let (top, height) = (self.wave_top(), self.wave_height());
        let place = || div().absolute().top(px(top)).h(px(height));
        let (left, width) = lanes.stretch(from, to);
        let mut list = vec![
            place()
                .id("timeline-section")
                .left(px(left))
                .w(px(width))
                .bg(alpha(color::FG, 0.13))
                .test_support()
                .into_any_element(),
        ];
        let entity = cx.entity();
        for (edge, secs, id, label) in [
            (Edge::Start, from, "timeline-section-start", t!("wave.section_start")),
            (Edge::End, to, "timeline-section-end", t!("wave.section_end")),
        ] {
            let entity = entity.clone();
            list.push(
                grip(
                    place().left(px(lanes.x(secs))),
                    id.into(),
                    t!("wave.drag_section"),
                    label,
                    move |e, cx| {
                        entity.update(cx, |this, cx| {
                            this.grab_section(edge, cx);
                            this.keep_grip(secs, e.position.x, cx);
                        });
                    },
                )
                .child(div().mx_auto().h_full().w(px(2.0)).bg(rgb(color::FG)))
                .into_any_element(),
            );
        }
        if self.press.is_some() {
            return list;
        }
        let button = |button: Button, glyph: Icon, label: String, does: SectionAction| {
            button
                .labelled_with(icon(glyph, px(14.0)), label)
                .min_h(space(7.5))
                .rounded(radius::MD)
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(TimelineEvent::Section(does))))
        };
        let (glyph, play) = if shown.previewing {
            (Icon::StopFill, t!("type.stop"))
        } else {
            (Icon::PlayFill, t!("wave.play_section"))
        };
        let vamp = (shown.jumps && !shown.locked).then(|| {
            button(
                filled("section-vamp", color::VAMP, color::CANVAS),
                Icon::Repeat,
                t!("wave.make_vamp"),
                SectionAction::Vamp,
            )
        });
        let hear = shown.jumps.then(|| {
            button(
                ghost_with("section-loop", shown.audible, color::FG),
                Icon::SpeakerHighFill,
                t!("wave.try_loop"),
                SectionAction::Loop,
            )
        });
        let play =
            button(ghost_with("section-play", shown.audible, color::FG), glyph, play, SectionAction::Play);
        let chip = div()
            .id("timeline-section-chip")
            .flex()
            .flex_none()
            .gap(space(1.0))
            .p(space(1.0))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::LINE_STRONG))
            .bg(rgb(color::POPOVER))
            .shadow_lg()
            .cursor_default()
            // A press beside the buttons does not reach the waveform.
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(vamp)
            .child(play)
            .children(hear);
        // Centred on the section by a box without a width, which the buttons stick out of on both sides.
        let middle = (lanes.x(from) + lanes.x(to)) / 2.0;
        let reach = CHIP_REACH.min(lanes.width / 2.0);
        let middle = middle.clamp(reach, lanes.width - reach);
        list.push(
            div()
                .absolute()
                .top(px(top + 12.0))
                .left(px(middle))
                .w(px(0.0))
                .flex()
                .justify_center()
                .child(chip)
                .into_any_element(),
        );
        list
    }

    /// The file lane's line below it, the stretch picked on it, and where its cursor and playhead are.
    pub(super) fn file_marks(
        &self,
        lanes: &Lanes,
        sound: &SoundCue,
        shown: &Shown,
    ) -> Vec<gpui_kit::AnyElement> {
        let lane = || div().absolute().top_0().h(px(FILE_LANE));
        let line = div().absolute().top(px(FILE_LANE)).left_0().right_0().h(px(1.0)).bg(rgb(color::LINE));
        let mut list = vec![line.into_any_element()];
        if let Selection::Stretch { from, to } = self.selection {
            list.push(
                lane()
                    .id("timeline-pick")
                    .left(px(lanes.file_x(from)))
                    .w(px((lanes.file_x(to) - lanes.file_x(from)).max(1.0)))
                    .border_1()
                    .border_color(rgb(color::PRIMARY))
                    .bg(alpha(color::PRIMARY, 0.28))
                    .test_support()
                    .into_any_element(),
            );
        }
        let in_file = |secs: f64| sound.file_time(secs, lanes.file_duration);
        if let Some(cursor) = self.cursor.and_then(in_file) {
            list.push(lane().left(px(lanes.file_x(cursor))).w(px(1.0)).bg(rgb(color::FG)).into_any_element());
        }
        if let Some(playhead) = shown.playhead.and_then(in_file) {
            list.push(
                lane()
                    .left(px(lanes.file_x(playhead)))
                    .ml(px(-1.0))
                    .w(space(0.5))
                    .bg(rgb(color::GO))
                    .into_any_element(),
            );
        }
        list
    }

    /// What a cue with parts adds to the waveform: the joins, the levels as numbers, the selected part's fade and the
    /// grip of its level line, and where a dragged part would go.
    pub(super) fn parts_layer(&self, lanes: &Lanes, cx: &mut Context<Self>) -> Vec<gpui_kit::AnyElement> {
        let (times, file) = (lanes.times, lanes.file_duration);
        let (top, height) = (self.wave_top(), self.wave_height());
        let x = |secs: f64| lanes.x(secs);
        let mut list = Vec::new();
        for span in lanes.spans.iter().skip(1) {
            let line = if span.pass > 0 { rgb(color::LINE_STRONG).into() } else { alpha(color::FG, 0.35) };
            list.push(
                div()
                    .absolute()
                    .top(px(top))
                    .h(px(height))
                    .left(px(x(span.at)))
                    .w(px(1.0))
                    .bg(line)
                    .into_any_element(),
            );
        }
        for span in lanes.spans.iter().filter(|span| span.pass == 0 && span.from.is_some()) {
            let Some(part) = times.parts.get(span.part).filter(|part| part.gain_db() != 0.0) else {
                continue;
            };
            let (left, width) = lanes.stretch(span.at, span.end());
            if width < 64.0 {
                continue;
            }
            let db = part.gain_db();
            let y = self.line_y(db);
            list.push(
                div()
                    .absolute()
                    .top(px(if db < -24.0 { y - 18.0 } else { y + 3.0 }))
                    .left(px(left + 10.0))
                    .font_family(font::MONO)
                    .text_size(px(11.0))
                    .line_height(px(15.0))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(rgb(color::FADE_SOFT))
                    .whitespace_nowrap()
                    .child(crate::format::db(Some(db)))
                    .into_any_element(),
            );
        }
        if let Some(part) = self.selected() {
            list.extend(self.fade_bar(lanes, part, cx));
            if !lanes.locked
                && let Some(item) = times.parts.get(part).filter(|part| !part.is_silence())
                && let Some((from, to)) = bounds(&times.parts, part, file)
            {
                let level = lanes
                    .resolved
                    .iter()
                    .find(|pass| pass.part == part)
                    .map_or(item.gain_db(), |p| p.gain_db);
                let (left, width) = lanes.stretch(from, to);
                list.push(
                    div()
                        .id("timeline-level")
                        .absolute()
                        .top(px(self.line_y(level) - LINE_GRIP / 2.0))
                        .h(px(LINE_GRIP))
                        .left(px(left))
                        .w(px(width.max(4.0)))
                        .cursor(CursorStyle::ResizeUpDown)
                        .touch_drag()
                        .role(Role::Button)
                        .aria_label(SharedString::from(t!("wave.part_level_line", number = part + 1)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.grab_level(part, cx);
                            }),
                        )
                        .with_tip(Tip::new(t!("wave.drag_level")))
                        .test_support()
                        .into_any_element(),
                );
            }
        }
        if let Some(Press::Move { slot: Some((_, secs)), .. }) = &self.press {
            let from = self.parts_top();
            list.push(
                div()
                    .absolute()
                    .top(px(from))
                    .h(px(top + height - from))
                    .left(px(x(*secs)))
                    .ml(px(-2.0))
                    .w(px(4.0))
                    .bg(rgb(color::FG))
                    .into_any_element(),
            );
        }
        list
    }

    /// The level lines: a thin one through every pass of the file and, for the selected part, a stronger one that
    /// reaches into its neighbours as far as the level fades on both sides of it do. None while all of it is at 0 dB
    /// and no part is selected.
    pub(super) fn level_lines(&self, lanes: &Lanes) -> Vec<LevelLine> {
        let (parts, file) = (&lanes.times.parts, lanes.file_duration);
        let selected = self.selected();
        if lanes.pps <= 0.0 || (selected.is_none() && parts.iter().all(|part| part.gain_db() == 0.0)) {
            return Vec::new();
        }
        let shown_from = lanes.left / lanes.pps;
        let shown_to = (lanes.left + f64::from(lanes.width)) / lanes.pps;
        // From one cue time to another, where it is in view, a point every 3 px.
        let line = |from: f64, to: f64, width: f32, opacity: f32| {
            let (from, to) = (from.max(shown_from), (to - 1e-6).min(shown_to));
            if to <= from {
                return None;
            }
            let count = (((to - from) * lanes.pps / 3.0).ceil() as usize).clamp(2, 2000);
            let step = (to - from) / (count - 1) as f64;
            let points = levels(lanes.resolved, from, to, count)
                .into_iter()
                .enumerate()
                .map(|(i, db)| (lanes.x(from + step * i as f64), self.line_y(db)))
                .collect();
            Some(LevelLine { points, width, opacity })
        };
        let mut lines: Vec<_> = lanes
            .spans
            .iter()
            .filter(|span| span.from.is_some())
            .filter_map(|span| line(span.at, span.end(), 1.5, 0.55))
            .collect();
        if let Some(part) = selected.filter(|&part| parts.get(part).is_some_and(|part| !part.is_silence()))
            && let Some((from, to)) = bounds(parts, part, file)
        {
            let fade = |into: usize| fade_window(lanes.times, into, file).filter(|w| w.join == Join::Level);
            let from = fade(part).map_or(from, |window| from - window.before);
            let to = fade(part + 1).map_or(to, |window| to + window.after);
            lines.extend(line(from, to, 2.5, 1.0));
        }
        lines
    }

    /// The y (in the view) of the level line at `db`.
    pub(crate) fn line_y(&self, db: f64) -> f32 {
        let height = self.wave_height() - 2.0 * LINE_MARGIN;
        self.wave_top() + LINE_MARGIN + db_share(db) as f32 * height.max(0.0)
    }

    /// The fade into part `part` as a window over the waveform with a yellow bar at its top, which is dragged sideways,
    /// and a handle at each of its ends, which changes its length (unless locked); nothing where no fade joins the part.
    fn fade_bar(&self, lanes: &Lanes, part: usize, cx: &mut Context<Self>) -> Vec<gpui_kit::AnyElement> {
        let locked = lanes.locked;
        let Some(window) = fade_window(lanes.times, part, lanes.file_duration) else {
            return Vec::new();
        };
        let wave_top = self.wave_top();
        let (from, width) = lanes.stretch(window.at - window.before, window.at + window.after);
        let width = width.max(1.0);
        let shade = div()
            .absolute()
            .top(px(wave_top))
            .h(px(self.wave_height()))
            .left(px(from))
            .w(px(width))
            .bg(alpha(color::FADE_SOFT, 0.14))
            .into_any_element();
        // At least as wide as a handle, around the window.
        let grip = width.max(12.0);
        let bar = div()
            .id("timeline-fade-bar")
            .absolute()
            .top(px(wave_top))
            .h(px(FADE_BAR + 4.0))
            .left(px(from + width / 2.0 - grip / 2.0))
            .w(px(grip))
            .flex()
            .justify_center()
            .role(Role::Button)
            .aria_label(SharedString::from(t!("wave.fade_into", number = part + 1)))
            .when(!locked, |this| {
                this.cursor(CursorStyle::ResizeLeftRight).touch_drag().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.grab_fade(part, e.position.x, cx);
                    }),
                )
            })
            .with_tip(Tip::new(t!("wave.drag_fade_bar")))
            .child(div().mt(px(1.0)).w(px(width.max(3.0))).h(px(FADE_BAR)).bg(rgb(color::FADE_SOFT)))
            .test_support()
            .into_any_element();
        if locked {
            return vec![shade, bar];
        }
        // The handles lie over the bar's ends; where it is too narrow for all three, beside it.
        let middle = from + width / 2.0;
        let handle = |edge: Edge, cx: &mut Context<Self>| {
            let (id, label) = match edge {
                Edge::Start => ("timeline-fade-start", t!("wave.fade_start", number = part + 1)),
                Edge::End => ("timeline-fade-end", t!("wave.fade_end", number = part + 1)),
            };
            let at_left = lanes.is_left(edge);
            let left = if at_left {
                (from + FADE_EDGE_IN).min(middle - 6.0) - FADE_EDGE
            } else {
                (from + width - FADE_EDGE_IN).max(middle + 6.0)
            };
            let line = div().w(px(3.0)).h_full().rounded(px(1.5)).bg(rgb(color::FADE_SOFT));
            div()
                .id(id)
                .absolute()
                .top(px(wave_top))
                .h(px(FADE_EDGE_HEIGHT))
                .left(px(left))
                .w(px(FADE_EDGE))
                .flex()
                // Its line at the edge of the fade.
                .map(|this| {
                    if at_left {
                        this.justify_end().pr(px(FADE_EDGE_IN - 3.0))
                    } else {
                        this.pl(px(FADE_EDGE_IN - 3.0))
                    }
                })
                .role(Role::Button)
                .aria_label(SharedString::from(label))
                .cursor(CursorStyle::ResizeLeftRight)
                .touch_drag()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.grab_fade_edge(part, edge, e.position.x, cx);
                    }),
                )
                .with_tip(Tip::new(t!("wave.drag_fade_edge")))
                .child(line)
                .test_support()
                .into_any_element()
        };
        vec![shade, bar, handle(Edge::Start, cx), handle(Edge::End, cx)]
    }

    /// The names of the lanes, left of them.
    pub(super) fn gutter(&self) -> impl IntoElement + use<> {
        let name = |top: f32, height: f32, name: String, colour: u32| {
            div()
                .absolute()
                .top(px(top))
                .left(space(2.5))
                .line_height(px(height))
                .text_color(rgb(colour))
                .whitespace_nowrap()
                .child(name)
        };
        let muted = color::MUTED_FOREGROUND;
        let below = self.wave_top() + self.wave_height();
        let jumps = self.jumps();
        let marks = if jumps { t!("sound_main.marks") } else { t!("triggers.title") };
        div()
            .relative()
            .flex_none()
            .w(px(GUTTER))
            .overflow_hidden()
            .rounded_l(radius::LG)
            .border_r_1()
            .border_color(rgb(color::LINE))
            .bg(rgb(color::PANEL))
            .text_size(px(12.0))
            .children(self.file_lane.then(|| name(0.0, FILE_LANE, t!("wave.lane_file"), muted)))
            .child(name(self.cue_top(), LANE, t!("wave.lane_cue"), color::FG))
            .children(self.has_parts().then(|| name(self.parts_top(), LANE, t!("wave.parts"), muted)))
            .children(jumps.then(|| name(below, LANE, t!("sound_main.vamps"), color::VAMP_SOFT)))
            .child(name(self.marks_top(), MARKS, marks, muted))
    }
}
