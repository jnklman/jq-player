//! The card of what is selected on the waveform dialog's timeline, at the right under it: its name, its times and other
//! settings in fields, a line about it, and what can be done with it. Its border has the colour the thing has on the
//! timeline.

use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, Hsla, SharedString, Stateful, TestSupportExt, Window, div, rgb};
use jq_show::Material;
use jq_show::parts::{DEFAULT_LEVEL_FADE, Join, MIN_FADE, PART_GAIN_MAX, PART_GAIN_MIN};

use super::{JOIN_LEAD, LOOP_LEAD, Look, WaveformDialog, card, column, end_at, end_of, start_at};
use crate::assets::Icon;
use crate::format::position as fmt_position;
use crate::i18n::t;
use crate::input::round_ms;
use crate::keys::PlayerKey;
use crate::theme::{color, space};
use crate::waveform::parts::{self as part_edit, bounds, sound_of};
use crate::waveform::selection::Selection;
use crate::waveform::{Edge, Times};
use crate::widgets::{NumberField, NumberSpec, Tip, TipExt, hint, outline, outline_content};

/// Widths of the fields (px), for all of a part to fit in a row: a time, one in the file, one with a "Here" button, a small number, a fade's milliseconds.
const TIME: f32 = 112.0;
const FILE_TIME: f32 = 116.0;
const TIME_HERE: f32 = 176.0;
const SMALL: f32 = 80.0;
const FADE: f32 = 136.0;

/// What a card shows of the thing selected.
struct Panel {
    title: String,
    note: String,
    colour: Hsla,
    fields: Vec<Div>,
    /// The line about it.
    text: String,
    actions: Vec<Stateful<Div>>,
}

impl WaveformDialog {
    pub(super) fn selection_card(
        &self,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let times = self.shown(cx);
        let panel = match self.selection(cx) {
            Selection::Cursor => self.cursor_panel(locked, cx),
            Selection::Section { from, to } => Some(self.section_panel(from, to, locked, window, cx)),
            Selection::Part(part) => self.part_panel(&times, part, locked, window, cx),
            Selection::Vamp(i) => self.vamp_panel(&times, i, locked, window, cx),
            Selection::Mark(i) => self.mark_panel(&times, i, locked, window, cx),
            Selection::Stretch { from, to } => Some(self.stretch_panel(from, to, locked, window, cx)),
            Selection::Cue => None,
        };
        let panel = panel.unwrap_or_else(|| Panel {
            title: t!("wave.nothing_selected"),
            note: String::new(),
            colour: rgb(color::LINE_STRONG).into(),
            fields: Vec::new(),
            text: if self.item.is_none() { t!("wave.nothing_hint") } else { t!("wave.nothing_hint_item") },
            actions: Vec::new(),
        });
        let line = div()
            .id("wf-selection-text")
            .role(gpui_kit::Role::Status)
            .aria_value(SharedString::from(panel.text.clone()))
            .child(hint(panel.text))
            .test_support();
        let row = || div().flex().flex_wrap().items_end();
        card("wf-selection", panel.title, panel.note, panel.colour, Some(panel.colour))
            .when(!panel.fields.is_empty(), |this| {
                this.child(row().gap_x(space(2.0)).gap_y(space(2.0)).children(panel.fields))
            })
            .child(line)
            .child(row().mt_auto().gap(space(1.5)).children(panel.actions))
    }

    /// The cursor, or the preview while it plays: what goes to that point.
    fn cursor_panel(&self, locked: bool, cx: &mut Context<Self>) -> Option<Panel> {
        let here = self.here(cx)?;
        let on = !locked;
        let sound = self.item.is_none();
        let duration = self.timeline.read(cx).duration(cx);
        let mut actions = vec![
            self.action(
                "wf-start-here",
                Look::Plain,
                Some(Icon::ArrowLineRight),
                t!("wave.start_here"),
                Tip::new(t!("wave.set_start")).keys(PlayerKey::Start.name()),
                on,
                move |this, cx| {
                    if let Some(at) = this.here(cx) {
                        this.change(|times| start_at(times, at, duration), cx);
                    }
                },
                cx,
            ),
            self.action(
                "wf-end-here",
                Look::Plain,
                Some(Icon::ArrowLineLeft),
                t!("wave.end_here"),
                Tip::new(t!("wave.set_end")).keys(PlayerKey::End.name()),
                on,
                |this, cx| {
                    if let Some(at) = this.here(cx) {
                        this.change(|times| end_at(times, at), cx);
                    }
                },
                cx,
            ),
            self.action(
                "wf-fade-in-here",
                Look::Plain,
                None,
                t!("wave.fade_in_here"),
                Tip::new(t!("wave.set_fade_in")),
                on,
                |this, cx| {
                    if let Some(at) = this.here(cx) {
                        this.change(|times| times.fade_in = round_ms((at - times.start).max(0.0)), cx);
                    }
                },
                cx,
            ),
        ];
        if sound {
            actions.push(self.action(
                "wf-fade-out-here",
                Look::Plain,
                None,
                t!("wave.fade_out_here"),
                Tip::new(t!("wave.set_fade_out")),
                on,
                move |this, cx| {
                    if let Some(at) = this.here(cx) {
                        this.change(
                            |times| {
                                times.fade_out = round_ms((end_of(times, duration) - at).max(0.0));
                                times.end_fade = true;
                            },
                            cx,
                        );
                    }
                },
                cx,
            ));
            actions.push(self.action(
                "wf-mark-here",
                Look::Plain,
                Some(Icon::Plus),
                t!("wave.mark_here"),
                Tip::new(t!("wave.mark_tip")).keys(PlayerKey::Mark.name()),
                on,
                Self::mark_here,
                cx,
            ));
        }
        actions.push(self.action(
            "wf-split",
            Look::Plain,
            Some(Icon::Scissors),
            t!("wave.split"),
            Tip::new(t!("wave.split_tip")).keys(PlayerKey::Split.name()),
            on && self.file_secs(cx) > 0.0,
            Self::split_here,
            cx,
        ));
        Some(Panel {
            title: t!("wave.cursor"),
            note: fmt_position(here),
            colour: rgb(color::FG).into(),
            fields: Vec::new(),
            text: t!("wave.cursor_text"),
            actions,
        })
    }

    /// A section: its times, and what becomes of it.
    fn section_panel(
        &self,
        from: f64,
        to: f64,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Panel {
        let duration = self.timeline.read(cx).duration(cx);
        let reselect = |this: &mut Self, a: f64, b: f64, cx: &mut Context<Self>| {
            if let Some(section) = Selection::section(round_ms(a), round_ms(b)) {
                this.select(section, cx);
            }
        };
        let max = Some(duration);
        // A section is no edit: its fields work in show mode too.
        let from_field = self.seconds(
            "wf-section-from",
            t!("wave.from_s"),
            String::new(),
            Some(from),
            max,
            false,
            move |this, v, cx| reselect(this, v.unwrap_or(0.0), to, cx),
            window,
            cx,
        );
        let to_field = self.seconds(
            "wf-section-to",
            t!("wave.to_s"),
            String::new(),
            Some(to),
            max,
            false,
            move |this, v, cx| reselect(this, from, v.unwrap_or(duration), cx),
            window,
            cx,
        );
        let length_field = self.seconds(
            "wf-section-length",
            t!("wave.length_s"),
            String::new(),
            Some(to - from),
            max,
            false,
            move |this, v, cx| {
                if let Some(v) = v.filter(|v| *v > 0.0) {
                    reselect(this, from, from + v, cx);
                }
            },
            window,
            cx,
        );
        let on = !locked;
        let can_cut = on && self.file_secs(cx) > 0.0;
        let vamp = self.item.is_none().then(|| {
            self.action(
                "wf-section-vamp",
                Look::Vamp,
                Some(Icon::Repeat),
                t!("wave.make_vamp"),
                Tip::new(t!("wave.make_vamp_tip")).keys(PlayerKey::Vamp.name()),
                on,
                Self::make_vamp,
                cx,
            )
        });
        let rest = [
            self.action(
                "wf-section-part",
                Look::Plain,
                Some(Icon::Scissors),
                t!("wave.own_part"),
                Tip::new(t!("wave.own_part_tip")),
                can_cut,
                Self::section_to_part,
                cx,
            ),
            self.action(
                "wf-section-cue",
                Look::Plain,
                None,
                t!("wave.section_to_cue"),
                Tip::new(t!("wave.section_to_cue_tip")),
                on,
                Self::section_to_cue,
                cx,
            ),
            self.action(
                "wf-section-silence",
                Look::Plain,
                None,
                t!("wave.silence"),
                Tip::new(t!("wave.silence_section_tip")),
                can_cut,
                Self::silence_section,
                cx,
            ),
            self.action(
                "wf-section-remove",
                Look::Danger,
                Some(Icon::Trash),
                t!("wave.remove_part"),
                Tip::new(t!("wave.remove_section_tip")).keys(PlayerKey::Remove.name()),
                can_cut,
                Self::remove_selected,
                cx,
            ),
        ];
        Panel {
            title: t!("wave.section"),
            note: t!("wave.section_note"),
            colour: rgb(color::FG).into(),
            fields: vec![
                column(t!("wave.from_s"), TIME, from_field),
                column(t!("wave.to_s"), TIME, to_field),
                column(t!("wave.length_s"), TIME, length_field),
            ],
            text: t!("wave.section_text"),
            actions: vamp.into_iter().chain(rest).collect(),
        }
    }

    fn vamp_panel(
        &self,
        times: &Times,
        i: usize,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Panel> {
        let vamp = *times.vamps.get(i)?;
        let number = i + 1;
        let start = self.seconds(
            "wf-vamp-start",
            t!("sound_main.vamp_start", number = number),
            String::new(),
            Some(vamp.start),
            None,
            locked,
            move |this, v, cx| {
                if let Some(v) = v {
                    this.set_vamp(i, Edge::Start, v, cx);
                }
            },
            window,
            cx,
        );
        let end = self.seconds(
            "wf-vamp-end",
            t!("sound_main.vamp_end", number = number),
            String::new(),
            Some(vamp.end),
            None,
            locked,
            move |this, v, cx| {
                if let Some(v) = v {
                    this.set_vamp(i, Edge::End, v, cx);
                }
            },
            window,
            cx,
        );
        let length = self.seconds(
            "wf-vamp-length",
            t!("wave.length_s"),
            String::new(),
            Some((vamp.end - vamp.start).max(0.0)),
            None,
            locked,
            move |this, v, cx| {
                if let Some(v) = v.filter(|v| *v > 0.0) {
                    this.set_vamp(i, Edge::End, vamp.start + v, cx);
                }
            },
            window,
            cx,
        );
        let start_here = self.here_button("wf-vamp-start-here", Edge::Start, number, locked, cx);
        let end_here = self.here_button("wf-vamp-end-here", Edge::End, number, locked, cx);
        let row = |control: Entity<NumberField>, button: Stateful<Div>| {
            div().flex().gap(space(1.5)).child(div().flex_1().min_w_0().child(control)).child(button)
        };
        let actions = vec![
            self.action(
                "wf-vamp-play",
                Look::Plain,
                Some(Icon::SpeakerHighFill),
                t!("wave.play_loop"),
                Tip::new(t!("wave.play_loop_tip", secs = LOOP_LEAD)),
                self.preview_set(cx) && vamp.start < vamp.end,
                |this, cx| {
                    // The one selected once what was typed is in the draft.
                    if let Selection::Vamp(i) = this.selection(cx)
                        && let Some(&vamp) = this.draft.vamps.get(i)
                    {
                        this.play_loop(&this.draft, vamp, cx);
                    }
                },
                cx,
            ),
            self.action(
                "wf-vamp-remove",
                Look::Danger,
                Some(Icon::Trash),
                t!("wave.remove_vamp"),
                Tip::new(t!("sound_main.vamp_remove", number = number)).keys(PlayerKey::Remove.name()),
                !locked,
                Self::remove_selected,
                cx,
            ),
        ];
        Some(Panel {
            title: t!("sound_main.vamp", number = number),
            note: String::new(),
            colour: rgb(color::VAMP).into(),
            fields: vec![
                column(t!("wave.start_s"), TIME_HERE, row(start, start_here)),
                column(t!("wave.end_s"), TIME_HERE, row(end, end_here)),
                column(t!("wave.length_s"), TIME, length),
            ],
            text: t!("sound_main.vamp_hint"),
            actions,
        })
    }

    /// "Here" beside a vamp's start or end: puts it where it plays or the cursor is.
    fn here_button(
        &self,
        id: &'static str,
        edge: Edge,
        number: usize,
        locked: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (label, tip) = match edge {
            Edge::Start => (t!("wave.vamp_start_to_pos", number = number), t!("wave.set_vamp_start")),
            Edge::End => (t!("wave.vamp_end_to_pos", number = number), t!("wave.set_vamp_end")),
        };
        div().id((id, 0usize)).flex().flex_none().with_tip(Tip::new(tip)).child(
            outline(id, !locked && self.here(cx).is_some())
                .px(space(2.0))
                .accessibility_label(label)
                .on_click(Self::on_press(
                    move |this, cx| {
                        if let (Selection::Vamp(i), Some(at)) = (this.selection(cx), this.here(cx)) {
                            this.set_vamp(i, edge, at, cx);
                        }
                    },
                    cx,
                ))
                .child(outline_content().child(t!("wave.here"))),
        )
    }

    fn mark_panel(
        &self,
        times: &Times,
        i: usize,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Panel> {
        let mark = *times.marks.get(i)?;
        let duration = self.timeline.read(cx).duration(cx);
        let time = self.seconds(
            "wf-mark",
            t!("wave.time_s"),
            String::new(),
            Some(mark),
            (duration > 0.0).then_some(duration),
            locked,
            move |this, v, cx| {
                if let Some(v) = v {
                    this.set_mark(i, v, cx);
                }
            },
            window,
            cx,
        );
        let actions = vec![
            self.action(
                "wf-mark-split",
                Look::Plain,
                Some(Icon::Scissors),
                t!("wave.split_here"),
                Tip::new(t!("wave.split_at_mark_tip")),
                !locked && self.file_secs(cx) > 0.0,
                |this, cx| {
                    if let Selection::Mark(i) = this.selection(cx)
                        && let Some(&at) = this.draft.marks.get(i)
                    {
                        this.split(at, cx);
                    }
                },
                cx,
            ),
            self.action(
                "wf-mark-remove",
                Look::Danger,
                Some(Icon::Trash),
                t!("wave.remove_mark"),
                Tip::new(t!("wave.remove_mark")).keys(PlayerKey::Remove.name()),
                !locked,
                Self::remove_selected,
                cx,
            ),
        ];
        Some(Panel {
            title: t!("wave.mark", number = i + 1),
            note: String::new(),
            colour: rgb(color::PRIMARY).into(),
            fields: vec![column(t!("wave.time_s"), TIME, time)],
            text: t!("wave.mark_text"),
            actions,
        })
    }

    /// A stretch of the source file, to go in as a part.
    fn stretch_panel(
        &self,
        from: f64,
        to: f64,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Panel {
        let file = self.file_secs(cx);
        let repick = |this: &mut Self, a: f64, b: f64, cx: &mut Context<Self>| {
            let (from, to) = (round_ms(a.min(b)), round_ms(a.max(b)));
            if to - from >= part_edit::MIN_PART {
                this.select(Selection::Stretch { from, to }, cx);
            }
        };
        let from_field = self.seconds(
            "wf-stretch-from",
            t!("wave.part_from_s"),
            String::new(),
            Some(from),
            Some(file),
            false,
            move |this, v, cx| repick(this, v.unwrap_or(0.0), to, cx),
            window,
            cx,
        );
        let to_field = self.seconds(
            "wf-stretch-to",
            t!("wave.part_to_s"),
            String::new(),
            Some(to),
            Some(file),
            false,
            move |this, v, cx| repick(this, from, v.unwrap_or(file), cx),
            window,
            cx,
        );
        let text = match self.here(cx) {
            Some(at) => t!("wave.stretch_text", time = fmt_position(at)),
            None => t!("wave.stretch_text_end"),
        };
        Panel {
            title: t!("wave.stretch"),
            note: String::new(),
            colour: rgb(color::PRIMARY).into(),
            fields: vec![
                column(t!("wave.part_from_s"), FADE, from_field),
                column(t!("wave.part_to_s"), FADE, to_field),
            ],
            text,
            actions: vec![self.action(
                "wf-insert",
                Look::Plain,
                Some(Icon::Plus),
                t!("wave.insert"),
                Tip::new(t!("wave.insert_tip")),
                !locked && file > 0.0,
                Self::insert_pick,
                cx,
            )],
        }
    }

    /// A part: its place in the file (or its silence's length), how often it plays, its level and the fade into it.
    fn part_panel(
        &self,
        times: &Times,
        part: usize,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Panel> {
        let file = self.file_secs(cx);
        let item = *times.parts.get(part)?;
        let count = times.parts.len();
        let (from, to) = bounds(&times.parts, part, file)?;
        let mut fields = self.material_fields(item, part, file, locked, window, cx);
        let join = sound_of(times).join_into(part, file).map(|(kind, pass)| (kind, pass.before));
        fields.extend(self.fade_fields(item, part, join, locked, window, cx));
        let text = match join.map(|(kind, _)| kind) {
            _ if part == 0 => t!("wave.join_first"),
            Some(Join::Same) => t!("wave.join_same"),
            Some(Join::Level) => t!("wave.join_level"),
            Some(Join::Jump) => t!("wave.join_jump", number = part),
            None => String::new(),
        };
        let title = if item.is_silence() { t!("wave.silence") } else { t!("wave.part", number = part + 1) };
        let place = t!("wave.part_place", count = count, from = fmt_position(from), to = fmt_position(to));
        Some(Panel {
            title,
            note: place,
            colour: part_edit::colour(&item, 0, file),
            fields,
            text,
            actions: self.part_actions(item, part, count, !locked && file > 0.0, cx),
        })
    }

    fn part_actions(
        &self,
        item: jq_show::Part,
        part: usize,
        count: usize,
        can: bool,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let audible = self.preview_set(cx);
        let (glyph, play) = if self.preview(cx).is_some() {
            (Icon::StopFill, t!("type.stop"))
        } else {
            (Icon::PlayFill, t!("wave.play_part"))
        };
        let mut actions = vec![
            self.action(
                "wf-part-play",
                Look::Plain,
                Some(glyph),
                play,
                Tip::new(t!("wave.play_part_tip")),
                audible,
                Self::play_selection,
                cx,
            ),
            self.action(
                "wf-play-join",
                Look::Plain,
                Some(Icon::SpeakerHighFill),
                t!("wave.play_join"),
                Tip::new(t!("wave.play_join_tip", secs = JOIN_LEAD)),
                audible && part > 0,
                Self::play_join,
                cx,
            ),
        ];
        // A playlist item has no vamps.
        if self.item.is_none() {
            actions.push(self.action(
                "wf-part-vamp",
                Look::Plain,
                Some(Icon::Repeat),
                t!("status.vamp"),
                Tip::new(t!("wave.vamp_part_tip")).keys(PlayerKey::Vamp.name()),
                can,
                Self::make_vamp,
                cx,
            ));
        }
        actions.extend([
            self.action(
                "wf-part-duplicate",
                Look::Plain,
                Some(Icon::Copy),
                t!("wave.duplicate_part"),
                Tip::new(t!("wave.duplicate_part_tip")).keys(PlayerKey::Duplicate.name()),
                can,
                Self::duplicate_part,
                cx,
            ),
            self.action(
                "wf-part-earlier",
                Look::Plain,
                None,
                t!("wave.earlier"),
                Tip::new(t!("wave.earlier_tip")).keys(PlayerKey::Earlier.name()),
                can && part > 0,
                |this, cx| this.move_part(false, cx),
                cx,
            ),
            self.action(
                "wf-part-later",
                Look::Plain,
                None,
                t!("wave.later"),
                Tip::new(t!("wave.later_tip")).keys(PlayerKey::Later.name()),
                can && part + 1 < count,
                |this, cx| this.move_part(true, cx),
                cx,
            ),
            self.action(
                "wf-part-silence",
                Look::Plain,
                None,
                t!("wave.silence"),
                Tip::new(t!("wave.silence_part_tip")),
                can && !item.is_silence(),
                Self::silence_part,
                cx,
            ),
            self.action(
                "wf-part-remove",
                Look::Danger,
                Some(Icon::Trash),
                t!("wave.remove_part"),
                Tip::new(t!("wave.remove_part_tip")).keys(PlayerKey::Remove.name()),
                can && count > 1,
                Self::remove_selected,
                cx,
            ),
        ]);
        actions
    }

    /// Where the part lies in the file, how often it plays and its level; of a silence, its length.
    fn material_fields(
        &self,
        item: jq_show::Part,
        part: usize,
        file: f64,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let (from, to, times) = match item.material {
            Material::File { from, to, times, .. } => (from, to, times),
            Material::Silence { silence } => {
                let length = self.seconds(
                    "wf-part-length",
                    t!("wave.part_length_s"),
                    String::new(),
                    Some(silence),
                    None,
                    locked,
                    move |this, v, cx| {
                        if let Some(v) = v.filter(|v| *v > 0.0) {
                            this.trim_to(part, 0.0, round_ms(v), cx);
                        }
                    },
                    window,
                    cx,
                );
                return vec![column(t!("wave.part_length_s"), TIME, length)];
            }
        };
        let from_field = self.seconds(
            "wf-part-from",
            t!("wave.part_from_s"),
            String::new(),
            Some(from),
            Some(file),
            locked,
            move |this, v, cx| {
                if let Some(v) = v {
                    this.trim_to(part, round_ms(v), to, cx);
                }
            },
            window,
            cx,
        );
        let to_field = self.seconds(
            "wf-part-to",
            t!("wave.part_to_s"),
            String::new(),
            Some(to),
            Some(file),
            locked,
            move |this, v, cx| {
                if let Some(v) = v {
                    this.trim_to(part, from, round_ms(v), cx);
                }
            },
            window,
            cx,
        );
        let spec = NumberSpec { min: Some(1.0), max: Some(999.0), step: 1.0, integer: true, optional: false };
        let times_field = self.number(
            "wf-part-times",
            t!("wave.part_plays"),
            String::new(),
            spec,
            Some(f64::from(times)),
            None,
            locked,
            move |this, v, cx| {
                if let Some(v) = v {
                    let n = v.round().clamp(1.0, 999.0) as u32;
                    this.change(|t| *t = part_edit::edit(t, |s| s.set_part_times(part, n, file)).0, cx);
                }
            },
            window,
            cx,
        );
        let spec = NumberSpec {
            min: Some(PART_GAIN_MIN),
            max: Some(PART_GAIN_MAX),
            step: 0.5,
            integer: false,
            optional: false,
        };
        let level_field = self.number(
            "wf-part-level",
            t!("wave.part_level"),
            String::new(),
            spec,
            Some(item.gain_db()),
            None,
            locked,
            move |this, v, cx| {
                if let Some(v) = v {
                    this.change(|t| *t = part_edit::with_gain(t, part, v), cx);
                }
            },
            window,
            cx,
        );
        vec![
            column(t!("wave.part_from_s"), FILE_TIME, from_field),
            column(t!("wave.part_to_s"), FILE_TIME, to_field),
            column(t!("wave.part_plays"), SMALL, times_field),
            column(t!("wave.part_level"), SMALL, level_field),
        ]
    }

    /// Part `part` from `from` to `to` in the file (a silence as long as from one to the other).
    fn trim_to(&mut self, part: usize, from: f64, to: f64, cx: &mut Context<Self>) {
        let file = self.file_secs(cx);
        self.change(|t| *t = part_edit::edit(t, |s| s.trim_part(part, from, to, file)).0, cx);
    }

    /// The fields of the fade into a part whose join is of a kind that fades (`join`: the kind, and how much of the fade
    /// lies before the split): its length (empty the default) and how much of it lies before the split (empty placed by
    /// itself), in ms, named by the kind. None where the file only goes on.
    fn fade_fields(
        &self,
        item: jq_show::Part,
        part: usize,
        join: Option<(Join, f64)>,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let Some((kind, before_split)) = join.filter(|(kind, _)| *kind != Join::Same) else {
            return Vec::new();
        };
        let (default, label) = match kind {
            Join::Level => (DEFAULT_LEVEL_FADE, t!("wave.level_fade_ms")),
            _ => (MIN_FADE, t!("wave.crossfade_ms")),
        };
        let ms = |secs: f64| (secs * 1000.0).round();
        let spec =
            NumberSpec { min: Some(0.0), max: Some(60_000.0), step: 1.0, integer: true, optional: true };
        let auto = |value: f64| t!("wave.auto_ms", ms = ms(value));
        let fade = self.number(
            "wf-part-fade",
            label.clone(),
            auto(default),
            spec,
            item.fade.map(ms),
            Some(ms(default)),
            locked,
            move |this, v, cx| {
                this.change(
                    |t| {
                        let before = t.parts.get(part).and_then(|part| part.fade_before);
                        *t = part_edit::with_fade(t, part, v.map(|ms| ms / 1000.0), before);
                    },
                    cx,
                );
            },
            window,
            cx,
        );
        let before = self.number(
            "wf-part-fade-before",
            t!("wave.fade_before_ms"),
            auto(before_split),
            spec,
            item.fade_before.map(ms),
            Some(ms(before_split)),
            locked,
            move |this, v, cx| {
                this.change(
                    |t| {
                        let fade = t.parts.get(part).and_then(|part| part.fade);
                        *t = part_edit::with_fade(t, part, fade, v.map(|ms| ms / 1000.0));
                    },
                    cx,
                );
            },
            window,
            cx,
        );
        vec![column(label, FADE, fade), column(t!("wave.fade_before_ms"), FADE, before)]
    }
}
