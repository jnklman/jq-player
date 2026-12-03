//! The rows of the cue list: a cue (`CueRow.svelte`), a scene marker (`SceneRow.svelte`), the end row and the
//! header of column titles. What a row shows is worked out first ([`CueLook`], [`SceneLook`]), so it can be tested
//! without drawing; the elements follow the Svelte classes.
//!
//! Chain arrows run from one row's middle to the next one's, over the row line, as the web UI's positioned SVGs do.
//! Rows paint in order, so a row would cover the arrow coming down into it from the row above: the row an arrow
//! points to draws it (reaching up into the row above, which has been painted already).

use gpui_kit::component::kbd::Kbd;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Entity, FontWeight, Hsla, PathBuilder, Role, Stateful,
    TestSupportExt, Window, canvas, div, point, px, rgb, transparent_black,
};
use jq_show::{Cue, CueId, CueKind};

use super::grid::{CUE_ROW, Col, LEFT, SCENE_ROW, cell, grid, span};
use super::status::{
    Status, chain_arrow, chain_waiting, cue_status, cue_warnings, is_running, repeat_badge, row_running,
};
use crate::assets::Icon;
use crate::control::{type_color, type_label};
use crate::cue::{cue_label, is_placeholder, linked_cues, second_trigger_label, vamp_spans};
use crate::format::midi_trigger;
use crate::i18n::t;
use crate::keys::key_text;
use crate::model::{RunState, ShowModel};
use crate::selection::Selection;
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, font, radius, space, text};
use crate::widgets::{Tip, TipExt, icon, tracked};

/// The rows' relations, from the list alone (not the runtime state), so they are not searched again per row.
pub struct Relations {
    /// The nearest cue above each row that is not a scene marker.
    pub before: Vec<Option<usize>>,
    /// The nearest one below: where a chain from the row runs on to (`nextPlayable`).
    pub after: Vec<Option<usize>>,
    /// The next scene marker below each row.
    pub next_scene: Vec<Option<usize>>,
}

pub fn is_scene(cue: &Cue) -> bool {
    matches!(cue.kind, CueKind::Scene(_))
}

impl Relations {
    pub fn of(list: &[Cue]) -> Self {
        let count = list.len();
        let (mut before, mut after, mut next_scene) =
            (vec![None; count], vec![None; count], vec![None; count]);
        let mut last = None;
        for (i, cue) in list.iter().enumerate() {
            before[i] = last;
            if !is_scene(cue) {
                last = Some(i);
            }
        }
        let (mut last, mut scene) = (None, None);
        for (i, cue) in list.iter().enumerate().rev() {
            after[i] = last;
            next_scene[i] = scene;
            if is_scene(cue) {
                scene = Some(i);
            } else {
                last = Some(i);
            }
        }
        Self { before, after, next_scene }
    }
}

/// What the rows share: the show, the state, the mode, the playhead's row, the selection.
pub struct Context<'a> {
    pub show: &'a ShowModel,
    pub state: &'a RunState,
    pub editing: bool,
    /// The playhead's row; the list's length when it is past the end.
    pub head: usize,
    pub selection: &'a Selection,
    pub relations: &'a Relations,
}

impl Context<'_> {
    fn cues(&self) -> &[Cue] {
        self.show.cues()
    }

    /// Whether a chain runs past the scene marker in row `i`, and whether its next cue waits (`chainThrough`).
    pub fn chain_through(&self, i: usize) -> Option<bool> {
        let before = &self.cues()[self.relations.before[i]?];
        let after = &self.cues()[self.relations.after[i]?];
        before.advance.start_next.then(|| chain_waiting(self.state, Some(before.id), Some(after.id)))
    }

    /// Whether the scene marker in row `i` is over: the playhead has passed the next marker (`sceneDone`).
    pub fn scene_done(&self, i: usize) -> bool {
        self.relations.next_scene[i].is_some_and(|next| next < self.head)
    }
}

/// The row's background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    None,
    /// At the playhead: `bg-row-next` with a frame in the accent colour.
    Head,
    Vamp,
    Running,
    Selected,
}

/// A small mark after the title, explained by its tooltip.
#[derive(Clone, Debug, PartialEq)]
pub enum Badge {
    Icon(Icon, String),
    /// Repeat: "×3" or the passes so far.
    Repeat(String),
    Warning(String),
    Hotkey(String),
}

/// A chain arrow: its label and whether its next cue waits to start (lit).
#[derive(Clone, Debug, PartialEq)]
pub struct Arrow {
    pub label: String,
    pub waiting: bool,
}

/// What a cue's row shows.
#[derive(Clone, Debug, PartialEq)]
pub struct CueLook {
    pub id: CueId,
    pub number: String,
    pub title: String,
    /// The first line of the notes, without their formatting markers.
    pub notes: Option<String>,
    pub script_ref: String,
    pub type_label: String,
    pub type_color: u32,
    pub color: Option<u32>,
    pub badges: Vec<Badge>,
    pub status: Status,
    /// Vamp regions on the progress bar.
    pub spans: Vec<(f32, f32)>,
    pub background: Background,
    pub head: bool,
    /// Above the playhead and over.
    pub done: bool,
    pub selected: bool,
    /// The chain arrow from the row above into this one.
    pub incoming: Option<Arrow>,
    /// A chain through the scene marker above runs into this row (lit while this cue waits).
    pub through: Option<bool>,
    /// The chain from this row stops at its bottom: the next row is a scene marker.
    pub outgoing_to_scene: Option<Arrow>,
}

/// `0xrrggbb` of a cue colour ("#5b4a8a").
pub fn parse_color(text: Option<&str>) -> Option<u32> {
    u32::from_str_radix(text?.trim_start_matches('#'), 16).ok()
}

/// The text without its formatting markers (`plainText` of `lib/richText.ts`): `**bold**`, `__underlined__`,
/// `~~struck~~` and `*italic*` pairs within the line lose their markers, unpaired ones stay.
pub fn plain_text(line: &str) -> String {
    const MARKERS: [&str; 4] = ["**", "__", "~~", "*"];
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    plain_into(&chars, &MARKERS, &mut out);
    return out;

    fn run(chars: &[char], at: usize, mark: char) -> usize {
        chars[at..].iter().take_while(|&&c| c == mark).count()
    }

    /// Where `marker` opened before `from` closes (`closing`): runs of its character count as a whole.
    fn closing(chars: &[char], from: usize, marker: &str) -> Option<usize> {
        let mark = marker.chars().next()?;
        let len = marker.chars().count();
        let mut at = from + 1;
        while at < chars.len() {
            if chars[at] != mark || chars[at - 1] == mark {
                at += 1;
                continue;
            }
            let count = run(chars, at, mark);
            if count == len || (mark == '*' && count == 3) {
                return Some(at + count - len);
            }
            at += count;
        }
        None
    }

    fn plain_into(chars: &[char], open: &[&str], out: &mut String) {
        let mut at = 0;
        while at < chars.len() {
            let found = open.iter().find(|marker| {
                let marker: Vec<char> = marker.chars().collect();
                chars[at..].starts_with(&marker)
            });
            if let Some(marker) = found {
                let len = marker.chars().count();
                if let Some(close) = closing(chars, at + len, marker).filter(|&close| close > 0) {
                    let rest: Vec<&str> = open.iter().copied().filter(|other| other != marker).collect();
                    plain_into(&chars[at + len..close], &rest, out);
                    at = close + len;
                    continue;
                }
            }
            out.push(chars[at]);
            at += 1;
        }
    }
}

/// The first line of a cue's notes as the list shows it.
fn notes_line(notes: &str) -> Option<String> {
    (!notes.is_empty()).then(|| plain_text(notes.split('\n').next().unwrap_or_default()))
}

impl CueLook {
    pub fn of(i: usize, now: &Context) -> Self {
        let cues = now.cues();
        let cue = &cues[i];
        let state = now.state;
        let live = is_running(cue, state);
        let status = cue_status(now.show, state, cue, live);
        let running = row_running(cue, state);
        let head = i == now.head;
        let selected = now.selection.contains(cue.id);
        let background = if head {
            Background::Head
        } else if status.vamp {
            Background::Vamp
        } else if running {
            Background::Running
        } else if selected {
            Background::Selected
        } else {
            Background::None
        };
        let next = now.relations.after[i].map(|at| &cues[at]);
        let before_scene = cues.get(i + 1).is_some_and(is_scene);
        let arrow = |from: &Cue, to: Option<&Cue>| {
            chain_arrow(from, to).map(|label| Arrow {
                label,
                waiting: chain_waiting(state, Some(from.id), to.map(|to| to.id)),
            })
        };
        // The arrow from the row above, unless that is a scene marker (which carries a chain on itself).
        let incoming = i
            .checked_sub(1)
            .map(|above| &cues[above])
            .filter(|above| !is_scene(above))
            .and_then(|above| arrow(above, Some(cue)));
        let through = i
            .checked_sub(1)
            .filter(|&above| is_scene(&cues[above]))
            .and_then(|above| now.chain_through(above));
        let mut badges = Vec::new();
        if is_placeholder(cue) {
            badges.push(Badge::Icon(Icon::FileDashed, t!("cuerow.placeholder_tip")));
        }
        if now.editing && cue.link.is_some() {
            let all = now.show.all_cues();
            let names: Vec<String> = linked_cues(cue, &all).into_iter().map(cue_label).collect();
            badges.push(Badge::Icon(Icon::LinkSimple, t!("cuerow.linked_with", cues = names.join(", "))));
        }
        if cue.second_trigger != jq_show::SecondTrigger::Ignore {
            let action = second_trigger_label(&cue.second_trigger);
            badges.push(Badge::Icon(Icon::Repeat, t!("cuerow.second_trigger", action = action)));
        }
        if let Some(passes) = repeat_badge(cue, state) {
            badges.push(Badge::Repeat(passes));
        }
        let warnings = cue_warnings(now.show, cue);
        if !warnings.is_empty() {
            badges.push(Badge::Warning(warnings.join("\n")));
        }
        if let Some(hotkey) = cue.hotkey.as_ref().filter(|hotkey| !hotkey.code.is_empty()) {
            badges.push(Badge::Hotkey(key_text(hotkey)));
        }
        if let Some(trigger) = &cue.midi_trigger {
            badges.push(Badge::Icon(
                Icon::PianoKeys,
                t!("cuerow.midi_trigger", trigger = midi_trigger(trigger)),
            ));
        }
        Self {
            id: cue.id,
            number: cue.number.clone(),
            title: if cue.title.is_empty() { t!("group.untitled") } else { cue.title.clone() },
            notes: notes_line(&cue.notes),
            script_ref: cue.script_ref.clone(),
            type_label: type_label(cue),
            type_color: type_color(&cue.kind),
            color: parse_color(cue.color.as_deref()),
            badges,
            spans: if status.progress.is_some() {
                vamp_spans(cue, now.show.info(cue.id))
            } else {
                Vec::new()
            },
            status,
            background,
            head,
            done: i < now.head && !running,
            selected,
            incoming,
            through,
            outgoing_to_scene: if before_scene { arrow(cue, next) } else { None },
        }
    }
}

/// What a scene marker's row shows.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneLook {
    pub id: CueId,
    pub title: String,
    pub notes: Option<String>,
    pub color: Option<u32>,
    pub selected: bool,
    pub done: bool,
    /// A chain runs past the marker: lit while its next cue waits.
    pub through: Option<bool>,
}

impl SceneLook {
    pub fn of(i: usize, now: &Context) -> Self {
        let cue = &now.cues()[i];
        Self {
            id: cue.id,
            title: if cue.title.is_empty() { t!("scene.untitled") } else { cue.title.clone() },
            notes: notes_line(&cue.notes),
            color: parse_color(cue.color.as_deref()),
            selected: now.selection.contains(cue.id),
            done: now.scene_done(i),
            through: now.chain_through(i),
        }
    }
}

/// A click on a row (`onclick`): in edit mode Ctrl adds or removes the cue, Shift selects the range; a double click
/// moves the playhead there (a cue) or selects the scene with its cues (a marker, in edit mode).
fn on_click(
    store: &Entity<Store>,
    id: CueId,
    scene: bool,
    editing: bool,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
    let store = store.clone();
    move |e, _, cx| {
        cx.stop_propagation();
        let modifiers = e.modifiers();
        store.update(cx, |store, cx| {
            if editing && (modifiers.control || modifiers.platform) {
                store.toggle_selected(id, cx);
            } else if editing && modifiers.shift {
                store.extend_selection(id, cx);
            } else {
                store.select(Some(id), cx);
            }
            if e.click_count() == 2 {
                if !scene {
                    store.act(jq_core::Action::SetPlayhead(id));
                } else if editing {
                    store.select_scene(id, cx);
                }
            }
        });
    }
}

/// `cueRow`: fixed height, room for the bottom line ([`row_lines`]), the default cursor.
fn row_box(id: ElementId, height: f32) -> Stateful<Div> {
    grid(div()).id(id).relative().w_full().h(px(height)).flex_none().pt(space(1.5)).pb(space(1.5) + px(1.0))
}

/// A row's lines: the bottom one (`border-b border-row-line`) and, for a scene marker, the top one
/// (`border-t-line-strong`). Not CSS borders: GPUI paints those after the children, over the chain lines that run
/// across them; these go in after the row's backgrounds and before its content.
fn row_lines(top: bool) -> impl Iterator<Item = Div> {
    let at = |this: Div, colour: u32| this.absolute().left_0().right_0().h(px(1.0)).bg(rgb(colour));
    top.then(|| at(div().top_0(), color::LINE_STRONG))
        .into_iter()
        .chain(std::iter::once(at(div().bottom_0(), color::ROW_LINE)))
}

/// The cue colour as a stripe on the left (`from-(--cue-color) from-[8px]`), under everything else.
fn stripe(colour: Option<u32>) -> Option<Div> {
    colour.map(|colour| div().absolute().top_0().bottom_0().left_0().w(px(8.0)).bg(rgb(colour)))
}

/// The playhead row's frame (`inset-ring inset-ring-primary`), inside the bottom line.
fn head_frame() -> Div {
    div().absolute().top_0().bottom(px(1.0)).left_0().right_0().border_1().border_color(rgb(color::PRIMARY))
}

fn chain_colour(waiting: bool) -> Hsla {
    rgb(if waiting { color::PRIMARY } else { color::DIM }).into()
}

/// The x of a chain line's middle in a row: the column's left plus the SVG's 6 px.
const CHAIN_X: f32 = LEFT + 6.0;

/// A vertical chain line from `top` to `bottom`, stroked 1.5 px wide as the SVG does: a path, smoothed like the
/// browser's stroke (a 1.5 px quad comes out a pixel thin).
fn line(top: f32, bottom: f32, colour: Hsla) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x + px(6.0);
            let mut path = PathBuilder::stroke(px(1.5));
            path.move_to(point(x, bounds.origin.y));
            path.line_to(point(x, bounds.origin.y + px(bottom - top)));
            if let Ok(path) = path.build() {
                window.paint_path(path, colour);
            }
        },
    )
    .absolute()
    .left(px(LEFT))
    .top(px(top))
    .w(px(12.0))
    .h(px(bottom - top))
    .into_any_element()
}

/// The dot a chain starts at (`<circle r="2.5">`).
fn dot(y: f32, colour: Hsla) -> Div {
    div().absolute().left(px(CHAIN_X - 2.5)).top(px(y - 2.5)).size(px(5.0)).rounded(radius::FULL).bg(colour)
}

/// An arrowhead with its tip at `tip` (`M3 41 L6 46 L9 41`).
fn head(tip: f32, colour: Hsla) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let origin = bounds.origin;
            let at = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
            let mut path = PathBuilder::stroke(px(1.5));
            path.move_to(at(3.0, 0.0));
            path.line_to(at(6.0, 5.0));
            path.line_to(at(9.0, 0.0));
            if let Ok(path) = path.build() {
                window.paint_path(path, colour);
            }
        },
    )
    .absolute()
    .left(px(LEFT))
    .top(px(tip - 5.0))
    .w(px(12.0))
    .h(px(6.0))
    .into_any_element()
}

/// The label on a chain arrow, centred on `y`.
fn arrow_label(arrow: &Arrow, y: f32) -> Div {
    let (border, foreground) =
        if arrow.waiting { (color::PRIMARY, color::PRIMARY) } else { (color::LINE_STRONG, color::FG_2) };
    div()
        .absolute()
        .left(px(LEFT + 10.0))
        .top(px(y - 9.0))
        .rounded(radius::SM)
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(color::PANEL))
        .px(space(1.0))
        .text_size(px(10.0))
        .line_height(px(16.0))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .text_color(rgb(foreground))
        .child(arrow.label.clone())
}

/// The middle of a cue row's content box (`top-1/2` of the self-stretched first cell).
const MIDDLE: f32 = 6.0 + (CUE_ROW - 13.0) / 2.0;

/// The chain arrows a cue row draws (see the module documentation).
fn chains(look: &CueLook) -> Vec<AnyElement> {
    let mut drawn = Vec::new();
    if let Some(arrow) = &look.incoming {
        // From the row above's middle: dot, line, head, the label on the row line.
        let colour = chain_colour(arrow.waiting);
        let start = MIDDLE - CUE_ROW;
        drawn.push(dot(start, colour).into_any_element());
        drawn.push(line(start, start + 45.0, colour));
        drawn.push(head(start + 46.0, colour));
        drawn.push(arrow_label(arrow, start + 24.0).into_any_element());
    }
    if let Some(waiting) = look.through {
        // From a scene marker above: a line from the top with the head.
        let colour = chain_colour(waiting);
        drawn.push(line(0.0, 21.0, colour));
        drawn.push(head(22.0, colour));
    }
    if let Some(arrow) = &look.outgoing_to_scene {
        // To the scene marker below, which carries the chain on.
        let colour = chain_colour(arrow.waiting);
        drawn.push(dot(MIDDLE, colour).into_any_element());
        drawn.push(line(MIDDLE, MIDDLE + 24.0, colour));
        drawn.push(arrow_label(arrow, MIDDLE + 12.0).into_any_element());
    }
    drawn
}

/// A key as `kbd.svelte` draws it (`py-0 text-fg-2` in a row).
fn kbd(keys: String) -> Kbd {
    Kbd::label(keys)
        .outline()
        .bg(transparent_black())
        .rounded(radius::SM)
        .border_color(rgb(color::INPUT))
        .min_w_0()
        .px(space(1.5))
        .py(px(0.0))
        .mono()
        .text_size(px(11.0))
        .line_height(px(16.5))
        .whitespace_nowrap()
        .text_color(rgb(color::FG_2))
}

fn badge(i: usize, badge: &Badge) -> AnyElement {
    let id = ("badge", i);
    match badge {
        Badge::Icon(glyph, tip) => div()
            .id(id)
            .flex()
            .flex_none()
            .text_color(rgb(color::FG_2))
            .child(icon(*glyph, px(14.0)))
            .with_tip(Tip::new(tip.clone()))
            .into_any_element(),
        Badge::Warning(tip) => div()
            .id(id)
            .flex()
            .flex_none()
            .text_color(rgb(color::STOP_SOFT))
            .child(icon(Icon::Warning, px(14.0)))
            .with_tip(Tip::new(tip.clone()))
            .into_any_element(),
        Badge::Repeat(passes) => div()
            .id(id)
            .flex_none()
            .text(text::XS)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(color::PRIMARY))
            .child(passes.clone())
            .with_tip(Tip::new(t!("cuerow.repeat_tip")))
            .into_any_element(),
        Badge::Hotkey(keys) => div()
            .id(id)
            .flex()
            .flex_none()
            .child(kbd(keys.clone()))
            .with_tip(Tip::new(t!("cuerow.hotkey")))
            .into_any_element(),
    }
}

/// The drag handle (edit mode; drag and drop is not ported yet).
fn handle(editing: bool) -> Stateful<Div> {
    cell(Col::Handle).when(editing, |this| {
        this.child(
            div()
                .id("handle")
                .flex()
                .text_color(rgb(color::DIM))
                .cursor_grab()
                .hover(|style| style.text_color(rgb(color::FG_2)))
                .child(icon(Icon::DotsSixVertical, px(16.8)))
                .with_tip(Tip::new(t!("cuerow.drag"))),
        )
    })
}

/// The progress bar (`bar`): the fill and the vamp regions over it.
fn bar(fraction: f64, fill: Hsla, spans: &[(f32, f32)]) -> Div {
    div()
        .relative()
        .h(px(6.0))
        .w_full()
        .overflow_hidden()
        .rounded(radius::FULL)
        .bg(rgb(color::LINE))
        .child(div().h_full().bg(fill).w(gpui_kit::relative(fraction.clamp(0.0, 1.0) as f32)))
        .children(spans.iter().map(|&(left, width)| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(gpui_kit::relative(left))
                .w(gpui_kit::relative(width))
                .bg(alpha(color::VAMP_SOFT, 0.35))
        }))
}

fn status_cell(look: &CueLook) -> Stateful<Div> {
    let status = &look.status;
    let fill = if status.copying {
        alpha(color::MUTED_FOREGROUND, 0.5)
    } else if status.paused {
        rgb(color::PAUSE).into()
    } else if status.silent {
        alpha(color::VAMP_SOFT, 0.5)
    } else if status.vamp {
        rgb(color::VAMP).into()
    } else if status.warn {
        rgb(color::FADE).into()
    } else {
        rgb(color::PROGRESS).into()
    };
    let info_colour = if status.paused {
        color::PAUSE_SOFT
    } else if status.vamp {
        color::VAMP_SOFT
    } else {
        color::PRIMARY
    };
    let text_colour = if status.bad {
        color::STOP_SOFT
    } else if status.warn {
        color::FADE
    } else {
        color::FG_2
    };
    cell(Col::Status)
        .flex()
        .flex_col()
        .gap(space(1.0))
        .child(
            div()
                .flex()
                .min_w_0()
                .justify_between()
                .gap(space(2.0))
                .text(text::XS)
                .text_color(rgb(color::FG_2))
                .child(
                    div()
                        .id("status")
                        .min_w_0()
                        .mono()
                        .line_clamp(2)
                        .text_ellipsis()
                        .text_color(rgb(text_colour))
                        .when(status.warn, |this| this.font_weight(FontWeight::SEMIBOLD))
                        .child(status.text.clone()),
                )
                .when_some(status.info.clone(), |this, info| {
                    this.child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(info_colour))
                            .child(info),
                    )
                }),
        )
        .when_some(status.progress, |this, progress| this.child(bar(progress, fill, &look.spans)))
}

/// A cue's row.
pub fn cue_row(i: usize, look: &CueLook, editing: bool, store: &Entity<Store>) -> impl IntoElement + use<> {
    let background = match look.background {
        Background::Head => Some(color::ROW_NEXT),
        Background::Vamp => Some(color::ROW_VAMP),
        Background::Running => Some(color::ROW_RUNNING),
        Background::Selected => Some(color::SELECTED),
        Background::None => None,
    };
    let title = div()
        .flex()
        .h(px(20.0))
        .min_w_0()
        .items_center()
        .gap(space(2.0))
        .child(
            div()
                .truncate()
                .min_w_0()
                .font_weight(FontWeight::MEDIUM)
                .when(look.done, |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
                .child(look.title.clone()),
        )
        .children(look.badges.iter().enumerate().map(|(i, each)| badge(i, each)));
    row_box(ElementId::named_usize("cue", i), CUE_ROW)
        .role(Role::Row)
        .aria_label(look.title.clone())
        .aria_selected(look.selected)
        .when_some(background, |this, background| this.bg(rgb(background)))
        .children(stripe(look.color))
        .children(row_lines(false))
        .when(look.head, |this| this.child(head_frame()))
        .child(cell(Col::Chain))
        .child(
            cell(Col::Mark)
                .flex()
                .text_color(rgb(color::PRIMARY))
                .when(look.head, |this| this.child(icon(Icon::PlayFill, px(15.6)))),
        )
        .child(
            cell(Col::Number)
                .mono()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .when(look.done, |this| this.text_color(rgb(color::DIM)))
                .child(look.number.clone()),
        )
        .child(cell(Col::Title).flex().flex_col().child(title).when_some(
            look.notes.clone(),
            |this, notes| {
                this.child(
                    div().truncate().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(notes),
                )
            },
        ))
        .child(
            cell(Col::Script)
                .truncate()
                .text_size(px(13.0))
                .text_color(rgb(color::FG_2))
                .child(look.script_ref.clone()),
        )
        .child(
            cell(Col::Type)
                .text(text::XS)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(look.type_color))
                .child(look.type_label.clone()),
        )
        .child(status_cell(look))
        .child(handle(editing))
        .children(chains(look))
        .on_click(on_click(store, look.id, false, editing))
        .test_support()
}

/// `color-mix(in oklab, colour 22%, base)`: a scene marker's tint.
pub fn tint(colour: u32, base: u32) -> u32 {
    fn linear(channel: f32) -> f32 {
        if channel <= 0.04045 { channel / 12.92 } else { ((channel + 0.055) / 1.055).powf(2.4) }
    }
    fn gamma(channel: f32) -> f32 {
        let channel = channel.clamp(0.0, 1.0);
        if channel <= 0.003_130_8 { channel * 12.92 } else { 1.055 * channel.powf(1.0 / 2.4) - 0.055 }
    }
    fn oklab(rgb: u32) -> [f32; 3] {
        let channel = |shift: u32| linear(((rgb >> shift) & 0xff) as f32 / 255.0);
        let (r, g, b) = (channel(16), channel(8), channel(0));
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        [
            0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        ]
    }
    let (from, to) = (oklab(colour), oklab(base));
    let [lightness, a, b] = [0, 1, 2].map(|i| from[i] * 0.22 + to[i] * 0.78);
    let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let r = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
    let g = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s;
    let blue = -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s;
    let byte = |channel: f32| (gamma(channel) * 255.0).round() as u32;
    (byte(r) << 16) | (byte(g) << 8) | byte(blue)
}

/// Where a scene marker's chain line starts: it draws back from the top as the cue below slides under the stuck
/// marker (`--chain-cut`), 0 where the marker is in its place.
pub const THROUGH_LINE: f32 = SCENE_ROW + 14.0;
/// How far below a cue row's top the arrowhead of a chain coming in through a marker ends.
pub const INCOMING_TIP: f32 = 17.0;

/// A scene marker's row; `id` tells the list's row from the copy stuck at the top, `cut` shortens its chain line.
pub fn scene_row(
    id: ElementId,
    look: &SceneLook,
    editing: bool,
    cut: f32,
    store: &Entity<Store>,
    window: &Window,
) -> impl IntoElement + use<> {
    let base = if look.selected { color::SELECTED } else { color::PANEL_2 };
    let tinted = look.color.map_or(base, |colour| tint(colour, base));
    let title_font = gpui_kit::Font { weight: FontWeight::BOLD, ..gpui_kit::font(font::SANS) };
    // `tracking-wide`: 0.025 em.
    let title = tracked(&look.title, title_font, px(15.0), px(20.0), px(15.0 * 0.025), window);
    row_box(id, SCENE_ROW)
        .role(Role::Row)
        .aria_label(look.title.clone())
        .aria_selected(look.selected)
        .pt(space(1.5) + px(1.0))
        .child(div().absolute().top_0().bottom_0().left(px(8.0)).right_0().bg(rgb(tinted)))
        .children(stripe(look.color))
        .children(row_lines(true))
        .child(cell(Col::Chain))
        .child(
            cell(Col::Mark)
                .flex()
                .text_color(rgb(if look.done { color::DIM } else { color::FG_2 }))
                .child(icon(Icon::FilmSlate, px(18.0))),
        )
        .child(
            span(Col::Number, Col::Status)
                .flex()
                .items_baseline()
                .gap(space(3.0))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .when(look.done, |this| this.text_color(rgb(color::MUTED_FOREGROUND)))
                        .child(title),
                )
                .when_some(look.notes.clone(), |this, notes| {
                    this.child(
                        div()
                            .truncate()
                            .min_w_0()
                            .text(text::XS)
                            .text_color(rgb(color::MUTED_FOREGROUND))
                            .child(notes),
                    )
                }),
        )
        .child(handle(editing))
        // From the row's top (or where the stuck copy draws it back to) to its bottom, over both lines.
        .when_some(look.through.filter(|_| cut < SCENE_ROW), |this, waiting| {
            this.child(line(cut, SCENE_ROW, chain_colour(waiting)))
        })
        .on_click(on_click(store, look.id, true, editing))
        .test_support()
}

/// The end row: "End", with the playhead mark when the playhead is past the last cue.
pub fn end_row(at_end: bool) -> impl IntoElement {
    row_box("end".into(), CUE_ROW)
        .role(Role::Row)
        .aria_label(t!("cuelist.end"))
        .children(row_lines(false))
        .when(at_end, |this| this.bg(rgb(color::ROW_NEXT)).child(head_frame()))
        .child(cell(Col::Chain))
        .child(
            cell(Col::Mark)
                .flex()
                .text_color(rgb(color::PRIMARY))
                .when(at_end, |this| this.child(icon(Icon::StopFill, px(15.6)))),
        )
        .child(cell(Col::Number))
        .child(cell(Col::Title).truncate().font_weight(FontWeight::MEDIUM).child(t!("cuelist.end")))
        .test_support()
}

/// The header of column titles: `h-8 border-b border-line bg-panel py-2 text-[11px] font-semibold
/// tracking-[0.8px] text-muted-foreground uppercase`.
pub fn header(window: &Window) -> impl IntoElement + use<> {
    let font = gpui_kit::Font { weight: FontWeight::SEMIBOLD, ..gpui_kit::font(font::SANS) };
    let title = |key: String| tracked(&key.to_uppercase(), font.clone(), px(11.0), px(16.0), px(0.8), window);
    let titled = |col: Col, key: String| cell(col).overflow_hidden().child(title(key));
    grid(div())
        .id("header")
        .role(Role::Row)
        .flex_none()
        .h(px(super::grid::HEADER))
        .border_b_1()
        .border_color(rgb(color::LINE))
        .bg(rgb(color::PANEL))
        .text_color(rgb(color::MUTED_FOREGROUND))
        .child(cell(Col::Chain))
        .child(cell(Col::Mark))
        .child(titled(Col::Number, t!("cuelist.col_number")))
        .child(titled(Col::Title, t!("cuelist.col_title")))
        .child(titled(Col::Script, t!("playhead.script_ref")))
        .child(titled(Col::Type, t!("cuelist.col_type")))
        .child(titled(Col::Status, t!("cuelist.col_status")))
        .child(cell(Col::Handle))
        .test_support()
}

/// The list's message when it has no cues (`empty`): `p-4 text-[13px] text-muted-foreground`.
pub fn empty(editing: bool) -> Div {
    div().p(space(4.0)).text_size(px(13.0)).text_color(rgb(color::MUTED_FOREGROUND)).child(if editing {
        t!("cuelist.empty_edit")
    } else {
        t!("playhead.no_cues")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_lose_their_markers() {
        assert_eq!(plain_text("**Bold** and *italic*, __under__ ~~gone~~"), "Bold and italic, under gone");
        assert_eq!(plain_text("2 * 3 = 6"), "2 * 3 = 6");
        assert_eq!(plain_text("***both***"), "both");
        assert_eq!(notes_line("First\nsecond"), Some("First".to_owned()));
        assert_eq!(notes_line(""), None);
    }

    #[test]
    fn scene_tints_mix_like_css() {
        // `color-mix(in oklab, #ff0000 22%, #16191e)`, as the browser computes it.
        let mixed = tint(0xff0000, color::PANEL_2);
        let red = (mixed >> 16) & 0xff;
        assert!(red > 0x40 && red < 0x70, "{mixed:06x}");
        assert_eq!(tint(color::PANEL_2, color::PANEL_2), color::PANEL_2);
    }
}
