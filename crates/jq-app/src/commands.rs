//! What the operator does to the cue list, shared by the toolbar and the keys (`app/src/lib/commands.ts`): one
//! function per command, so a button and its shortcut do the same, the selection afterwards included. Each sends
//! an edit through [`Store::edit`] and, where the web UI does, selects what came out once its view has arrived.
//! Sound and playlist cues (adding, another file, more items) pick their files first ([`crate::media::pick_audio`]).

use std::collections::HashSet;
use std::path::PathBuf;

use gpui_kit::{App, Context, Entity, Task, Window};
use jq_backend::session::EditOp;
use jq_i18n::Lang;
use jq_show::{ControlKind, Cue, CueId, CueKind};

use crate::cue::is_placeholder;
use crate::dialogs::question::{Answer, Ask};
use crate::i18n::{t, translate_in};
use crate::media::{import_audio, is_audio_file, pick_audio};
use crate::model::ShowModel;
use crate::store::{Scroll, Store, StoreEvent};

/// The cues of `list` whose ids are not in `before`.
fn added(before: &HashSet<CueId>, list: &[Cue]) -> Vec<CueId> {
    list.iter().map(|cue| cue.id).filter(|id| !before.contains(id)).collect()
}

fn main_ids(store: &Store) -> HashSet<CueId> {
    store.show.as_ref().map_or_else(HashSet::new, |show| show.cues().iter().map(|cue| cue.id).collect())
}

/// Selects `ids` and shows the first.
fn select_and_reveal(store: &mut Store, ids: &[CueId], cx: &mut Context<Store>) {
    store.select_all(ids, cx);
    if let Some(&first) = ids.first() {
        cx.emit(StoreEvent::Reveal(first, Scroll::Smooth));
    }
}

/// Copies the selection onto the backend's clipboard (`copyCues`).
pub fn copy(store: &mut Store, cx: &mut Context<Store>) {
    let ids = store.selected();
    if !ids.is_empty() {
        store.edit(EditOp::Copy { ids }, |_, _| {}, cx);
    }
}

/// Cuts (`cut`) or deletes the selection; the cue taking the first one's place is selected (`removeCues`).
pub fn remove(store: &mut Store, cut: bool, cx: &mut Context<Store>) {
    let ids = store.selected();
    let Some(&first) = ids.first() else {
        return;
    };
    let at = store.show.as_ref().and_then(|show| show.position(first));
    let op = if cut { EditOp::Cut { ids } } else { EditOp::Delete { ids } };
    store.edit(
        op,
        move |store, cx| {
            let Some(at) = at else {
                return;
            };
            let next = store.show.as_ref().and_then(|show| {
                let cues = show.cues();
                cues.get(at.min(cues.len().saturating_sub(1))).map(|cue| cue.id)
            });
            store.select(next, cx);
        },
        cx,
    );
}

/// Pastes after the last selected cue (or at the end) and selects what was pasted; `linked` makes the copies
/// instances of their originals (`pasteCues`).
pub fn paste(store: &mut Store, linked: bool, cx: &mut Context<Store>) {
    let after = store.selected().last().copied();
    paste_and_select(store, EditOp::Paste { after, linked }, cx);
}

/// Replaces the selected cues with the clipboard; `swap` puts the replaced ones on the clipboard
/// (`pasteOverCues`).
pub fn paste_over(store: &mut Store, swap: bool, cx: &mut Context<Store>) {
    let ids = store.selected();
    if !ids.is_empty() {
        paste_and_select(store, EditOp::PasteReplace { ids, swap }, cx);
    }
}

fn paste_and_select(store: &mut Store, op: EditOp, cx: &mut Context<Store>) {
    let before = main_ids(store);
    store.edit(
        op,
        move |store, cx| {
            let pasted = store.show.as_ref().map_or_else(Vec::new, |show| added(&before, show.cues()));
            select_and_reveal(store, &pasted, cx);
        },
        cx,
    );
}

/// The cue right after `id` in its list, also inside groups (`cueAfter`): where a duplicate puts its copy.
fn cue_after(list: &[Cue], id: CueId) -> Option<CueId> {
    if let Some(at) = list.iter().position(|cue| cue.id == id) {
        return list.get(at + 1).map(|cue| cue.id);
    }
    list.iter().find_map(|cue| match &cue.kind {
        CueKind::Group(group) => cue_after(&group.cues, id),
        _ => None,
    })
}

/// Duplicates the selected cue; `linked`: the copy is an instance of it. A copy in the main list is selected
/// (`duplicateCue`).
pub fn duplicate(store: &mut Store, linked: bool, cx: &mut Context<Store>) {
    let Some(id) = store.selection.selected else {
        return;
    };
    let in_main = store.show.as_ref().is_some_and(|show| show.position(id).is_some());
    store.edit(
        EditOp::Duplicate { id, linked },
        move |store, cx| {
            let copy = store.show.as_ref().and_then(|show| cue_after(show.cues(), id));
            if let (Some(copy), true) = (copy, in_main) {
                store.select(Some(copy), cx);
                cx.emit(StoreEvent::Reveal(copy, Scroll::Smooth));
            }
        },
        cx,
    );
}

/// Duplicates the cue `id` inside its list, leaving the selection as it is (`duplicateCue` of a group's cue): the
/// copy's id once the show has it, `None` if refused.
pub fn duplicate_cue(
    store: &mut Store,
    id: CueId,
    cx: &mut Context<Store>,
) -> impl Future<Output = Option<CueId>> + use<> {
    let (sender, copied) = async_channel::bounded(1);
    store.edit(
        EditOp::Duplicate { id, linked: false },
        move |store, _| {
            let _ = sender.try_send(store.show.as_ref().and_then(|show| cue_after(show.cues(), id)));
        },
        cx,
    );
    async move { copied.recv().await.ok().flatten() }
}

/// The selected cues of every list (groups' included), in show order.
fn selected_cues(store: &Store) -> Vec<&Cue> {
    let Some(show) = store.show.as_ref() else {
        return Vec::new();
    };
    show.all_cues().into_iter().filter(|cue| store.selection.contains(cue.id)).collect()
}

/// The cue whose settings linking the selection would take (the selected one), if the selection can be linked:
/// several cues of its type, no groups or scenes (`linkSource`).
pub fn link_source(store: &Store) -> Option<&Cue> {
    let cues = selected_cues(store);
    let source = cues.iter().copied().find(|cue| Some(cue.id) == store.selection.selected)?;
    if matches!(source.kind, CueKind::Group(_) | CueKind::Scene(_)) || cues.len() < 2 {
        return None;
    }
    let kind = source.kind.type_name();
    cues.iter().all(|cue| cue.kind.type_name() == kind).then_some(source)
}

/// Whether the selected cue can be linked (`canLink`): groups and scene markers cannot.
pub fn can_link(store: &Store) -> bool {
    let selected = store.selection.selected.and_then(|id| store.show.as_ref()?.cue(id));
    selected.is_some_and(|cue| !matches!(cue.kind, CueKind::Group(_) | CueKind::Scene(_)))
}

/// Whether a selected cue is linked (unlinking has something to do).
pub fn any_linked(store: &Store) -> bool {
    selected_cues(store).iter().any(|cue| cue.link.is_some())
}

/// The selected cues take the settings of the link source (`linkCues`).
pub fn link(store: &mut Store, cx: &mut Context<Store>) {
    let Some(source) = link_source(store).map(|cue| cue.id) else {
        return;
    };
    let ids = store.selected();
    store.edit(EditOp::LinkCues { source, ids }, |_, _| {}, cx);
}

/// `unlinkCues()`: the selected cues.
pub fn unlink(store: &mut Store, cx: &mut Context<Store>) {
    let ids = store.selected();
    unlink_cues(store, ids, cx);
}

/// `unlinkCues(ids)`.
pub fn unlink_cues(store: &mut Store, ids: Vec<CueId>, cx: &mut Context<Store>) {
    if !ids.is_empty() {
        store.edit(EditOp::UnlinkCues { ids }, |_, _| {}, cx);
    }
}

/// Writes changed cues as one undo step (`edit({ op: 'update_cues' })`); `refused` runs if the backend refuses.
pub fn update_cues(
    store: &mut Store,
    cues: Vec<Cue>,
    refused: impl FnOnce(&mut Store, &mut Context<Store>) + 'static,
    cx: &mut Context<Store>,
) {
    store.edit_or(EditOp::UpdateCues { cues }, |_, _| {}, refused, cx);
}

/// `renumber`.
pub fn renumber(store: &mut Store, cx: &mut Context<Store>) {
    store.edit(EditOp::Renumber, |_, _| {}, cx);
}

/// What grouping offers for the selection (`groupAction`): a single group is dissolved, anything else grouped;
/// disabled with nothing selected or a scene marker or group among several.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grouping {
    pub ungroup: bool,
    pub enabled: bool,
}

pub fn grouping(store: &Store) -> Grouping {
    let picked = selected_cues(store);
    if let [one] = picked.as_slice()
        && matches!(one.kind, CueKind::Group(_))
    {
        return Grouping { ungroup: true, enabled: true };
    }
    let enabled = !picked.is_empty()
        && picked.iter().all(|cue| !matches!(cue.kind, CueKind::Group(_) | CueKind::Scene(_)));
    Grouping { ungroup: false, enabled }
}

/// Groups the selection or dissolves the single group; what comes out is selected (`toggleGroup`).
pub fn toggle_group(store: &mut Store, cx: &mut Context<Store>) {
    let Grouping { ungroup, enabled } = grouping(store);
    if !enabled {
        return;
    }
    let ids = store.selected();
    if ungroup {
        let groups: Vec<&Cue> = store.show.as_ref().map_or_else(Vec::new, |show| {
            show.cues()
                .iter()
                .filter(|cue| ids.contains(&cue.id) && matches!(cue.kind, CueKind::Group(_)))
                .collect()
        });
        let freed: Vec<CueId> = groups
            .iter()
            .flat_map(|group| match &group.kind {
                CueKind::Group(inner) => inner.cues.iter().map(|cue| cue.id).collect(),
                _ => Vec::new(),
            })
            .collect();
        let ids = groups.iter().map(|group| group.id).collect();
        store.edit(EditOp::Ungroup { ids }, move |store, cx| select_and_reveal(store, &freed, cx), cx);
        return;
    }
    let before = main_ids(store);
    store.edit(
        EditOp::Group { ids },
        move |store, cx| {
            let group = store.show.as_ref().and_then(|show| added(&before, show.cues()).first().copied());
            if let Some(group) = group {
                store.select(Some(group), cx);
                cx.emit(StoreEvent::Reveal(group, Scroll::Smooth));
            }
        },
        cx,
    );
}

/// What the toolbar's add buttons and menu add (`AddItem` without the ones that pick files or open a dialog).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Add {
    Control(ControlKind),
    Placeholder,
    Wait,
    Group,
    GoTo,
    Scene,
    Osc,
    Midi,
}

/// Adds a cue after the selected one (or at the end), selects it and shows it (`addCueAndSelect`). A control cue
/// acts on the selected cues if several are, else on the entry before it.
pub fn add(store: &mut Store, what: Add, cx: &mut Context<Store>) {
    if let Some(index) = place_after_selection(store) {
        add_at(store, what, index, cx);
    }
}

/// [`add`] at `index` of the main list (`None`: the end): the cue menu's "Add above" and "Add below".
pub fn add_at(store: &mut Store, what: Add, index: Option<usize>, cx: &mut Context<Store>) {
    let targets = Some(store.selected()).filter(|marked| marked.len() > 1);
    if let Some(op) = add_op(what, Place { index, group: None }, targets) {
        add_and_select(store, op, cx);
    }
}

/// Where a new cue goes (`Place`): at `index` (`None`: the end) of the main list, or of the group `group`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub index: Option<usize>,
    pub group: Option<CueId>,
}

/// The edit that adds `what` at `place` (`addOp`); `None` for a group or scene marker inside a group. `targets`: the
/// cues a control cue acts on (in the main list only).
pub fn add_op(what: Add, place: Place, targets: Option<Vec<CueId>>) -> Option<EditOp> {
    let Place { index, group } = place;
    Some(match what {
        Add::Control(kind) => {
            EditOp::AddControl { kind, index, targets: targets.filter(|_| group.is_none()), group }
        }
        Add::Placeholder => EditOp::AddPlaceholder { index, group },
        Add::Wait => EditOp::AddWait { index, group },
        Add::Group if group.is_none() => EditOp::AddGroup { index },
        Add::Scene if group.is_none() => EditOp::AddScene { index },
        Add::Group | Add::Scene => return None,
        Add::GoTo => EditOp::AddGoto { index, group },
        Add::Osc => EditOp::AddOsc { index, group },
        Add::Midi => EditOp::AddMidi { index, group },
    })
}

/// Group and scene markers go only into the main list (`mainListOnly`).
pub fn main_list_only(what: Add) -> bool {
    matches!(what, Add::Group | Add::Scene)
}

/// The ids of the main list's cues (`group` `None`) or of the group `group`'s.
fn ids_of(store: &Store, group: Option<CueId>) -> Vec<CueId> {
    let Some(show) = store.show.as_ref() else {
        return Vec::new();
    };
    let list = match group {
        None => show.cues(),
        Some(group) => match show.cue(group).map(|cue| &cue.kind) {
            Some(CueKind::Group(inner)) => inner.cues.as_slice(),
            _ => &[],
        },
    };
    list.iter().map(|cue| cue.id).collect()
}

/// What an add button or menu entry adds: a cue at once, or sound or playlist cues of files picked first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adding {
    Cue(Add),
    Files(Files),
}

/// Adds a cue at `place` (`addCue`), leaving the selection as it is; the task ends with the new cue's id once the
/// show has it, `None` if nothing was added (cancelled, refused). Sound and playlist cues pick their files first.
pub fn add_cue(
    store: &Entity<Store>,
    what: Adding,
    place: Place,
    window: &Window,
    cx: &mut App,
) -> Task<Option<CueId>> {
    let Place { index, group } = place;
    let files = match what {
        // Sent at once: nothing to pick first.
        Adding::Cue(add) => {
            let Some(op) = add_op(add, place, None) else {
                return Task::ready(None);
            };
            let added = store.update(cx, |store, cx| add_into(store, op, group, cx));
            return cx.spawn(async move |_| added.await);
        }
        Adding::Files(files) => files,
    };
    let picked = pick_audio(store, true, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        let picked = picked.await?;
        let (paths, import) = (picked.paths, picked.import);
        let op = match files {
            Files::Sounds => EditOp::AddSounds { paths, index, import, group },
            Files::Playlist => EditOp::AddPlaylist { paths, index, import, group },
        };
        store.update(cx, |store, cx| add_into(store, op, group, cx)).await
    })
}

/// Opens the library dialog to add a cue after the selection (`openLibrary`).
pub fn open_library(store: &mut Store, cx: &mut Context<Store>) {
    if let Some(index) = place_after_selection(store) {
        open_library_at(store, index, cx);
    }
}

/// Opens the library dialog to add a cue at `index` of the main list.
pub fn open_library_at(store: &mut Store, index: Option<usize>, cx: &mut Context<Store>) {
    store.open_dialog(crate::dialogs::DialogKind::Library(Place { index, group: None }), cx);
}

/// Opens the dialog to save cue `id` as a preset of one of the operator's own libraries (`savePresetFrom`), where
/// the cue can become one ([`crate::preset_draft::can_save_as_preset`]).
pub fn save_preset_from(store: &mut Store, id: CueId, cx: &mut Context<Store>) {
    let can = store.show.as_ref().is_some_and(|show| crate::preset_draft::can_save_as_preset(show.cue(id)));
    if can {
        store.open_dialog(crate::dialogs::DialogKind::SavePreset(id), cx);
    }
}

/// Adds a cue from a library preset with `params` at `place` (`addPreset`), selects it and scrolls it into view;
/// `done` runs once the show has it (`true`) or the edit was refused (`false`, shown as an error notice).
pub fn add_preset(
    store: &mut Store,
    key: jq_backend::library::PresetKey,
    params: crate::library::Values,
    place: Place,
    done: impl FnOnce(bool, &mut App) + 'static,
    cx: &mut Context<Store>,
) {
    let Place { index, group } = place;
    let before = ids_of(store, group);
    let done = std::rc::Rc::new(std::cell::RefCell::new(Some(done)));
    let refused = done.clone();
    let op = EditOp::AddPreset { library: key.library, preset: key.preset, params, index, group };
    store.edit_or(
        op,
        move |store, cx| {
            let new = ids_of(store, group).into_iter().find(|id| !before.contains(id));
            if let Some(id) = new {
                store.select(Some(id), cx);
                cx.emit(StoreEvent::Reveal(id, Scroll::Smooth));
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

/// Sends `op`, which adds cues to the main list or `group`; the first new cue's id once the show has it.
fn add_into(
    store: &mut Store,
    op: EditOp,
    group: Option<CueId>,
    cx: &mut Context<Store>,
) -> impl Future<Output = Option<CueId>> + use<> {
    add_into_then(store, op, group, |_| {}, cx)
}

/// [`add_into`] that runs `shown` in the update that shows the new cues (not if the edit is refused).
fn add_into_then<F: FnOnce(&mut App) + 'static>(
    store: &mut Store,
    op: EditOp,
    group: Option<CueId>,
    shown: F,
    cx: &mut Context<Store>,
) -> impl Future<Output = Option<CueId>> + use<F> {
    let (sender, added) = async_channel::bounded(1);
    // Taken now (after the file picker, which can take long): the show may have changed meanwhile.
    let before = ids_of(store, group);
    store.edit(
        op,
        move |store, cx| {
            let new = ids_of(store, group).into_iter().find(|id| !before.contains(id));
            shown(cx);
            let _ = sender.try_send(new);
        },
        cx,
    );
    async move { added.recv().await.ok().flatten() }
}

/// Where new cues go in the main list (`placeAfterSelection`): after the selected cue, else at the end; `None`
/// without a show.
pub fn place_after_selection(store: &Store) -> Option<Option<usize>> {
    let show = store.show.as_ref()?;
    Some(Some(
        store.selection.selected.and_then(|id| show.position(id)).map_or(show.cues().len(), |at| at + 1),
    ))
}

/// Where new cues go in the main list (`placeBeforeSelection`): before the selected cue, else at the end; `None`
/// without a show.
pub fn place_before_selection(store: &Store) -> Option<Option<usize>> {
    let show = store.show.as_ref()?;
    Some(Some(store.selection.selected.and_then(|id| show.position(id)).unwrap_or(show.cues().len())))
}

/// Sends an edit that adds cues to the main list and selects and shows the first new one.
fn add_and_select(store: &mut Store, op: EditOp, cx: &mut Context<Store>) {
    let before = main_ids(store);
    store.edit(
        op,
        move |store, cx| {
            let new = store.show.as_ref().and_then(|show| added(&before, show.cues()).first().copied());
            if let Some(new) = new {
                store.select(Some(new), cx);
                cx.emit(StoreEvent::Reveal(new, Scroll::Smooth));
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

/// Picks audio files and adds a sound cue for each, or one playlist, after the selection (`addCueAndSelect` with
/// `sound` or `playlist`); the first new cue is selected and shown.
pub fn add_files(store: &Entity<Store>, files: Files, window: &Window, cx: &mut App) {
    if let Some(index) = place_after_selection(store.read(cx)) {
        add_files_at(store, files, index, window, cx);
    }
}

/// [`add_files`] at `index` of the main list (`None`: the end), taken before the picker opens.
pub fn add_files_at(
    store: &Entity<Store>,
    files: Files,
    index: Option<usize>,
    window: &Window,
    cx: &mut App,
) {
    let picked = pick_audio(store, true, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        let Some(picked) = picked.await else {
            return;
        };
        let (paths, import) = (picked.paths, picked.import);
        let op = match files {
            Files::Sounds => EditOp::AddSounds { paths, index, import, group: None },
            Files::Playlist => EditOp::AddPlaylist { paths, index, import, group: None },
        };
        store.update(cx, |store, cx| add_and_select(store, op, cx));
    })
    .detach();
}

/// Adds a sound cue for each audio file dropped onto a list at `place` (`addDroppedAudio`): the others are left out
/// with a warning; files outside the media folder are offered to be copied in, as picked ones are. Dropped onto the
/// main list, the first new cue is selected and shown; the task ends with its id (`None`: nothing added).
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
        let Place { index, group } = place;
        let op = EditOp::AddSounds { paths: picked.paths, index, import: picked.import, group };
        let added = store.update(cx, |store, cx| add_into_then(store, op, group, shown, cx)).await?;
        if group.is_none() {
            store.update(cx, |store, cx| {
                store.select(Some(added), cx);
                cx.emit(StoreEvent::Reveal(added, Scroll::Smooth));
            });
        }
        Some(added)
    })
}

/// The number a cue added at `at` to the main list or `group` gets (`place`: [`jq_show::new_numbers`], with the
/// numbers in use taken).
pub fn new_number(show: &ShowModel, group: Option<CueId>, at: usize) -> Option<String> {
    let (list, prefix) = match group {
        None => (show.cues(), String::new()),
        Some(group) => match show.cue(group)? {
            Cue { kind: CueKind::Group(inner), number, .. } => {
                (inner.cues.as_slice(), if number.is_empty() { String::new() } else { format!("{number}.") })
            }
            _ => return None,
        },
    };
    let all = show.all_cues();
    let mut taken: HashSet<&str> = all.iter().map(|cue| cue.number.as_str()).collect();
    taken.insert("");
    jq_show::new_numbers(list, &prefix, at, 1, &taken, show.view.show.numbering).pop()
}

/// Picks files and appends them to a playlist cue (`addToPlaylist`).
pub fn add_to_playlist(store: &Entity<Store>, id: CueId, window: &Window, cx: &mut App) {
    let picked = pick_audio(store, true, window, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        if let Some(picked) = picked.await {
            let op = EditOp::AddToPlaylist { id, paths: picked.paths, import: picked.import };
            store.update(cx, |store, cx| store.edit(op, |_, _| {}, cx));
        }
    })
    .detach();
}

/// The file name of `path` without its extension, as the backend titles a cue (`name`).
pub fn file_stem(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    match name.rfind('.') {
        Some(dot) => name[..dot].to_owned(),
        None => name.to_owned(),
    }
}

/// Whether a sound cue given the file `path` takes its name as title without asking: a placeholder with no title
/// or its default one (in any language).
fn retitles_by_itself(cue: &Cue) -> bool {
    is_placeholder(cue)
        && (cue.title.is_empty()
            || Lang::ALL.iter().any(|&lang| translate_in(lang, "cue.placeholder_title", &[]) == cue.title))
}

/// Another file for this sound cue only (`replaceSoundFile`; other cues using the old file keep it); asks whether
/// the title follows. A placeholder's default title follows without asking.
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
        let name = file_stem(&path.to_string_lossy());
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

/// Another file for item `item` of a playlist (`replacePlaylistFile`; other cues using the old file keep it).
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

/// Selects every cue of the main list (`selectEveryCue`).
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
    use jq_show::{GroupCue, WaitCue};

    use super::*;

    fn wait() -> Cue {
        Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))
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
    fn a_file_names_its_cue_without_the_extension() {
        assert_eq!(file_stem("/music/Rain.final.wav"), "Rain.final");
        assert_eq!(file_stem("C:\\x\\Storm.mp3"), "Storm");
        assert_eq!(file_stem("noext"), "noext");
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

    #[test]
    fn duplicates_land_after_their_original() {
        let inner = wait();
        let copy = wait();
        let group = Cue::new(CueKind::Group(GroupCue {
            cues: vec![inner.clone(), copy.clone()],
            ..GroupCue::default()
        }));
        let list = vec![wait(), group];
        assert_eq!(cue_after(&list, list[0].id), Some(list[1].id));
        assert_eq!(cue_after(&list, inner.id), Some(copy.id));
        assert_eq!(cue_after(&list, copy.id), None);
        let before: HashSet<CueId> = [list[0].id].into();
        assert_eq!(added(&before, &list), [list[1].id]);
    }
}
