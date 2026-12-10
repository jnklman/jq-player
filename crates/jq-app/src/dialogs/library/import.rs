//! A cue library file to install: opened by the settings' "Install library …" with the file picked, and at start with a
//! library file given on the command line (double-clicked in the file manager); it works without a show. The file is
//! read off the UI thread; then its name, author, revision, preset count and devices, description, homepage, how it
//! compares with what is installed, and its presets by category. "Install" (or "Replace" where it is installed already)
//! copies it into the libraries folder (also off the UI thread), says so in a notice and closes; a refusal is an error
//! notice.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle,
    FontWeight, Render, Role, ScrollHandle, SharedString, TestSupportExt, Window, div, px, radians, rgb,
};
use jq_backend::library::{Comparison, Inspection};
use jq_library::Library;

use super::type_icon;
use crate::assets::Icon;
use crate::errors::error_text;
use crate::i18n::t;
use crate::library::{Values, localized, param_values, preset_title};
use crate::store::Store;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{
    DialogView, HoverBar, close_button, dialog_body, dialog_box, dialog_footer, dialog_header, hint, icon,
    outline, outline_content, primary,
};

/// The dialog's width.
const WIDTH: f32 = 640.0;
/// The dialog's height, at most the window less 32 px.
const HEIGHT: f32 = 608.0;

/// What is known of the file.
enum Read {
    Reading,
    Ready(Box<Inspection>),
    /// Why it cannot be installed, as worded.
    Failed(String),
}

pub struct LibraryImportDialog {
    store: Entity<Store>,
    path: PathBuf,
    read: Read,
    installing: bool,
    close: FocusHandle,
    scroll: ScrollHandle,
    bar: HoverBar,
}

impl EventEmitter<DismissEvent> for LibraryImportDialog {}

impl LibraryImportDialog {
    pub fn new(store: Entity<Store>, path: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut dialog = Self {
            store,
            path,
            read: Read::Reading,
            installing: false,
            close: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
        };
        dialog.inspect(cx);
        dialog
    }

    /// Shows another file in place of this one (a second one opened while this one is shown).
    pub fn show_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.path = path;
        self.read = Read::Reading;
        self.installing = false;
        self.inspect(cx);
        cx.notify();
    }

    /// Reads the file off the UI thread; only the answer for the file shown now is kept.
    fn inspect(&mut self, cx: &mut Context<Self>) {
        let Some(libraries) = self.store.read(cx).libraries().cloned() else {
            self.read = Read::Failed(t!("error.no_library_folder"));
            return;
        };
        let path = self.path.clone();
        let read = cx.background_executor().spawn(async move { libraries.inspect(&path) });
        let asked = self.path.clone();
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                if this.path != asked {
                    return;
                }
                this.read = match read {
                    Ok(inspection) => Read::Ready(Box::new(inspection)),
                    Err(e) => Read::Failed(error_text(&e)),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Copies the file into the libraries folder, says so and closes; a refusal is an error notice and keeps the
    /// dialog.
    fn install(&mut self, cx: &mut Context<Self>) {
        let Read::Ready(inspection) = &self.read else {
            return;
        };
        if self.installing {
            return;
        }
        let Some(libraries) = self.store.read(cx).libraries().cloned() else {
            return;
        };
        self.installing = true;
        cx.notify();
        let name = localized(&inspection.library.name);
        let (path, asked) = (self.path.clone(), self.path.clone());
        let done = cx.background_executor().spawn(async move { libraries.install(&path) });
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let done = done.await;
            let installed = done.is_ok();
            store.update(cx, |store, cx| match done {
                Ok(()) => {
                    store.change_libraries(|_| Ok(()), cx);
                    store.warn_with("library.installed", vec![("name", name)], cx);
                }
                Err(e) => store.fail(e, cx),
            });
            let _ = this.update(cx, |this, cx| {
                // Another file is shown by now ([`Self::show_file`]): it stays.
                if this.path != asked {
                    return;
                }
                this.installing = false;
                if installed {
                    cx.emit(DismissEvent);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn file_name(&self) -> String {
        self.path
            .file_name()
            .map_or_else(|| self.path.display().to_string(), |name| name.to_string_lossy().into())
    }

    /// The error box (13 px on `panel_2`, bordered in `stop_line`; an alert for accessibility clients).
    fn failed(&self, error: &str) -> AnyElement {
        div()
            .id("library-import-error")
            .role(Role::Alert)
            .m(space(4.0))
            .flex()
            .items_start()
            .gap(space(3.0))
            .rounded(radius::SM)
            .border_1()
            .border_color(rgb(color::STOP_LINE))
            .bg(rgb(color::PANEL_2))
            .px(space(4.0))
            .py(space(3.0))
            .text(text::arbitrary(13.0))
            .child(
                div()
                    .flex_none()
                    .mt(space(0.5))
                    .text_color(rgb(color::STOP_SOFT))
                    .child(icon(Icon::Warning, px(16.0))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(space(1.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t!("library.unusable", file = self.file_name())),
                    )
                    .child(div().text_color(rgb(color::FG_2)).child(error.to_owned())),
            )
            .test_support()
            .into_any_element()
    }

    /// "Reading the library …" with its turning circle (still with reduced motion).
    fn reading(cx: &App) -> AnyElement {
        let spinner = icon(Icon::CircleNotch, px(16.0));
        let spinner = if cx.reduce_motion() {
            spinner.into_any_element()
        } else {
            spinner
                .with_animation(
                    "library-import-spin",
                    Animation::new(Duration::from_secs(1)).repeat(),
                    |icon, progress| icon.rotate(radians(progress * std::f32::consts::TAU)),
                )
                .into_any_element()
        };
        div()
            .id("library-import-reading")
            .flex()
            .items_center()
            .gap(space(2.0))
            .p(space(4.0))
            .text(text::arbitrary(13.0))
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(spinner)
            .child(t!("library.reading"))
            .test_support()
            .into_any_element()
    }

    /// The library's head and its presets by category.
    fn contents(inspection: &Inspection) -> Vec<AnyElement> {
        let library = &inspection.library;
        let meta = [
            (!library.author.is_empty()).then(|| t!("library.by", author = library.author.as_str())),
            Some(t!("library.revision", revision = library.revision)),
            Some(t!("library.preset_count", count = library.presets.len())),
            (!library.devices.is_empty()).then(|| {
                library
                    .devices
                    .iter()
                    .map(|device| format!("{} :{}", localized(&device.name), device.port))
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let description = localized(&library.description);
        let (comparison, older) = match inspection.comparison {
            Comparison::New => (t!("library.compare.new"), false),
            Comparison::Newer => {
                (t!("library.compare.newer", installed = inspection.installed.unwrap_or(0)), false)
            }
            Comparison::Same => (t!("library.compare.same"), false),
            Comparison::Older => {
                (t!("library.compare.older", installed = inspection.installed.unwrap_or(0)), true)
            }
        };
        let head = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(space(2.0))
            .border_b_1()
            .border_color(rgb(color::LINE))
            .p(space(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space(3.0))
                    .child(
                        div().flex_none().text_color(rgb(color::PRIMARY)).child(icon(Icon::Books, px(32.0))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .id("library-import-name")
                                    .text(text::BASE)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(localized(&library.name))
                                    .test_support(),
                            )
                            .child(hint(meta)),
                    ),
            )
            .when(!description.is_empty(), |this| {
                this.child(
                    div()
                        .text(text::arbitrary(13.0))
                        .line_height(gpui_kit::relative(1.5))
                        .text_color(rgb(color::FG_2))
                        .child(description),
                )
            })
            .when(!library.homepage.is_empty(), |this| {
                this.child(
                    div()
                        .font_family(font::MONO)
                        .text_size(px(11.0))
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(library.homepage.clone()),
                )
            })
            .child(
                div()
                    .id("library-import-comparison")
                    .role(Role::Status)
                    .aria_label(SharedString::from(comparison.clone()))
                    .text(text::arbitrary(13.0))
                    .text_color(rgb(if older { color::STOP_SOFT } else { color::FG_2 }))
                    .child(comparison)
                    .test_support(),
            );
        let mut children = vec![head.into_any_element()];
        for (name, presets) in groups(library) {
            children.push(
                div()
                    .px(space(4.0))
                    .pt(space(3.0))
                    .pb(space(1.0))
                    .text(text::XS)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(name.to_uppercase())
                    .into_any_element(),
            );
            let rows = presets.into_iter().map(|index| {
                let preset = &library.presets[index];
                let kind = preset.cue.get("type").and_then(|kind| kind.as_str()).unwrap_or_default();
                let description = localized(&preset.description);
                div()
                    .id(("library-import-preset", index))
                    .flex()
                    .items_start()
                    .gap(space(2.5))
                    .rounded(radius::SM)
                    .px(space(2.0))
                    .py(space(1.0))
                    .child(
                        div()
                            .flex_none()
                            .mt(space(0.5))
                            .text_color(rgb(color::MUTED_FOREGROUND))
                            .child(icon(type_icon(kind).unwrap_or(Icon::Books), px(16.0))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text(text::arbitrary(13.0))
                                    .child(preset_title(preset, &param_values(preset, &Values::new()))),
                            )
                            .when(!description.is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(rgb(color::MUTED_FOREGROUND))
                                        .child(description),
                                )
                            }),
                    )
                    .test_support()
            });
            children.push(
                div().flex().flex_col().px(space(2.0)).pb(space(1.0)).children(rows).into_any_element(),
            );
        }
        children
    }
}

/// The presets by category: the library's categories in their order, then those of no known category
/// under "Other"; empty categories left out. Each preset by its index.
fn groups(library: &Library) -> Vec<(String, Vec<usize>)> {
    let in_category = |category: Option<&str>| -> Vec<usize> {
        (0..library.presets.len()).filter(|&i| library.presets[i].category.as_deref() == category).collect()
    };
    let mut named: Vec<(String, Vec<usize>)> = library
        .categories
        .iter()
        .map(|category| (localized(&category.name), in_category(Some(category.id.as_str()))))
        .collect();
    let other: Vec<usize> = (0..library.presets.len())
        .filter(|&i| {
            let category = library.presets[i].category.as_deref();
            !library.categories.iter().any(|known| Some(known.id.as_str()) == category)
        })
        .collect();
    if !other.is_empty() {
        named.push((t!("library.uncategorized"), other));
    }
    named.retain(|(_, presets)| !presets.is_empty());
    named
}

impl DialogView for LibraryImportDialog {
    fn label(&self, _: &App) -> SharedString {
        t!("library.import_title").into()
    }

    fn initial_focus(&self, _: &App) -> FocusHandle {
        self.close.clone()
    }

    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }
}

impl Render for LibraryImportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content: Vec<AnyElement> = match &self.read {
            Read::Reading => vec![Self::reading(cx)],
            Read::Failed(error) => vec![self.failed(error)],
            Read::Ready(inspection) => Self::contents(inspection),
        };
        let (can_install, label) = match &self.read {
            Read::Ready(inspection) if inspection.comparison != Comparison::New => {
                (!self.installing, t!("library.replace"))
            }
            Read::Ready(_) => (!self.installing, t!("library.install")),
            _ => (false, t!("library.install")),
        };
        let body = dialog_body(
            &self.scroll,
            |this: &mut Self| &mut this.bar,
            &self.bar,
            div().flex().flex_col().children(content),
            cx,
        )
        .flex_1();
        let height = (window.viewport_size().height - space(8.0)).min(px(HEIGHT));
        dialog_box("library-import-dialog", px(WIDTH), window)
            .h(height)
            .child(
                dialog_header(t!("library.import_title")).child(
                    close_button(&self.close)
                        .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
                ),
            )
            .child(body)
            .child(
                dialog_footer()
                    .items_center()
                    .child(hint(self.file_name()).mr_auto().min_w_0().flex_1().truncate())
                    .child(
                        outline("library-import-cancel", true)
                            .accessibility_label(t!("common.cancel"))
                            .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx)))
                            .child(outline_content().child(t!("common.cancel"))),
                    )
                    .child(
                        primary("library-import-install")
                            .min_h(space(8.0))
                            .px(space(3.0))
                            .disabled(!can_install)
                            .accessibility_label(label.clone())
                            .on_click(cx.listener(|this, _, _, cx| this.install(cx)))
                            .child(outline_content().child(label)),
                    ),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, WindowHandle};
    use jq_backend::channel::Backend;
    use jq_backend::library::Libraries;

    use super::*;

    /// A library file of `revision` in a folder of its own; the folder is the libraries folder's sibling.
    fn library_file(name: &str, revision: u32) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("jq-app-import-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A bundled library under an id of its own.
        let bundled = Libraries::load(None, None, None);
        let id = bundled.view().libraries.iter().find_map(|summary| summary.id).expect("a bundled library");
        let mut library = (*bundled.library(id).unwrap()).clone();
        library.id = uuid::Uuid::new_v4();
        library.revision = revision;
        let file = dir.join("test.jqlibrary");
        std::fs::write(&file, serde_json::to_vec(&library).unwrap()).unwrap();
        (dir.join("installed"), file)
    }

    fn dialog(
        cx: &mut TestAppContext,
        installed: PathBuf,
        file: PathBuf,
    ) -> (WindowHandle<LibraryImportDialog>, Entity<Store>) {
        crate::theme::init_test(cx);
        let (tx, _rx) = std::sync::mpsc::channel();
        let libraries = Arc::new(Libraries::load(Some(installed), None, None));
        let store = cx.new(|_| Store::new(Backend::new(tx), None).with_libraries(libraries));
        let opened = store.clone();
        let window = cx.add_window(move |_, cx| LibraryImportDialog::new(opened, file, cx));
        (window, store)
    }

    /// The file is read and shown with its presets by category; Install puts it among the libraries.
    #[gpui_kit::test]
    fn reads_and_installs(cx: &mut TestAppContext) {
        let (installed, file) = library_file("installs", 3);
        let (window, store) = dialog(cx, installed.clone(), file);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("library-import-reading").is_some());
            assert_eq!(window.find("library-import-install").disabled(), Some(true));
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("library-import-name").is_some());
            assert!(window.try_find(("library-import-preset", 0usize)).is_some());
            assert_ne!(window.find("library-import-install").disabled(), Some(true));
            window.click("library-import-install", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let (listed, notices) = store.read_with(cx, |store, _| {
            let view = store.library_view.as_ref().unwrap();
            let installed = view
                .libraries
                .iter()
                .filter(|library| library.source == jq_backend::library::Source::Installed);
            (installed.count(), store.notices.shown().len())
        });
        assert_eq!((listed, notices), (1, 1), "installed, listed and said");
        let _ = std::fs::remove_dir_all(installed.parent().unwrap());
    }

    /// A file that cannot be read says why, and cannot be installed.
    #[gpui_kit::test]
    fn a_broken_file_says_why(cx: &mut TestAppContext) {
        let (installed, file) = library_file("broken", 1);
        std::fs::write(&file, b"not a library").unwrap();
        let (window, _) = dialog(cx, installed.clone(), file);
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("library-import-error").is_some());
            assert_eq!(window.find("library-import-install").disabled(), Some(true));
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(installed.parent().unwrap());
    }

    #[test]
    fn groups_by_category_then_other() {
        let library: Library = serde_json::from_value(serde_json::json!({
            "format": "jqlibrary", "version": 1, "id": "6f0c8f0e-5b7b-4a52-9d55-6f1f5b0b9c12",
            "name": { "en": "L" }, "revision": 1,
            "categories": [{ "id": "a", "name": { "en": "A" } }, { "id": "b", "name": { "en": "B" } }],
            "presets": [
                { "id": "1", "revision": 1, "title": { "en": "x" }, "cue": { "type": "wait" } },
                { "id": "2", "revision": 1, "title": { "en": "y" }, "category": "a", "cue": { "type": "wait" } }
            ]
        }))
        .unwrap();
        let groups = groups(&library);
        assert_eq!(groups, vec![("A".to_owned(), vec![1]), (t!("library.uncategorized"), vec![0])]);
    }

    /// Another file opened while one is being installed: the dialog stays and shows it.
    #[gpui_kit::test]
    fn a_file_shown_during_an_install_stays(cx: &mut TestAppContext) {
        let (installed, file) = library_file("second", 1);
        let second = file.with_file_name("second.jqlibrary");
        std::fs::copy(&file, &second).unwrap();
        let (window, _) = dialog(cx, installed.clone(), file);
        let closed = std::rc::Rc::new(std::cell::Cell::new(false));
        let view = window.root(cx).unwrap();
        cx.update(|cx| {
            let closed = closed.clone();
            cx.subscribe(&view, move |_, _: &DismissEvent, _| closed.set(true)).detach();
        });
        cx.run_until_parked();
        window
            .update(cx, |dialog, _, cx| {
                dialog.install(cx);
                assert!(dialog.installing);
                dialog.show_file(second.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(!closed.get());
        window
            .update(cx, |dialog, _, _| {
                assert_eq!(dialog.path, second);
                assert!(matches!(dialog.read, Read::Ready(_)) && !dialog.installing);
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(installed.parent().unwrap());
    }
}
