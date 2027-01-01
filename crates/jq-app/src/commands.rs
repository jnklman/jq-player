//! What the operator does to the cue list, shared by the toolbar and the keys: one function per command, so a button
//! and its shortcut do the same, the selection afterwards included. Each sends an edit through [`Store::edit`] and,
//! where it helps, selects what came out once its view has arrived. Sound and playlist cues (adding, another file, more
//! items) pick their files first ([`crate::media::pick_audio`]).

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::{App, Context, Entity, Task, Window};
use jq_backend::session::{BoardOp, EditOp, Import};
use jq_core::command;
use jq_i18n::Lang;
use jq_show::paths::title_of;
use jq_show::{ControlKind, Cue, CueId, CueKind};

use crate::board::{self, BoardCell};
use crate::dialogs::DialogKind;
use crate::dialogs::flag_note::Noting;
use crate::dialogs::question::{Answer, Ask};
use crate::i18n::{t, translate_in};
use crate::media::{import_audio, is_audio_file, pick_audio};
use crate::model::ShowModel;
use crate::store::{Scroll, Store, StoreEvent};

/// "Reset show": brings back the show as last saved (the edits since are one undo step), then stops everything and
/// puts the playhead on the first cue. A show locked in show mode keeps its edits; the rest happens all the same.
pub fn reset_show(store: &mut Store, cx: &mut Context<Store>) {
    let Some(show) = store.show.as_ref() else { return };
    if show.view.show.show_mode_locked {
        store.act(jq_core::Action::ResetShow);
        return;
    }
    store.edit_or(
        EditOp::RevertToSaved,
        |store, _| store.act(jq_core::Action::ResetShow),
        |store, _| store.act(jq_core::Action::ResetShow),
        cx,
    );
}

/// The ids of the main list and its groups.
fn list_ids(store: &Store) -> HashSet<CueId> {
    store.show.as_ref().map_or_else(HashSet::new, |show| show.tree().iter().map(|cue| cue.id).collect())
}

/// The cues of the main list and its groups whose ids are not in `before`, in show order.
fn added_to_list(before: &HashSet<CueId>, store: &Store) -> Vec<CueId> {
    store.show.as_ref().map_or_else(Vec::new, |show| {
        show.tree().iter().map(|cue| cue.id).filter(|id| !before.contains(id)).collect()
    })
}

/// Selects `ids` and shows the first.
fn select_and_reveal(store: &mut Store, ids: &[CueId], cx: &mut Context<Store>) {
    store.select_all(ids, cx);
    if let Some(&first) = ids.first() {
        cx.emit(StoreEvent::Reveal(first, Scroll::Smooth));
    }
}

/// Copies the selection onto the backend's clipboard: the list's cues, or the selected soundboard button's.
pub fn copy(store: &mut Store, cx: &mut Context<Store>) {
    if store.board.is_some() { board::copy(store, cx) } else { copy_cues(store, cx) }
}

/// [`copy`] of the list's selected cues.
pub fn copy_cues(store: &mut Store, cx: &mut Context<Store>) {
    let ids = store.selected_outer();
    if !ids.is_empty() {
        store.edit(EditOp::Copy { ids }, |_, _| {}, cx);
    }
}

/// Cuts or deletes the selection, in the list or on the soundboard.
pub fn remove(store: &mut Store, cut: bool, cx: &mut Context<Store>) {
    if store.board.is_some() { board::remove(store, cut, cx) } else { remove_cues(store, cut, cx) }
}

/// Cuts or deletes the list's selected cues; the cue taking the first one's place is selected.
pub fn remove_cues(store: &mut Store, cut: bool, cx: &mut Context<Store>) {
    let ids = store.selected_outer();
    let Some(&first) = ids.first() else {
        return;
    };
    let next = place_once_gone(store, first, &ids);
    let op = if cut { EditOp::Cut { ids } } else { EditOp::Delete { ids } };
    store.edit(op, move |store, cx| select_at(store, next, cx), cx);
}

/// Where the cue comes that takes the place of `of` once `gone` are deleted, it or a group around it among them: the
/// group it is in and its index there.
fn place_once_gone(store: &Store, of: CueId, gone: &[CueId]) -> Option<(Option<CueId>, usize)> {
    let show = &store.show.as_ref()?.view.show;
    let outer = show.outermost(gone.to_vec());
    let holder = outer.into_iter().find(|id| show.cue(*id).is_some_and(|cue| cue.holds(of)))?;
    let (group, at) = show.place_of(holder)?;
    let before = show.list_of(group)?.iter().take(at).filter(|cue| !gone.contains(&cue.id)).count();
    Some((group, before))
}

/// Selects the cue at `place` ([`place_once_gone`]) or else the last of its list; the group, if it has none left.
fn select_at(store: &mut Store, place: Option<(Option<CueId>, usize)>, cx: &mut Context<Store>) {
    let Some((group, at)) = place else {
        return;
    };
    let next = store.show.as_ref().and_then(|show| {
        let cues = show.view.show.list_of(group).unwrap_or_default();
        cues.get(at.min(cues.len().saturating_sub(1))).map(|cue| cue.id).or(group)
    });
    store.select(next, cx);
}

/// Changes the selection once the show has an edit.
pub type Select = Box<dyn FnOnce(&mut Store, &mut Context<Store>)>;

/// What a command that does `edit` to `cues` selects where it takes the selected cues out of the list, as the keys and
/// buttons for the same do: after deleting or cutting the cue in their place, after ungrouping the cues that came out.
/// `None` where the selection stays.
pub fn selection_after(store: &Store, edit: &command::Edit, cues: &[CueId]) -> Option<Select> {
    let selected = store.selection.selected.filter(|_| store.board.is_none())?;
    let select: Select = match edit {
        command::Edit::Delete | command::Edit::Cut => {
            let next = place_once_gone(store, selected, cues)?;
            Box::new(move |store, cx| select_at(store, Some(next), cx))
        }
        command::Edit::Ungroup => {
            let picked = store.selected();
            let groups: Vec<CueId> = cues.iter().copied().filter(|id| picked.contains(id)).collect();
            let freed = freed_from(store, &groups);
            Box::new(move |store, cx| select_and_reveal(store, &freed, cx))
        }
        _ => return None,
    };
    // Others that are selected too may still be there.
    Some(Box::new(move |store, cx| {
        if store.selection.selected.is_none() && store.board.is_none() {
            select(store, cx);
        }
    }))
}

/// Pastes where the selection is, in the list or on the soundboard, and selects what was pasted; `linked` makes the
/// copies instances of their originals.
pub fn paste(store: &mut Store, linked: bool, cx: &mut Context<Store>) {
    if store.board.is_some() { board::paste(store, linked, cx) } else { paste_cues(store, linked, cx) }
}

/// [`paste`] into the list, after the last selected cue (or at the end).
pub fn paste_cues(store: &mut Store, linked: bool, cx: &mut Context<Store>) {
    let after = store.selected_outer().last().copied();
    edit_and_select(store, EditOp::Paste { after, linked }, cx);
}

/// Replaces the selected cues with the clipboard; `swap` puts the replaced ones on the clipboard.
pub fn paste_over(store: &mut Store, swap: bool, cx: &mut Context<Store>) {
    let ids = store.selected_outer();
    if !ids.is_empty() {
        edit_and_select(store, EditOp::PasteReplace { ids, swap }, cx);
    }
}

/// Sends `op`, which adds cues to the list, and selects and shows them.
fn edit_and_select(store: &mut Store, op: EditOp, cx: &mut Context<Store>) {
    let before = list_ids(store);
    store.edit(op, move |store, cx| select_added(store, &before, cx), cx);
}

/// Selects and shows the cues that are not in `before`, a group without those inside it.
fn select_added(store: &mut Store, before: &HashSet<CueId>, cx: &mut Context<Store>) {
    let added = added_to_list(before, store);
    let added = store.show.as_ref().map(|show| show.view.show.outermost(added)).unwrap_or_default();
    select_and_reveal(store, &added, cx);
}

/// Duplicates the selection, in the list or on the soundboard, and selects the copies.
pub fn duplicate(store: &mut Store, linked: bool, cx: &mut Context<Store>) {
    if store.board.is_some() {
        board::duplicate(store, linked, cx);
    } else {
        duplicate_cues(store, linked, cx);
    }
}

/// [`duplicate`] of the list's selected cues: the copy of one cue goes right after it, those of several after the last
/// of them. `linked`: the copies are instances of the originals; without a cue that can be linked nothing happens.
pub fn duplicate_cues(store: &mut Store, linked: bool, cx: &mut Context<Store>) {
    if linked && !can_link(store) {
        return;
    }
    let ids = store.selected_outer();
    let op = match ids[..] {
        [] => return,
        [id] => EditOp::Duplicate { id, linked },
        [.., last] => {
            let Some((group, at)) = store.show.as_ref().and_then(|show| show.view.show.place_of(last)) else {
                return;
            };
            EditOp::DuplicateInto { ids, group, index: at + 1, linked }
        }
    };
    edit_and_select(store, op, cx);
}

/// Duplicates the cue `id` inside its list (a group's cue), leaving the selection as it is: the copy's id once the show
/// has it, `None` if refused.
pub fn duplicate_cue(
    store: &mut Store,
    id: CueId,
    cx: &mut Context<Store>,
) -> impl Future<Output = Option<CueId>> + use<> {
    let (sender, copied) = async_channel::bounded(1);
    store.edit(
        EditOp::Duplicate { id, linked: false },
        move |store, _| {
            let copy = store.show.as_ref().and_then(|show| {
                let show = &show.view.show;
                let (group, at) = show.place_of(id)?;
                show.list_of(group)?.get(at + 1).map(|cue| cue.id)
            });
            let _ = sender.try_send(copy);
        },
        cx,
    );
    async move { copied.recv().await.ok().flatten() }
}

/// The cues `ids` that are in the show.
fn cues_of(store: &Store, ids: Vec<CueId>) -> Vec<&Cue> {
    let show = store.show.as_ref();
    ids.into_iter().filter_map(|id| show?.cue(id)).collect()
}

/// The list's selected cues, in show order; of a group and cues inside it the group ([`Store::selected_outer`]).
fn selected_cues(store: &Store) -> Vec<&Cue> {
    cues_of(store, store.selected_outer())
}

/// The cues arming and flagging act on: the cue of the selected soundboard button, else the selected ones.
fn marked_cues(store: &Store) -> Vec<&Cue> {
    cues_of(store, store.target_cues())
}

/// Whether all the selected cues are armed; `None` without one that can be (scene markers cannot).
pub fn armed(store: &Store) -> Option<bool> {
    jq_show::all_armed(marked_cues(store))
}

/// Arms the selected cues, or disarms them if all are armed.
pub fn toggle_armed(store: &mut Store, cx: &mut Context<Store>) {
    let Some(disarm) = armed(store) else {
        return;
    };
    let cues = marked_cues(store).into_iter().filter_map(|cue| cue.with_disarmed(disarm)).collect();
    update_cues(store, cues, |_, _| {}, cx);
}

/// Cues with their flags: the note, `None` without a flag.
pub type Flags = Vec<(CueId, Option<String>)>;

/// How soon the flag key is pressed again to write the note.
const DOUBLE_PRESS: Duration = Duration::from_millis(400);

/// How long the flag key waits before it takes a flag off: a quick second press comes before, so the flag doesn't
/// flicker, and a single one is not felt to lag.
const REMOVE_DELAY: Duration = Duration::from_millis(100);

/// The last press of the flag key: when, the run of edits it began and the flags before it.
pub struct FlagPress {
    at: Instant,
    run: u64,
    before: Flags,
    /// Takes the flags off after [`REMOVE_DELAY`]; dropped before, they stay.
    removing: Option<Task<()>>,
    /// It has taken them off.
    removed: bool,
}

/// Whether all the selected cues are flagged; `None` without one.
pub fn flagged(store: &Store) -> Option<bool> {
    all_flagged_of(store, &store.target_cues())
}

/// [`flagged`] for the cues `ids`.
pub fn all_flagged_of(store: &Store, ids: &[CueId]) -> Option<bool> {
    let flags = flags_of(store, ids);
    (!flags.is_empty()).then(|| flags.iter().all(|(_, flag)| flag.is_some()))
}

/// The flags of the cues `ids` that are in the show.
fn flags_of(store: &Store, ids: &[CueId]) -> Flags {
    let Some(show) = store.show.as_ref() else {
        return Vec::new();
    };
    ids.iter().filter_map(|&id| Some((id, show.cue(id)?.flag.clone()))).collect()
}

/// All of them flagged, those there are with their notes.
fn all_flagged(flags: Flags) -> Flags {
    flags.into_iter().map(|(id, flag)| (id, Some(flag.unwrap_or_default()))).collect()
}

/// The flags after toggling: all flagged (a flag there is keeps its note), or none if all were.
fn toggled(flags: Flags) -> Flags {
    if flags.iter().all(|(_, flag)| flag.is_some()) {
        return flags.into_iter().map(|(id, _)| (id, None)).collect();
    }
    all_flagged(flags)
}

/// Sets the flags, also in show mode; `run`: the run of edits it belongs to, one undo step together.
pub fn set_flags(store: &mut Store, flags: Flags, run: Option<u64>, cx: &mut Context<Store>) {
    if flags.is_empty() {
        return;
    }
    crate::widgets::in_step_run(run, cx, |cx| store.edit(EditOp::SetFlags { flags }, |_, _| {}, cx));
}

/// Flags the selected cues (a flag there is keeps its note), or takes the flags off if all have one.
pub fn toggle_flag(store: &mut Store, cx: &mut Context<Store>) {
    let ids = store.target_cues();
    toggle_flag_of(store, &ids, cx);
}

/// [`toggle_flag`] for the cues `ids`.
pub fn toggle_flag_of(store: &mut Store, ids: &[CueId], cx: &mut Context<Store>) {
    let flags = toggled(flags_of(store, ids));
    set_flags(store, flags, None, cx);
}

/// The flag key: toggles the flags; pressed again at once it flags the cues in any case, with the notes they had, and
/// asks for the note. Flagging is done at once, taking flags off after [`REMOVE_DELAY`]; a second press after that puts
/// them back. All of it is one undo step with the note.
pub fn press_flag(store: &mut Store, cx: &mut Context<Store>) {
    let now = cx.background_executor().now();
    let ids: Vec<CueId> = marked_cues(store).iter().map(|cue| cue.id).collect();
    if let Some(last) = store.flag_press.take() {
        let same = last.before.iter().map(|(id, _)| *id).eq(ids.iter().copied());
        if same && now.saturating_duration_since(last.at) <= DOUBLE_PRESS {
            let flags = all_flagged(last.before);
            if last.removed {
                set_flags(store, flags.clone(), Some(last.run), cx);
            }
            return ask_note(store, Noting { flags, run: Some(last.run) }, cx);
        }
        // Other cues now: those before still lose their flags.
        if let Some(removing) = last.removing {
            removing.detach();
        }
    }
    let before = flags_of(store, &ids);
    if before.is_empty() {
        return;
    }
    let run = crate::widgets::new_step_run(cx);
    let after = toggled(before.clone());
    let removing = if after.iter().all(|(_, flag)| flag.is_none()) {
        Some(cx.spawn(async move |store, cx| {
            cx.background_executor().timer(REMOVE_DELAY).await;
            let _ = store.update(cx, |store, cx| {
                let off = flags_of(store, &ids).into_iter().map(|(id, _)| (id, None)).collect();
                set_flags(store, off, Some(run), cx);
                if let Some(press) = store.flag_press.as_mut().filter(|press| press.run == run) {
                    press.removed = true;
                }
            });
        }))
    } else {
        set_flags(store, after, Some(run), cx);
        None
    };
    store.flag_press = Some(FlagPress { at: now, run, before, removing, removed: false });
}

/// Asks for the note on the flags of the cues `ids`, flagged or not.
pub fn note_flags(store: &mut Store, ids: &[CueId], cx: &mut Context<Store>) {
    let flags = flags_of(store, ids);
    if !flags.is_empty() {
        ask_note(store, Noting { flags, run: None }, cx);
    }
}

fn ask_note(store: &mut Store, noting: Noting, cx: &mut Context<Store>) {
    store.noting = Some(noting);
    store.open_dialog(DialogKind::FlagNote, cx);
}

/// The cues the cue `id` acts on or goes to, as far as it names any (not all of them, nor those of a bus).
pub fn targets_of(show: &ShowModel, id: CueId) -> Vec<CueId> {
    let Some(cue) = show.cue(id) else {
        return Vec::new();
    };
    let targets = match (&cue.kind, cue.kind.targets()) {
        (CueKind::GoTo(goto), _) => goto.target.into_iter().collect(),
        (_, Some(targets)) => show.view.show.chosen_targets(id, targets),
        _ => Vec::new(),
    };
    targets.into_iter().filter(|&target| show.cue(target).is_some()).collect()
}

/// Selects the cues the cue `id` acts on or goes to and shows the first; the groups around them open.
pub fn jump_to_target(store: &mut Store, id: CueId, cx: &mut Context<Store>) {
    let targets = store.show.as_ref().map(|show| targets_of(show, id)).unwrap_or_default();
    select_cues(store, &targets, cx);
}

/// Selects `ids` and shows the first; the groups around them open.
pub fn select_cues(store: &mut Store, ids: &[CueId], cx: &mut Context<Store>) {
    match ids {
        [] => {}
        [one] => store.show_cue(*one, cx),
        several => {
            for &id in several {
                store.open_around(id, cx);
            }
            select_and_reveal(store, several, cx);
        }
    }
}

/// The cue whose settings linking the selection would take (the selected one), if the selection can be linked: several
/// cues of its type, no groups or scenes, that are not all linked to each other already.
pub fn link_source(store: &Store) -> Option<&Cue> {
    let cues = selected_cues(store);
    let source = cues.iter().copied().find(|cue| Some(cue.id) == store.selection.selected)?;
    if !source.can_link() || cues.len() < 2 {
        return None;
    }
    let kind = source.kind.type_name();
    let together = source.link.is_some() && cues.iter().all(|cue| cue.link == source.link);
    (!together && cues.iter().all(|cue| cue.kind.type_name() == kind)).then_some(source)
}

/// Whether one of the selected cues can be linked to its copy: groups and scene markers cannot.
pub fn can_link(store: &Store) -> bool {
    selected_cues(store).iter().any(|cue| cue.can_link())
}

/// Whether a selected cue is linked (unlinking has something to do).
pub fn any_linked(store: &Store) -> bool {
    selected_cues(store).iter().any(|cue| cue.link.is_some())
}

/// The selected cues take the settings of the link source.
pub fn link(store: &mut Store, cx: &mut Context<Store>) {
    let Some(source) = link_source(store).map(|cue| cue.id) else {
        return;
    };
    let ids = store.selected_outer();
    store.edit(EditOp::LinkCues { source, ids }, |_, _| {}, cx);
}

/// Unlinks the selected cues.
pub fn unlink(store: &mut Store, cx: &mut Context<Store>) {
    let ids = store.selected_outer();
    unlink_cues(store, ids, cx);
}

/// Unlinks the cues `ids`.
pub fn unlink_cues(store: &mut Store, ids: Vec<CueId>, cx: &mut Context<Store>) {
    if !ids.is_empty() {
        store.edit(EditOp::UnlinkCues { ids }, |_, _| {}, cx);
    }
}

/// Writes changed cues as one undo step; `refused` runs if the backend refuses.
pub fn update_cues(
    store: &mut Store,
    cues: Vec<Cue>,
    refused: impl FnOnce(&mut Store, &mut Context<Store>) + 'static,
    cx: &mut Context<Store>,
) {
    store.edit_or(EditOp::UpdateCues { cues }, |_, _| {}, refused, cx);
}

/// Numbers the cues anew by the numbering of the show.
pub fn renumber(store: &mut Store, cx: &mut Context<Store>) {
    store.edit(EditOp::Renumber, |_, _| {}, cx);
}

/// What grouping offers for the selection: a single group is dissolved, anything else grouped; disabled with nothing
/// selected, cues of more than one list, a scene marker among them or groups that would nest too deep
/// ([`jq_show::MAX_GROUP_DEPTH`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grouping {
    pub ungroup: bool,
    pub enabled: bool,
}

pub fn grouping(store: &Store) -> Grouping {
    let picked = selected_cues(store);
    if let [one] = picked.as_slice()
        && one.is_group()
    {
        return Grouping { ungroup: true, enabled: true };
    }
    let ids: Vec<CueId> = picked.iter().map(|cue| cue.id).collect();
    let enabled = store.show.as_ref().is_some_and(|show| show.view.show.can_group(&ids));
    Grouping { ungroup: false, enabled }
}

/// The cues that come out of `groups` when they are dissolved.
fn freed_from(store: &Store, groups: &[CueId]) -> Vec<CueId> {
    let lists = groups.iter().filter_map(|&group| store.show.as_ref()?.view.show.list_of(Some(group)));
    lists.flatten().map(|cue| cue.id).collect()
}

/// Groups the selection or dissolves the single group; what comes out is selected.
pub fn toggle_group(store: &mut Store, cx: &mut Context<Store>) {
    let Grouping { ungroup, enabled } = grouping(store);
    if !enabled {
        return;
    }
    let ids = store.selected_outer();
    if ungroup {
        let freed = freed_from(store, &ids);
        store.edit(EditOp::Ungroup { ids }, move |store, cx| select_and_reveal(store, &freed, cx), cx);
        return;
    }
    let before = list_ids(store);
    store.edit(
        EditOp::Group { ids },
        move |store, cx| {
            let group = added_to_list(&before, store).first().copied();
            if let Some(group) = group {
                store.select(Some(group), cx);
                cx.emit(StoreEvent::Reveal(group, Scroll::Smooth));
            }
        },
        cx,
    );
}

/// What the toolbar's add buttons and menu add (without the ones that pick files or open a dialog).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Add {
    Control(ControlKind),
    Placeholder,
    Live,
    Timecode,
    Wait,
    Group,
    GoTo,
    Scene,
    Osc,
    Midi,
}

/// Adds a cue after the selected one (or at the end), selects it and shows it. A control cue acts on the selected cues
/// if several are, else on the nearest one before it with sound.
pub fn add(store: &mut Store, what: Add, cx: &mut Context<Store>) {
    if let Some(place) = place_after_selection(store) {
        add_at(store, what, place, cx);
    }
}

/// `place` in a group, for what goes only into the main list ([`can_add`]): after the cue of the main list that holds
/// the group.
fn main_place(store: &Store, what: Add, place: Place) -> Place {
    let (Some(group), None) = (place.group, place.board) else {
        return place;
    };
    if can_add(what, place) {
        return place;
    }
    let show = store.show.as_ref();
    match show.and_then(|show| show.position(show.top_of(group)?)) {
        Some(at) => Place::at(at + 1),
        None => place,
    }
}

/// [`add`] at `place`: the cue menu's "Add above" and "Add below", a soundboard cell.
pub fn add_at(store: &mut Store, what: Add, place: Place, cx: &mut Context<Store>) {
    let place = main_place(store, what, place);
    let targets = Some(store.selected_outer()).filter(|marked| marked.len() > 1);
    if let Some(op) = add_op(what, place, targets) {
        add_and_select(store, op, place, cx);
    }
}

/// Where a new cue goes: at `index` (`None`: the end) of the main list, or of the group `group`; or onto the
/// soundboard, or into a trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub index: Option<usize>,
    pub group: Option<CueId>,
    /// On buttons from this cell on, instead of into a list.
    pub board: Option<BoardCell>,
    /// The own cue of the trigger in [`Store::making`], instead of into a list.
    pub trigger: bool,
}

impl Place {
    /// At `index` of the main list.
    pub fn at(index: usize) -> Self {
        Self { index: Some(index), ..Self::default() }
    }

    /// At `index` of the group `group`.
    pub fn in_group(group: CueId, index: usize) -> Self {
        Self { index: Some(index), group: Some(group), ..Self::default() }
    }

    pub fn on_board(cell: BoardCell) -> Self {
        Self { board: Some(cell), ..Self::default() }
    }

    /// The own cue of a trigger ([`crate::own_cues`]).
    pub fn on_trigger() -> Self {
        Self { trigger: true, ..Self::default() }
    }

    /// `op`, which adds cues to a list, so that they come to this place.
    fn op(self, op: EditOp) -> EditOp {
        match self.board {
            Some(BoardCell { page, cell }) => EditOp::Board(BoardOp::Fill { page, cell, op: Box::new(op) }),
            None => op,
        }
    }
}

/// Whether `what` can be added at `place`: scene markers go only into the main list (a group into a group as long as
/// they nest no deeper than [`jq_show::MAX_GROUP_DEPTH`], which the show checks), and a button does not hold a scene
/// marker or a wait, which do nothing on their own. A trigger starts all but a scene marker.
pub fn can_add(what: Add, place: Place) -> bool {
    match what {
        Add::Scene => place.group.is_none() && place.board.is_none() && !place.trigger,
        Add::Wait => place.board.is_none(),
        _ => true,
    }
}

/// Whether `what` added at `place` keeps groups within [`jq_show::MAX_GROUP_DEPTH`]: a group in a group needs room
/// for one level more. The add menus disable what doesn't fit.
pub fn fits(store: &Store, what: Add, place: Place) -> bool {
    let group = Cue::new(CueKind::Group(jq_show::GroupCue::default()));
    what != Add::Group || store.show.as_ref().is_none_or(|show| show.view.show.fits_in(place.group, [&group]))
}

/// The edit that adds `what` at `place`; `None` where it can't be ([`can_add`]). `targets`: the cues a control cue acts
/// on (in the main list only).
pub fn add_op(what: Add, place: Place, targets: Option<Vec<CueId>>) -> Option<EditOp> {
    if !can_add(what, place) {
        return None;
    }
    let Place { index, group, .. } = place;
    Some(place.op(match what {
        Add::Control(kind) => {
            EditOp::AddControl { kind, index, targets: targets.filter(|_| group.is_none()), group }
        }
        Add::Placeholder => EditOp::AddPlaceholder { index, group },
        Add::Live => EditOp::AddLive { index, group },
        Add::Timecode => EditOp::AddTimecode { index, group },
        Add::Wait => EditOp::AddWait { index, group },
        Add::Group => EditOp::AddGroup { index, group },
        Add::Scene => EditOp::AddScene { index },
        Add::GoTo => EditOp::AddGoto { index, group },
        Add::Osc => EditOp::AddOsc { index, group },
        Add::Midi => EditOp::AddMidi { index, group },
    }))
}

/// The ids of the cues where `place` is: the main list's, a group's or the soundboard buttons' own.
fn ids_of(store: &Store, place: Place) -> Vec<CueId> {
    let Some(show) = store.show.as_ref() else {
        return Vec::new();
    };
    if place.board.is_some() {
        return show.view.show.board_cues().map(|cue| cue.id).collect();
    }
    show.view.show.list_of(place.group).unwrap_or_default().iter().map(|cue| cue.id).collect()
}

/// What finds the first cue an edit has added at `place`, made before the edit is sent and called once its show has
/// arrived.
fn new_cue_at(store: &Store, place: Place) -> impl FnOnce(&Store) -> Option<CueId> + use<> {
    let before = ids_of(store, place);
    move |store| ids_of(store, place).into_iter().find(|id| !before.contains(id))
}

/// What an add button or menu entry adds: a cue at once, or sound or playlist cues of files picked first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adding {
    Cue(Add),
    Files(Files),
}

/// Adds a cue at `place`, leaving the selection as it is; the task ends with the new cue's id once the show has it,
/// `None` if nothing was added (cancelled, refused). Sound and playlist cues pick their files first.
pub fn add_cue(
    store: &Entity<Store>,
    what: Adding,
    place: Place,
    window: &Window,
    cx: &mut App,
) -> Task<Option<CueId>> {
    let files = match what {
        // Sent at once: nothing to pick first.
        Adding::Cue(add) => {
            let Some(op) = add_op(add, place, None) else {
                return Task::ready(None);
            };
            let added = store.update(cx, |store, cx| add_into(store, op, place, cx));
            return cx.spawn(async move |_| added.await);
        }
        Adding::Files(files) => files,
    };
    let picked = pick_files(store, files, place, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        let op = picked.await?;
        store.update(cx, |store, cx| add_into(store, op, place, cx)).await
    })
}

/// Opens the library dialog to add a cue after the selection.
pub fn open_library(store: &mut Store, cx: &mut Context<Store>) {
    if let Some(place) = place_after_selection(store) {
        open_library_at(store, place, cx);
    }
}

/// Opens the library dialog to add a cue at `place`.
pub fn open_library_at(store: &mut Store, place: Place, cx: &mut Context<Store>) {
    store.open_dialog(DialogKind::Library(place), cx);
}

/// Opens the dialog to save cue `id` as a preset of one of the operator's own libraries, where the cue can become one
/// ([`crate::preset_draft::can_save_as_preset`]).
pub fn save_preset_from(store: &mut Store, id: CueId, cx: &mut Context<Store>) {
    let can = store.show.as_ref().is_some_and(|show| crate::preset_draft::can_save_as_preset(show.cue(id)));
    if can {
        store.open_dialog(DialogKind::SavePreset(id), cx);
    }
}

/// Adds a cue from a library preset with `params` at `place`, selects it and scrolls it into view; `done` runs once the
/// show has it (`true`) or the edit was refused (`false`, shown as an error notice).
pub fn add_preset(
    store: &mut Store,
    key: jq_backend::library::PresetKey,
    params: crate::library::Values,
    place: Place,
    done: impl FnOnce(bool, &mut App) + 'static,
    cx: &mut Context<Store>,
) {
    let Place { index, group, .. } = place;
    if place.trigger {
        let op = EditOp::AddPreset { library: key.library, preset: key.preset, params, index, group };
        if let Some(making) = store.making.clone() {
            crate::own_cues::open_after(&cx.entity(), making, Some(op), done, cx);
        }
        return;
    }
    let new_cue = new_cue_at(store, place);
    let done = std::rc::Rc::new(std::cell::RefCell::new(Some(done)));
    let refused = done.clone();
    let op = place.op(EditOp::AddPreset { library: key.library, preset: key.preset, params, index, group });
    store.edit_or(
        op,
        move |store, cx| {
            if let Some(id) = new_cue(store) {
                store.show_cue(id, cx);
            }
            if let Some(done) = done.borrow_mut().take() {
                done(true, cx);
            }
        },
        move |_, cx| {
            if let Some(done) = refused.borrow_mut().take() {
                done(false, cx);
            }
        },
        cx,
    );
}

/// Sends `op`, which adds cues at `place`; the first new cue's id once the show has it.
fn add_into(
    store: &mut Store,
    op: EditOp,
    place: Place,
    cx: &mut Context<Store>,
) -> impl Future<Output = Option<CueId>> + use<> {
    add_into_then(store, op, place, |_| {}, cx)
}

/// [`add_into`] that runs `shown` in the update that shows the new cues (not if the edit is refused).
fn add_into_then<F: FnOnce(&mut App) + 'static>(
    store: &mut Store,
    op: EditOp,
    place: Place,
    shown: F,
    cx: &mut Context<Store>,
) -> impl Future<Output = Option<CueId>> + use<F> {
    let (sender, added) = async_channel::bounded(1);
    // Taken now (after the file picker, which can take long): the show may have changed meanwhile.
    let new_cue = new_cue_at(store, place);
    store.edit(
        op,
        move |store, cx| {
            shown(cx);
            let _ = sender.try_send(new_cue(store));
        },
        cx,
    );
    async move { added.recv().await.ok().flatten() }
}

/// Where the selected cue is in the list: the group holding it (`None`: the main list) and its index there. Only for a
/// cue of the main list or one of its groups.
fn selected_place(store: &Store) -> Option<(Option<CueId>, usize)> {
    let show = store.show.as_ref()?;
    let id = store.selection.selected.filter(|&id| show.top_of(id).is_some())?;
    show.view.show.place_of(id)
}

/// `index` of the main list or of the group `group`.
pub fn place_in(group: Option<CueId>, index: usize) -> Place {
    match group {
        Some(group) => Place::in_group(group, index),
        None => Place::at(index),
    }
}

/// Where new cues go: after the selected cue in its list (a group's too), else at the end of the main list; `None`
/// without a show.
pub fn place_after_selection(store: &Store) -> Option<Place> {
    place_by_selection(store, 1)
}

/// Where new cues go: before the selected cue in its list (a group's too), else at the end of the main list; `None`
/// without a show.
pub fn place_before_selection(store: &Store) -> Option<Place> {
    place_by_selection(store, 0)
}

/// `offset` past the selected cue in its list, else at the end of the main list.
fn place_by_selection(store: &Store, offset: usize) -> Option<Place> {
    let show = store.show.as_ref()?;
    Some(match selected_place(store) {
        Some((group, at)) => place_in(group, at + offset),
        None => Place::at(show.cues().len()),
    })
}

/// Sends an edit that adds cues at `place` and selects and shows the first new one.
pub fn add_and_select(store: &mut Store, op: EditOp, place: Place, cx: &mut Context<Store>) {
    let new_cue = new_cue_at(store, place);
    store.edit(
        op,
        move |store, cx| {
            if let Some(new) = new_cue(store) {
                store.show_cue(new, cx);
            }
        },
        cx,
    );
}

/// Which cues of files [`add_files`] adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Files {
    /// A sound cue per file.
    Sounds,
    /// One playlist with all of them.
    Playlist,
}

/// Lets the operator pick audio files: the edit that adds cues of them at `place`, taken before the picker opens;
/// `None` if cancelled. A trigger starts one sound.
pub fn pick_files(
    store: &Entity<Store>,
    files: Files,
    place: Place,
    window: &Window,
    cx: &mut App,
) -> Task<Option<EditOp>> {
    let several = !place.trigger || files == Files::Playlist;
    let picked = pick_audio(store, several, window, cx);
    cx.spawn(async move |_| {
        let picked = picked.await?;
        Some(files_op(files, picked.paths, picked.import, place))
    })
}

/// Picks audio files and adds a sound cue for each, or one playlist, after the selection; the first new cue is selected
/// and shown.
pub fn add_files(store: &Entity<Store>, files: Files, window: &Window, cx: &mut App) {
    if let Some(place) = place_after_selection(store.read(cx)) {
        add_files_at(store, files, place, window, cx);
    }
}

/// The edit that adds cues of `files` at `place`.
fn files_op(files: Files, paths: Vec<PathBuf>, import: Import, place: Place) -> EditOp {
    let Place { index, group, .. } = place;
    place.op(match files {
        Files::Sounds => EditOp::AddSounds { paths, index, import, group },
        Files::Playlist => EditOp::AddPlaylist { paths, index, import, group },
    })
}

/// [`add_files`] at `place`.
pub fn add_files_at(store: &Entity<Store>, files: Files, place: Place, window: &Window, cx: &mut App) {
    let picked = pick_files(store, files, place, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        if let Some(op) = picked.await {
            store.update(cx, |store, cx| add_and_select(store, op, place, cx));
        }
    })
    .detach();
}

/// Adds a sound cue for each audio file dropped onto a list at `place`: the others are left out with a warning; files
/// outside the media folder are offered to be copied in, as picked ones are. Dropped onto the main list, the first new
/// cue is selected and shown, as on the soundboard; the task ends with its id (`None`: nothing added).
pub fn add_dropped_audio(
    store: &Entity<Store>,
    paths: Vec<PathBuf>,
    place: Place,
    shown: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) -> Task<Option<CueId>> {
    let (audio, skipped): (Vec<PathBuf>, Vec<PathBuf>) =
        paths.into_iter().partition(|path| is_audio_file(path));
    if !skipped.is_empty() {
        let count = skipped.len().to_string();
        store.update(cx, |store, cx| store.warn_with("media.drop_skipped", vec![("count", count)], cx));
    }
    if audio.is_empty() {
        return Task::ready(None);
    }
    let store = store.clone();
    cx.spawn(async move |cx| {
        let picked = import_audio(&store, audio, cx).await?;
        let op = files_op(Files::Sounds, picked.paths, picked.import, place);
        let added = store.update(cx, |store, cx| add_into_then(store, op, place, shown, cx)).await?;
        if place.group.is_none() {
            store.update(cx, |store, cx| store.show_cue(added, cx));
        }
        Some(added)
    })
}

/// The number a cue added at `at` to the main list or `group` gets (`place`: [`jq_show::new_numbers`], with the
/// numbers in use taken).
pub fn new_number(show: &ShowModel, group: Option<CueId>, at: usize) -> Option<String> {
    let (list, prefix) = show.view.show.numbered_list(group)?;
    let all = show.all_cues();
    let mut taken: HashSet<&str> = all.iter().map(|cue| cue.number.as_str()).collect();
    taken.insert("");
    jq_show::new_numbers(list, &prefix, at, 1, &taken, show.view.show.numbering).pop()
}

/// Picks files and adds them to a playlist cue, before the item `index` or at the end.
pub fn add_to_playlist(
    store: &Entity<Store>,
    id: CueId,
    index: Option<usize>,
    window: &Window,
    cx: &mut App,
) {
    let picked = pick_audio(store, true, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        if let Some(picked) = picked.await {
            let op = EditOp::AddToPlaylist { id, paths: picked.paths, index, import: picked.import };
            store.update(cx, |store, cx| store.edit(op, |_, _| {}, cx));
        }
    })
    .detach();
}

/// Whether a sound cue given the file `path` takes its name as title without asking: a placeholder with no title
/// or its default one (in any language).
fn retitles_by_itself(cue: &Cue) -> bool {
    cue.is_placeholder()
        && (cue.title.is_empty()
            || Lang::ALL.iter().any(|&lang| translate_in(lang, "cue.placeholder_title", &[]) == cue.title))
}

/// Another file for this sound cue only (other cues using the old file keep it); asks whether the title follows. A
/// placeholder's default title follows without asking.
pub fn replace_sound_file(store: &Entity<Store>, cue: &Cue, window: &Window, cx: &mut App) {
    if !matches!(cue.kind, CueKind::Sound(_)) {
        return;
    }
    let (id, title, by_itself) = (cue.id, cue.title.clone(), retitles_by_itself(cue));
    let picked = pick_audio(store, false, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        let Some(picked) = picked.await else {
            return;
        };
        let Some(path) = picked.paths.into_iter().next() else {
            return;
        };
        let name = title_of(&path);
        let mut retitle = by_itself;
        if !retitle && name != title {
            let question = Ask {
                title: t!("commands.retitle_title"),
                text: t!("commands.retitle_text", title = title, name = name),
                answers: vec![
                    Answer::new(t!("common.cancel")),
                    Answer::focused(t!("commands.keep_title")),
                    Answer::new(t!("commands.take_name")),
                ],
                escape: Some(0),
            };
            match store.update(cx, |store, cx| store.ask(question, cx)).await {
                Some(1) => {}
                Some(2) => retitle = true,
                _ => return,
            }
        }
        let op = EditOp::SetFile { id, path, item: None, retitle, import: picked.import };
        store.update(cx, |store, cx| store.edit(op, |_, _| {}, cx));
    })
    .detach();
}

/// Another file for item `item` of a playlist (other cues using the old file keep it).
pub fn replace_playlist_file(store: &Entity<Store>, id: CueId, item: usize, window: &Window, cx: &mut App) {
    let picked = pick_audio(store, false, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        let Some(picked) = picked.await else {
            return;
        };
        let Some(path) = picked.paths.into_iter().next() else {
            return;
        };
        let op = EditOp::SetFile { id, path, item: Some(item), retitle: false, import: picked.import };
        store.update(cx, |store, cx| store.edit(op, |_, _| {}, cx));
    })
    .detach();
}

/// Selects every cue of the main list.
pub fn select_every_cue(store: &mut Store, cx: &mut Context<Store>) {
    let ids: Vec<CueId> =
        store.show.as_ref().map_or_else(Vec::new, |show| show.cues().iter().map(|cue| cue.id).collect());
    store.select_all(&ids, cx);
}

/// Undo and redo of the show's history.
pub fn undo(store: &mut Store, redo: bool, cx: &mut Context<Store>) {
    store.edit(if redo { EditOp::Redo } else { EditOp::Undo }, |_, _| {}, cx);
}

#[cfg(test)]
mod tests {
    use jq_core::Action;
    use jq_core::keys::ControlAction;
    use jq_show::{GroupCue, WaitCue};

    use super::*;

    fn wait() -> Cue {
        Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))
    }

    /// A store on `cues` and the requests it sends.
    fn store_of(
        cues: Vec<Cue>,
        cx: &mut gpui_kit::TestAppContext,
    ) -> (Entity<Store>, std::sync::mpsc::Receiver<jq_backend::backend::Request>) {
        let mut view = crate::model::View::default();
        view.show.cues = cues;
        crate::testing::store_of(view, cx)
    }

    /// Arming sends only the cues it changes: where they differ, the disarmed ones are armed. Scene
    /// markers are never disarmed.
    #[gpui_kit::test]
    fn arming_takes_the_selected_cues(cx: &mut gpui_kit::TestAppContext) {
        let scene = Cue::new(CueKind::Scene(Default::default()));
        let off = Cue { disarmed: true, ..wait() };
        let cues = vec![wait(), off, scene];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let (store, rx) = store_of(cues, cx);
        let mut run = |ids: &[CueId], command: fn(&mut Store, &mut Context<Store>)| {
            store.update(cx, |store, cx| {
                store.select_all(ids, cx);
                command(store, cx);
            });
            let sent = rx.try_iter().filter_map(|request| match request {
                jq_backend::backend::Request::Edit(op, _) => match *op {
                    EditOp::UpdateCues { cues } => Some(cues),
                    _ => None,
                },
                _ => None,
            });
            sent.flatten().map(|cue| (cue.id, cue.disarmed)).collect::<Vec<_>>()
        };
        assert_eq!(run(&ids, toggle_armed), [(ids[1], false)]);
        assert_eq!(run(&ids[..1], toggle_armed), [(ids[0], true)]);
        assert_eq!(run(&ids[1..], toggle_armed), [(ids[1], false)]);
        assert_eq!(run(&ids[2..], toggle_armed), [], "a scene marker");
    }

    /// A group selected with a cue inside it counts as the group: for arming, grouping and duplicating, which takes all
    /// selected cues.
    #[gpui_kit::test]
    fn a_group_and_its_cues_are_the_group(cx: &mut gpui_kit::TestAppContext) {
        let inner = wait();
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner.clone()], ..Default::default() }));
        let single = wait();
        let (store, rx) = store_of(vec![group.clone(), single.clone()], cx);
        let ops: Vec<EditOp> = store.update(cx, |store, cx| {
            store.select_all(&[group.id, inner.id, single.id], cx);
            assert_eq!(grouping(store), Grouping { ungroup: false, enabled: true });
            toggle_armed(store, cx);
            toggle_group(store, cx);
            duplicate(store, false, cx);
            store.select_all(&[group.id, inner.id], cx);
            assert!(grouping(store).ungroup);
            let edits = rx.try_iter().filter_map(|request| match request {
                jq_backend::backend::Request::Edit(op, _) => Some(*op),
                _ => None,
            });
            edits.collect()
        });
        let both = [group.id, single.id];
        assert!(matches!(&ops[0], EditOp::UpdateCues { cues } if cues.iter().map(|cue| cue.id).eq(both)));
        assert!(matches!(&ops[1], EditOp::Group { ids } if *ids == both));
        assert!(matches!(
            &ops[2],
            EditOp::DuplicateInto { ids, group: None, index: 2, linked: false } if *ids == both
        ));
    }

    /// The playhead goes to the selected cue; for one in a group the runner takes the group of the main list.
    #[gpui_kit::test]
    fn the_playhead_goes_to_the_selected_cue(cx: &mut gpui_kit::TestAppContext) {
        let inner = wait();
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner.clone()], ..Default::default() }));
        let single = wait();
        let (store, rx) = store_of(vec![group.clone(), single.clone()], cx);
        for (selected, head) in [(single.id, single.id), (inner.id, inner.id)] {
            store.update(cx, |store, cx| {
                store.select_all(&[selected], cx);
                store.act_on_selected(ControlAction::PlayheadToSelected, cx);
            });
            let sent: Vec<_> = rx
                .try_iter()
                .filter_map(|request| match request {
                    jq_backend::backend::Request::Action(action) => Some(action),
                    _ => None,
                })
                .collect();
            assert_eq!(sent, [Action::SetPlayhead(head)]);
        }
    }

    /// The flag key flags the selected cues, or takes the flags off if all have one. Pressed twice they are flagged
    /// with the notes they had, in one run, and the note is asked for, without a flag going meanwhile; a later press
    /// toggles again.
    #[gpui_kit::test]
    fn the_flag_key_pressed_twice_asks_for_the_note(cx: &mut gpui_kit::TestAppContext) {
        use jq_backend::backend::Request;
        let noted = Cue { flag: Some("too loud".into()), ..wait() };
        let cues = vec![wait(), noted.clone(), Cue { id: CueId::new(), ..noted }];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let (store, rx) = store_of(cues, cx);
        // The flags sent; the requests are dropped at once, as the tasks that wait for their answers run here.
        let (sent, flags) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for request in rx {
                if let Request::EditInRun(op, _, _reply) = request
                    && let EditOp::SetFlags { flags } = *op
                {
                    sent.send(flags).unwrap();
                }
            }
        });
        // The flags sent and the notes asked for.
        let press = |ids: &[CueId], times: usize, cx: &mut gpui_kit::TestAppContext| {
            let noting = store.update(cx, |store, cx| {
                store.select_all(ids, cx);
                (0..times).for_each(|_| press_flag(store, cx));
                store.noting.take()
            });
            cx.executor().advance_clock(DOUBLE_PRESS * 2);
            cx.run_until_parked();
            (flags.try_iter().collect::<Vec<Flags>>(), noting.map(|noting| noting.flags))
        };
        let flagged = vec![(ids[0], Some(String::new())), (ids[1], Some("too loud".into()))];
        let both = &ids[..2];
        assert_eq!(press(both, 1, cx), (vec![flagged.clone()], None));
        assert_eq!(press(both, 1, cx), (vec![flagged.clone()], None), "too late for a second press");
        assert_eq!(press(both, 2, cx), (vec![flagged.clone()], Some(flagged.clone())));
        let off = |id: CueId| vec![(id, None)];
        assert_eq!(press(&ids[1..2], 1, cx), (vec![off(ids[1])], None));
        assert_eq!(press(&ids[1..2], 2, cx), (Vec::new(), Some(flagged[1..].to_vec())), "the flag stays");
        assert_eq!(press(&[], 2, cx), (Vec::new(), None));
        // A second press after the flag went brings it back.
        store.update(cx, |store, cx| {
            store.select_all(&ids[1..2], cx);
            press_flag(store, cx);
        });
        cx.executor().advance_clock(REMOVE_DELAY);
        cx.run_until_parked();
        let again = press(&ids[1..2], 1, cx);
        assert_eq!(again, (vec![off(ids[1]), flagged[1..].to_vec()], Some(flagged[1..].to_vec())));
        // Another cue's press in between: both lose their flags.
        store.update(cx, |store, cx| {
            store.select_all(&ids[1..2], cx);
            press_flag(store, cx);
        });
        let (sent, noting) = press(&ids[2..], 1, cx);
        assert!(sent.len() == 2 && ids[1..].iter().all(|&id| sent.contains(&off(id))), "{sent:?}");
        assert_eq!(noting, None);
    }

    /// Jumping to a cue's targets selects them, the groups around them open; a cue without any does nothing.
    #[gpui_kit::test]
    fn jumping_to_targets_selects_them(cx: &mut gpui_kit::TestAppContext) {
        let (inner, last) = (wait(), wait());
        let group = Cue::new(CueKind::Group(GroupCue { cues: vec![inner.clone()], ..GroupCue::default() }));
        let mut goto = Cue::new(CueKind::GoTo(Default::default()));
        let CueKind::GoTo(content) = &mut goto.kind else { unreachable!() };
        content.target = Some(inner.id);
        let (from, around) = (goto.id, group.id);
        let (store, _rx) = store_of(vec![goto, group, last.clone()], cx);
        store.update(cx, |store, cx| {
            jump_to_target(store, last.id, cx);
            assert_eq!(store.selection.selected, None);
            jump_to_target(store, from, cx);
            assert_eq!(store.selection.selected, Some(inner.id));
            assert!(store.is_open(around));
            store.open_all(false, cx);
            assert!(!store.is_open(around));
            store.open_all(true, cx);
            assert!(store.is_open(around));
        });
    }

    /// The number shown for a cue about to be added (a dropped file, the group dialog) reads as the show says.
    #[test]
    fn a_new_number_follows_the_shows_numbering() {
        let numbered = |number: &str| Cue { number: number.into(), ..wait() };
        let mut group = numbered("1");
        group.kind =
            CueKind::Group(GroupCue { cues: vec![numbered("1.9"), numbered("1.10")], ..GroupCue::default() });
        let id = group.id;
        let show = |numbering| {
            let mut view = crate::model::View::default();
            view.show.cues = vec![group.clone(), numbered("2"), numbered("3")];
            view.show.numbering = numbering;
            ShowModel::new(view)
        };
        let decimal = show(jq_show::Numbering::Decimal);
        assert_eq!(new_number(&decimal, None, 2).as_deref(), Some("2.5"));
        assert_eq!(
            new_number(&decimal, Some(id), 1).as_deref(),
            Some("1.9.5"),
            "in group 1: between 9 and 10"
        );
        let parts = show(jq_show::Numbering::Parts);
        assert_eq!(new_number(&parts, None, 2).as_deref(), Some("2.1"));
        assert_eq!(new_number(&parts, Some(id), 1).as_deref(), Some("1.9.1"));
    }

    #[test]
    fn a_placeholder_takes_the_file_name_without_asking() {
        let mut placeholder = Cue::new(CueKind::Sound(jq_show::SoundCue::placeholder()));
        assert!(retitles_by_itself(&placeholder));
        placeholder.title = translate_in(Lang::De, "cue.placeholder_title", &[]);
        assert!(retitles_by_itself(&placeholder), "its default title in any language");
        placeholder.title = "Thunder".into();
        assert!(!retitles_by_itself(&placeholder));
        let sound = Cue::new(CueKind::Sound(jq_show::SoundCue::new("a.wav")));
        assert!(!retitles_by_itself(&sound));
    }
}
