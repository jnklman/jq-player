//! The app's dialogs (`App.svelte`'s `ui.*Open` flags), drawn with [`crate::widgets::DialogHost`] and its parts.
//! A region asks for one with [`Store::open_dialog`](crate::store::Store::open_dialog); the main view opens it on
//! the window's host ([`open`]). A dialog already open is not opened twice.

pub mod clash;
pub mod edit;
pub mod question;
pub mod stopwatches;

use gpui_kit::{App, AppContext, Entity, Window};

use crate::store::{Asked, Store};
use crate::widgets::DialogHost;
use clash::ClashDialog;
use stopwatches::StopwatchesDialog;

/// A dialog a region can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    /// `StopwatchesDialog` (`ui.stopwatchesOpen`).
    Stopwatches,
}

/// Puts the questions waiting in the store on `host` (`ui.question`, `ui.clashQuestion`), each answer to its asker.
pub fn ask_waiting(store: &Entity<Store>, host: &Entity<DialogHost>, window: &mut Window, cx: &mut App) {
    let asked = store.update(cx, |store, _| std::mem::take(&mut store.asked));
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
        }
    }
}

/// Opens the dialog `kind` on `host`, unless it is open already or no show is.
pub fn open(
    kind: DialogKind,
    store: &Entity<Store>,
    host: &Entity<DialogHost>,
    window: &mut Window,
    cx: &mut App,
) {
    if store.read(cx).show.is_none() {
        return;
    }
    match kind {
        DialogKind::Stopwatches => {
            if host.read(cx).shows::<StopwatchesDialog>() {
                return;
            }
            let (store, weak) = (store.clone(), host.downgrade());
            let view = cx.new(|cx| StopwatchesDialog::new(store, weak, window, cx));
            host.update(cx, |host, cx| host.open(view, window, cx));
        }
    }
}
