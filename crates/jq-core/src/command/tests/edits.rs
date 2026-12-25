//! What a line does to the show or to what plays: which cues it takes, and what is planned for them.

use super::*;

/// Cues left out are the selected ones, for what does not play cues.
#[test]
fn cues_can_be_left_out() {
    let show = show();
    let now = Now {
        edit: true,
        selected: vec![3, 0],
        running: vec![0, 3],
        undo: true,
        clipboard: true,
        ..Now::default()
    };
    let selected = [show.cues[0].id, show.cues[3].id];
    for (line, full) in [
        ("set volume -20", "selected set volume -20"),
        ("live pan left", "selected live pan left"),
        ("add marks 5", "selected add marks 5"),
        ("delete", "selected delete"),
        ("duplicate linked", "selected duplicate linked"),
        ("copy", "selected copy"),
        ("cut", "selected cut"),
        ("group", "selected group"),
        ("move after cue 2", "selected move after cue 2"),
        ("deselect", "selected deselect"),
        ("select targets", "selected select targets"),
        ("restore preset", "selected restore preset"),
    ] {
        let bare = now.check(&show, line);
        assert_eq!(bare, now.check(&show, full), "{line}");
        if let Ok(plan) = bare {
            assert_eq!(plan.cues, selected, "{line}");
        }
    }
    // `go` by itself is the plain GO.
    for form in FORMS.iter().filter(|form| form.of_cues() && !form.bare() && form.key != "cue.go") {
        let (_, line) = LINES.iter().find(|(key, _)| *key == form.key).unwrap();
        let at = line.find(form.verb().unwrap()).unwrap();
        assert!(
            matches!(
                wrong(&line[at..]),
                Problem::WithoutCue { .. } | Problem::Unexpected { .. } | Problem::Incomplete { .. }
            ),
            "{line}"
        );
    }
}

/// `set` writes the show and never only plays; `live` only plays and never writes it.
#[test]
fn set_edits_and_live_plays() {
    let show = show();
    let edit = Now { edit: true, running: vec![0], ..Now::default() };
    for (_, line) in LINES.iter().filter(|(key, _)| matches!(*key, "cue.set" | "cue.add" | "cue.remove")) {
        if let Ok(plan) = edit.check(&show, line) {
            assert!(plan.edits && plan.incoming.is_empty(), "{line}");
        }
    }
    let plan = edit.check(&show, "cue 10 set volume -8").unwrap();
    assert!(plan.edits && plan.incoming.is_empty(), "also while it does not run");
    for now in [&edit, &Now { edit: false, ..edit.clone() }] {
        let plan = now.check(&show, "cue 1* live volume -8 and pan by 5 over 2").unwrap();
        assert!(!plan.edits && plan.edit.is_none());
        assert_eq!((&plan.cues[..], &plan.skipped[..]), (&[show.cues[0].id][..], &[show.cues[3].id][..]));
        let cue = show.cues[0].id;
        assert_eq!(
            plan.incoming,
            [
                Incoming::Control(Control::Volume { cue, db: -8.0, fade: 2.0, relative: false }),
                Incoming::Control(Control::Pan { cue, pan: 0.05, fade: 2.0, relative: true }),
            ]
        );
        assert_eq!((plan.changes.len(), plan.over), (2, Some(2.0)));
    }
    let max = show.level_limits.max_db;
    for line in ["cue 1 set volume 50", "cue 1 live volume 50"] {
        assert_eq!(edit.check(&show, line).unwrap().limited, Some(max), "{line}");
    }
    assert_eq!(edit.check(&show, "cue 1 set volume -50").unwrap().limited, None);
    // In show mode only the flag.
    let shown = Now { edit: false, selected: vec![0], undo: true, ..edit.clone() };
    for line in [
        "cue 1 set title 'x'",
        "cue 1 armed",
        "cue 1 armed off",
        "cue 1 set color none",
        "cue 1 add marks 5",
        "cue 1 delete",
        "cue 1 item 1 delete",
        "copy",
        "undo",
        "show renumber",
        "show save-as",
    ] {
        assert_eq!(shown.check(&show, line), Err(Problem::ShowMode), "{line}");
    }
    for line in ["cue 1 flag", "flag 'x'", "cue 1 flag off", "show save", "deselect"] {
        assert!(shown.check(&show, line).is_ok(), "{line}");
    }
}

/// A GO on a cue by number is never a plain GO.
#[test]
fn a_go_to_a_cue_is_not_a_plain_go() {
    let show = show();
    let go = |line| playing().check(&show, line).unwrap().incoming;
    assert_eq!(go("go"), [Incoming::Action(Action::Go)]);
    assert_eq!(go("cue 1 go"), [Incoming::Action(Action::GoCue(show.cues[0].id))]);
    assert_eq!(go("fade-all over 0"), [Incoming::Control(Control::FadeAll { time: 0.0 })]);
}

/// Ranges go by the list's order and leave scenes out; `+` adds and `-` takes out.
#[test]
fn several_cues_are_picked() {
    let mut show = show();
    show.cues.insert(2, Cue { title: "Act 2".into(), ..Cue::new(CueKind::Scene(jq_show::SceneCue {})) });
    let now = Now { edit: true, running: vec![0, 1, 4], selected: vec![4, 0], ..Now::default() };
    let picked = |line: &str| {
        let plan = now.check(&show, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        let number = |id: &CueId| show.cue(*id).unwrap().number.clone();
        plan.cues.iter().map(number).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(picked("cue 1 thru 10 armed"), "1 2 3 10");
    assert_eq!(picked("cue 10 THRU 2 armed"), "2 3 10");
    assert_eq!(picked("cue 1 thru 3 + 10 - 2 armed"), "1 3 10");
    // As far as there are cues between the numbers.
    assert_eq!(picked("cue 1 thru 12 armed"), "1 2 3 10");
    assert_eq!(picked("cue 1.5 thru 9 armed"), "2 3");
    assert_eq!(picked("cue 3.1 thru 3.9 armed"), "3.1", "in the list of the end there is");
    assert_eq!(picked("cue 10 + 1 + 1 armed"), "1 10", "each once, in the list's order");
    assert_eq!(picked("cue 1 - 3 armed"), "1");
    assert_eq!(picked("selected armed"), "1 10", "in the list's order too");
    assert_eq!(picked("selected + cue 2 armed"), "1 2 10");
    assert_eq!(picked("running - cue 2 stop"), "1 10");
    assert_eq!(picked("running - cue 2 + 2 - 1 stop"), "2 10");
    assert_eq!(picked("cue 3 + 3.1 set volume by 3"), "3 3.1", "each is changed once as an edit");
    let wrong = |line: &str| now.check(&show, line).unwrap_err();
    assert_eq!(wrong("cue 1 thru 3.1 stop"), Problem::Apart { from: "1".into(), to: "3.1".into() });
    assert_eq!(wrong("cue 20 thru 30 stop"), Problem::NoCue { name: "20".into() });
    assert_eq!(wrong("cue 1 thru x stop"), Problem::NoCue { name: "x".into() });
    assert_eq!(wrong("cue 3 - 3.1 stop"), Problem::InGroup { name: "3.1".into() });
    assert_eq!(wrong("cue 1 - 1 stop"), Problem::NoneLeft);
    assert_eq!(wrong("cue 1 thru 3 go"), Problem::OneCue { count: 3 });
    assert_eq!(wrong("cue 1 thruu 3 stop"), Problem::Unknown { word: "thruu".into(), similar: Some("thru") });
    // Live, a group takes the step with what is in it.
    let all = Now { running: vec![0, 1, 3, 4], ..Now::default() };
    let plan = all.check(&show, "cue 1 + 3 + 3.1 live volume by 3").unwrap();
    assert_eq!(plan.cues.len(), 2);
}

#[test]
fn edits_are_planned() {
    let show = show();
    let ids: Vec<CueId> = show.cues.iter().map(|cue| cue.id).collect();
    let CueKind::Group(group) = &show.cues[2].kind else { unreachable!() };
    let inner = group.cues[0].id;
    let now = Now { edit: true, selected: vec![1, 2], undo: true, clipboard: true, ..Now::default() };
    let edit = |line: &str| {
        let plan = now.check(&show, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        (plan.edit.unwrap(), plan.edits)
    };
    assert_eq!(edit("undo"), (Edit::Undo(1), false));
    assert_eq!(edit("undo 3"), (Edit::Undo(3), false));
    assert_eq!(edit("show save"), (Edit::Ui(Ui::Save), false));
    assert_eq!(edit("show set mode show"), (Edit::Modes(vec![ModeStep::Show(true)]), false));
    assert_eq!(edit("help vol-ume"), (Edit::Help(Some("volume")), false));
    assert_eq!(edit("cue * select").0, Edit::Ui(Ui::SelectAll));
    assert_eq!(edit("cue * deselect").0, Edit::Ui(Ui::SelectNone));
    assert_eq!(edit("cue 1 select").0, Edit::Ui(Ui::Select));
    let panel = Ui::Panel(ControlAction::ToggleInspector, Switch::Off);
    assert_eq!(edit("panel inspector close").0, Edit::Ui(panel));
    // Counted among the cues that are not moved.
    let to = |line: &str| match edit(line).0 {
        Edit::Move { beside, after, group, to } => (beside, after, group, to),
        other => panic!("{other:?}"),
    };
    assert_eq!(to("cue 1 move after cue 10"), (ids[3], true, None, 3));
    assert_eq!(to("cue 10 move before cue 2"), (ids[1], false, None, 1));
    assert_eq!(to("cue 1 move after cue 3.1"), (inner, true, Some(ids[2]), 1));
    assert_eq!(to("cue 10 move before"), (ids[1], false, None, 1), "the first of the selected ones");
    assert_eq!(to("cue 1 move after"), (ids[2], true, None, 2), "the last of them");
    let spot = |line: &str| edit(line).0.spot().map(|spot| (spot.beside, spot.after, spot.index));
    assert_eq!(spot("insert wait after cue 1"), Some((ids[0], true, 1)));
    assert_eq!(spot("insert wait before"), Some((ids[1], false, 1)));
    assert_eq!(spot("insert wait"), None);
    assert_eq!(spot("insert scene after cue 3.1"), Some((ids[2], true, 3)), "only in the main list");
    assert_eq!(spot("paste"), Some((ids[2], true, 3)));
    assert_eq!(spot("paste linked before cue 1"), Some((ids[0], false, 0)));
    assert_eq!(spot("cue 1 duplicate"), None);
    assert_eq!(spot("cue 1 + 2 duplicate"), Some((ids[1], true, 2)));
    assert_eq!(edit("cue 1 link to cue 10").0, Edit::Link { source: ids[3] });
    let plan = now.check(&show, "cue 1 + 2 set pre-wait 1:30").unwrap();
    assert!(plan.edits && plan.cues == ids[..2] && plan.incoming.is_empty());

    let wrong = |line: &str| now.check(&show, line).unwrap_err();
    assert_eq!(wrong("cue 1 set number 10"), Problem::NumberTaken { number: "10".into() });
    assert!(now.check(&show, "cue 1 set number 1").is_ok(), "its own");
    assert_eq!(wrong("cue 1 + 2 set number 5"), Problem::OneCue { count: 2 });
    assert_eq!(wrong("cue 1 thru 3 move after cue 2"), Problem::MoveItself);
    assert_eq!(wrong("cue 2 + 3 move after"), Problem::MoveItself);
    assert_eq!(wrong("cue 3 move after cue 3.1"), Problem::MoveItself);
    assert_eq!(wrong("cue 1 link to cue 1 + 10"), Problem::OneCue { count: 2 });
    assert_eq!(wrong("cue 1 link to cue 1"), Problem::NotTheirs);
    assert_eq!(wrong("redo"), Problem::NothingToRedo);
    // Nothing is selected: at the end of the list.
    let none = Now { selected: Vec::new(), ..now.clone() };
    assert_eq!(none.check(&show, "paste").unwrap().edit.unwrap().spot(), None);
    assert_eq!(none.check(&show, "insert wait after"), Err(Problem::NoneSelected));
    // Into show mode and out of it, one step after the other.
    let shown = Now { edit: false, ..now.clone() };
    let locked = Show { show_mode_locked: true, ..show.clone() };
    assert_eq!(shown.check(&locked, "show set mode edit"), Err(Problem::ModeLocked));
    assert_eq!(shown.check(&locked, "show set mode edit and locked off"), Err(Problem::ModeLocked));
    let steps = vec![ModeStep::Locked(false), ModeStep::Show(false)];
    let plan = shown.check(&locked, "show set locked off and mode toggle").unwrap();
    assert_eq!(plan.edit, Some(Edit::Modes(steps)));
}
