//! The cue libraries tab (`LibraryTab.svelte`): the bundled and installed libraries of this machine, each with its
//! description and facts (or why it cannot be used), whether it is offered when adding cues, and editing (own ones),
//! copying to edit (the others), exporting and removing (installed ones); then a new library of one's own, installing
//! one from a file, the libraries folder and reading it again. Everything applies at once, not with "Apply" (the
//! group's badge says so), also in show mode: shows never depend on a library.

use gpui_kit::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, Pixels, ScrollHandle, SharedString, TestSupportExt, Window,
    canvas, div, point, px, rgb,
};
use jq_backend::library::{LibrarySummary, Source};

use super::SettingsDialog;
use super::search::{Badge, Panel};
use crate::assets::Icon;
use crate::dialogs::DialogKind;
use crate::errors::detail_text;
use crate::i18n::t;
use crate::library::{
    copy_library, export_library, localized, new_library, open_library_folder, pick_library_file,
    remove_library,
};
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{Button, Tip, TipExt, ghost, hint, icon, outline, outline_content, switch};

/// Keeps the rows after the list of libraries where they are when the list changes length (a new library, a copy, one
/// installed or removed): the browser's scroll anchoring, which GPUI lacks. Without it a new row pushes "New library"
/// down under the pointer that clicked it. A marker in the "New library" row remembers where it was drawn and how long
/// the list was; drawn again after the list changed while it was in view, it scrolls by how far it moved (the next
/// frame shows it, the editor opening over it meanwhile).
#[derive(Clone, Default)]
pub struct ListAnchor(Rc<Cell<Option<(usize, Pixels)>>>);

impl ListAnchor {
    /// The marker, in a list of `count` libraries, in the area scrolled by `scroll`.
    fn marker(&self, count: usize, scroll: ScrollHandle) -> impl IntoElement + use<> {
        let anchor = self.0.clone();
        canvas(
            move |bounds, window, _| {
                let y = bounds.origin.y;
                if let Some((before, was)) = anchor.get()
                    && before != count
                    && was != y
                {
                    let view = scroll.bounds();
                    if view.top() <= was && was <= view.bottom() {
                        let offset = scroll.offset();
                        let most = scroll.max_offset().y;
                        let target = (offset.y - (y - was)).clamp(-most, px(0.0));
                        scroll.set_offset(point(offset.x, target));
                        anchor.set(Some((count, y + (target - offset.y))));
                        window.refresh();
                        return;
                    }
                }
                anchor.set(Some((count, y)));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0()
    }
}

/// A `size="sm"` button: `min-h-7 rounded-md px-2.5 text-xs`.
fn small(button: Button, label: String) -> Button {
    let label: SharedString = label.into();
    button
        .min_h(space(7.0))
        .px(space(2.5))
        .rounded(radius::MD)
        .accessibility_label(label.clone())
        .child(outline_content().text(text::XS).child(label))
}

/// A row's facts (`meta`): author, revision, preset count and languages.
fn meta(library: &LibrarySummary) -> String {
    [
        (!library.author.is_empty()).then(|| t!("library.by", author = library.author.as_str())),
        Some(t!("library.revision", revision = library.revision)),
        Some(t!("library.preset_count", count = library.presets)),
        (!library.languages.is_empty()).then(|| library.languages.join(", ").to_uppercase()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// Opens library `id` to edit (`ui.libraryEditor = id`).
fn edit(store: &Entity<Store>, id: uuid::Uuid, cx: &mut App) {
    store.update(cx, |store, cx| store.open_dialog(DialogKind::LibraryEditor(id), cx));
}

/// A listener for a button of the tab, given the store.
fn on(
    store: &Entity<Store>,
    act: impl Fn(&Entity<Store>, &mut Window, &mut App) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let store = store.clone();
    move |_, window, cx| act(&store, window, cx)
}

fn library_row(
    at: usize,
    library: &LibrarySummary,
    store: &Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id = |part: &str| gpui_kit::ElementId::Name(format!("library-{part}-{at}").into());
    let mut parts: Vec<AnyElement> = Vec::new();
    if let Some(error) = &library.error {
        let error = serde_json::json!({ "kind": "library_file", "path": library.file, "error": error });
        parts.push(
            div()
                .flex()
                .items_start()
                .gap(space(2.0))
                .text(text::XS)
                .text_color(rgb(color::STOP_SOFT))
                .child(div().flex_none().mt(space(0.5)).child(icon(Icon::Warning, px(14.0))))
                .child(div().min_w_0().child(t!("library_tab.broken", error = detail_text(&error))))
                .into_any_element(),
        );
    } else {
        let description = localized(&library.description);
        if !description.is_empty() {
            parts.push(
                div()
                    .text(text::XS)
                    .line_height(gpui_kit::relative(1.5))
                    .text_color(rgb(color::FG_2))
                    .child(description)
                    .into_any_element(),
            );
        }
        parts.push(hint(meta(library)).into_any_element());
        if !library.active {
            parts.push(hint(t!("library_tab.superseded")).into_any_element());
        }
    }

    let mut controls: Vec<AnyElement> = Vec::new();
    if let (Some(library_id), true) = (library.id, library.active) {
        // `<Label>` around the switch: a click on its text switches too.
        let enabled = library.enabled;
        let set = move |store: &Entity<Store>, on: bool, cx: &mut App| {
            store.update(cx, |store, cx| {
                store.change_libraries(
                    |libraries| {
                        libraries.set_enabled(library_id, on);
                        Ok(())
                    },
                    cx,
                )
            });
        };
        let toggle = {
            let store = store.clone();
            switch(
                format!("library-offer-{at}"),
                enabled,
                false,
                t!("library_tab.offer").into(),
                move |on, _, cx| set(&store, on, cx),
                window,
                cx,
            )
        };
        controls.push(
            div()
                .id(id("offer-label"))
                .flex()
                .items_center()
                .gap(space(2.0))
                .text(text::SM)
                .text_color(rgb(color::FG_2))
                .cursor_pointer()
                .on_click(on(store, move |store, _, cx| set(store, !enabled, cx)))
                .child(toggle)
                .child(t!("library_tab.offer"))
                .test_support()
                .into_any_element(),
        );
        if library.own {
            controls.push(
                small(outline(id("edit"), true), t!("library_tab.edit"))
                    .on_click(on(store, move |store, _, cx| edit(store, library_id, cx)))
                    .into_any_element(),
            );
        } else {
            let name = library.name.clone();
            controls.push(
                div()
                    .id(id("copy-tip"))
                    .flex()
                    .with_tip(Tip::new(t!("library_tab.copy_tip")))
                    .child(small(ghost(id("copy"), true), t!("library_tab.copy")).on_click(on(
                        store,
                        move |store, _, cx| {
                            if let Some(copy) = copy_library(store, library_id, &name, cx) {
                                edit(store, copy, cx);
                            }
                        },
                    )))
                    .into_any_element(),
            );
        }
        let english = library.name.get("en").to_owned();
        controls.push(
            small(ghost(id("export"), true), t!("library_tab.export"))
                .on_click(on(store, move |store, window, cx| {
                    export_library(store, library_id, &english, window, cx)
                }))
                .into_any_element(),
        );
    }
    if library.source == Source::Installed {
        let summary = library.clone();
        controls.push(
            small(ghost(id("remove"), true), t!("library_tab.remove"))
                .on_click(on(store, move |store, _, cx| remove_library(store, &summary, cx)))
                .into_any_element(),
        );
    }
    if !controls.is_empty() {
        parts.push(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space(3.0))
                .pt(space(0.5))
                .children(controls)
                .into_any_element(),
        );
    }
    div().flex().flex_col().gap(space(1.5)).children(parts).into_any_element()
}

pub fn library_tab(
    this: &mut SettingsDialog,
    panel: &mut Panel,
    window: &mut Window,
    cx: &mut Context<SettingsDialog>,
) {
    let store = this.store.clone();
    let view = store.read(cx).library_view.clone();
    let list = view.as_ref().map(|view| view.libraries.clone()).unwrap_or_default();
    let folder = view.and_then(|view| view.folder);

    panel.description(t!("library_tab.description"));
    panel.group_with(Some(t!("library_tab.installed")), Some(Badge::Now), None);
    for (at, library) in list.iter().enumerate() {
        let label = if library.id.is_some() { localized(&library.name) } else { library.file.clone() };
        let keywords = format!("{} {} {}", t!("library_tab.keywords"), library.file, library.author);
        let badge = match (library.source, library.own) {
            (Source::Bundled, _) => Some(Badge::Bundled),
            (_, true) => Some(Badge::Own),
            _ => None,
        };
        panel.row_with(label, keywords, badge, || library_row(at, library, &store, window, cx));
    }

    panel.group(Some(t!("library_tab.add")));
    let marker = this.fields.library_anchor.marker(list.len(), this.scroll.clone());
    panel.row(t!("library_tab.new"), t!("library_tab.new_keywords"), || {
        let new = small(outline("library-new", true), t!("library_tab.new_button")).on_click(on(
            &store,
            |store, _, cx| {
                if let Some(made) = new_library(store, cx) {
                    edit(store, made, cx);
                }
            },
        ));
        div()
            .relative()
            .flex()
            .flex_col()
            .gap(space(1.5))
            .child(marker)
            .child(div().flex().child(new))
            .child(hint(t!("library_tab.new_hint")))
            .into_any_element()
    });
    panel.row(t!("library_tab.import"), t!("library_tab.import_keywords"), || {
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(space(2.0))
            .child(
                small(outline("library-import", true), t!("library_tab.import_button"))
                    .on_click(on(&store, |store, window, cx| pick_library_file(store, window, cx))),
            )
            .child(
                small(ghost("library-open-folder", true), t!("library_tab.open_folder"))
                    .on_click(on(&store, |store, _, cx| open_library_folder(store, cx))),
            )
            .child(small(ghost("library-rescan", true), t!("library_tab.rescan")).on_click(on(
                &store,
                |store, _, cx| {
                    store.update(cx, |store, cx| {
                        store.change_libraries(
                            |libraries| {
                                libraries.rescan();
                                Ok(())
                            },
                            cx,
                        )
                    })
                },
            )));
        div()
            .flex()
            .flex_col()
            .gap(space(1.5))
            .child(buttons)
            .child(hint(t!("library_tab.import_hint")))
            .children(folder.map(|folder| {
                div()
                    .id("library-folder")
                    .font_family(font::MONO)
                    .text_size(px(11.0))
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(folder.display().to_string())
            }))
            .into_any_element()
    });
}
