//! The box of a cue made from a library preset.

use super::*;

/// A cue made from the bundled X32 library's "ch-mute" preset, compared as `state` says; the store has the bundled
/// libraries.
fn preset_harness(state: Option<crate::model::PresetState>, cx: &mut TestAppContext) -> (Harness, CueId) {
    let libraries = std::sync::Arc::new(jq_backend::library::Libraries::load(None, None, None));
    let view = libraries.view();
    let x32 =
        view.libraries.iter().find(|summary| summary.file == "x32.jqlibrary").and_then(|summary| summary.id);
    let mut cue = wait("1");
    cue.preset = Some(jq_show::PresetRef {
        library: x32.expect("the bundled X32 library"),
        preset: "ch-mute".into(),
        revision: 1,
        params: Default::default(),
    });
    let id = cue.id;
    let info = CueInfo { preset: state, ..CueInfo::default() };
    let harness = harness_with(vec![cue], |view| drop(view.cue_info.insert(id, info)), Some(libraries), cx);
    select(&harness.1, &[id], cx);
    frame(harness.0, cx);
    (harness, id)
}

/// The preset box opens on its summary; without the library it says so.
#[gpui_kit::test]
fn the_preset_box_without_its_library(cx: &mut TestAppContext) {
    let ((window, _, _), _) = preset_harness(Some(crate::model::PresetState::Missing), cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("preset-box").is_some());
        assert!(window.try_find("preset-missing").is_none(), "closed at first");
        window.click("preset-summary", cx);
        window.render_frame(cx);
        assert!(window.try_find("preset-missing").is_some());
    })
    .unwrap();
}

/// A changed field is reset on its own or with all the others; detaching forgets the preset; the parameters apply
/// only once changed.
#[gpui_kit::test]
fn the_preset_box_resets_and_detaches(cx: &mut TestAppContext) {
    let library = jq_library::Text(Default::default());
    let state = crate::model::PresetState::Linked {
        library: library.clone(),
        title: library,
        modified: vec!["title".into()],
        update: None,
    };
    let ((window, _, requests), id) = preset_harness(Some(state), cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("preset-summary", cx);
        window.render_frame(cx);
        assert_eq!(window.find("preset-apply").disabled(), Some(true), "nothing changed");
        assert!(window.try_find(("preset-param", 1usize)).is_some(), "the choice of the preset's form");
        window.click(("preset-reset-field", 0usize), cx);
        window.click("preset-reset-all", cx);
        window.click("preset-detach", cx);
    })
    .unwrap();
    let ops = edits(&requests);
    assert!(
        matches!(&ops[..], [
            EditOp::ResetToPreset { ids: a, fields: Some(fields) },
            EditOp::ResetToPreset { ids: b, fields: None },
            EditOp::DetachPreset { ids: c },
        ] if a == &[id] && b == &[id] && c == &[id] && fields == &["title".to_owned()]),
        "{ops:?}"
    );
    cx.run_until_parked();
}
