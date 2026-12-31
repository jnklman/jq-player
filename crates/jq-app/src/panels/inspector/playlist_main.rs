//! The first tab of playlist cues: the items, the gap, loop and shuffle, the fades. With several playlists all but
//! the items. Each item opens its waveform, where the parts of its file it plays are arranged.

use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, Entity, TestSupportExt, Window, div, px, rgb};
use jq_show::paths::file_name;
use jq_show::{CueKind, PlaylistCue, PlaylistItem, Shuffle};

use super::edit::{CueEdit, Shared, patch};
use super::fades::fade_rows;
use super::item_overrides::item_overrides;
use super::rows::{FieldGroup, FieldRow, NumberRow, Rows, number_row, select_row, switch_row};
use crate::assets::Icon;
use crate::commands::{add_to_playlist, replace_playlist_file};
use crate::dialogs::DialogKind;
use crate::i18n::t;
use crate::model::CueInfo;
use crate::options::shuffle_choices;
use crate::store::Store;
use crate::theme::{StyleExt, color, font, space, text};
use crate::widgets::{Side, Tip, TipExt, ghost, ghost_with, icon, outline};

fn playlist(cue: &jq_show::Cue) -> Option<&PlaylistCue> {
    match &cue.kind {
        CueKind::Playlist(playlist) => Some(playlist),
        _ => None,
    }
}

/// The items with item `at` and the one `by` away swapped; `None` past either end.
pub fn moved(items: &[PlaylistItem], at: usize, by: isize) -> Option<Vec<PlaylistItem>> {
    let to = at.checked_add_signed(by).filter(|to| *to < items.len())?;
    if at >= items.len() {
        return None;
    }
    let mut items = items.to_vec();
    items.swap(at, to);
    Some(items)
}

/// What was arranged in an item's waveform: how many parts of its file it plays and how many triggers it has.
fn arranged(item: &PlaylistItem) -> Vec<String> {
    let (parts, triggers) = (item.parts.len(), item.marks.len());
    let parts = (parts > 0).then(|| t!("sound_tab.parts", count = parts));
    let triggers = (triggers > 0).then(|| t!("playlist.item_triggers", count = triggers));
    parts.into_iter().chain(triggers).collect()
}

/// The tab's groups; `info` is the one cue's (none for several).
pub fn playlist_main(
    edit: &CueEdit,
    rows: &Rows,
    store: &Entity<Store>,
    info: Option<&CueInfo>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<FieldGroup> {
    let mut groups = Vec::new();
    if let Some((cue, list)) = edit.single().and_then(|cue| playlist(cue).map(|list| (cue, list))) {
        groups.push(items_group(cue.id, list, rows, store, info));
    }
    let gap = NumberRow {
        unit: Some("s".into()),
        step: 0.5,
        min: Some(0.0),
        ..NumberRow::new("gap", t!("playlist.gap"))
    };
    let gap = number_row(
        rows,
        gap,
        edit.value(|cue| playlist(cue).map(|list| list.gap)),
        |cue, secs| {
            if let (CueKind::Playlist(list), Some(secs)) = (&mut cue.kind, secs) {
                list.gap = secs;
            }
        },
        window,
        cx,
    );
    let looping = switch_row(
        rows,
        "loop",
        t!("playlist.at_end"),
        t!("playlist.restart"),
        edit.value(|cue| playlist(cue).is_some_and(|list| list.looping)),
        rows.setter.write(|cue, on: &bool| {
            if let CueKind::Playlist(list) = &mut cue.kind {
                list.looping = *on;
            }
        }),
        window,
        cx,
    );
    let shuffle = match edit.value(|cue| playlist(cue).map(|list| list.shuffle)) {
        Shared::Same(Some(shuffle)) => Shared::Same(shuffle),
        _ => Shared::Mixed,
    };
    let shuffle = select_row(
        rows,
        "shuffle",
        t!("playlist.shuffle"),
        shuffle_choices(),
        shuffle,
        rows.setter.write(|cue, shuffle: &Shuffle| {
            if let CueKind::Playlist(list) = &mut cue.kind {
                list.shuffle = *shuffle;
            }
        }),
    );
    groups.push(FieldGroup::new(t!("inspector.tab.playback")).row(gap).row(looping).row(shuffle));
    groups.push(FieldGroup::new(t!("playlist.fades")).rows(fade_rows(
        edit,
        rows,
        Some(t!("playlist.per_item")),
        window,
        cx,
    )));
    groups
}

/// The items in playing order (or "random order"), with their count: per item its number (a warning while its file
/// is missing), its file's name, its waveform (in the primary colour while it plays parts of its file or has triggers;
/// also in show mode, to listen), its own settings, replace, up, down and remove; then "+ Item".
fn items_group(
    id: jq_show::CueId,
    list: &PlaylistCue,
    rows: &Rows,
    store: &Entity<Store>,
    info: Option<&CueInfo>,
) -> FieldGroup {
    let title = if list.shuffle == Shuffle::Off {
        t!("playlist.items_in_order")
    } else {
        t!("playlist.items_shuffled")
    };
    let count = list.items.len();
    let icon_button = |key: &str, at: usize, glyph: Icon, label: String, enabled: bool| {
        ghost(ElementId::NamedInteger(key.to_owned().into(), at as u64), enabled && !rows.locked)
            .with_icon(glyph, 19.2, label)
    };
    let lines: Vec<_> = list
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let number = i + 1;
            let missing = info.and_then(|info| info.missing_items.get(i).copied()).unwrap_or(false);
            let timing = info.and_then(|info| info.item_timing.get(i).cloned()).unwrap_or_default();
            let name = file_name(&item.file).to_owned();
            let mark = if missing {
                div()
                    .id(ElementId::NamedInteger("item-missing".into(), i as u64))
                    .role(gpui_kit::Role::Image)
                    .aria_label(t!("status.file_missing"))
                    .flex()
                    .justify_end()
                    .text_color(rgb(color::STOP_SOFT))
                    .child(icon(Icon::Warning, px(13.0 * 1.2)))
                    .test_support()
                    .into_any_element()
            } else {
                div().child(number.to_string()).into_any_element()
            };
            let tip = if missing {
                t!("playlist.file_missing", file = item.file.as_str())
            } else {
                item.file.clone()
            };
            let file = div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(space(1.0))
                .text_color(rgb(if missing { color::STOP_SOFT } else { color::FG_2 }))
                .child(
                    div()
                        .id(ElementId::NamedInteger("item-file".into(), i as u64))
                        .min_w_0()
                        .truncate()
                        .child(name)
                        .with_tip(Tip::new(tip).side(Side::Right)),
                );
            let waveform = {
                let store = store.clone();
                let arranged = arranged(item);
                let tint = if arranged.is_empty() { color::MUTED_FOREGROUND } else { color::PRIMARY };
                let tip = arranged.into_iter().chain([t!("cuemenu.edit_waveform")]).collect::<Vec<_>>();
                ghost_with(ElementId::NamedInteger("item-waveform".into(), i as u64), !missing, tint)
                    .with_icon(Icon::Waveform, 19.2, t!("playlist.item_waveform", number = number))
                    .with_tip(Tip::new(tip.join(" · ")))
                    .on_click(move |_, _, cx| {
                        store.update(cx, |store, cx| store.open_dialog(DialogKind::ItemWaveform(id, i), cx))
                    })
            };
            let replace = {
                let store = store.clone();
                icon_button("item-replace", i, Icon::Swap, t!("playlist.replace_item", number = number), true)
                    .with_tip(Tip::new(t!("cuemenu.replace_file")))
                    .on_click(move |_, window, cx| replace_playlist_file(&store, id, i, window, cx))
            };
            let move_by = |by: isize| {
                let setter = rows.setter.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                    setter.set(
                        patch(move |cue| {
                            if let CueKind::Playlist(list) = &mut cue.kind
                                && let Some(items) = moved(&list.items, i, by)
                            {
                                list.items = items;
                            }
                        }),
                        false,
                        cx,
                    )
                }
            };
            let up = icon_button("item-up", i, Icon::CaretUp, t!("playlist.item_up", number = number), i > 0)
                .on_click(move_by(-1));
            let down = icon_button(
                "item-down",
                i,
                Icon::CaretDown,
                t!("playlist.item_down", number = number),
                number < count,
            )
            .on_click(move_by(1));
            let setter = rows.setter.clone();
            let remove =
                icon_button("item-remove", i, Icon::X, t!("playlist.remove_item", number = number), true)
                    .on_click(move |_, _, cx| {
                        setter.set(
                            patch(move |cue| {
                                if let CueKind::Playlist(list) = &mut cue.kind
                                    && i < list.items.len()
                                {
                                    list.items.remove(i);
                                }
                            }),
                            false,
                            cx,
                        )
                    });
            div()
                .flex()
                .items_center()
                .gap(space(1.5))
                .text(text::arbitrary(13.0))
                .child(
                    div()
                        .w(space(6.0))
                        .flex_none()
                        .text_right()
                        .font_family(font::MONO)
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(mark),
                )
                .child(file)
                .child(waveform)
                .child(item_overrides(id, list, i, &timing, &rows.setter, store, rows.locked))
                .child(replace)
                .child(up)
                .child(down)
                .child(remove)
        })
        .collect();
    let store = store.clone();
    let add = outline("playlist-add", !rows.locked)
        .small(t!("playlist.add_item"))
        .on_click(move |_, window, cx| add_to_playlist(&store, id, None, window, cx));
    FieldGroup::new(title)
        .aside(t!("status.items", count = count))
        .row(FieldRow::bare().field("files").children(lines).child(div().flex().child(add)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_tells_what_was_arranged_in_it() {
        let mut item = PlaylistItem::new("a.wav");
        assert!(arranged(&item).is_empty());
        item.marks = vec![jq_show::Mark::trigger(1.0, None), jq_show::Mark::trigger(2.0, None)];
        assert_eq!(arranged(&item), [t!("playlist.item_triggers", count = 2)]);
        item.parts = vec![jq_show::Part::file(0.0, 4.0)];
        assert_eq!(
            arranged(&item),
            [t!("sound_tab.parts", count = 1), t!("playlist.item_triggers", count = 2)]
        );
    }

    #[test]
    fn items_move_within_the_list() {
        let items: Vec<PlaylistItem> = ["a", "b", "c"].map(PlaylistItem::new).to_vec();
        let files = |items: Vec<PlaylistItem>| items.into_iter().map(|item| item.file).collect::<Vec<_>>();
        assert_eq!(files(moved(&items, 0, 1).unwrap()), ["b", "a", "c"]);
        assert_eq!(files(moved(&items, 2, -1).unwrap()), ["a", "c", "b"]);
        assert!(moved(&items, 0, -1).is_none());
        assert!(moved(&items, 2, 1).is_none());
        assert!(moved(&items, 7, -1).is_none());
    }
}
