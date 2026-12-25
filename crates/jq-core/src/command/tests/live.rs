//! Live cues in commands: what they have of a sound cue, and their inputs.

use super::*;

#[test]
fn a_live_cue_has_what_a_sound_has_but_nothing_of_a_file() {
    let mut show = Show::default();
    let mut live = Cue::new(CueKind::Live(jq_show::LiveCue::new("mic")));
    live.number = "1".into();
    let group = GroupCue {
        cues: vec![Cue::new(CueKind::Sound(SoundCue::new("a.wav"))), live.clone()],
        ..Default::default()
    };
    let mut group = Cue::new(CueKind::Group(group));
    group.number = "2".into();
    show.cues = vec![live.clone(), group];
    live.id = CueId::new();
    show.cues[0].id = live.id;
    let of = |cue: &Cue| match &cue.kind {
        CueKind::Live(live) => live.clone(),
        _ => unreachable!(),
    };
    done(&mut show, "cue 1 set volume -6 and pan 50 and fade-in 2 and second-trigger stop").unwrap();
    let cue = show.cues[0].clone();
    assert_eq!((of(&cue).volume_db, of(&cue).pan, of(&cue).fade_in), (-6.0, 0.5, 2.0));
    assert_eq!(cue.second_trigger, jq_show::SecondTrigger::Stop);
    done(&mut show, "cue 1 set follow fade-in").unwrap();
    for line in [
        "cue 1 set rate 90",
        "cue 1 set start-point 2",
        "cue 1 set follow fade-out",
        "cue 1 set follow end -2",
    ] {
        assert!(done(&mut show, line).is_err(), "{line}");
    }
    // A group takes what its sounds have.
    done(&mut show, "cue 2 set rate 90").unwrap();
    done(&mut show, "cue 2 set volume -3").unwrap();
    let CueKind::Group(group) = &show.cues[1].kind else { unreachable!() };
    let CueKind::Sound(sound) = &group.cues[0].kind else { unreachable!() };
    assert_eq!((sound.speed.rate, sound.volume_db, of(&group.cues[1]).volume_db), (90.0, -3.0, -3.0));
}

#[test]
fn the_input_of_a_live_cue_is_set_by_its_name() {
    let mut show = all_types();
    show.inputs.push(jq_show::Input::new("mic 1", "Third"));
    let input = |show: &Show| match &numbered(show, "live").kind {
        CueKind::Live(live) => live.input.clone(),
        _ => unreachable!(),
    };
    for (line, id) in [
        ("cue live set input 'player'", "i2"),
        ("cue live set input ' MIC 1 '", "i1"),
        ("cue live set input 'i2'", "i2"),
        ("cue live set input none", ""),
        // Those that have none are left out.
        ("cue live + sound set input 'Third'", "mic 1"),
    ] {
        done(&mut show, line).unwrap();
        assert_eq!(input(&show), id, "{line}");
    }
    let wrong = |line: &str| editing().check(&show, line).unwrap_err();
    assert_eq!(wrong("cue live set input 'Mic 7'"), Problem::NoInput { name: "Mic 7".into() });
    assert_eq!(wrong("cue sound set input 'Player'"), Problem::NoneHas { field: Field::Input });
    assert_eq!(
        editing().next(&show, "cue live set input "),
        ["\"Mic 1\"", "\"Player\"", "\"Third\"", "none"]
    );
    assert_eq!(editing().next(&show, "cue live set input 'pl"), ["\"Player\""]);
    assert!(!editing().next(&show, "cue sound set ").contains(&"input".into()));
    // One that is gone reads as its id.
    show.inputs.clear();
    let now = now(Field::Input, numbered(&show, "live"), &show);
    assert_eq!(now, Some(Given::Named { id: "mic 1".into(), name: "mic 1".into() }));
}

#[test]
fn a_live_cue_lasts_for_a_time_or_until_it_is_stopped() {
    let mut show = all_types();
    let at = |show: &Show| now(Field::Duration, numbered(show, "live"), show).unwrap();
    assert_eq!(at(&show), Given::Word("forever"));
    let cannot = Err(Problem::CannotBe { field: Field::Duration });
    assert_eq!(editing().check(&show, "cue live set duration by 5"), cannot, "from no end");
    for (line, after) in [
        ("cue live set duration 1:30", Given::Number(90.0)),
        ("cue live set duration by -30", Given::Number(60.0)),
        ("cue live set duration by -90", Given::Number(0.1)),
        ("cue live set duration forever", Given::Word("forever")),
    ] {
        done(&mut show, line).unwrap();
        assert_eq!(at(&show), after, "{line}");
    }
    for line in ["cue live set duration none", "cue live set duration 0", "cue wait set duration forever"] {
        assert_eq!(editing().check(&show, line), cannot, "{line}");
    }
    let next = |cue: &str| editing().next(&show, &format!("cue {cue} set duration "));
    assert_eq!(next("live"), ["forever", "by"]);
    assert_eq!(next("fade"), ["none", "by"]);
    assert_eq!(next("wait"), ["by"]);
}

/// A live cue has no position, loop or speed: such lines are for the others, and refused where there are none.
#[test]
fn what_plays_of_a_file_leaves_live_cues_out() {
    let mut show = all_types();
    let place = |number: &str| show.cues.iter().position(|cue| cue.number == number).unwrap();
    let (at, running) = (place("live"), vec![place("live"), place("sound")]);
    let playing = Now { running, ..Now::default() };
    let CueKind::Live(live) = &mut show.cues[at].kind else { unreachable!() };
    live.duration = Some(60.0);
    assert!(playing.check(&show, "cue live jump to end").is_ok(), "it has one to jump to");
    assert_eq!(playing.check(&show, "cue live jump to 5"), Err(Problem::NotTheirs));
    let show = all_types();
    let check = |line: &str| playing.check(&show, line);
    let ids = |numbers: &[&str]| numbers.iter().map(|cue| numbered(&show, cue).id).collect::<Vec<_>>();
    for line in ["jump to 5", "jump to end", "jump to mark next", "exit-loop"] {
        assert_eq!(check(&format!("cue live {line}")), Err(Problem::NotTheirs), "{line}");
        let plan = check(&format!("cue live + sound {line}")).unwrap();
        assert_eq!((plan.cues, plan.unfit), (ids(&["sound"]), ids(&["live"])), "{line}");
        assert_eq!(plan.incoming.len(), 1, "{line}");
    }
    for (line, field) in [("rate 90", Field::Rate), ("transpose 2 over 3", Field::Transpose)] {
        assert_eq!(check(&format!("cue live live {line}")), Err(Problem::NoneHas { field }));
        let plan = check(&format!("cue live + sound live volume -3 and {line}")).unwrap();
        assert_eq!(plan.cues, ids(&["sound", "live"]));
        let skipped: Vec<_> = plan.changes.iter().map(|change| change.skipped.clone()).collect();
        assert_eq!(skipped, [vec![], ids(&["live"])], "{line}");
        assert_eq!(plan.incoming.len(), 3, "{line}");
    }
    for line in ["pause", "stop", "fade over 3", "live volume -6 and pan 20 over 2", "reset", "preview"] {
        assert!(check(&format!("cue live {line}")).is_ok(), "{line}");
    }
    let next = playing.next(&show, "cue live ");
    assert!(next.contains(&"live".into()) && next.contains(&"reset".into()), "{next:?}");
    assert!(!next.contains(&"jump".into()) && !next.contains(&"exit-loop".into()), "{next:?}");
    assert_eq!(playing.next(&show, "cue live live "), ["volume", "pan"]);
    let triggers = editing().next(&show, "cue live set second-trigger ");
    assert_eq!(triggers, ["ignore", "pause", "stop", "fade", "restart"]);
    let exits = editing().check(&show, "cue live set second-trigger exit-loop");
    assert_eq!(exits, Err(Problem::CannotBe { field: Field::SecondTrigger }));
}

/// A group is what is in it: with a sound beside a live cue it has what a sound has.
#[test]
fn a_group_with_a_sound_and_a_live_cue_plays_files() {
    let live = || Cue::new(CueKind::Live(jq_show::LiveCue::new("i1")));
    let group = |number: &str, cues| Cue {
        number: number.into(),
        ..Cue::new(CueKind::Group(GroupCue { cues, ..GroupCue::default() }))
    };
    let sound = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
    let show = Show { cues: vec![group("1", vec![live(), sound]), group("2", vec![live()])], ..all_types() };
    let playing = Now { running: vec![0, 1], ..Now::default() };
    assert!(playing.next(&show, "cue 1 ").contains(&"jump".into()));
    assert!(!playing.next(&show, "cue 2 ").contains(&"jump".into()));
    assert!(playing.check(&show, "cue 1 jump to 5").is_ok());
    assert_eq!(playing.check(&show, "cue 2 jump to 5"), Err(Problem::NotTheirs));
}

#[test]
fn live_cues_are_inserted_and_their_inputs_set_up() {
    let show = all_types();
    let ui = |now: &Now, line: &str| match now.check(&show, line).unwrap().edit {
        Some(Edit::Ui(ui)) => ui,
        other => panic!("{line}: {other:?}"),
    };
    assert_eq!(ui(&editing(), "insert live"), Ui::Add(NewCue::Live, None));
    assert!(matches!(ui(&editing(), "insert live after cue wait"), Ui::Add(NewCue::Live, Some(_))));
    assert_eq!(playing().check(&show, "insert live"), Err(Problem::ShowMode));
    // The patch is also for show mode, where the inputs are locked.
    assert_eq!(ui(&editing(), "settings inputs open"), Ui::Inputs);
    assert_eq!(playing().check(&show, "settings inputs open"), Err(Problem::ShowMode));
    assert_eq!(ui(&playing(), "settings input-routing open"), Ui::InputRouting);
    assert_eq!(ui(&playing(), "settings output-routing open"), Ui::OutputRouting);
}
