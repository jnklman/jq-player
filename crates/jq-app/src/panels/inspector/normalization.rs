//! The loudness of a sound or playlist cue's files and their normalization, one row (`Normalization.svelte`):
//! what was measured, the offset or the suggestion, "Normalize" / "Recalculate" and "Remove".

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window, div, rgb};
use jq_backend::session::EditOp;
use jq_show::{Cue, CueKind};

use super::edit::patch;
use super::rows::{FieldRow, Rows, small_button, warning};
use crate::format::{db, lufs};
use crate::i18n::t;
use crate::model::CueInfo;
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{ghost, outline_content};

/// The row for `cue` (a sound or playlist cue); `target` is the show's loudness target.
pub fn normalization(
    cue: &Cue,
    info: Option<&CueInfo>,
    target: f64,
    rows: &Rows,
    store: &Entity<Store>,
    cx: &App,
) -> FieldRow {
    let loudness = info.map(|info| info.loudness.as_slice()).unwrap_or_default();
    let measuring = info.is_some_and(|info| info.measuring);
    let measured = loudness.iter().flatten().count();
    let muted = |line: String| div().text_color(rgb(color::MUTED_FOREGROUND)).child(line);
    // `flex min-h-8 flex-col justify-center text-xs text-fg-2`.
    let mut lines = div()
        .flex()
        .flex_col()
        .justify_center()
        .min_h(space(8.0))
        .text(text::XS)
        .text_color(rgb(color::FG_2));
    let normalized = match &cue.kind {
        CueKind::Sound(sound) => {
            match loudness.first().copied().flatten() {
                Some(file) => {
                    let peak = t!("normalization.true_peak", peak = db(file.peak_db));
                    lines = lines.child(div().child(format!("{} \u{b7} {peak}", lufs(file.lufs))));
                    if let Some(offset) = sound.normalize_db {
                        lines = lines.child(muted(t!(
                            "normalization.offset",
                            offset = db(Some(offset)),
                            target = lufs(Some(target))
                        )));
                    } else if let Some(offset) = file.suggested_db {
                        lines = lines.child(muted(t!(
                            "normalization.suggestion",
                            offset = db(Some(offset)),
                            target = lufs(Some(target))
                        )));
                    }
                }
                None => {
                    let state =
                        if measuring { t!("normalization.measuring") } else { t!("normalization.unknown") };
                    lines = lines.child(muted(state));
                }
            }
            sound.normalize_db.is_some()
        }
        CueKind::Playlist(playlist) => {
            let count = playlist.items.iter().filter(|item| item.normalize_db.is_some()).count();
            let done = t!("normalization.measured", done = measured, count = loudness.len());
            let dots = if measuring { " \u{2026}" } else { "" };
            lines = lines
                .child(div().child(format!("{done}{dots}")))
                .child(muted(t!("normalization.normalized", count = count)));
            count > 0
        }
        _ => false,
    };
    let stale = info.is_some_and(|info| info.normalize_stale).then(|| warning(t!("normalization.stale")));

    let label = if normalized { t!("normalization.recalculate") } else { t!("normalization.normalize") };
    let normalize = small_button("normalize-cue", label, measured > 0 && !rows.locked, cx).on_click({
        let (store, id) = (store.clone(), cue.id);
        move |_, _: &mut Window, cx| {
            store.update(cx, |store, cx| store.edit(EditOp::Normalize { ids: vec![id] }, |_, _| {}, cx));
        }
    });
    // `variant="ghost" size="sm"`.
    let label = t!("normalization.remove");
    let setter = rows.setter.clone();
    let remove = ghost("normalize-remove", normalized && !rows.locked, cx)
        .accessibility_label(label.clone())
        .min_h(space(7.0))
        .px(space(2.5))
        .rounded(radius::MD)
        .on_click(move |_, _, cx| {
            setter.set(
                patch(|cue| match &mut cue.kind {
                    CueKind::Sound(sound) => sound.normalize_db = None,
                    CueKind::Playlist(playlist) => {
                        playlist.items.iter_mut().for_each(|item| item.normalize_db = None)
                    }
                    _ => {}
                }),
                false,
                cx,
            )
        })
        .child(outline_content().text(text::XS).child(label));
    let buttons = div().flex().flex_wrap().gap(space(1.5)).child(normalize).child(remove);
    FieldRow::new(t!("normalization.loudness")).field("normalize").child(lines).children(stale).child(buttons)
}
