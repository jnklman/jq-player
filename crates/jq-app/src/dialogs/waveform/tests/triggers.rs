//! Triggers in the waveform dialog: setting, choosing what they start and when, undo, "Done".

use gpui_kit::test::TestQueryExt;
use jq_show::{CueStart, Passes};

use super::*;
use crate::problems::{problem_text, timing_text};

/// The dialog on a sound cue of 40 s, with the rest of its `kind`, and a list cue "Lights" and one "Strobe" after it.
fn music(
    cx: &mut TestAppContext,
    show_mode: bool,
    more: serde_json::Value,
) -> (WindowHandle<WaveformDialog>, Receiver<Request>, [CueId; 3]) {
    let mut kind = serde_json::json!({ "type": "sound", "file": "rain.wav" });
    kind.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let others = ["Lights", "Strobe"].map(|title| {
        let cue = Cue::new(CueKind::Wait(jq_show::WaitCue { duration: 1.0 }));
        Cue { title: title.into(), ..cue }
    });
    let [lights, strobe] = [others[0].id, others[1].id];
    let (window, rx, id) = dialog_and(cx, show_mode, kind, |_| others.into());
    cx.update(|cx| cx.set_reduce_motion(true));
    (window, rx, [id, lights, strobe])
}

fn cursor_at(window: WindowHandle<WaveformDialog>, secs: f64, cx: &mut TestAppContext) {
    window
        .update(cx, |dialog, _, cx| {
            dialog.timeline.update(cx, |timeline, cx| timeline.set_cursor(Some(secs), cx));
        })
        .unwrap();
}

/// What a trigger starts and on which passes.
type Started = (Option<CueId>, String);

/// Its marks: when, what they start (`None` for one to jump to) and on which passes.
fn marks(window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext) -> Vec<(f64, Option<Started>)> {
    let started =
        |trigger: &jq_show::MarkTrigger| (crate::triggers::linked(trigger), trigger.passes.to_string());
    draft(window, cx).marks.iter().map(|mark| (mark.at, mark.as_trigger().map(started))).collect()
}

fn undo(window: WindowHandle<WaveformDialog>, redo: bool, cx: &mut TestAppContext) {
    window.update(cx, |dialog, window, cx| dialog.undo(redo, window, cx)).unwrap();
    crate::testing::draw(window, cx);
}

fn problems(window: WindowHandle<WaveformDialog>, cx: &mut TestAppContext) -> Option<String> {
    crate::testing::draw(window, cx);
    cx.update_window(window.into(), |_, window, _| {
        window.try_find("wf-selection-problems").map(|found| found.value().unwrap_or_default().to_owned())
    })
    .unwrap()
}

/// T sets a trigger at the cursor and selects it, the same again takes the one still empty; the cue is picked from the
/// list, without the music cue itself. Undo steps back through all of it, and "Done" sends one edit.
#[gpui_kit::test]
fn a_trigger_is_set_and_given_a_cue(cx: &mut TestAppContext) {
    let (window, rx, [_, lights, strobe]) = music(cx, false, serde_json::json!({}));
    press(window, PlayerKey::Trigger, cx);
    assert!(marks(window, cx).is_empty(), "no cursor");
    cursor_at(window, 10.0, cx);
    press(window, PlayerKey::Mark, cx);
    press(window, PlayerKey::Trigger, cx);
    press(window, PlayerKey::Trigger, cx);
    let empty = Some((None, String::new()));
    assert_eq!(marks(window, cx), [(10.0, None), (10.0, empty.clone())]);
    assert_eq!(selection(window, cx), Selection::Mark(1));
    crate::testing::draw(window, cx);
    assert!(
        !shows(window, ("timeline-trigger", 0usize), cx) && shows(window, ("timeline-trigger", 1usize), cx)
    );
    assert!(shows(window, ("timeline-mark", 0usize), cx));

    click(window, "wf-trigger-starts", cx);
    cx.update_window(window.into(), |_, window, _| {
        assert_eq!(window.find(("menu-item", 0usize)).label(), Some("\u{201c}Lights\u{201d}"));
        assert!(window.try_find(("menu-item", 2usize)).is_none(), "not the cue itself");
    })
    .unwrap();
    click(window, ("menu-item", 1usize), cx);
    assert_eq!(marks(window, cx)[1], (10.0, Some((Some(strobe), String::new()))));
    press(window, PlayerKey::Trigger, cx);
    assert_eq!(marks(window, cx).len(), 3, "another one beside one that starts something");
    click(window, "wf-trigger-starts", cx);
    click(window, ("menu-item", 0usize), cx);
    let all = marks(window, cx);
    assert_eq!(all[2].1, Some((Some(lights), String::new())));
    assert!(updates(&rx).is_empty(), "only the draft");

    for _ in 0..4 {
        undo(window, false, cx);
    }
    assert_eq!(marks(window, cx), [(10.0, None)]);
    for _ in 0..4 {
        undo(window, true, cx);
    }
    assert_eq!(marks(window, cx), all);
    let sent = draft(window, cx).marks;
    click(window, "dialog-apply", cx);
    let updates = updates(&rx);
    let [cue] = updates.as_slice() else { panic!("one update: {updates:?}") };
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    assert_eq!(sound.marks, sent);
}

/// The switch makes a trigger of a mark and back, which drops its cue; undo brings that back. "Cancel" sends nothing.
#[gpui_kit::test]
fn the_switch_changes_what_a_mark_does(cx: &mut TestAppContext) {
    let (window, rx, [_, lights, _]) = music(cx, false, serde_json::json!({ "marks": [5.0, 10.0] }));
    select(window, Selection::Mark(0), cx);
    assert!(!shows(window, "wf-trigger-starts", cx));
    click(window, ("toggle", 1usize), cx);
    assert_eq!(marks(window, cx), [(5.0, Some((None, String::new()))), (10.0, None)]);
    assert_eq!(selection(window, cx), Selection::Mark(0));
    click(window, "wf-trigger-starts", cx);
    click(window, ("menu-item", 0usize), cx);
    // Its time, past the other mark.
    type_in(window, &t!("wave.time_s"), "12", cx);
    let chosen = [(10.0, None), (12.0, Some((Some(lights), String::new())))];
    assert_eq!(marks(window, cx), chosen);
    assert_eq!(selection(window, cx), Selection::Mark(1));
    click(window, ("toggle", 0usize), cx);
    assert_eq!(marks(window, cx), [(10.0, None), (12.0, None)]);
    undo(window, false, cx);
    assert_eq!(marks(window, cx), chosen);
    press(window, PlayerKey::Remove, cx);
    assert_eq!(marks(window, cx), chosen[..1]);
    click(window, "dialog-cancel", cx);
    assert!(updates(&rx).is_empty());
}

/// The passes are there only in a loop; what is no list of passes puts the old ones back, nothing is every pass.
#[gpui_kit::test]
fn the_passes_are_typed_where_the_cue_repeats(cx: &mut TestAppContext) {
    let vamps = serde_json::json!({ "vamps": [{ "start": 4.0, "end": 8.0 }] });
    let (window, _rx, _) = music(cx, false, vamps);
    cursor_at(window, 10.0, cx);
    press(window, PlayerKey::Trigger, cx);
    crate::testing::draw(window, cx);
    let name = t!("triggers.passes");
    let there = |cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, _| !window.find_all_by_label(&name).is_empty()).unwrap()
    };
    assert!(!there(cx));
    type_in(window, &t!("wave.time_s"), "5", cx);
    crate::testing::draw(window, cx);
    assert!(there(cx));
    let typed = |text: &str, passes: &str, cx: &mut TestAppContext| {
        type_in(window, &name, text, cx);
        cx.run_until_parked();
        assert_eq!(marks(window, cx)[0].1, Some((None, passes.to_owned())), "{text}");
        let shown = cx
            .update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                text_field(window, &name).value().map(str::to_owned)
            })
            .unwrap();
        assert_eq!(shown.as_deref(), Some(passes), "{text}");
    };
    typed("5,2, 8-10", "2, 5, 8-10", cx);
    typed("2, x", "2, 5, 8-10", cx);
    typed("0", "2, 5, 8-10", cx);
    crate::testing::type_into_field(window, &name, "x", cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.press("backspace", cx);
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(marks(window, cx)[0].1, Some((None, String::new())), "every pass");
}

/// What is wrong with the selected trigger is told of the draft: a deleted cue, a pass that never comes, a circle.
#[gpui_kit::test]
fn problems_are_told_of_the_draft(cx: &mut TestAppContext) {
    use jq_backend::session::{CueProblem, Problem};
    let more = serde_json::json!({ "loop": 4 });
    let (window, _rx, [id, lights, _]) = music(cx, false, more);
    let mut give = |starts: CueId, passes: Passes| {
        window
            .update(cx, |dialog, _, cx| {
                let mut mark = Mark::trigger(5.0, Some(CueStart::Link(starts)));
                mark.as_trigger_mut().unwrap().passes = passes;
                dialog.change(|times| times.marks = vec![mark], cx);
            })
            .unwrap();
        select(window, Selection::Mark(0), cx);
        problems(window, cx)
    };
    assert_eq!(give(lights, Passes::only([4])), None);
    let never = jq_show::TimingIssue::TriggerPassNever { at: 5.0, pass: 5, passes: 4 };
    assert_eq!(give(lights, Passes::only([2, 5])), Some(timing_text(&never)));
    let circle = problem_text(&Problem::Cue(CueProblem::TriggerCircle));
    assert_eq!(give(id, Passes::Every), Some(circle));
    let deleted = problem_text(&Problem::Cue(CueProblem::TriggerDeleted {
        place: jq_show::MarkPlace { item: None, at: 5.0 },
    }));
    assert_eq!(give(CueId::new(), Passes::Every), Some(deleted));
}

/// An item of a playlist has triggers, but no switch, as it has no marks to jump to. Their passes, those of the playlist,
/// are there where that starts anew. "Done" writes them to the item.
#[gpui_kit::test]
fn an_item_has_triggers_only(cx: &mut TestAppContext) {
    for looping in [false, true] {
        let lights = Cue::new(CueKind::Wait(jq_show::WaitCue { duration: 1.0 }));
        let target = lights.id;
        let (window, rx, ..) = item_dialog_with(cx, |list| list.looping = looping, vec![lights]);
        cx.update(|cx| cx.set_reduce_motion(true));
        cursor_at(window, 10.0, cx);
        crate::testing::draw(window, cx);
        assert!(shows(window, "wf-trigger-here-button", cx) && !shows(window, "wf-mark-here-button", cx));
        press(window, PlayerKey::Trigger, cx);
        crate::testing::draw(window, cx);
        assert!(shows(window, ("timeline-trigger", 0usize), cx));
        assert!(!shows(window, "wf-mark-function", cx) && !shows(window, ("toggle", 1usize), cx));
        click(window, "wf-trigger-starts", cx);
        click(window, ("menu-item", 0usize), cx);
        let name = t!("triggers.passes");
        let passes = cx
            .update_window(window.into(), |_, window, _| !window.find_all_by_label(&name).is_empty())
            .unwrap();
        assert_eq!(passes, looping);
        if looping {
            type_in(window, &name, "2, 7", cx);
            cx.run_until_parked();
        }
        assert_eq!(problems(window, cx), None, "every pass comes some time");
        type_in(window, &t!("wave.time_s"), "12", cx);
        click(window, "dialog-apply", cx);
        let updates = updates(&rx);
        let [cue] = updates.as_slice() else { panic!("one update: {updates:?}") };
        let CueKind::Playlist(list) = &cue.kind else { panic!("the playlist") };
        assert!(list.items[0].marks.is_empty());
        let [mark] = list.items[1].marks.as_slice() else { panic!("one trigger") };
        let trigger = mark.as_trigger().unwrap();
        assert_eq!((mark.at, crate::triggers::linked(trigger)), (12.0, Some(target)));
        assert_eq!(trigger.passes, if looping { Passes::only([2, 7]) } else { Passes::Every });
        assert!(!list.items[1].has_overrides(), "nothing else is its own");
    }
}

/// In show mode a trigger can be looked at but not changed.
#[gpui_kit::test]
fn show_mode_leaves_the_triggers_alone(cx: &mut TestAppContext) {
    let trigger = serde_json::to_value(Mark::trigger(5.0, None)).unwrap();
    let more = serde_json::json!({ "marks": [trigger], "loop": "forever" });
    let (window, rx, _) = music(cx, true, more);
    click(window, ("timeline-trigger", 0usize), cx);
    assert_eq!(selection(window, cx), Selection::Mark(0));
    let before = draft(window, cx);
    cx.update_window(window.into(), |_, window, _| {
        assert_eq!(window.find("wf-trigger-starts").disabled(), Some(true));
        assert_eq!(text_field(window, &t!("triggers.passes")).disabled(), Some(true));
        assert_eq!(window.find("wf-mark-remove-button").disabled(), Some(true));
    })
    .unwrap();
    click(window, ("toggle", 0usize), cx);
    cursor_at(window, 10.0, cx);
    for key in [PlayerKey::Trigger, PlayerKey::Remove] {
        press(window, key, cx);
    }
    assert_eq!(draft(window, cx), before);
    assert!(updates(&rx).is_empty());
}

/// Another cue chosen takes the place of a trigger's own one, which undo brings back; choosing that itself changes nothing.
#[gpui_kit::test]
fn a_cue_of_the_list_takes_the_place_of_an_own_one(cx: &mut TestAppContext) {
    let own = Cue { title: "Thunder".into(), ..Cue::new(CueKind::Wait(jq_show::WaitCue { duration: 1.0 })) };
    let mark = Mark::trigger(5.0, Some(CueStart::Own(Box::new(own.clone()))));
    let (window, _rx, [_, lights, _]) = music(cx, false, serde_json::json!({ "marks": [mark] }));
    let own_cue =
        |cx: &mut TestAppContext| draft(window, cx).marks[0].as_trigger().unwrap().own_cue().cloned();
    let can_undo =
        |cx: &mut TestAppContext| window.read_with(cx, |dialog, _| dialog.history.can_undo()).unwrap();
    select(window, Selection::Mark(0), cx);
    let pick = |i: usize, cx: &mut TestAppContext| {
        click(window, "wf-trigger-starts", cx);
        click(window, ("menu-item", i), cx);
    };
    pick(0, cx);
    assert!(own_cue(cx).as_ref() == Some(&own) && !can_undo(cx));
    pick(1, cx);
    assert_eq!(marks(window, cx), [(5.0, Some((Some(lights), String::new())))]);
    undo(window, false, cx);
    assert_eq!(own_cue(cx), Some(own));
}
