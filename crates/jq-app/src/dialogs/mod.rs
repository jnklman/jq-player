//! The app's dialogs, drawn with [`crate::widgets::DialogHost`] and its parts. A region asks for one with
//! [`Store::open_dialog`](crate::store::Store::open_dialog); the main view opens it on the window's host ([`open`]). A
//! dialog already open is not opened twice.

pub mod about;
pub mod clash;
pub mod devices;
pub mod edit;
pub mod flag_note;
pub mod group;
pub mod leave;
pub mod library;
pub mod load_at;
pub mod new_show;
pub mod outputs;
pub mod question;
pub mod recovery;
pub mod relink;
pub mod settings;
pub mod stopwatches;
pub mod waveform;

use gpui_kit::{App, AppContext, Entity, Window};
use jq_show::CueId;

use crate::store::{Asked, Store};
use crate::widgets::DialogHost;
use about::AboutDialog;
use clash::ClashDialog;
use devices::DevicesDialog;
use flag_note::FlagNoteDialog;
use group::GroupDialog;
use leave::LeaveDialog;
use library::LibraryDialog;
use library::editor::LibraryEditorDialog;
use library::import::LibraryImportDialog;
use library::save_preset::SavePresetDialog;
use load_at::LoadAtDialog;
use new_show::{NewShowDialog, SaveAsDialog};
use outputs::OutputsDialog;
use question::Question;
use recovery::RecoveryDialog;
use relink::RelinkDialog;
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
    /// The settings, at a tab or the first.
    Settings(Option<SettingsTab>),
    /// The show's logical outputs.
    Outputs,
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
        host.close_all::<ClashDialog>(window, cx);
        host.close_all::<DevicesDialog>(window, cx);
        host.close_all::<FlagNoteDialog>(window, cx);
        host.close_all::<GroupDialog>(window, cx);
        host.close_all::<LibraryDialog>(window, cx);
        host.close_all::<LoadAtDialog>(window, cx);
        host.close_all::<OutputsDialog>(window, cx);
        host.close_all::<RelinkDialog>(window, cx);
        host.close_all::<SavePresetDialog>(window, cx);
        host.close_all::<SettingsDialog>(window, cx);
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
    if host.read(cx).shows::<RecoveryDialog>() {
        return;
    }
    let store = store.clone();
    let view = cx.new(|cx| RecoveryDialog::new(store, saved_at, cx));
    host.update(cx, |host, cx| host.open(view, window, cx));
}

/// Opens the dialog `kind` on `host`, unless it is open already or (but About, a new show and a library to
/// install) no show is.
pub fn open(
    kind: DialogKind,
    store: &Entity<Store>,
    host: &Entity<DialogHost>,
    window: &mut Window,
    cx: &mut App,
) {
    let without_show = matches!(kind, DialogKind::About | DialogKind::NewShow | DialogKind::LibraryImport);
    if !without_show && store.read(cx).show.is_none() {
        return;
    }
    match kind {
        DialogKind::About => {
            if host.read(cx).shows::<AboutDialog>() {
                return;
            }
            let view = cx.new(|cx| AboutDialog::new(store.clone(), window, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::NewShow => {
            if host.read(cx).shows::<NewShowDialog>() || store.read(cx).opening {
                return;
            }
            let view = cx.new(|cx| NewShowDialog::new(store.clone(), window, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::SaveAs => {
            let now = store.read(cx);
            let locked = now.show.as_ref().is_some_and(|show| show.view.settings.show_mode);
            if host.read(cx).shows::<SaveAsDialog>() || now.opening || locked {
                return;
            }
            let view = cx.new(|cx| SaveAsDialog::new(store.clone(), window, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::Settings(tab) => {
            if host.read(cx).shows::<SettingsDialog>() {
                return;
            }
            let (store, weak) = (store.clone(), host.downgrade());
            let view = cx.new(|cx| SettingsDialog::new(store, weak, tab, window, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::Outputs => {
            if host.read(cx).shows::<OutputsDialog>() {
                return;
            }
            let (store, weak) = (store.clone(), host.downgrade());
            let view = cx.new(|cx| OutputsDialog::new(store, weak, window, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::Devices => {
            if host.read(cx).shows::<DevicesDialog>() {
                return;
            }
            let (store, weak) = (store.clone(), host.downgrade());
            let view = cx.new(|cx| DevicesDialog::new(store, weak, window, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::Relink => {
            if host.read(cx).shows::<RelinkDialog>() {
                return;
            }
            let store = store.clone();
            let view = cx.new(|cx| RelinkDialog::new(store, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::Stopwatches => {
            if host.read(cx).shows::<StopwatchesDialog>() {
                return;
            }
            let (store, weak) = (store.clone(), host.downgrade());
            let view = cx.new(|cx| StopwatchesDialog::new(store, weak, window, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::Group(group) => {
            let is_group = store
                .read(cx)
                .show
                .as_ref()
                .and_then(|show| show.cue(group))
                .is_some_and(|cue| matches!(cue.kind, jq_show::CueKind::Group(_)));
            if !is_group {
                return;
            }
            // One group dialog: a group's "Edit group" inside it (a nested group) switches it.
            if let Some(open) = host.read(cx).find::<GroupDialog>() {
                open.update(cx, |dialog, cx| dialog.show_group(group, cx));
                return;
            }
            let store = store.clone();
            let view = cx.new(|cx| GroupDialog::new(store, group, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::Library(place) => {
            if host.read(cx).shows::<LibraryDialog>() {
                return;
            }
            let store = store.clone();
            let view = cx.new(|cx| LibraryDialog::new(store, place, window, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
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
            let store = store.clone();
            let view = cx.new(|cx| LibraryImportDialog::new(store, path, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::LibraryEditor(id) => {
            // One at a time: another library's "Edit" while one is open leaves the open one as it is.
            if host.read(cx).shows::<LibraryEditorDialog>() {
                return;
            }
            let (store, weak) = (store.clone(), host.downgrade());
            let view = cx.new(|cx| LibraryEditorDialog::new(store, weak, id, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::SavePreset(cue) => {
            // One at a time: the open one keeps the cue it was opened for.
            if host.read(cx).shows::<SavePresetDialog>() {
                return;
            }
            let Some(cue) = store.read(cx).show.as_ref().and_then(|show| show.cue(cue)).cloned() else {
                return;
            };
            let (store, weak) = (store.clone(), host.downgrade());
            let view = cx.new(|cx| SavePresetDialog::new(store, weak, cue, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::LoadAt(cue) => {
            // One at a time: the open one keeps the cue it was opened for.
            if host.read(cx).shows::<LoadAtDialog>()
                || store.read(cx).show.as_ref().and_then(|show| show.cue(cue)).is_none()
            {
                return;
            }
            let store = store.clone();
            let view = cx.new(|cx| LoadAtDialog::new(store, cue, window, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::FlagNote => {
            let Some(noting) = store.update(cx, |store, _| store.noting.take()) else {
                return;
            };
            if host.read(cx).shows::<FlagNoteDialog>() {
                return;
            }
            let store = store.clone();
            let view = cx.new(|cx| FlagNoteDialog::new(store, noting, window, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
        DialogKind::Waveform(cue) => {
            if host.read(cx).shows::<WaveformDialog>() || !waveform::can_open(store.read(cx), cue) {
                return;
            }
            let (store, weak) = (store.clone(), host.downgrade());
            let view = cx.new(|cx| WaveformDialog::new(store, weak, cue, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
    }
}

#[cfg(test)]
pub mod test_support {
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    use gpui_kit::{Keystroke, Modifiers, Role, TestAppContext, VisualTestContext, WindowHandle};

    /// Clicks into the field named `name` and types `typed` in place of its text, leaving the focus in it.
    pub fn type_into_field<V: 'static>(
        window: WindowHandle<V>,
        name: &str,
        typed: &str,
        cx: &mut TestAppContext,
    ) {
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let at = visual.update(|window, cx| {
            // Focus events need an active window.
            window.activate_window();
            window.render_frame(cx);
            window.render_frame(cx);
            let named = window.find_all_by_label(name);
            let field = named.iter().find(|element| element.role() == Some(Role::TextInput));
            field.expect(name).bounds().center()
        });
        visual.simulate_click(at, Modifiers::default());
        visual.update(|window, cx| {
            window.render_frame(cx);
            window.dispatch_keystroke(Keystroke::parse("ctrl-a").unwrap(), cx);
            window.input(typed, cx);
            window.render_frame(cx);
        });
        visual.run_until_parked();
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use jq_backend::channel::Backend;

    use super::*;
    use crate::model::{ShowModel, View};

    /// Another show opened: a dialog with a draft of the old show closes without asking, a waiting question goes
    /// unanswered, and a dialog that is not about the show stays.
    #[gpui_kit::test]
    fn another_show_closes_the_dialogs_of_the_old_one(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(View::default()))));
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
