//! The app's dialogs, drawn with [`crate::widgets::DialogHost`] and its parts. A region asks for one with
//! [`Store::open_dialog`](crate::store::Store::open_dialog); the main view opens it on the window's host ([`open`]). A
//! dialog already open is not opened twice.

pub mod about;
pub mod busses;
pub mod clash;
pub mod devices;
pub mod edit;
pub mod flag_note;
pub mod group;
pub mod inputs;
pub mod leave;
pub mod library;
pub mod load_at;
pub mod named;
pub mod new_show;
pub mod own_cue;
pub mod question;
pub mod recovery;
pub mod relink;
pub mod rows;
pub mod save_chain;
pub mod settings;
pub mod stopwatches;
pub mod waveform;

use gpui_kit::{App, AppContext, Context, Entity, Window};
use jq_show::CueId;

use crate::redundancy::{Matter, MatterDialog};
use crate::store::{Asked, Store};
use crate::widgets::{DialogHost, DialogView};
use about::AboutDialog;
use busses::BussesDialog;
use clash::ClashDialog;
use devices::DevicesDialog;
use flag_note::FlagNoteDialog;
use group::GroupDialog;
use inputs::InputsDialog;
use leave::LeaveDialog;
use library::LibraryDialog;
use library::editor::LibraryEditorDialog;
use library::import::LibraryImportDialog;
use library::save_preset::SavePresetDialog;
use load_at::LoadAtDialog;
use new_show::{NewShowDialog, SaveAsDialog};
use own_cue::OwnCueDialog;
use question::Question;
use recovery::RecoveryDialog;
use relink::RelinkDialog;
use save_chain::SaveChainDialog;
use settings::{SettingsDialog, SettingsTab};
use stopwatches::StopwatchesDialog;
use waveform::WaveformDialog;

/// A dialog a region can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    /// About the program, also without a show.
    About,
    /// Creates a show, also without one open; not while a show is being opened.
    NewShow,
    /// Saves the show as a new one; not in show mode nor while a show is being opened.
    SaveAs,
    /// The settings, at a tab or the first. Already open, they go to the tab.
    Settings(Option<SettingsTab>),
    /// The show's inputs.
    Inputs,
    /// The show's busses.
    Busses,
    /// The show's network devices.
    Devices,
    /// The missing media files, to relink.
    Relink,
    /// The show's stopwatches.
    Stopwatches,
    /// The group dialog of a soundboard button's own group (a group of the cue list opens in the list).
    Group(CueId),
    /// The waveform of a sound cue, where it can show the cue.
    Waveform(CueId),
    /// The waveform of a playlist's item (by its place), where it can show the item.
    ItemWaveform(CueId, usize),
    /// The own cue of a trigger in [`Store::own_cue`], to edit, with a store of its own.
    OwnCue,
    /// The library dialog, to add a cue at this place.
    Library(crate::commands::Place),
    /// The library file in [`Store::library_import`], to install; also without a show.
    LibraryImport,
    /// The editor of one of the operator's own libraries.
    LibraryEditor(uuid::Uuid),
    /// The save preset dialog of a cue.
    SavePreset(CueId),
    /// Loads or starts a cue at a time.
    LoadAt(CueId),
    /// The note on the flags of the cues in [`Store::noting`].
    FlagNote,
    /// Stores the chain of effects in [`Store::saving_chain`] in a library.
    SaveChain,
    /// What has to be decided about the two computers with the same show, also without one open.
    Redundancy(Matter),
}

/// Which of the waiting questions a window asks: whether to leave the show only the main window, the others the window
/// the operator works in, a panel window too ([`crate::panel_windows`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    All,
    Leave,
    Questions,
}

/// Puts the questions waiting in the store on `host`, each answer to its asker; only those `take` names.
pub fn ask_waiting(
    store: &Entity<Store>,
    host: &Entity<DialogHost>,
    take: Take,
    window: &mut Window,
    cx: &mut App,
) {
    let asked: Vec<Asked> = store.update(cx, |store, _| {
        let (taken, left) = std::mem::take(&mut store.asked).into_iter().partition(|asked| {
            let leave = matches!(asked, Asked::Leave(_));
            match take {
                Take::All => true,
                Take::Leave => leave,
                Take::Questions => !leave,
            }
        });
        store.asked = left;
        taken
    });
    for asked in asked {
        match asked {
            Asked::Question(ask, answer) => question::ask(
                host,
                ask,
                move |i, _, _| {
                    let _ = answer.try_send(i);
                },
                window,
                cx,
            ),
            Asked::Clashes(clashes, answer) => {
                let view = cx.new(|cx| {
                    ClashDialog::new(
                        clashes,
                        move |choices, _, _| {
                            let _ = answer.try_send(choices);
                        },
                        cx,
                    )
                });
                host.update(cx, |host, cx| host.open(view, window, cx));
            }
            Asked::Leave(leaving) => {
                let view = cx.new(|cx| LeaveDialog::new(store.clone(), leaving, cx));
                host.update(cx, |host, cx| host.open(view, window, cx));
            }
        }
    }
}

/// Another show was opened: closes the dialogs on `host` that edit or ask about the one before, whose drafts must not
/// go into the new show.
pub fn show_replaced(host: &Entity<DialogHost>, window: &mut Window, cx: &mut App) {
    host.update(cx, |host, cx| {
        host.close_all::<Question>(window, cx);
        host.close_all::<BussesDialog>(window, cx);
        host.close_all::<ClashDialog>(window, cx);
        host.close_all::<DevicesDialog>(window, cx);
        host.close_all::<FlagNoteDialog>(window, cx);
        host.close_all::<GroupDialog>(window, cx);
        host.close_all::<InputsDialog>(window, cx);
        host.close_all::<LibraryDialog>(window, cx);
        host.close_all::<LoadAtDialog>(window, cx);
        host.close_all::<OwnCueDialog>(window, cx);
        host.close_all::<RelinkDialog>(window, cx);
        host.close_all::<SaveChainDialog>(window, cx);
        host.close_all::<SavePresetDialog>(window, cx);
        let settings = host.find::<SettingsDialog>();
        if !settings.is_some_and(|settings| settings.update(cx, |settings, cx| settings.renew(window, cx))) {
            host.close_all::<SettingsDialog>(window, cx);
        }
        host.close_all::<StopwatchesDialog>(window, cx);
        host.close_all::<WaveformDialog>(window, cx);
    });
}

/// Opens the recovery question on `host` while the show has an autosave not yet decided on, unless it is open; it
/// closes itself once decided.
pub fn ask_recovery(store: &Entity<Store>, host: &Entity<DialogHost>, window: &mut Window, cx: &mut App) {
    let Some(saved_at) = recovery::pending(store.read(cx)) else {
        return;
    };
    let store = store.clone();
    open_once(host, window, cx, |_, cx| RecoveryDialog::new(store, saved_at, cx));
}

/// Opens the dialog `kind` on `host`, unless it is open already or (but About, a new show, a library to
/// install, the settings, an own library and what is about the two computers) no show is.
pub fn open(
    kind: DialogKind,
    store: &Entity<Store>,
    host: &Entity<DialogHost>,
    window: &mut Window,
    cx: &mut App,
) {
    let without_show = matches!(
        kind,
        DialogKind::About
            | DialogKind::NewShow
            | DialogKind::LibraryImport
            | DialogKind::LibraryEditor(_)
            | DialogKind::Settings(_)
            | DialogKind::Redundancy(_)
    );
    if !without_show && store.read(cx).show.is_none() {
        return;
    }
    let (opening, locked) = (store.read(cx).opening, store.read(cx).locked());
    let (own, weak) = (store.clone(), host.downgrade());
    match kind {
        DialogKind::About => open_once(host, window, cx, |window, cx| AboutDialog::new(own, window, cx)),
        DialogKind::NewShow if opening => {}
        DialogKind::NewShow => open_once(host, window, cx, |window, cx| NewShowDialog::new(own, window, cx)),
        DialogKind::SaveAs if opening || locked => {}
        DialogKind::SaveAs => open_once(host, window, cx, |window, cx| SaveAsDialog::new(own, window, cx)),
        DialogKind::Settings(tab) => {
            // The dialog of the busses or inputs lies over the settings when it was opened there, and leads back to them.
            if let (Some(open), Some(tab)) = (host.read(cx).find::<SettingsDialog>(), tab) {
                open.update(cx, |dialog, cx| dialog.open_tab(tab, window, cx));
                return;
            }
            open_once(host, window, cx, |window, cx| SettingsDialog::new(own, weak, tab, window, cx));
        }
        DialogKind::Redundancy(matter) => {
            open_once(host, window, cx, |_, cx| MatterDialog::new(own, matter, cx));
        }
        DialogKind::Inputs => {
            open_once(host, window, cx, |window, cx| InputsDialog::new(own, weak, window, cx));
        }
        DialogKind::Busses => {
            open_once(host, window, cx, |window, cx| BussesDialog::new(own, weak, window, cx));
        }
        DialogKind::Devices => {
            open_once(host, window, cx, |window, cx| DevicesDialog::new(own, weak, window, cx));
        }
        DialogKind::Relink => open_once(host, window, cx, |_, cx| RelinkDialog::new(own, cx)),
        DialogKind::Stopwatches => {
            open_once(host, window, cx, |window, cx| StopwatchesDialog::new(own, weak, window, cx));
        }
        DialogKind::Group(group) => {
            let cue = store.read(cx).show.as_ref().and_then(|show| show.cue(group));
            if !cue.is_some_and(|cue| cue.is_group()) {
                return;
            }
            // One group dialog: a group's "Edit group" inside it (a nested group) switches it.
            let open = host.read(cx).all_of::<GroupDialog>();
            if let Some(open) = open.into_iter().find(|open| open.read(cx).store == *store) {
                open.update(cx, |dialog, cx| dialog.show_group(group, cx));
                return;
            }
            open_view(host, window, cx, |_, cx| GroupDialog::new(own, group, cx));
        }
        DialogKind::OwnCue => {
            let Some(opened) = store.update(cx, |store, _| store.own_cue.take()) else {
                return;
            };
            // There is one working copy at a time.
            host.update(cx, |host, cx| host.close_all::<OwnCueDialog>(window, cx));
            if let Some(view) = OwnCueDialog::open(store, opened, weak, window, cx) {
                host.update(cx, |host, cx| host.open(view, window, cx));
            }
        }
        DialogKind::Library(place) => {
            open_once(host, window, cx, |window, cx| LibraryDialog::new(own, place, window, cx));
        }
        DialogKind::LibraryImport => {
            // One at a time, the newest file in place of the one shown.
            let Some(path) = store.update(cx, |store, _| store.library_import.take()) else {
                return;
            };
            if let Some(open) = host.read(cx).find::<LibraryImportDialog>() {
                open.update(cx, |dialog, cx| dialog.show_file(path, cx));
                return;
            }
            open_once(host, window, cx, |_, cx| LibraryImportDialog::new(own, path, cx));
        }
        // Another library's "Edit" while one is open leaves the open one as it is.
        DialogKind::LibraryEditor(id) => {
            open_once(host, window, cx, |_, cx| LibraryEditorDialog::new(own, weak, id, cx));
        }
        // The open one keeps the cue it was opened for, here and below.
        DialogKind::SavePreset(cue) => {
            let Some(cue) = store.read(cx).show.as_ref().and_then(|show| show.cue(cue)).cloned() else {
                return;
            };
            open_once(host, window, cx, |_, cx| SavePresetDialog::new(own, weak, cue, cx));
        }
        DialogKind::LoadAt(cue) => {
            if store.read(cx).show.as_ref().and_then(|show| show.cue(cue)).is_none() {
                return;
            }
            open_once(host, window, cx, |window, cx| LoadAtDialog::new(own, cue, window, cx));
        }
        DialogKind::FlagNote => {
            let Some(noting) = store.update(cx, |store, _| store.noting.take()) else {
                return;
            };
            open_once(host, window, cx, |window, cx| FlagNoteDialog::new(own, noting, window, cx));
        }
        DialogKind::SaveChain => {
            let Some(chain) = store.update(cx, |store, _| store.saving_chain.take()) else {
                return;
            };
            open_once(host, window, cx, |window, cx| SaveChainDialog::new(own, chain, window, cx));
        }
        DialogKind::Waveform(cue) => {
            if !waveform::can_open(store.read(cx), cue) || shows_waveform(store, host, cx) {
                return;
            }
            open_view(host, window, cx, |_, cx| WaveformDialog::new(own, weak, cue, None, cx));
        }
        DialogKind::ItemWaveform(cue, item) => {
            if !waveform::can_open_item(store.read(cx), cue, item) || shows_waveform(store, host, cx) {
                return;
            }
            open_view(host, window, cx, |_, cx| WaveformDialog::new(own, weak, cue, Some(item), cx));
        }
    }
}

/// Opens the dialog that `make` builds on `host`, unless one of its type is open there.
fn open_once<V: DialogView>(
    host: &Entity<DialogHost>,
    window: &mut Window,
    cx: &mut App,
    make: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) {
    if !host.read(cx).shows::<V>() {
        open_view(host, window, cx, make);
    }
}

/// Whether a waveform dialog of a cue of `store` is open: over it can be that of a trigger's own cue, whose store is another.
fn shows_waveform(store: &Entity<Store>, host: &Entity<DialogHost>, cx: &App) -> bool {
    host.read(cx).all_of::<WaveformDialog>().iter().any(|open| open.read(cx).store == *store)
}

/// Opens the dialog that `make` builds on `host`.
fn open_view<V: DialogView>(
    host: &Entity<DialogHost>,
    window: &mut Window,
    cx: &mut App,
    make: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) {
    let view = cx.new(|cx| make(window, cx));
    host.update(cx, |host, cx| host.open(view, window, cx));
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::model::View;

    /// Another show opened: a dialog with a draft of the old show closes without asking, a waiting question goes
    /// unanswered, and a dialog that is not about the show stays.
    #[gpui_kit::test]
    fn another_show_closes_the_dialogs_of_the_old_one(cx: &mut TestAppContext) {
        let (store, _rx) = crate::testing::store_of(View::default(), cx);
        let window = cx.add_window(|_, _| DialogHost::default());
        let host = window.root(cx).unwrap();
        let answer = store.update(cx, |store, cx| {
            store.ask(
                question::Ask {
                    title: String::new(),
                    text: String::new(),
                    answers: Vec::new(),
                    escape: None,
                },
                cx,
            )
        });
        cx.update_window(window.into(), |_, window, cx| {
            for kind in [DialogKind::NewShow, DialogKind::Settings(None), DialogKind::Stopwatches] {
                open(kind, &store, &host, window, cx);
            }
            assert!(host.read(cx).shows::<SettingsDialog>() && host.read(cx).shows::<StopwatchesDialog>());
            store.update(cx, |store, cx| store.show_replaced(cx));
            show_replaced(&host, window, cx);
            assert!(!host.read(cx).shows::<SettingsDialog>() && !host.read(cx).shows::<StopwatchesDialog>());
            assert!(host.read(cx).shows::<NewShowDialog>());
            assert!(store.read(cx).asked.is_empty());
        })
        .unwrap();
        assert_eq!(cx.foreground_executor().block_test(answer), None);
    }
}
