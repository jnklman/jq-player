//! The routing matrix: a line for each side of every bus, a column for each channel of the audio device
//! ([`Columns`]), a level where they cross. It is part of the settings draft and heard as
//! it is there ([`SettingsDialog::hear`]). Under it lie the faders of the channels (`outputs.rs`).
//!
//! A click switches a crosspoint between off and 0 dB; the right button, Enter or typing a number opens a field for its
//! level (empty: off; Enter and leaving it take what was typed, Esc closes it). Arrows, Home and End move between the
//! crosspoints, Space switches, Delete switches off. Only Tab gives the matrix the focus for these keys: a click does
//! not, and a field opened with the mouse leaves it to the dialog when it closes. A bus's name opens a menu that lays it onto a pair, both sides onto
//! one channel, or onto none.
//!
//! The box scrolls both ways inside the dialog, the channel numbers and the bus names staying: they are strips of their
//! own that take the scroll area's offset while it is laid out. Only what is in view (and a little around it) is drawn,
//! so 64 busses and 64 channels cost no more than a few.
//!
//! Built on gpui-base's [`Toggle`] rather than gpui-component's `Table`, which selects rows and columns, not single
//! cells, and has no controls in them. The matrix as a whole has the focus and names the crosspoint the keys act on as
//! its active descendant: one drawn only in view could not keep the focus itself.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::base::Toggle;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, Bounds, Context, ElementId, Entity, FocusHandle, FontWeight, KeyDownEvent,
    MouseButton, Pixels, Role, ScrollHandle, SharedString, Subscription, TestSupportExt, WeakEntity, Window,
    canvas, div, point, px, rgb, size,
};
use jq_core::{BusSide, LocalSettings, Route};
use jq_show::{Bus, SILENCE_DB};

use super::crosspoints::{Columns, SIDES, clear, level, mono_of, set_level, set_mono, set_pair};
use super::{SettingsDialog, WIDTH};
use crate::assets::Icon;
use crate::format::{channel_list, db, number};
use crate::i18n::t;
use crate::input::{parse_number, plain_number};
use crate::theme::{StyleExt, alpha, color, radius, space, text};
use crate::widgets::{
    HoverBar, HoverBarExt, Menu, MenuExt, MenuItem, SubMenu, Tip, TipExt, commit_typing, decibels_only,
    focus_outline, focus_visible, ghost, hint, icon, reveal, sends_on_blur, smooth_wheel, text_input,
};

/// The size of a crosspoint: a line's height and a column's width.
const LINE: f32 = 28.0;
pub(super) const COLUMN: f32 = 56.0;
/// The height of the channel numbers.
const HEAD: f32 = 32.0;
/// The width of the bus names with the sides.
pub(super) const NAMES: f32 = 168.0;
/// What the box is wider than names and columns: its border, and room for what the display's scale rounds that and the
/// widths up to, or there would be a fraction of a pixel to scroll.
const FRAME: f32 = 4.0;
/// The most lines in view; the half one shows that there are more.
const MOST_LINES: f32 = 12.5;
/// Lines and columns drawn beyond those in view on either side, for the frames of a glide.
const SPARE: usize = 4;
/// The most channels the menu of a bus offers.
const MENU_CHANNELS: usize = 128;

/// The key context of the matrix: the keys that move in it and set levels are its own while it has the focus
/// (`window_base.rs`).
pub const CONTEXT: &str = "RoutingMatrix";

/// A crosspoint of the matrix.
#[derive(Clone, Debug, PartialEq)]
struct Crosspoint {
    bus: String,
    side: BusSide,
    channel: usize,
}

/// What the matrix keeps between frames.
pub struct MatrixFields {
    scroll: ScrollHandle,
    /// The strips of the channel numbers and of the bus names, moved along.
    head: ScrollHandle,
    names: ScrollHandle,
    /// How far the faders were last scrolled along: farther, Tab has brought one into view, and the matrix follows.
    outputs_at: Rc<Cell<Pixels>>,
    bar: HoverBar,
    pub(super) focus: FocusHandle,
    /// The line and the column the keys act on.
    pub(super) cursor: (usize, usize),
    /// It had the focus in the last frame.
    focused: bool,
    /// The field for a level and the crosspoint it is open for.
    pub(super) level: Entity<InputState>,
    editing: Option<Crosspoint>,
    /// The field was opened while the matrix had the focus, which it gets back.
    from_keys: bool,
}

impl MatrixFields {
    pub fn new(
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<SettingsDialog>,
    ) -> Self {
        let level = cx.new(|cx| decibels_only(InputState::new(window, cx)));
        subscriptions.push(cx.subscribe_in(&level, window, |this, level, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => {
                    this.write_level(cx);
                    this.close_level(window, cx);
                }
                _ if sends_on_blur(
                    level.entity_id(),
                    event,
                    |this: &mut SettingsDialog, _, cx| this.write_level(cx),
                    cx,
                ) =>
                {
                    this.write_level(cx);
                    this.fields.routing.matrix.editing = None;
                    cx.notify();
                }
                // Taken already ("Apply" was clicked meanwhile).
                InputEvent::Blur => {
                    this.fields.routing.matrix.editing = None;
                    cx.notify();
                }
                _ => {}
            }
        }));
        Self {
            scroll: ScrollHandle::new(),
            head: ScrollHandle::new(),
            names: ScrollHandle::new(),
            outputs_at: Rc::default(),
            bar: HoverBar::default(),
            focus: cx.focus_handle(),
            cursor: (0, 0),
            focused: false,
            level,
            editing: None,
            from_keys: false,
        }
    }

    /// Whether the field for a level is open.
    pub fn editing(&self) -> bool {
        self.editing.is_some()
    }
}

impl SettingsDialog {
    /// The show's busses and the channels as the draft has them; `None` without a show or busses.
    fn matrix_shape(&self, cx: &gpui_kit::App) -> Option<(Vec<Bus>, Columns)> {
        let view = &self.store.read(cx).show.as_ref()?.view;
        let limit = self.setup.main_limit(&self.draft, view);
        let busses = view.show.busses.clone();
        (!busses.is_empty()).then(|| (busses, Columns::new(&self.draft, view, limit)))
    }

    /// The crosspoint the keys act on.
    fn at_cursor(&self, cx: &gpui_kit::App) -> Option<Crosspoint> {
        let (busses, columns) = self.matrix_shape(cx)?;
        let (line, column) = self.fields.routing.matrix.cursor;
        let bus = busses.get(line / 2)?.id.clone();
        let channel = columns.channel(column.min(columns.count() - 1));
        Some(Crosspoint { bus, side: SIDES[line % 2], channel })
    }

    fn set_crosspoint(&mut self, at: &Crosspoint, level: Option<f64>, cx: &mut Context<Self>) {
        set_level(&mut self.draft, &self.initial, &at.bus, at.side, at.channel, level);
        cx.notify();
    }

    /// Off to 0 dB, anything else to off.
    fn toggle_crosspoint(&mut self, at: &Crosspoint, cx: &mut Context<Self>) {
        let on = level(&self.draft, &at.bus, at.side, at.channel).is_some();
        self.set_crosspoint(at, (!on).then_some(0.0), cx);
    }

    /// Opens the field for the level of `at`: with `typed` in it, or with the level it has, selected.
    fn open_level(
        &mut self,
        at: Crosspoint,
        typed: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What another one's field holds: moved, the field keeps the focus and hears of no blur.
        self.write_level(cx);
        let matrix = &mut self.fields.routing.matrix;
        matrix.from_keys = matrix.focus.is_focused(window);
        let now = level(&self.draft, &at.bus, at.side, at.channel).map(plain_number).unwrap_or_default();
        self.fields.routing.matrix.level.update(cx, |field, cx| {
            field.set_value(typed.map_or(now, str::to_owned), window, cx);
            field.focus(window, cx);
            if typed.is_none() {
                field.select_all(window, cx);
            }
        });
        self.fields.routing.matrix.editing = Some(at);
        cx.notify();
    }

    /// Takes what the open field holds into the draft: a level, off if it is empty; nothing if it is no number.
    fn write_level(&mut self, cx: &mut Context<Self>) {
        let matrix = &self.fields.routing.matrix;
        let Some(at) = matrix.editing.clone() else {
            return;
        };
        let typed = matrix.level.read(cx).value().to_string();
        // Only looked at: a level finer than the field shows stays.
        if level(&self.draft, &at.bus, at.side, at.channel).is_some_and(|level| plain_number(level) == typed)
        {
            return;
        }
        let level = match parse_number(&typed) {
            Some(level) => Some(level.clamp(SILENCE_DB, Route::MAX_DB)),
            None if typed.trim().is_empty() => None,
            None => return,
        };
        self.set_crosspoint(&at, level, cx);
    }

    /// Closes the field for a level without taking what it holds. The keys are the matrix's again if they were before.
    pub(super) fn close_level(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let matrix = &mut self.fields.routing.matrix;
        matrix.editing = None;
        if matrix.from_keys {
            window.focus(&matrix.focus, cx);
        } else {
            window.blur(cx);
        }
        cx.notify();
    }

    fn on_matrix_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = &e.keystroke.modifiers;
        // Not those the open field leaves alone.
        if !self.fields.routing.matrix.focus.is_focused(window)
            || modifiers.control
            || modifiers.alt
            || modifiers.platform
        {
            return;
        }
        let Some((busses, columns)) = self.matrix_shape(cx) else {
            return;
        };
        let Some(at) = self.at_cursor(cx) else {
            return;
        };
        let (last_line, last_column) = (busses.len() * 2 - 1, columns.count() - 1);
        let (line, column) = self.fields.routing.matrix.cursor;
        let to = match e.keystroke.key.as_str() {
            "left" => Some((line, column.saturating_sub(1))),
            "right" => Some((line, (column + 1).min(last_column))),
            "up" => Some((line.saturating_sub(1), column)),
            "down" => Some(((line + 1).min(last_line), column)),
            "home" => Some((line, 0)),
            "end" => Some((line, last_column)),
            "space" if e.is_held => None,
            "space" => {
                self.toggle_crosspoint(&at, cx);
                None
            }
            "delete" | "backspace" => {
                self.set_crosspoint(&at, None, cx);
                None
            }
            "enter" => {
                self.open_level(at, None, window, cx);
                None
            }
            _ => {
                let typed = e.keystroke.key_char.as_deref().unwrap_or(&e.keystroke.key);
                if !begins_level(typed) {
                    return;
                }
                self.open_level(at, Some(typed), window, cx);
                None
            }
        };
        // Handled: the character is not typed into the field a second time.
        window.prevent_default();
        cx.stop_propagation();
        if let Some(to) = to {
            self.fields.routing.matrix.cursor = to;
            self.show_cursor();
            cx.notify();
        }
    }

    /// Scrolls the matrix, and the dialog around it, so that the crosspoint the keys act on is in view, by where they
    /// were last drawn.
    fn show_cursor(&self) {
        let matrix = &self.fields.routing.matrix;
        let (line, column) = matrix.cursor;
        let at = matrix.scroll.bounds().origin + matrix.scroll.offset() + cell_at(line, column);
        reveal(&[self.scroll.clone(), matrix.scroll.clone()], Bounds::new(at, size(px(COLUMN), px(LINE))));
    }
}

/// Whether `typed` is the start of a level: a digit, a sign or a decimal sign.
fn begins_level(typed: &str) -> bool {
    let mut characters = typed.chars();
    matches!((characters.next(), characters.next()), (Some('0'..='9' | '-' | '\u{2212}' | ',' | '.'), None))
}

/// Whether the matrix, having the focus, takes `key` also after a click somewhere: those that move in it, and, where nothing is
/// played by them (`editing`), those that set a level. Not Space, which is GO then as everywhere.
pub fn keeps_key(key: &str, editing: bool) -> bool {
    matches!(key, "up" | "down" | "left" | "right" | "home" | "end")
        || (editing && (matches!(key, "enter" | "delete" | "backspace") || begins_level(key)))
}

/// Where a crosspoint lies in the matrix.
fn cell_at(line: usize, column: usize) -> gpui_kit::Point<Pixels> {
    point(px(column as f32 * COLUMN), px(line as f32 * LINE))
}

/// The lines or columns (`step` px each, `count` of them) to draw of a strip scrolled by `scrolled` that shows `view`
/// px.
fn in_view(scrolled: Pixels, view: f32, step: f32, count: usize) -> Range<usize> {
    let first = (f32::from(scrolled).max(0.0) / step) as usize;
    let last = first + (view / step).ceil() as usize + 1 + SPARE;
    first.saturating_sub(SPARE).min(count)..last.min(count)
}

/// A level in a crosspoint, for which it is wide enough: "−6", "+1.5".
fn short_level(level: f64) -> String {
    let tenths = (level * 10.0).round() / 10.0;
    let sign = if tenths < 0.0 {
        "\u{2212}"
    } else if tenths > 0.0 {
        "+"
    } else {
        ""
    };
    format!("{sign}{}", number(tenths.abs(), None))
}

fn side_name(side: BusSide) -> String {
    match side {
        BusSide::Left => t!("routing.side_left"),
        BusSide::Right => t!("routing.side_right"),
    }
}

/// What is to be said of a channel: that the device lacks it, that the preview plays on it, that it is the pilot tone's
/// or the timecode's.
fn channel_notes(columns: &Columns, channel: usize) -> Vec<String> {
    let missing = columns.lacks(channel).then(|| t!("routing.is_missing"));
    let preview = columns.previews(channel).then(|| t!("routing.is_preview"));
    let tone = columns.has_tone(channel).then(|| t!("routing.is_tone"));
    let timecode = columns.has_timecode(channel).then(|| t!("routing.is_timecode"));
    missing.into_iter().chain(preview).chain(tone).chain(timecode).collect()
}

/// `name` and the notes on `channel`, separated by commas.
fn noted(name: String, columns: &Columns, channel: usize) -> SharedString {
    let mut parts = vec![name];
    parts.extend(channel_notes(columns, channel));
    parts.join(", ").into()
}

/// The matrix of `busses` and `columns` with how it works above it and what is wrong with it below.
pub fn matrix(
    this: &mut SettingsDialog,
    busses: &[Bus],
    columns: &Columns,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let (lines, count) = (busses.len() * 2, columns.count());
    {
        // Busses and columns come and go.
        let matrix = &mut this.fields.routing.matrix;
        matrix.cursor = (matrix.cursor.0.min(lines.saturating_sub(1)), matrix.cursor.1.min(count - 1));
        let focused = matrix.focus.is_focused(window);
        let came = focused && !matrix.focused;
        matrix.focused = focused;
        // Reached with Tab; what is clicked is in view.
        if came && crate::widgets::keyboard_input(cx) {
            this.show_cursor();
        }
    }
    let outputs = this.fields.routing.outputs.clone();
    let outputs_scroll = outputs.read(cx).scroll.clone();
    let state = &this.fields.routing.matrix;
    if outputs_scroll.offset().x != state.outputs_at.get() {
        state.scroll.set_offset(point(outputs_scroll.offset().x, state.scroll.offset().y));
    }
    let scrolled = state.scroll.offset();
    let height = lines as f32 * LINE;
    let shown_height = height.min(MOST_LINES * LINE);
    let shown_lines = in_view(-scrolled.y, shown_height, LINE, lines);
    // The matrix is narrower than the dialog.
    let shown_columns = in_view(-scrolled.x, f32::from(WIDTH) - NAMES, COLUMN, count);
    let shown_busses = shown_lines.start / 2..shown_lines.end.div_ceil(2);
    let width = count as f32 * COLUMN;
    let levels = &this.draft.output_levels;
    outputs.update(cx, |outputs, _| outputs.show(levels, columns, shown_columns.clone()));

    let head = shown_columns.clone().map(|at| channel_head(columns, at));
    let head = div()
        .id("matrix-head")
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .track_scroll(&state.head)
        .child(div().relative().flex_none().h_full().w(px(width)).children(head));
    let names = shown_busses.clone().map(|at| bus_name(this, &busses[at], at, columns, cx));
    let names = div()
        .id("matrix-names")
        .flex_none()
        .w(px(NAMES))
        .h_full()
        .overflow_hidden()
        .border_r_1()
        .border_color(rgb(color::LINE))
        .track_scroll(&state.names)
        .child(div().relative().flex_none().w_full().h(px(height)).children(names));

    let mut cells = Vec::new();
    for line in shown_lines.clone() {
        let bus = &busses[line / 2];
        for at in shown_columns.clone() {
            cells.push(cell(this, bus, line, at, columns, window, cx));
        }
    }
    // The open field stays drawn wherever the matrix is scrolled, or it would lose the focus.
    if let Some(editing) = &state.editing
        && let Some(bus) = busses.iter().position(|bus| bus.id == editing.bus)
        && let Some(at) = (0..count).find(|at| columns.channel(*at) == editing.channel)
    {
        let line = bus * 2 + usize::from(editing.side == BusSide::Right);
        if !shown_lines.contains(&line) || !shown_columns.contains(&at) {
            cells.push(cell(this, &busses[bus], line, at, columns, window, cx));
        }
    }
    let rules = shown_busses.filter(|at| *at > 0).map(|at| rule(at).w(px(width)));
    let now = Instant::now();
    let area = div()
        .id("matrix")
        .role(Role::Group)
        .aria_label(SharedString::from(t!("routing.matrix")))
        .key_context(CONTEXT)
        .test_support()
        .track_focus(&state.focus.clone().tab_stop(true))
        .on_key_down(cx.listener(SettingsDialog::on_matrix_key))
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .child(
            div().id("matrix-scroll").size_full().overflow_scroll().track_scroll(&state.scroll).child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(width))
                    .h(px(height))
                    // After the open field, which takes the focus by itself: a press gives the matrix none.
                    .on_any_mouse_down(|_, window, _| window.prevent_default())
                    .children(rules)
                    .children(cells),
            ),
        )
        .children(state.bar.scrollbar(&state.scroll, now))
        .children(state.bar.sideways_scrollbar(&state.scroll, now));

    // Laid out after the wheel's glide has moved the scroll area and before the strips.
    let (scroll, head_scroll, names_scroll) = (state.scroll.clone(), state.head.clone(), state.names.clone());
    let outputs_at = state.outputs_at.clone();
    let along = canvas(
        move |_, _, _| {
            let offset = scroll.offset();
            head_scroll.set_offset(point(offset.x, px(0.0)));
            names_scroll.set_offset(point(px(0.0), offset.y));
            outputs_scroll.set_offset(point(offset.x, px(0.0)));
            outputs_at.set(offset.x);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0();
    let corner = div()
        .flex()
        .flex_none()
        .w(px(NAMES))
        .h_full()
        .items_center()
        .justify_end()
        .px(space(2.0))
        .border_r_1()
        .border_color(rgb(color::LINE))
        .text(text::XS)
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(t!("device.channels"));
    let table = div()
        .id("matrix-box")
        .relative()
        .flex()
        .flex_col()
        .w_full()
        .max_w(px(NAMES + width + FRAME))
        .rounded(radius::LG)
        .border_1()
        .border_color(rgb(color::LINE_STRONG))
        .overflow_hidden()
        .child(smooth_wheel("matrix-wheel", &state.scroll).both_ways())
        .child(along)
        .child(
            div()
                .flex()
                .flex_none()
                .h(px(HEAD))
                .border_b_1()
                .border_color(rgb(color::LINE))
                .bg(rgb(color::PANEL_2))
                .child(corner)
                .child(head),
        )
        .child(div().flex().flex_none().h(px(shown_height)).child(names).child(area))
        .child(div().flex_none().w_full().child(outputs))
        .hover_bar(|this: &mut SettingsDialog| &mut this.fields.routing.matrix.bar, cx);

    let missing = columns.missing();
    let missing = (!missing.is_empty()).then(|| {
        div()
            .id("matrix-missing")
            .text(text::XS)
            .text_color(rgb(color::STOP_SOFT))
            .child(missing_text(&missing, columns.limit()))
            .test_support()
    });
    let unknown = columns
        .limit()
        .is_none()
        .then(|| hint(t!("routing.count_unknown", tab = super::SettingsTab::Device.title())));
    div()
        .flex()
        .flex_col()
        .gap(space(2.5))
        .py(space(2.5))
        .child(table)
        .children(missing)
        .children(unknown)
        .child(hint(t!("routing.matrix_hint")))
        .child(hint(t!("routing.outputs_hint")))
        .into_any_element()
}

/// That the channels `missing` do not exist, there being only `limit`.
pub fn missing_text(missing: &[usize], limit: Option<u16>) -> String {
    t!(
        "routing.missing",
        count = missing.len(),
        list = channel_list(missing),
        limit = limit.unwrap_or_default()
    )
}

/// The line over bus `at`.
fn rule(at: usize) -> gpui_kit::Div {
    div().absolute().left_0().top(px(at as f32 * 2.0 * LINE)).h(px(1.0)).bg(rgb(color::LINE))
}

/// A channel's number over its column; red with a warning sign where the device lacks it, with a speaker where the
/// preview plays, a wave where the pilot tone does, a clock where timecode goes out, and a tooltip that says so.
fn channel_head(columns: &Columns, at: usize) -> AnyElement {
    let channel = columns.channel(at);
    let (missing, preview) = (columns.lacks(channel), columns.previews(channel));
    let (tone, timecode) = (columns.has_tone(channel), columns.has_timecode(channel));
    let notes = channel_notes(columns, channel);
    let colour = if missing {
        color::STOP_SOFT
    } else if preview || tone || timecode {
        color::FADE_SOFT
    } else {
        color::FG_2
    };
    div()
        .id(ElementId::Name(format!("matrix-channel-{channel}").into()))
        .role(Role::ColumnHeader)
        .aria_label(noted(t!("routing.channel", channel = channel), columns, channel))
        .absolute()
        .top_0()
        .left(px(at as f32 * COLUMN))
        .w(px(COLUMN))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(2.0))
        .overflow_hidden()
        .mono()
        .text(text::XS)
        .text_color(rgb(colour))
        .when(!notes.is_empty(), |this| {
            this.with_tip(Tip::new(noted(t!("routing.channel", channel = channel), columns, channel)))
        })
        .children(missing.then(|| icon(Icon::WarningFill, px(12.0))))
        .children(preview.then(|| icon(Icon::SpeakerHighFill, px(12.0))))
        .children(tone.then(|| icon(Icon::WaveformRegular, px(12.0))))
        .children(timecode.then(|| icon(Icon::Clock, px(12.0))))
        .child(channel.to_string())
        .test_support()
        .into_any_element()
}

/// The name of bus `at` over its two lines, a button with the bus's menu, and the sides. Only the button of the bus the
/// keys are at is a Tab stop, or Tab would pass every bus on its way to the matrix.
fn bus_name(
    this: &SettingsDialog,
    bus: &Bus,
    at: usize,
    columns: &Columns,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let label = t!("routing.bus_menu", name = bus.name.as_str());
    let dialog = cx.weak_entity();
    let (id, name) = (bus.id.clone(), bus.name.clone());
    let (pair, mono) = (this.draft.pair_of(&bus.id), mono_of(&this.draft, &bus.id));
    let silent = SIDES.iter().all(|side| {
        !this.draft.routes(&bus.id).iter().any(|route| route.side == *side && !route.is_silent())
    });
    let channels: Vec<usize> = columns.existing().take(MENU_CHANNELS).collect();
    let button = ghost(ElementId::Name(format!("matrix-bus-{at}").into()), true)
        .w_full()
        .h(px(LINE * 2.0 - 8.0))
        .px(space(2.0))
        .rounded(radius::MD)
        .ring_offset(-2.0)
        .tab_stop(this.fields.routing.matrix.cursor.0 / 2 == at)
        .accessibility_label(label.clone())
        .with_tip(Tip::new(label))
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(space(1.0))
                .text(text::arbitrary(13.0))
                .child(div().min_w_0().truncate().child(bus.name.clone()))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(icon(Icon::CaretDown, px(12.0))),
                ),
        )
        .menu(Anchor::TopLeft, move |menu, _, _| {
            bus_menu(menu, &dialog, &id, &name, &channels, pair, mono, silent)
        })
        .stretch();
    let sides = SIDES.map(|side| {
        div().flex().h(px(LINE)).items_center().justify_center().child(match side {
            BusSide::Left => t!("routing.left"),
            BusSide::Right => t!("routing.right"),
        })
    });
    div()
        .absolute()
        .left_0()
        .top(px(at as f32 * 2.0 * LINE))
        .w_full()
        .h(px(LINE * 2.0))
        .flex()
        .items_center()
        .pl(space(1.0))
        .children(
            (at > 0).then(|| div().absolute().top_0().left_0().w_full().h(px(1.0)).bg(rgb(color::LINE))),
        )
        .child(div().flex().flex_1().min_w_0().child(button))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(space(6.0))
                .mono()
                .text(text::XS)
                .text_color(rgb(color::MUTED_FOREGROUND))
                .children(sides),
        )
        .into_any_element()
}

/// The menu of a bus: off (onto no channel), mono on a channel, stereo on a pair.
#[allow(clippy::too_many_arguments)]
fn bus_menu(
    menu: Menu,
    dialog: &WeakEntity<SettingsDialog>,
    bus: &str,
    name: &str,
    channels: &[usize],
    pair: Option<usize>,
    mono: Option<usize>,
    silent: bool,
) -> Menu {
    let item =
        |label: String, checked: bool, write: fn(&mut LocalSettings, &LocalSettings, &str, usize), to| {
            let (dialog, bus) = (dialog.clone(), bus.to_owned());
            MenuItem::new(label).checked(checked).on_click(move |_, cx| {
                let _ = dialog.update(cx, |dialog, cx| {
                    write(&mut dialog.draft, &dialog.initial, &bus, to);
                    cx.notify();
                });
            })
        };
    let mono_items = channels.iter().fold(SubMenu::default(), |sub, &channel| {
        sub.item(item(t!("routing.channel", channel = channel), mono == Some(channel), set_mono, channel))
    });
    let pairs = channels.as_chunks::<2>().0;
    let stereo_items = pairs.iter().fold(SubMenu::default(), |sub, both| {
        let label = t!("routing.pair", first = both[0], second = both[1]);
        sub.item(item(label, pair == Some(both[0]), set_pair, both[0]))
    });
    // What is chosen shows without opening the submenu.
    let mono_now = mono.map(|channel| channel.to_string()).unwrap_or_default();
    let pair_now = pair.map(|first| format!("{first}/{}", first + 1)).unwrap_or_default();
    let trigger =
        |label: String, now: String, none: bool| MenuItem::new(label).item_look().hint(now).disabled(none);
    menu.accessibility_label(t!("routing.bus_menu", name = name))
        .item(item(t!("routing.clear"), silent, |draft, initial, bus, _| clear(draft, initial, bus), 0))
        .submenu_of(trigger(t!("routing.mono"), mono_now, channels.is_empty()), mono_items)
        .submenu_of(trigger(t!("routing.stereo"), pair_now, pairs.is_empty()), stereo_items)
}

/// The crosspoint of `line` and column `at`: a box, empty while off; on, it is filled and has a check for 0 dB, else its
/// level, red where the device lacks the channel or the preview, the pilot tone or
/// timecode plays on it. Or the open field for its level.
fn cell(
    this: &SettingsDialog,
    bus: &Bus,
    line: usize,
    at: usize,
    columns: &Columns,
    window: &Window,
    cx: &mut Context<SettingsDialog>,
) -> AnyElement {
    let state = &this.fields.routing.matrix;
    let (side, channel) = (SIDES[line % 2], columns.channel(at));
    let place = cell_at(line, at);
    let here = Crosspoint { bus: bus.id.clone(), side, channel };
    if state.editing.as_ref() == Some(&here) {
        let name =
            t!("routing.level_name", bus = bus.name.as_str(), side = side_name(side), channel = channel);
        return div()
            .absolute()
            .left(place.x)
            .top(place.y)
            .w(px(COLUMN))
            .h(px(LINE))
            .p(px(1.0))
            .child(
                text_input(&state.level, false)
                    .h(px(LINE - 2.0))
                    .px(space(1.0))
                    .mono()
                    .text(text::XS)
                    .aria_label(name),
            )
            .into_any_element();
    }
    let level = level(&this.draft, &bus.id, side, channel);
    let on = level.is_some();
    let name = t!(
        "routing.point_name",
        bus = bus.name.as_str(),
        side = side_name(side),
        channel = channel,
        level = level.map_or_else(|| t!("common.off"), |level| db(Some(level)))
    );
    let wrong = columns.lacks(channel)
        || columns.previews(channel)
        || columns.has_tone(channel)
        || columns.has_timecode(channel);
    let (fill, line_colour, foreground) = match (on, wrong) {
        (true, false) => (rgb(color::PRIMARY).into(), color::PRIMARY, color::PRIMARY_FOREGROUND),
        (true, true) => (rgb(color::STOP_BG).into(), color::STOP_SOFT, color::FG),
        (false, false) => (gpui_kit::transparent_black(), color::LINE_STRONG, color::FG),
        (false, true) if columns.lacks(channel) => {
            (gpui_kit::transparent_black(), color::STOP_LINE, color::FG)
        }
        (false, true) => (alpha(color::FADE, 0.1), color::FADE_LINE, color::FG),
    };
    let shown = level.map(|level| {
        if level == 0.0 {
            icon(Icon::Check, px(12.0)).into_any_element()
        } else {
            short_level(level).into_any_element()
        }
    });
    let is_cursor = state.cursor == (line, at);
    let ring = is_cursor && focus_visible(&state.focus, window, cx);
    let (pressed, opened) = (here.clone(), here.clone());
    let dialog = cx.weak_entity();
    Toggle::new(ElementId::Name(format!("matrix-{line}-{channel}").into()))
        .pressed(on)
        .tab_stop(false)
        .accessibility_label(noted(name, columns, channel))
        .when(is_cursor, |this| this.aria_active_descendant())
        .absolute()
        .left(place.x)
        .top(place.y)
        .w(px(COLUMN))
        .h(px(LINE))
        .p(px(2.0))
        .cursor_pointer()
        .group("crosspoint")
        // No focus, neither for the crosspoint nor for the matrix; a field being typed into is done.
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                window.prevent_default();
                this.fields.routing.matrix.cursor = (line, at);
                cx.notify();
                window.defer(cx, commit_typing);
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                this.fields.routing.matrix.cursor = (line, at);
                cx.notify();
            }),
        )
        // On the release: one opened by the press would be under it and show its own menu.
        .on_mouse_up(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                if this.fields.routing.matrix.cursor == (line, at) {
                    this.open_level(opened.clone(), None, window, cx);
                }
            }),
        )
        .on_change(move |_, _, _, cx| {
            let _ = dialog.update(cx, |dialog, cx| dialog.toggle_crosspoint(&pressed, cx));
        })
        .child(
            div()
                .relative()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .rounded(radius::SM)
                .border_1()
                .border_color(rgb(line_colour))
                .bg(fill)
                .text_color(rgb(foreground))
                .mono()
                .text(text::arbitrary(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .when(!on, |this| this.group_hover("crosspoint", |style| style.bg(rgb(color::HOVER))))
                .children(shown),
        )
        .children(ring.then(|| focus_outline(radius::SM, -2.0)))
        .into_any_element()
}

#[cfg(test)]
mod tests;
