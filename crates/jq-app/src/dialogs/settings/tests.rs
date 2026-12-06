use std::sync::mpsc::Receiver;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, WindowHandle};
use jq_backend::channel::Backend;

use super::*;
use crate::model::{ShowModel, View};

fn dialog(
    cx: &mut TestAppContext,
    tab: Option<SettingsTab>,
) -> (WindowHandle<SettingsDialog>, Receiver<Request>) {
    crate::theme::init_test(cx);
    let (tx, rx) = std::sync::mpsc::channel();
    let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(View::default()))));
    let window =
        cx.add_window(|window, cx| SettingsDialog::new(store, WeakEntity::new_invalid(), tab, window, cx));
    (window, rx)
}

fn sent(rx: &Receiver<Request>) -> Vec<LocalSettings> {
    rx.try_iter()
        .filter_map(|request| match request {
            Request::SetSettings(settings, _) => Some(*settings),
            _ => None,
        })
        .collect()
}

fn found(window: &mut Window, id: &str) -> bool {
    window.try_find(gpui_kit::ElementId::Name(id.to_owned().into())).is_some()
}

/// The open tab shows; a click on another opens it. A change counts in the footer and marks its tab; "Apply" sends
/// the settings and the dialog stays open.
#[gpui_kit::test]
fn edits_and_applies_the_settings(cx: &mut TestAppContext) {
    let (window, rx) = dialog(cx, None);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "settings-panel-device"));
        assert!(!found(window, "settings-panel-show"));
        window.click("settings-tab-show", cx);
        window.render_frame(cx);
        assert!(found(window, "settings-panel-show"));
        assert!(!found(window, "settings-changed-show"));
        // Nothing changed: nothing to apply.
        window.click("dialog-apply", cx);
    })
    .unwrap();
    assert!(sent(&rx).is_empty());
    window
        .update(cx, |dialog, _, cx| {
            dialog.draft.fade_all = 7.5;
            dialog.draft.wheel = jq_core::WheelMode::Playhead;
            assert!(dialog.draft_state(cx).can_apply());
            cx.notify();
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "settings-changed-show") && found(window, "settings-changed-ui"));
        assert!(!found(window, "settings-changed-media"));
        window.click("dialog-apply", cx);
    })
    .unwrap();
    let sent = sent(&rx);
    let [settings] = &sent[..] else {
        panic!("one change: {sent:?}");
    };
    assert_eq!((settings.fade_all, settings.wheel), (7.5, jq_core::WheelMode::Playhead));
    assert!(window.update(cx, |dialog, _, _| dialog.saving).unwrap(), "waits for the answer, still open");
}

/// A search shows every tab with hits, only the rows it finds; Enter opens the first hit's tab and ends it, Esc
/// clears it first.
#[gpui_kit::test]
fn the_search_finds_rows_in_every_tab(cx: &mut TestAppContext) {
    let (window, _rx) = dialog(cx, Some(SettingsTab::Device));
    let peak_cache = format!("setting-{}", t!("media_tab.peak_cache"));
    let watch = format!("setting-{}", t!("media_tab.watch"));
    window
        .update(cx, |dialog, window, cx| {
            dialog.search.update(cx, |search, cx| search.set_value(t!("media_tab.peak_cache"), window, cx));
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "settings-panel-media"));
        assert!(!found(window, "settings-panel-device"));
        assert!(found(window, &peak_cache));
        assert!(!found(window, &watch), "a row the search leaves out");
    })
    .unwrap();
    window
        .update(cx, |dialog, window, cx| {
            dialog.open_first_hit(window, cx);
            assert_eq!(dialog.tab, SettingsTab::Media);
            assert!(dialog.query(cx).is_empty());
        })
        .unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, &watch), "the whole tab again");
    })
    .unwrap();
    window
        .update(cx, |dialog, window, cx| {
            dialog.search.update(cx, |search, cx| {
                search.set_value("nothing like this", window, cx);
                search.focus(window, cx);
            });
            dialog.escape(window, cx);
            assert!(dialog.query(cx).is_empty(), "Esc clears the search");
        })
        .unwrap();
}

/// The audio menu opens the dialog at the device tab.
#[gpui_kit::test]
fn opens_at_a_tab(cx: &mut TestAppContext) {
    let (window, _rx) = dialog(cx, Some(SettingsTab::Media));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(found(window, "settings-panel-media"));
    })
    .unwrap();
}
