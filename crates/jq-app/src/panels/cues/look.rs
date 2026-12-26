//! What the rows of the cue list show, worked out apart from drawing them ([`CueLook`], [`SceneLook`]), so it can be
//! tested without a window: the rows with their relations ([`Rows`]), the chains between them, how they are nested.

use std::collections::{HashMap, HashSet};

use jq_show::{Cue, CueId, color_value};

use super::status::{
    Status, chain_arrow, chain_waiting, cue_status, cue_warnings, is_queued, is_running, repeat_badge,
    row_running,
};
use crate::assets::Icon;
use crate::cue::{EffectsMark, cue_label, effects_mark, linked_cues, second_trigger_label, vamp_spans};
use crate::cue::{type_color, type_label};
use crate::format::midi_trigger;
use crate::i18n::t;
use crate::keys::key_text;
use crate::model::{RunState, ShowModel};
use crate::selection::Selection;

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
        let open = rows.iter().map(|row| row.cue.is_group() && open.contains(&row.cue.id)).collect();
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
    Effects(EffectsMark),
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
    if cues.get(from)?.is_scene() || cues.get(to)?.is_scene() || !now.rows.same_list(from, to) {
        return None;
    }
    now.chain_to(from, Some(to))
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
            group: rows.cues[i].is_group().then(|| rows.open[i]),
            opens: rows.opens(i),
            ends: rows.ends(i),
        }
    }

    /// Whether the row is tinted as part of an open group: one of its cues, or the group itself.
    pub fn tinted(&self) -> bool {
        self.depth > 0 || self.opens
    }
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
        badges.extend(effects_mark(cue).map(Badge::Effects));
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
            color: cue.color.as_deref().and_then(color_value),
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
    let group = group_above(i, now.rows)?;
    now.chain_to(group, Some(i)).map(|arrow| arrow.waiting)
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
            color: cue.color.as_deref().and_then(color_value),
            flag: flag_badge(cue),
            found: now.found == Some(cue.id),
            selected: now.selection.contains(cue.id),
            done: now.scene_done(i),
            through: now.chain_through(i),
            portal_in: now.chain_through(i).is_some() && group_above(i, now.rows).is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use jq_show::CueKind;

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

    /// Struck through only while every effect is off; the tip says which are.
    #[test]
    fn a_cue_with_effects_is_marked() {
        use jq_show::{Effect, EffectKind, EffectType};
        let effect = |kind, off| Effect { off, ..Effect::new(EffectKind::new(kind, false)) };
        let mark = |effects: Vec<Effect>| {
            let sound = jq_show::LiveCue { effects: effects.into(), ..jq_show::LiveCue::new("mic") };
            effects_mark(&Cue::new(CueKind::Live(sound)))
        };
        assert_eq!(mark(Vec::new()), None);
        let on = mark(vec![effect(EffectType::Eq, false), effect(EffectType::Reverb, false)]).unwrap();
        assert_eq!((on.on, on.tip), (true, t!("cuerow.effects", effects = "EQ · Reverb")));
        let half = mark(vec![effect(EffectType::Eq, true), effect(EffectType::Reverb, false)]).unwrap();
        assert!(half.on && half.tip.contains(&t!("cuerow.effects_off", effects = "EQ")));
        let off = mark(vec![effect(EffectType::Eq, true)]).unwrap();
        assert_eq!((off.on, off.tip), (false, t!("cuerow.effects_off", effects = "EQ")));
        assert_eq!(effects_mark(&Cue::new(CueKind::Wait(jq_show::WaitCue { duration: 1.0 }))), None);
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
}
