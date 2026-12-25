//! The curves of the cue libraries in the editor: which there are, and storing, updating and deleting them. Which of
//! the operator's own libraries takes one holds for chains of effects as well.

use gpui_kit::{App, Entity};
use jq_backend::library::Libraries;
use jq_core::command::LibraryCurve;
use jq_core::error::Error;
use jq_library::Text;
use jq_show::{CurveRef, FadeCurve};
use uuid::Uuid;

use super::Way;
use crate::dialogs::question::{Answer, Ask};
use crate::i18n::t;
use crate::library::{lang, localized};
use crate::store::Store;

/// Every curve of the libraries in use.
pub fn all(store: &Entity<Store>, cx: &App) -> Vec<LibraryCurve> {
    store.read(cx).libraries().map(|libraries| libraries.curves()).unwrap_or_default()
}

/// The operator's own libraries, by name.
pub fn own(store: &Entity<Store>, cx: &App) -> Vec<(Uuid, String)> {
    let store = store.read(cx);
    let list = store.library_view.as_ref().map(|view| view.libraries.as_slice()).unwrap_or_default();
    let own = list.iter().filter(|library| library.own && library.active);
    own.filter_map(|library| Some((library.id?, localized(&library.name)))).collect()
}

/// Which of the `own` libraries a curve or a chain goes into first: the one the last went into.
pub fn target(own: &[(Uuid, String)], store: &Entity<Store>, cx: &App) -> Option<Uuid> {
    let last = store.read(cx).library_view.as_ref().and_then(|view| view.prefs.curve_library);
    last.filter(|last| own.iter().any(|(id, _)| id == last)).or_else(|| own.first().map(|(id, _)| *id))
}

/// The library's curve that `curve` was taken from, where it has changed since: what an update would make of it.
pub fn changed(curve: &FadeCurve, way: Way, store: &Entity<Store>, cx: &App) -> Option<FadeCurve> {
    let from = curve.preset.as_ref()?;
    let now = store.read(cx).libraries()?.curve(from)?;
    (!way.same(curve, &now)).then_some(now)
}

/// `library`, or for `None` a new one of the operator's own, "My presets".
pub fn into_own(libraries: &Libraries, library: Option<Uuid>) -> Result<Uuid, Error> {
    match library {
        Some(library) => Ok(library),
        None => {
            let name = Text([(lang().to_owned(), t!("curve.new_library"))].into());
            libraries.create(name, String::new())
        }
    }
}

/// Stores `curve` as `name` in `library` (`None`: a new one, "My presets"); `None` if that was refused, which a notice
/// says.
pub fn save(
    store: &Entity<Store>,
    library: Option<Uuid>,
    name: &str,
    curve: FadeCurve,
    cx: &mut App,
) -> Option<FadeCurve> {
    let mut stored = None;
    store.update(cx, |store, cx| {
        store.change_libraries(
            |libraries| {
                let library = into_own(libraries, library)?;
                stored = Some(libraries.save_curve(library, name, curve)?);
                Ok(())
            },
            cx,
        )
    });
    stored
}

/// Deletes `from`, a curve of one of the operator's own libraries, once they have said so.
pub fn delete(store: &Entity<Store>, from: CurveRef, cx: &mut App) {
    let question = Ask {
        title: t!("curve.delete_title"),
        text: t!("curve.delete_text", name = from.name.as_str()),
        answers: vec![Answer::focused(t!("common.cancel")), Answer::danger(t!("common.delete"))],
        escape: Some(0),
    };
    let store = store.clone();
    cx.spawn(async move |cx| {
        if store.update(cx, |store, cx| store.ask(question, cx)).await == Some(1) {
            store.update(cx, |store, cx| {
                store.change_libraries(|libraries| libraries.remove_curve(&from), cx);
            });
        }
    })
    .detach();
}
