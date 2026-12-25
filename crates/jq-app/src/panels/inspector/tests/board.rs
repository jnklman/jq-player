//! What is selected on the soundboard.

use super::*;

/// The soundboard's selection: a button's own cue has the cue's fields without a number and without "Then", a button
/// that starts a cue of the list or does an action its colour and label on top and below what it starts or does (the
/// page a page opening opens) and its triggers, an empty cell what can go there, a page its settings.
#[gpui_kit::test]
fn the_soundboard_selection_has_its_fields(cx: &mut TestAppContext) {
    use crate::board::Pick;
    let mut show = crate::board::tests::board();
    let beds = show.soundboard[1].id;
    let opens = jq_show::BoardButton::action(jq_show::Cell::new(2, 0), jq_show::BoardAction::OpenPage(beds));
    show.soundboard[0].buttons.push(opens);
    let page = show.soundboard[0].clone();
    let (window, store, rx) = harness(Vec::new(), |view| view.show = show.clone(), cx);
    let pick = |pick, cx: &mut TestAppContext| {
        store.update(cx, |store, cx| store.pick(pick, cx));
        cx.run_until_parked();
        frame(window, cx);
        frame(window, cx);
    };
    let found = |id: &'static str, cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, _| window.try_find(id).is_some()).unwrap()
    };

    pick(Pick::Button(page.buttons[0].id), cx);
    assert!(found("inspector-tab-trigger", cx) && found("board-page-of", cx));
    assert_eq!(
        body(window, cx).read_with(cx, |body, _| body.edit.ids().to_vec()),
        [page.buttons[0].cue_id().unwrap()]
    );

    pick(Pick::Button(page.buttons[1].id), cx);
    assert!(found("trigger-keys", cx) && !found("inspector-tab-trigger", cx));
    assert!(found("swatch", cx) && found("board-type", cx), "a head like a cue's");

    pick(Pick::Button(page.buttons[2].id), cx);
    assert!(found("swatch", cx) && found("board-action", cx) && found("board-open-page", cx));

    pick(Pick::Cell(page.id, jq_show::Cell::new(3, 3)), cx);
    assert!(found("board-add-sound", cx) && found("board-cell-cue", cx));
    cx.update_window(window.into(), |_, window, cx| window.click("board-add-placeholder", cx)).unwrap();
    let sent = edits(&rx);
    assert!(matches!(&sent[..], [EditOp::Board(jq_backend::session::BoardOp::Fill { .. })]), "{sent:?}");

    pick(Pick::Page(page.id), cx);
    assert!(found("trigger-keys", cx) && !found("board-add-sound", cx));
    assert!(found("swatch", cx) && found("board-type", cx), "a head like a cue's");

    store.update(cx, |store, cx| store.select(Some(show.cues[0].id), cx));
    cx.run_until_parked();
    frame(window, cx);
    assert!(!found("board-page-of", cx) && found("inspector-tab-trigger", cx), "the list's cue again");
}

/// What the soundboard can have selected draws with an accessibility client connected (a touch connects one on
/// Windows), where two elements with equal ids are a duplicate node, which ends a debug build.
#[gpui_kit::test]
fn the_soundboard_selection_has_ids_of_its_own(cx: &mut TestAppContext) {
    use crate::board::Pick;
    let show = crate::board::tests::board();
    let (first, second) = (show.soundboard[0].clone(), show.soundboard[1].clone());
    let view = View { name: "Show".into(), show, ..View::default() };
    let (store, _rx) = crate::testing::store_of(view, cx);
    let (_view, vcx) = cx.add_window_view({
        let store = store.clone();
        |window, cx| Inspector::new(store, window, cx)
    });
    vcx.simulate_accessibility_activation();
    let mut picks =
        vec![Pick::Page(first.id), Pick::Page(second.id), Pick::Cell(second.id, jq_show::Cell::new(0, 0))];
    picks.extend(first.buttons.iter().map(|button| Pick::Button(button.id)));
    for pick in picks {
        store.update(vcx, |store, cx| store.pick(pick, cx));
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
        assert!(vcx.update(|window, _| window.is_a11y_active()));
    }
}
