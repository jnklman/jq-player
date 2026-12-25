//! The flow, trigger and notes tabs.

use super::*;

#[gpui_kit::test]
fn the_flow_tab_starts_the_next_cue_at_a_point(cx: &mut TestAppContext) {
    let mut first = wait("1");
    first.follow = jq_show::Follow::new(jq_show::FollowWhen::After { secs: 3.0 });
    let second = wait("2");
    let (first_id, second_id) = (first.id, second.id);
    let (window, store, rx) = harness(vec![first, second], |_| {}, cx);
    select(&store, &[second_id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-flow", cx);
        window.render_frame(cx);
        assert!(window.try_find(row(t!("check.field.pre_wait"))).is_some());
        assert!(window.try_find(row("repeat")).is_some(), "a top-level cue repeats");
        // Off: no point to choose.
        assert!(window.try_find("select-follow").is_none());
        window.click("switch-row-next", cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    assert!(cue.follow.active);
    select(&store, &[first_id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("select-follow").is_some());
        assert!(window.try_find("select-exit-of").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_trigger_tab_records_a_hotkey_and_offers_the_second_trigger(cx: &mut TestAppContext) {
    let cue = sound("1", "Rain", "main");
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |view| view.midi.port = Some("In".into()), cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-trigger", cx);
        window.render_frame(cx);
        assert!(window.try_find("select-second-trigger").is_some());
        assert!(window.try_find("switch-row-release").is_some(), "a sound cue plays media");
        assert!(window.try_find("midi-learn").is_some());
        window.click("key-capture", cx);
        window.render_frame(cx);
        // Not `simulate_keystrokes`: running until parked would wait for the edit's answer.
        window.dispatch_keystroke(gpui_kit::Keystroke::parse("f5").unwrap(), cx);
    })
    .unwrap();
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    assert_eq!(cue.hotkey.as_ref().map(|chord| chord.code.as_str()), Some("F5"));
    // The learn button asks for a control for this cue.
    cx.update_window(window.into(), |_, window, cx| window.click("midi-learn", cx)).unwrap();
    let learns: Vec<_> = rx
        .try_iter()
        .filter_map(|request| match request {
            Request::MidiLearn(target, _) => Some(target),
            _ => None,
        })
        .collect();
    assert_eq!(learns, [Some(jq_backend::session::LearnTarget::Cue { cue: id })]);
}

#[gpui_kit::test]
fn leaving_the_trigger_tab_ends_a_learn(cx: &mut TestAppContext) {
    let cue = sound("1", "Rain", "main");
    let id = cue.id;
    let learning = Some(jq_backend::session::LearnTarget::Cue { cue: id });
    let (window, store, rx) = harness(vec![cue], |view| view.midi.learning = learning, cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-trigger", cx);
        window.render_frame(cx);
        assert!(window.try_find("midi-learn-cancel").is_some(), "learning");
        window.click("inspector-tab-main", cx);
        window.render_frame(cx);
    })
    .unwrap();
    let learns: Vec<_> = rx
        .try_iter()
        .filter_map(|request| match request {
            Request::MidiLearn(target, _) => Some(target),
            _ => None,
        })
        .collect();
    assert_eq!(learns, [None]);
}

#[gpui_kit::test]
fn the_notes_tab_formats_the_detail_text_and_sends_it_when_left(cx: &mut TestAppContext) {
    let mut cue = wait("1");
    cue.notes = "a word".into();
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    let field = format!("rich-text-{}", t!("inspector.tab.notes"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-notes", cx);
        window.render_frame(cx);
        window.click(field.clone(), cx);
        window.render_frame(cx);
        for keys in ["ctrl-a", "ctrl-b"] {
            window.dispatch_keystroke(gpui_kit::Keystroke::parse(keys).unwrap(), cx);
        }
        window.render_frame(cx);
        // The button keeps the focus in the field and switches the format for the selection.
        window.click("richtext-italic", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert!(updated(&rx).is_empty(), "nothing sent while it has the focus");
    blur(window, cx);
    let sent = updated(&rx);
    let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
    assert_eq!(cue.notes, "***a word***");
}

#[gpui_kit::test]
fn the_notes_tab_is_locked_in_show_mode(cx: &mut TestAppContext) {
    let mut cue = wait("1");
    cue.notes = "a word".into();
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |view| view.settings.show_mode = true, cx);
    select(&store, &[id], cx);
    let field = format!("rich-text-{}", t!("inspector.tab.notes"));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("inspector-tab-notes", cx);
        window.render_frame(cx);
        window.click(field.clone(), cx);
        window.render_frame(cx);
        for keys in ["ctrl-a", "ctrl-b"] {
            window.dispatch_keystroke(gpui_kit::Keystroke::parse(keys).unwrap(), cx);
        }
        window.click("richtext-italic", cx);
        window.render_frame(cx);
    })
    .unwrap();
    blur(window, cx);
    assert!(updated(&rx).is_empty(), "nothing changes in show mode");
}
