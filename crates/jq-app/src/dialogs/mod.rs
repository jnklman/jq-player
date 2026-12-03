//! The app's dialogs (`App.svelte`'s `ui.*Open` flags), drawn with [`crate::widgets::DialogHost`] and its parts.
//! A region asks for one with [`Store::open_dialog`](crate::store::Store::open_dialog); the main view opens it on
//! the window's host ([`open`]). A dialog already open is not opened twice.

pub mod edit;
pub mod question;
pub mod stopwatches;

use gpui_kit::{App, AppContext, Entity, Window};

use crate::store::Store;
use crate::widgets::DialogHost;
use stopwatches::StopwatchesDialog;

/// A dialog a region can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    /// `StopwatchesDialog` (`ui.stopwatchesOpen`).
    Stopwatches,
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
