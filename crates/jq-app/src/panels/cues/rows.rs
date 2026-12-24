//! The rows of the cue list: a cue, a scene marker, the end row and the header of column titles. What a row shows is
//! worked out first ([`CueLook`], [`SceneLook`]), so it can be tested without drawing.
//!
//! A group's row has a caret before its title that shows its cues under it (an open group) or hides them. The cues of an
//! open group are indented by a step per group around them, their titles under the group's, and tinted with the
//! group's row; a rail runs down from the group's caret past its cues and turns at the bottom of its last one, so where
//! the group ends is plain.
//!
//! An open group's chain to the cue after it would run across its cues and their own chains, so it goes through a
//! portal: from the group's row down into a ring on its bottom edge, and out of a ring on the top edge of the cue it
//! starts. A ring is drawn by the lower of the two rows, which paints over the upper.
//!
//! Chain arrows run from one row's middle to the next one's, over the row line. Rows paint in order, so a row would
//! cover the arrow coming down into it from the row above: the row an arrow points to draws it (reaching up into the
//! row above, which has been painted already).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::component::kbd::Kbd;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Entity, FontWeight, Hsla, MouseButton, MouseDownEvent,
    PathBuilder, Pixels, Point, Role, Stateful, TestSupportExt, Window, canvas, div, point, px, relative,
    rgb,
};
use jq_show::{Cue, CueId, CueKind};

use super::drag::FilesLook;
use super::entries::group_caret;
use super::grid::{CUE_ROW, Col, LEFT, SCENE_ROW, cell, grid, span};
use super::status::{
    Status, chain_arrow, chain_waiting, cue_status, cue_warnings, is_queued, is_running, repeat_badge,
    row_running,
};
use crate::assets::Icon;
use crate::cue::{cue_label, linked_cues, second_trigger_label, vamp_spans};
use crate::cue::{type_color, type_label};
use crate::format::midi_trigger;
use crate::i18n::t;
use crate::keys::key_text;
use crate::model::{Progress, RunState, ShowModel};
use crate::selection::Selection;
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, font, radius, shadow, space, text};
use crate::widgets::{Part, Tip, TipExt, fill_bar, icon, numbers, tracked};

/// The list's rows, from the show and the groups shown open alone (not the runtime state), with their relations, so
/// they are not searched again per row. Built again with each new view and each group opened or closed.
pub struct Rows {
    /// The cues of the rows, in order: the main list, each open group's cues under it.
    pub cues: Vec<Cue>,
    /// How deep in open groups each row is (0: the main list).
    pub depth: Vec<usize>,
    /// The group each row is in.
    pub parent: Vec<Option<CueId>>,
    /// The rows of groups shown open.
    pub open: Vec<bool>,
    /// The nearest cue above each row in its list that is not a scene marker.
    pub before: Vec<Option<usize>>,
    /// The nearest one below in its list: where a chain from the row runs on to.
    pub after: Vec<Option<usize>>,
    /// The next scene marker below each row.
    pub next_scene: Vec<Option<usize>>,
    index: HashMap<CueId, usize>,
}

impl Rows {
    pub fn of(show: &ShowModel, open: &HashSet<CueId>) -> Self {
        let rows = show.rows(open);
        let count = rows.len();
        let cues: Vec<Cue> = rows.iter().map(|row| row.cue.clone()).collect();
        let depth: Vec<usize> = rows.iter().map(|row| row.depth).collect();
        let parent: Vec<Option<CueId>> = rows.iter().map(|row| row.parent).collect();
        let open = rows
            .iter()
            .map(|row| matches!(row.cue.kind, CueKind::Group(_)) && open.contains(&row.cue.id))
            .collect();
        let (mut before, mut after, mut next_scene) =
            (vec![None; count], vec![None; count], vec![None; count]);
        // Per list, the last cue that is no scene marker.
        let mut last: HashMap<Option<CueId>, usize> = HashMap::new();
        for (i, cue) in cues.iter().enumerate() {
            before[i] = last.get(&parent[i]).copied();
            if !cue.is_scene() {
                last.insert(parent[i], i);
            }
        }
        let (mut last, mut scene): (HashMap<Option<CueId>, usize>, _) = (HashMap::new(), None);
        for (i, cue) in cues.iter().enumerate().rev() {
            after[i] = last.get(&parent[i]).copied();
            next_scene[i] = scene;
            if cue.is_scene() {
                scene = Some(i);
            } else {
                last.insert(parent[i], i);
            }
        }
        let index = cues.iter().enumerate().map(|(i, cue)| (cue.id, i)).collect();
        Self { cues, depth, parent, open, before, after, next_scene, index }
    }

    /// The row of the cue `id`.
    pub fn position(&self, id: CueId) -> Option<usize> {
        self.index.get(&id).copied()
    }

    pub fn len(&self) -> usize {
        self.cues.len()
    }

    /// Whether rows `a` and `b` are in the same list (the main list or one group's).
    pub fn same_list(&self, a: usize, b: usize) -> bool {
        a < self.len() && b < self.len() && self.parent[a] == self.parent[b]
    }

    /// How many open groups end with row `i`: it is the last of their cues shown.
    pub fn ends(&self, i: usize) -> usize {
        let below = self.depth.get(i + 1).copied().unwrap_or(0);
        self.depth.get(i).map_or(0, |&depth| depth.saturating_sub(below))
    }

    /// Whether row `i` is a group shown open with its cues under it.
    pub fn opens(&self, i: usize) -> bool {
        self.open.get(i).copied().unwrap_or(false)
            && self.depth.get(i + 1).is_some_and(|&below| below > self.depth[i])
    }
}

/// A press on a row's handle: the row's cue and where the pointer is (window).
pub type Grab = Rc<dyn Fn(CueId, Point<Pixels>, &mut Window, &mut App)>;

/// What the list gives every row: the store its clicks go to, the handle's press, and whether the click that ends
/// a drag is left alone (set when a drag starts, cleared by the next press on the list), and the cue right-clicked,
/// which the context menu is for (`None` after a press beside the rows).
#[derive(Clone)]
pub struct Hooks {
    pub store: Entity<Store>,
    pub grab: Grab,
    pub suppress_click: Rc<Cell<bool>>,
    pub menu_cue: Rc<Cell<Option<CueId>>>,
}

/// How a row is drawn while rows are dragged.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Normal,
    /// The gap in the list where the dragged cues would go: tinted, its content faded to 30 %; for several cues only
    /// their count.
    Gap(Option<String>),
    /// The copy following the pointer: on `panel_2`, rounded, ringed and shadowed; for several cues
    /// a stack of cards showing only their count.
    Float(Option<String>),
}

impl Phase {
    /// How visible the row's content is.
    pub fn content(&self) -> f32 {
        match self {
            Phase::Normal | Phase::Float(None) => 1.0,
            Phase::Gap(None) => 0.3,
            Phase::Gap(Some(_)) | Phase::Float(Some(_)) => 0.0,
        }
    }

    fn label(&self) -> Option<&String> {
        match self {
            Phase::Gap(label) | Phase::Float(label) => label.as_ref(),
            Phase::Normal => None,
        }
    }
}

/// Fades a row's content (cells, chain arrows) for its [`Phase`].
fn faded<E: Styled>(element: E, content: f32) -> E {
    if content < 1.0 { element.opacity(content) } else { element }
}

/// The count of a group being dragged, over its gap or floating copy: semibold 13 px in `primary`.
pub fn drag_count(label: &str) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color::PRIMARY))
        .child(label.to_owned())
}

/// The floating copy's frame: `radius::MD`, a large shadow and a 1 px ring in `primary` at 60 %; for several cues two
/// cards stacked behind it, each 5 px further right and down, `panel_2` edged in `primary` (shadows without blur). GPUI
/// paints the shadows in order, the last on top, so the nearest card goes in last.
fn float_frame<E: Styled>(element: E, group: bool) -> E {
    let mut shadows = shadow::xxl();
    if group {
        let card = |offset: f32, spread: f32, colour: Hsla| shadow::css(offset, offset, 0.0, spread, colour);
        shadows.extend([
            card(10.0, 0.0, rgb(color::PRIMARY).into()),
            card(10.0, -1.0, rgb(color::PANEL_2).into()),
            card(5.0, 0.0, rgb(color::PRIMARY).into()),
            card(5.0, -1.0, rgb(color::PANEL_2).into()),
        ]);
    }
    shadows.push(shadow::css(0.0, 0.0, 0.0, 1.0, alpha(color::PRIMARY, 0.6)));
    element.rounded(radius::MD).overflow_hidden().shadow(shadows)
}

/// What the rows share: the show, the state, the mode, the playhead's row, the selection.
pub struct Context<'a> {
    pub show: &'a ShowModel,
    pub state: &'a RunState,
    pub editing: bool,
    /// The playhead's row; the list's length when it is past the end.
    pub head: usize,
    pub selection: &'a Selection,
    /// The match the find field shows ([`super::find`]).
    pub found: Option<CueId>,
    pub rows: &'a Rows,
}

impl Context<'_> {
    fn cues(&self) -> &[Cue] {
        &self.rows.cues
    }

    /// Whether a chain runs past the scene marker in row `i`, and whether its next cue waits.
    pub fn chain_through(&self, i: usize) -> Option<bool> {
        self.chain_past(self.rows.before[i], self.rows.after[i])
    }

    /// Whether a chain runs from row `before` past scene markers into row `after`, and whether `after` waits.
    pub fn chain_past(&self, before: Option<usize>, after: Option<usize>) -> Option<bool> {
        let before = &self.cues()[before?];
        let after = &self.cues()[after?];
        before.follow.active.then(|| chain_waiting(self.state, Some(before.id), Some(after.id)))
    }

    /// The chain from row `from` to row `to` (the next cue in its list, past scene markers), if it has one.
    pub fn chain_to(&self, from: usize, to: Option<usize>) -> Option<Arrow> {
        let (cue, next) = (&self.cues()[from], to.map(|to| &self.cues()[to]));
        chain_arrow(cue, next).map(|label| Arrow {
            label,
            waiting: chain_waiting(self.state, Some(cue.id), next.map(|next| next.id)),
        })
    }

    /// Whether the scene marker in row `i` is over: the playhead has passed the next marker.
    pub fn scene_done(&self, i: usize) -> bool {
        self.rows.next_scene[i].is_some_and(|next| next < self.head)
    }
}

/// The row's background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    None,
    /// At the playhead: `row_next` with a frame in the accent colour.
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
    /// Flagged, with the flag's note.
    Flag(String),
}

/// A chain arrow: its label and whether its next cue waits to start (lit).
#[derive(Clone, Debug, PartialEq)]
pub struct Arrow {
    pub label: String,
    pub waiting: bool,
}

/// The arrow the row `i` draws down into the row below it: none from a scene marker, nor into one, which carries a
/// chain on itself, nor between rows of different lists (into the cues of an open group, out of its last one).
pub fn arrow_below(i: usize, now: &Context) -> Option<Arrow> {
    arrow_between(i, i + 1, now)
}

/// [`arrow_below`] past the cues of row `i`'s group, when they are not shown under it (they are dragged with it): into
/// the next row of its list.
pub fn arrow_past(i: usize, now: &Context) -> Option<Arrow> {
    arrow_between(i, next_in_list(i, now.rows)?, now)
}

/// The arrow row `i` draws into whatever cue row is shown below it while rows are dragged: its chain (to the next cue
/// in its list, past its group's cues and scene markers, which may have been dragged away).
pub fn arrow_shown(i: usize, now: &Context) -> Option<Arrow> {
    if now.cues()[i].is_scene() {
        return None;
    }
    now.chain_to(i, now.rows.after[i])
}

/// The row after row `i` and the cues of its group: the next one at its depth or less.
fn next_in_list(i: usize, rows: &Rows) -> Option<usize> {
    (i + 1..rows.len()).find(|&j| rows.depth[j] <= rows.depth[i])
}

/// The arrow from row `from` down into row `to` (see [`arrow_below`]).
fn arrow_between(from: usize, to: usize, now: &Context) -> Option<Arrow> {
    let cues = now.cues();
    let (source, target) = (cues.get(from)?, cues.get(to)?);
    if source.is_scene() || target.is_scene() || !now.rows.same_list(from, to) {
        return None;
    }
    chain_arrow(source, Some(target))
        .map(|label| Arrow { label, waiting: chain_waiting(now.state, Some(source.id), Some(target.id)) })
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
    /// The find field shows it.
    pub found: bool,
    /// Vamp regions on the progress bar.
    pub spans: Vec<(f32, f32)>,
    pub background: Background,
    pub head: bool,
    /// Yet to start by itself, by a chain or after its pre-wait.
    pub queued: bool,
    /// Above the playhead and over.
    pub done: bool,
    /// The show passes over it: its title is struck through.
    pub disarmed: bool,
    pub selected: bool,
    /// The chain arrow from the row above into this one: it starts there, but this row draws it so the rows below never
    /// paint over it. While rows are dragged, the arrow of the row shown above now ([`arrow_below`]): an arrow goes
    /// with the row it starts from.
    pub incoming: Option<Arrow>,
    /// How visible `incoming` is: the content of the row it starts from (faded in the gap).
    pub incoming_content: f32,
    /// How far `incoming` is drawn down from its place: the row it starts from slides by that much more than this
    /// one (an arrow moves with its start, never with the row it points into).
    pub incoming_shift: f32,
    /// A chain through the scene marker above runs into this row (lit while this cue waits).
    pub through: Option<bool>,
    /// The chain from this row stops at its bottom: the next row is a scene marker.
    pub outgoing_to_scene: Option<Arrow>,
    /// An open group with its cues under it whose chain goes on to the cue after them: it goes into a portal at the
    /// bottom of its row.
    pub portal_out: Option<Arrow>,
    /// The ring on this row's top edge that the chain of the open group above goes into (lit while it waits).
    pub portal_entry: Option<bool>,
    /// The chain of the open group above comes out of a portal at the top of this row (lit while this cue waits).
    pub portal_in: Option<bool>,
    /// Where the row is among groups: its depth, its caret, the rails beside it.
    pub nesting: Nesting,
}

/// Where a row is among open groups, as it draws it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Nesting {
    /// How deep in open groups the row is (0: the main list).
    pub depth: usize,
    /// A group's row: whether it is shown open (its caret).
    pub group: Option<bool>,
    /// The row is a group shown open with its cues under it: its rail starts under its caret.
    pub opens: bool,
    /// How many of the groups around it end with this row (their rails turn at its bottom).
    pub ends: usize,
}

impl Nesting {
    /// The row `i` of `rows`.
    pub fn of(i: usize, rows: &Rows) -> Self {
        Self {
            depth: rows.depth[i],
            group: matches!(rows.cues[i].kind, CueKind::Group(_)).then(|| rows.open[i]),
            opens: rows.opens(i),
            ends: rows.ends(i),
        }
    }

    /// Whether the row is tinted as part of an open group: one of its cues, or the group itself.
    pub fn tinted(&self) -> bool {
        self.depth > 0 || self.opens
    }
}

/// `0xrrggbb` of a cue colour ("#5b4a8a").
pub fn parse_color(text: Option<&str>) -> Option<u32> {
    u32::from_str_radix(text?.trim_start_matches('#'), 16).ok()
}

/// The first line of a cue's notes as the list shows it.
fn notes_line(notes: &str) -> Option<String> {
    (!notes.is_empty()).then(|| crate::rich_text::plain_text(notes.split('\n').next().unwrap_or_default()))
}

/// The badge of a flagged cue.
fn flag_badge(cue: &Cue) -> Option<Badge> {
    cue.flag.as_ref().map(|note| Badge::Flag(note.clone()))
}

impl CueLook {
    pub fn of(i: usize, now: &Context) -> Self {
        let cues = now.cues();
        let cue = &cues[i];
        let state = now.state;
        let live = is_running(cue, state);
        let status = cue_status(now.show, state, cue, live);
        let running = row_running(cue, state);
        let queued = is_queued(cue, state);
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
        let before_scene = cues.get(i + 1).is_some_and(Cue::is_scene) && now.rows.same_list(i, i + 1);
        let incoming = i.checked_sub(1).and_then(|above| arrow_below(above, now));
        let through = i
            .checked_sub(1)
            .filter(|&above| cues[above].is_scene())
            .and_then(|above| now.chain_through(above));
        let mut badges = Vec::new();
        badges.extend(flag_badge(cue));
        if cue.disarmed {
            badges.push(Badge::Icon(Icon::Prohibit, t!("cuerow.disarmed_tip")));
        }
        if cue.is_placeholder() {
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
            queued,
            done: i < now.head && !running && !queued,
            disarmed: cue.disarmed,
            found: now.found == Some(cue.id),
            selected,
            incoming,
            incoming_content: 1.0,
            incoming_shift: 0.0,
            through,
            outgoing_to_scene: if before_scene { now.chain_to(i, now.rows.after[i]) } else { None },
            portal_out: if now.rows.opens(i) { now.chain_to(i, now.rows.after[i]) } else { None },
            portal_entry: i
                .checked_sub(1)
                .filter(|&group| now.rows.opens(group))
                .and_then(|group| now.chain_to(group, now.rows.after[group]))
                .map(|arrow| arrow.waiting),
            portal_in: portal_from(i, now),
            nesting: Nesting::of(i, now.rows),
        }
    }
}

impl CueLook {
    /// Row `i`, an open group, shown without its cues under it (they are dragged with it): no portal; its chain stops at
    /// the bottom of its row where a scene marker follows its cues.
    pub fn as_closed(&mut self, i: usize, now: &Context) {
        let Some(arrow) = self.portal_out.take() else {
            return;
        };
        let next = next_in_list(i, now.rows).filter(|&j| now.rows.same_list(i, j));
        if next.is_some_and(|j| now.cues()[j].is_scene()) {
            self.outgoing_to_scene = Some(arrow);
        }
    }
}

/// Whether the chain of an open group comes out of a portal into row `i`, and whether it waits: the row follows the
/// group's cues directly, in the group's list.
fn portal_from(i: usize, now: &Context) -> Option<bool> {
    let rows = now.rows;
    let group = group_above(i, rows)?;
    let (from, to) = (&rows.cues[group], &rows.cues[i]);
    chain_arrow(from, Some(to))?;
    Some(chain_waiting(now.state, Some(from.id), Some(to.id)))
}

/// The open group whose cues row `i` follows directly, in the group's list.
fn group_above(i: usize, rows: &Rows) -> Option<usize> {
    let above = i.checked_sub(1)?;
    if rows.depth[above] <= rows.depth[i] {
        return None;
    }
    rows.before[i].filter(|&group| rows.opens(group))
}

/// What a scene marker's row shows.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneLook {
    pub id: CueId,
    pub title: String,
    pub notes: Option<String>,
    pub color: Option<u32>,
    pub flag: Option<Badge>,
    /// The find field shows it.
    pub found: bool,
    pub selected: bool,
    pub done: bool,
    /// A chain runs past the marker: lit while its next cue waits.
    pub through: Option<bool>,
    /// The chain running past comes from the open group above, out of a portal at the top of this row.
    pub portal_in: bool,
}

impl SceneLook {
    pub fn of(i: usize, now: &Context) -> Self {
        let cue = &now.cues()[i];
        Self {
            id: cue.id,
            title: if cue.title.is_empty() { t!("scene.untitled") } else { cue.title.clone() },
            notes: notes_line(&cue.notes),
            color: parse_color(cue.color.as_deref()),
            flag: flag_badge(cue),
            found: now.found == Some(cue.id),
            selected: now.selection.contains(cue.id),
            done: now.scene_done(i),
            through: now.chain_through(i),
            portal_in: now.chain_through(i).is_some() && group_above(i, now.rows).is_some(),
        }
    }
}

/// A click on a row: Ctrl adds or removes the cue, Shift selects the range; a double click moves the playhead there (a
/// cue) or selects the scene with its cues (a marker).
fn on_click(
    store: &Entity<Store>,
    id: CueId,
    scene: bool,
    suppress: Rc<Cell<bool>>,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
    let store = store.clone();
    move |e, _, cx| {
        cx.stop_propagation();
        // The release that ended a drag is no click.
        if suppress.replace(false) {
            return;
        }
        let modifiers = e.modifiers();
        store.update(cx, |store, cx| {
            if modifiers.control || modifiers.platform {
                store.toggle_selected(id, cx);
            } else if modifiers.shift {
                store.extend_selection(id, cx);
            } else {
                store.select(Some(id), cx);
            }
            if e.click_count() == 2 {
                if !scene {
                    store.act(jq_core::Action::SetPlayhead(id));
                } else {
                    store.select_scene(id, cx);
                }
            }
        });
    }
}

/// A right click on a cue is for its context menu. In edit mode one outside the selection is selected first, so the
/// menu acts on the cue under the pointer. In show mode the menu is told the cue and the selection stays: selecting
/// could move the playhead. Not stopped: the list opens the menu after.
fn aim_menu(
    hooks: &Hooks,
    id: CueId,
    editing: bool,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + use<> {
    let (store, menu_cue) = (hooks.store.clone(), hooks.menu_cue.clone());
    move |_, _, cx| {
        // The scene marker stuck over the top hears the press first; the row beneath it leaves the press to it.
        if menu_cue.get().is_some() {
            return;
        }
        menu_cue.set(Some(id));
        if !editing {
            return;
        }
        store.update(cx, |store, cx| {
            if !store.selected().contains(&id) {
                store.select(Some(id), cx);
            }
        });
    }
}

/// A cue row's box: fixed height, room for the bottom line ([`row_lines`]), the default cursor.
fn row_box(id: ElementId, height: f32) -> Stateful<Div> {
    grid(div()).id(id).relative().w_full().h(px(height)).flex_none().pt(space(1.5)).pb(space(1.5) + px(1.0))
}

/// A row's lines: the bottom one (`ROW_LINE`) and, for a scene marker, the top one (`line_strong`). Not borders: GPUI
/// paints those after the children, over the chain lines that run across them; these go in after the row's backgrounds
/// and before its content.
fn row_lines(top: bool) -> impl Iterator<Item = Div> {
    let at = |this: Div, colour: u32| this.absolute().left_0().right_0().h(px(1.0)).bg(rgb(colour));
    top.then(|| at(div().top_0(), color::LINE_STRONG))
        .into_iter()
        .chain(std::iter::once(at(div().bottom_0(), color::ROW_LINE)))
}

/// The cue colour as a stripe on the left, under everything else.
fn stripe(colour: Option<u32>) -> Option<Div> {
    colour.map(|colour| div().absolute().top_0().bottom_0().left_0().w(px(8.0)).bg(rgb(colour)))
}

/// The playhead row's frame (1 px in `primary`), inside the bottom line.
fn head_frame() -> Div {
    div().absolute().top_0().bottom(px(1.0)).left_0().right_0().border_1().border_color(rgb(color::PRIMARY))
}

/// The frame of the row the find field shows (2 px in `fade`), inside the bottom line.
fn found_frame() -> Div {
    div().absolute().top_0().bottom(px(1.0)).left_0().right_0().border_2().border_color(rgb(color::FADE))
}

fn chain_colour(waiting: bool) -> Hsla {
    rgb(if waiting { color::PRIMARY } else { color::DIM }).into()
}

/// The x of a chain line's middle in a row: 6 px from the column's left.
const CHAIN_X: f32 = LEFT + 6.0;

/// A vertical chain line from `top` to `bottom`, stroked 1.5 px wide: a path, which is smoothed (a 1.5 px quad comes
/// out a pixel thin).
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

/// How wide a chain's portal is (see the module documentation).
const PORTAL: f32 = 8.0;

/// A chain's portal: a ring centred on the row's top edge (the lines end at its rim), filled with the panel so it covers
/// the row line and the playhead's frame there.
fn portal_ring(colour: Hsla) -> impl IntoElement + use<> {
    div()
        .id("chain-portal")
        .test_support()
        .absolute()
        .left(px(CHAIN_X - PORTAL / 2.0))
        .top(px(-PORTAL / 2.0))
        .size(px(PORTAL))
        .rounded(radius::FULL)
        .bg(rgb(color::PANEL))
        .border_1()
        .border_color(colour)
}

/// The dot a chain starts at.
fn dot(y: f32, colour: Hsla) -> Div {
    div().absolute().left(px(CHAIN_X - 2.5)).top(px(y - 2.5)).size(px(5.0)).rounded(radius::FULL).bg(colour)
}

/// An arrowhead with its tip at `tip`, 6 px wide and 5 px high.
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

/// The label on a chain arrow, centred on `y`: one line of 16 px, or two closer ones.
fn arrow_label(arrow: &Arrow, y: f32) -> Div {
    let (border, foreground) =
        if arrow.waiting { (color::PRIMARY, color::PRIMARY) } else { (color::LINE_STRONG, color::FG_2) };
    let lines = arrow.label.lines().count() as f32;
    let line_height = if lines > 1.0 { 11.0 } else { 16.0 };
    div()
        .absolute()
        .left(px(LEFT + 10.0))
        .top(px(y - 1.0 - lines * line_height / 2.0))
        .rounded(radius::SM)
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(color::PANEL))
        .px(space(1.0))
        .text_size(px(10.0))
        .line_height(px(line_height))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .text_center()
        .text_color(rgb(foreground))
        .child(arrow.label.clone())
}

/// The middle of a cue row's content box (half the height of its stretched first cell).
const MIDDLE: f32 = 6.0 + (CUE_ROW - 13.0) / 2.0;

/// How far a group's cues are indented per group around them: the caret and the room after it, so their titles
/// start under the group's.
pub const INDENT: f32 = 24.0;
/// A group's caret button, square.
pub const CARET: f32 = 20.0;
/// A group's rail: its width (the 2 px borders of its end), how far from the bottom of the group's last row it turns, and how long the turn is.
const RAIL: f32 = 2.0;
const RAIL_TURN: f32 = 8.0;
const RAIL_FOOT: f32 = 8.0;
/// The radius of the rail's turn.
const RAIL_ROUND: f32 = 6.0;

/// The colour of the rails (also the group dialog's) and how strongly the rows of an open group are tinted (with `primary`).
pub fn rail_colour() -> Hsla {
    alpha(color::PRIMARY, 0.45)
}
const GROUP_TINT: f32 = 0.05;

/// The rails beside a row of an open group ([`Nesting`]): one per group around it, from the group's caret down the
/// row, turning right at its bottom where the group ends; under an open group's own caret, the start of its rail.
fn rails(nesting: &Nesting) -> Vec<Div> {
    let x = |level: usize| Col::Title.left() + level as f32 * INDENT + (CARET - RAIL) / 2.0;
    let rail = |level: usize, top: f32, bottom: f32| {
        div().absolute().left(px(x(level))).top(px(top)).w(px(RAIL)).h(px(bottom - top)).bg(rail_colour())
    };
    let ends_from = nesting.depth.saturating_sub(nesting.ends);
    let mut drawn = Vec::new();
    for level in 0..nesting.depth {
        if level < ends_from {
            drawn.push(rail(level, 0.0, CUE_ROW));
        } else {
            // The group ends here: down, round the corner and a foot to the right, one stroke (two pieces would
            // overlap at the corner, which their translucent colour shows).
            drawn.push(
                div()
                    .absolute()
                    .left(px(x(level)))
                    .top_0()
                    .w(px(RAIL_FOOT))
                    .h(px(CUE_ROW - RAIL_TURN))
                    .border_l_2()
                    .border_b_2()
                    .rounded_bl(px(RAIL_ROUND))
                    .border_color(rail_colour()),
            );
        }
    }
    if nesting.opens {
        drawn.push(rail(nesting.depth, MIDDLE + CARET / 2.0 + 2.0, CUE_ROW));
    }
    drawn
}

/// The chain arrows a cue row draws (see the module documentation).
fn chains(look: &CueLook) -> Vec<AnyElement> {
    let mut drawn = Vec::new();
    if let Some(waiting) = look.through {
        // From a scene marker above: a line from the top with the head.
        let colour = chain_colour(waiting);
        drawn.push(line(0.0, 21.0, colour));
        drawn.push(head(22.0, colour));
    }
    if let Some(arrow) = &look.portal_out {
        // Into the portal at the bottom: the chain goes on at the cue after the group's.
        let colour = chain_colour(arrow.waiting);
        drawn.push(dot(MIDDLE, colour).into_any_element());
        drawn.push(line(MIDDLE, CUE_ROW - PORTAL / 2.0, colour));
        drawn.push(arrow_label(arrow, (MIDDLE + CUE_ROW) / 2.0).into_any_element());
    }
    if let Some(waiting) = look.portal_entry {
        drawn.push(portal_ring(chain_colour(waiting)).into_any_element());
    }
    if let Some(waiting) = look.portal_in {
        // Out of the portal on the top edge, into the row.
        let colour = chain_colour(waiting);
        drawn.push(portal_ring(colour).into_any_element());
        drawn.push(line(PORTAL / 2.0, 21.0, colour));
        drawn.push(head(22.0, colour));
    }
    if let Some(arrow) = &look.outgoing_to_scene {
        // To the scene marker below, which carries the chain on.
        let colour = chain_colour(arrow.waiting);
        drawn.push(dot(MIDDLE, colour).into_any_element());
        drawn.push(line(MIDDLE, MIDDLE + 24.0, colour));
        drawn.push(arrow_label(arrow, MIDDLE + 12.0).id("chain-to-scene").test_support().into_any_element());
    }
    drawn
}

/// The chain arrow from the row above (see [`CueLook::incoming`]): from its middle, dot, line, head, the label on the
/// row line.
fn incoming(look: &CueLook) -> Vec<AnyElement> {
    look.incoming.as_ref().map(|arrow| full_arrow(arrow, MIDDLE - CUE_ROW, "chain-label")).unwrap_or_default()
}

/// A chain arrow from a cue row's middle at `start` into the middle of the next row; its label found by `id` in tests.
fn full_arrow(arrow: &Arrow, start: f32, id: &'static str) -> Vec<AnyElement> {
    let colour = chain_colour(arrow.waiting);
    vec![
        dot(start, colour).into_any_element(),
        line(start, start + 45.0, colour),
        head(start + 46.0, colour),
        arrow_label(arrow, start + 24.0).id(id).test_support().into_any_element(),
    ]
}

/// The chain arrows of the floating copy of the cue row `look` (list index `i`), over it and not cut off by its rounded
/// frame: its own arrow down into the row below (the full one, or the short one into a scene marker; a group's past its
/// cues, which are dragged with it) and the one coming in through a scene marker above. None for several cues.
pub fn floating_chains(i: usize, look: &CueLook, phase: &Phase, now: &Context) -> Div {
    let layer = div().absolute().inset_0();
    if phase.content() < 1.0 {
        return layer;
    }
    let own = arrow_past(i, now)
        .map(|arrow| full_arrow(&arrow, MIDDLE, "floating-chain-label"))
        .unwrap_or_default();
    layer.children(own).children(chains(look))
}

/// A key cap ([`Kbd`]) without vertical padding, its text `fg_2`.
fn kbd(keys: String) -> Kbd {
    crate::widgets::kbd(keys).py(px(0.0)).text_color(rgb(color::FG_2))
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
        Badge::Flag(note) => {
            let label = t!("cuerow.flagged");
            let tip = if note.is_empty() { label } else { format!("{label}: {note}") };
            div()
                .id(id)
                .flex()
                .flex_none()
                .text_color(rgb(color::FADE))
                .child(icon(Icon::FlagFill, px(14.0)))
                .with_tip(Tip::new(tip))
                .into_any_element()
        }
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

/// The drag handle (edit mode): a press may become a drag of the row ([`super::drag`]); without one it is a click
/// on the row. Its tooltip is gone while the row is dragged (the gap and the copy have none).
fn handle(editing: bool, id: CueId, phase: &Phase, hooks: &Hooks) -> Stateful<Div> {
    let grab = hooks.grab.clone();
    let tip = *phase == Phase::Normal;
    cell(Col::Handle).when(editing, |this| {
        let handle = div()
            .id("handle")
            .flex()
            .text_color(rgb(color::DIM))
            .cursor_grab()
            .touch_drag()
            .hover(|style| style.text_color(rgb(color::FG_2)))
            .child(icon(Icon::DotsSixVertical, px(16.8)))
            .on_mouse_down(MouseButton::Left, move |e, window, cx| grab(id, e.position, window, cx));
        this.child(if tip { handle.with_tip(Tip::new(t!("cuerow.drag"))) } else { handle })
    })
}

/// The progress bar (`bar`): the fill and the vamp regions over it.
fn bar(progress: Progress, fill: Hsla, spans: &[(f32, f32)]) -> Div {
    fill_bar(
        px(6.0),
        radius::FULL,
        std::iter::once(Part::fill(progress, fill)).chain(spans.iter().copied().map(Part::vamp)),
    )
    .w_full()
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
    } else if status.dry && !status.fading_out {
        color::STOP_SOFT
    } else if status.fading_out {
        color::FADE
    } else if status.vamp {
        color::VAMP_SOFT
    } else {
        color::PRIMARY
    };
    let text_colour = if status.bad || status.dry {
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
                .items_center()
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
                    // On two lines where it is long (the levels of a fade), so the target beside it can still be read.
                    this.child(
                        div()
                            .flex_none()
                            .max_w(relative(0.7))
                            .line_clamp(2)
                            .text_ellipsis()
                            .text_right()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(info_colour))
                            .child(numbers(info)),
                    )
                }),
        )
        .when_some(status.progress, |this, progress| this.child(bar(progress, fill, &look.spans)))
}

/// A cue's row.
pub fn cue_row(
    id: ElementId,
    look: &CueLook,
    editing: bool,
    phase: &Phase,
    hooks: &Hooks,
) -> impl IntoElement + use<> {
    let store = &hooks.store;
    let background: Option<Hsla> = match (phase, look.background) {
        // The gap tinted with `primary` at 10 %, the floating copy on `panel_2`, over the row's own.
        (Phase::Gap(_), _) => Some(alpha(color::PRIMARY, 0.1)),
        (Phase::Float(_), _) => Some(rgb(color::PANEL_2).into()),
        (_, Background::Head) => Some(rgb(color::ROW_NEXT).into()),
        (_, Background::Vamp) => Some(rgb(color::ROW_VAMP).into()),
        (_, Background::Running) => Some(rgb(color::ROW_RUNNING).into()),
        (_, Background::Selected) => Some(rgb(color::SELECTED).into()),
        (_, Background::None) if look.nesting.tinted() => Some(alpha(color::PRIMARY, GROUP_TINT)),
        (_, Background::None) => None,
    };
    let content = phase.content();
    let nested = if matches!(phase, Phase::Float(_)) { Vec::new() } else { rails(&look.nesting) };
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
                .when(look.disarmed, |this| this.text_color(rgb(color::DIM)).line_through())
                .child(look.title.clone()),
        )
        .children(look.badges.iter().enumerate().map(|(i, each)| badge(i, each)));
    let row = row_box(id, CUE_ROW)
        .role(Role::Row)
        .aria_label(format!("{} {}", look.number, look.title).trim().to_owned())
        .aria_selected(look.selected)
        .when_some(background, |this, background| this.bg(background))
        .children(stripe(look.color))
        .children(row_lines(false))
        .children(nested)
        .when(look.head, |this| this.child(head_frame()))
        .when(look.found, |this| this.child(found_frame()))
        .child(faded(cell(Col::Chain), content))
        .child(faded(
            cell(Col::Mark).flex().text_color(rgb(color::PRIMARY)).map(|this| {
                match (look.head, look.queued) {
                    (true, _) => this.child(icon(Icon::PlayFill, px(15.6))),
                    // Fainter than the playhead's mark.
                    (false, true) => this.child(icon(Icon::ClockCountdown, px(15.6)).opacity(0.7)),
                    (false, false) => this,
                }
            }),
            content,
        ))
        .child(faded(
            cell(Col::Number)
                .mono()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .when(look.done || look.disarmed, |this| this.text_color(rgb(color::DIM)))
                .child(look.number.clone()),
            content,
        ))
        .child(faded(
            cell(Col::Title)
                .flex()
                .items_center()
                .gap(px(INDENT - CARET))
                .pl(px(look.nesting.depth as f32 * INDENT))
                .when_some(look.nesting.group.filter(|_| !matches!(phase, Phase::Float(_))), |this, open| {
                    this.child({
                        let (store, id) = (store.clone(), look.id);
                        group_caret("group-caret", open, move |_, _, cx| {
                            store.update(cx, |store, cx| store.set_open(id, !open, cx))
                        })
                    })
                })
                .child(div().flex().flex_col().flex_1().min_w_0().child(title).when_some(
                    look.notes.clone(),
                    |this, notes| {
                        this.child(
                            div()
                                .truncate()
                                .text(text::XS)
                                .text_color(rgb(color::MUTED_FOREGROUND))
                                .child(notes),
                        )
                    },
                )),
            content,
        ))
        .child(faded(
            cell(Col::Script)
                .truncate()
                .text_size(px(13.0))
                .text_color(rgb(color::FG_2))
                .child(look.script_ref.clone()),
            content,
        ))
        .child(faded(
            cell(Col::Type)
                .text(text::XS)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(look.type_color))
                .child(look.type_label.clone()),
            content,
        ))
        .child(faded(status_cell(look), content))
        .child(faded(handle(editing, look.id, phase, hooks), content))
        // The floating copy's are drawn over its frame, which would cut them off (`floating_chains`).
        .when(!matches!(phase, Phase::Float(_)), |this| {
            this.child(faded(div().absolute().inset_0().children(chains(look)), content)).child(faded(
                div().absolute().inset_0().top(px(look.incoming_shift)).children(incoming(look)),
                look.incoming_content,
            ))
        })
        .children(phase.label().map(|label| drag_count(label)));
    let row = match phase {
        Phase::Float(label) => float_frame(row, label.is_some()),
        Phase::Gap(_) | Phase::Normal => row
            .on_click(on_click(store, look.id, false, hooks.suppress_click.clone()))
            .on_mouse_down(MouseButton::Right, aim_menu(hooks, look.id, editing)),
    };
    row.test_support()
}

/// The row standing for audio files dragged over the list where they would go: the gap's look (`primary` at 10 %, the
/// content at 30 %) with the sound cue a file becomes, or only the count of several (the number the cue gets in `look`,
/// filled in by the list); the chain arrow of the row above into it (`incoming`, drawn that much lower: it slides with
/// the row it starts from).
pub fn files_row(
    look: &FilesLook,
    incoming: Option<(Arrow, f32)>,
    nesting: Nesting,
) -> impl IntoElement + use<> {
    let content = if look.count.is_some() { 0.0 } else { 0.3 };
    let arrow = incoming.map(|(arrow, shift)| {
        div().absolute().inset_0().top(px(shift)).children(full_arrow(
            &arrow,
            MIDDLE - CUE_ROW,
            "chain-label",
        ))
    });
    row_box("files-row".into(), CUE_ROW)
        .role(Role::Row)
        .aria_label(look.label())
        .bg(alpha(color::PRIMARY, 0.1))
        .children(row_lines(false))
        .children(rails(&nesting))
        .child(cell(Col::Chain))
        .child(cell(Col::Mark))
        .child(faded(
            cell(Col::Number)
                .mono()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .children(look.number.clone()),
            content,
        ))
        .child(faded(
            cell(Col::Title)
                .flex()
                .items_center()
                .h(px(20.0))
                .pl(px(nesting.depth as f32 * INDENT))
                .child(div().truncate().min_w_0().font_weight(FontWeight::MEDIUM).child(look.title.clone())),
            content,
        ))
        .child(cell(Col::Script))
        .child(faded(
            cell(Col::Type)
                .text(text::XS)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color::PRIMARY))
                .child(t!("type.sound")),
            content,
        ))
        .child(cell(Col::Status))
        .child(cell(Col::Handle))
        .children(arrow)
        .children(look.count.as_deref().map(drag_count))
        .test_support()
}

/// A scene marker's tint: 22 % of `colour` over `base`, mixed in OKLab.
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
/// marker, 0 where the marker is in its place.
pub const THROUGH_LINE: f32 = SCENE_ROW + 14.0;
/// How far below a cue row's top the arrowhead of a chain coming in through a marker ends.
pub const INCOMING_TIP: f32 = 17.0;

/// A scene marker's row; `id` tells the list's row from the copy stuck at the top, `cut` shortens its chain line.
pub fn scene_row(
    id: ElementId,
    look: &SceneLook,
    editing: bool,
    cut: f32,
    phase: &Phase,
    hooks: &Hooks,
    window: &Window,
) -> impl IntoElement + use<> {
    let store = &hooks.store;
    let content = phase.content();
    let base = if look.selected { color::SELECTED } else { color::PANEL_2 };
    let tinted = look.color.map_or(base, |colour| tint(colour, base));
    let title_font = gpui_kit::Font { weight: FontWeight::BOLD, ..gpui_kit::font(font::SANS) };
    // Tracked wide: 0.025 em.
    let title = tracked(&look.title, title_font, px(15.0), px(20.0), px(15.0 * 0.025), window);
    let row = row_box(id, SCENE_ROW)
        .role(Role::Row)
        .aria_label(look.title.clone())
        .aria_selected(look.selected)
        .pt(space(1.5) + px(1.0))
        .child(div().absolute().top_0().bottom_0().left(px(8.0)).right_0().bg(rgb(tinted)))
        .children(stripe(look.color))
        .children(row_lines(true))
        .when(look.found, |this| this.child(found_frame()))
        .child(faded(cell(Col::Chain), content))
        .child(faded(
            cell(Col::Mark)
                .flex()
                .text_color(rgb(if look.done { color::DIM } else { color::FG_2 }))
                .child(icon(Icon::FilmSlate, px(18.0))),
            content,
        ))
        .child(faded(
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
                .children(look.flag.as_ref().map(|flag| badge(0, flag)))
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
            content,
        ))
        .child(faded(handle(editing, look.id, phase, hooks), content))
        // From the row's top (or where the stuck copy draws it back to) to its bottom, over both lines. It is the chain
        // of the cue above, not the marker's: drawn whole across the gap of a marker dragged there too.
        .when_some(
            look.through.filter(|_| cut < SCENE_ROW && content > 0.0 && !matches!(phase, Phase::Float(_))),
            |this, waiting| {
                // Out of the portal on the top edge, where the chain of an open group above comes from.
                let portal = look.portal_in && cut == 0.0;
                let colour = chain_colour(waiting);
                let top = if portal { PORTAL / 2.0 } else { cut };
                this.child(
                    div()
                        .id("chain-through")
                        .test_support()
                        .absolute()
                        .inset_0()
                        .child(line(top, SCENE_ROW, colour))
                        .when(portal, |this| this.child(portal_ring(colour))),
                )
            },
        )
        .children(phase.label().map(|label| drag_count(label)));
    let row = match phase {
        Phase::Float(label) => float_frame(row, label.is_some()),
        Phase::Gap(_) | Phase::Normal => row
            .on_click(on_click(store, look.id, true, hooks.suppress_click.clone()))
            .on_mouse_down(MouseButton::Right, aim_menu(hooks, look.id, editing)),
    };
    row.test_support()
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

/// The header of column titles: semibold 11 px capitals, tracked wide, in `muted_foreground` on `panel`, `line` under
/// them.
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

/// The list's message when it has no cues: 13 px in `muted_foreground`, `space(4)` around it.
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

    /// Cues a chain starts later are above the playhead already, but not over.
    #[test]
    fn a_queued_cue_is_marked_and_not_dimmed() {
        let cues: Vec<Cue> =
            (0..3).map(|_| Cue::new(CueKind::Wait(jq_show::WaitCue { duration: 1.0 }))).collect();
        let follow = crate::model::Following { cue: cues[1].id, after: cues[0].id, ..Default::default() };
        let mut view = crate::model::View::default();
        view.show.cues = cues;
        let show = ShowModel::new(view);
        let rows = Rows::of(&show, &HashSet::new());
        let state = RunState { following: vec![follow], ..RunState::default() };
        let selection = Selection::default();
        let now = Context {
            show: &show,
            state: &state,
            editing: false,
            head: 2,
            selection: &selection,
            found: None,
            rows: &rows,
        };
        let looks = [0, 1, 2].map(|i| CueLook::of(i, &now));
        assert_eq!(looks.each_ref().map(|look| look.done), [true, false, false]);
        assert_eq!(looks.each_ref().map(|look| look.queued), [false, true, false]);
    }

    /// An open group's cues follow it, one deeper; the last ends it; chains run only between cues of one list.
    #[test]
    fn an_open_groups_cues_are_rows_of_their_own() {
        let wait = || {
            let mut cue = Cue::new(CueKind::Wait(jq_show::WaitCue { duration: 1.0 }));
            cue.follow.active = true;
            cue
        };
        let group =
            Cue::new(CueKind::Group(jq_show::GroupCue { cues: vec![wait(), wait()], ..Default::default() }));
        let id = group.id;
        let mut group = group;
        group.follow.active = true;
        let mut view = crate::model::View::default();
        view.show.cues = vec![wait(), group, wait()];
        let show = ShowModel::new(view);
        let closed = Rows::of(&show, &HashSet::new());
        assert_eq!(closed.len(), 3);
        let rows = Rows::of(&show, &HashSet::from([id]));
        assert_eq!(rows.depth, [0, 0, 1, 1, 0]);
        assert_eq!(rows.parent, [None, None, Some(id), Some(id), None]);
        assert_eq!((0..5).map(|i| rows.ends(i)).collect::<Vec<_>>(), [0, 0, 0, 1, 0]);
        assert!(rows.opens(1) && !rows.opens(0));
        let nesting = Nesting::of(1, &rows);
        assert_eq!((nesting.group, nesting.tinted()), (Some(true), true));
        let (state, selection) = (RunState::default(), Selection::default());
        let now = Context {
            show: &show,
            state: &state,
            editing: true,
            head: 5,
            selection: &selection,
            found: None,
            rows: &rows,
        };
        let arrows: Vec<bool> = (0..5).map(|i| arrow_below(i, &now).is_some()).collect();
        assert_eq!(arrows, [true, false, true, false, false], "not into the group's cues, nor out of them");
        let looks: Vec<CueLook> = (0..5).map(|i| CueLook::of(i, &now)).collect();
        let portals: Vec<(bool, bool, bool)> = looks
            .iter()
            .map(|look| (look.portal_out.is_some(), look.portal_entry.is_some(), look.portal_in.is_some()))
            .collect();
        let none = (false, false, false);
        assert_eq!(
            portals,
            [none, (true, false, false), (false, true, false), none, (false, false, true)],
            "the group's chain goes through a portal to the cue after its cues"
        );
        let closed_now = Context { rows: &closed, ..now };
        assert!(
            (0..3).all(|i| CueLook::of(i, &closed_now).portal_out.is_none()),
            "a closed group draws its arrow"
        );
        assert!(arrow_below(1, &closed_now).is_some());
    }

    #[test]
    fn notes_lose_their_markers() {
        assert_eq!(notes_line("**First** line\nsecond"), Some("First line".to_owned()));
        assert_eq!(notes_line("First\nsecond"), Some("First".to_owned()));
        assert_eq!(notes_line(""), None);
    }

    #[test]
    fn scene_tints_mix_like_css() {
        // CSS: `color-mix(in oklab, #ff0000 22%, #16191e)`.
        let mixed = tint(0xff0000, color::PANEL_2);
        let red = (mixed >> 16) & 0xff;
        assert!(red > 0x40 && red < 0x70, "{mixed:06x}");
        assert_eq!(tint(color::PANEL_2, color::PANEL_2), color::PANEL_2);
    }
}
