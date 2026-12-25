//! Commands about busses: their levels, where cues sound, and what volume cues fade.

use super::*;

/// A line about a bus does what its OSC message does, and never writes the show, in show mode and in edit mode.
#[test]
fn busses_are_played_with_as_over_osc() {
    let mut show = show();
    show.busses.push(Bus::new("b2", "Foyer \"left\""));
    show.busses.push(Bus::new("b3", "Stage/1"));
    show.busses.push(Bus::new("b4", "main"));
    for (line, osc) in [
        ("bus \"Main\" live volume -6", "/bus/main/volume -6"),
        ("bus 'MAIN' live volume -6 dB over 2", "/bus/main/volume -6 2"),
        ("bus 'main' live volume -inf over 500ms", "/bus/main/volume -inf 0.5"),
        ("bus 'main' live volume by 3", "/bus/main/volume/+ 3"),
        ("bus 'main' live volume by -3 over 2", "/bus/main/volume/- 3 2"),
        ("bus 'main' mute", "/bus/main/mute 1"),
        ("bus 'main' mute on", "/bus/main/mute 1"),
        ("bus 'main' mute off", "/bus/main/mute 0"),
        ("bus 'main' mute toggle", "/bus/main/mute/toggle"),
        ("bus 'main' reset", "/bus/main/reset"),
    ] {
        for now in [playing(), editing()] {
            let plan = now.check(&show, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
            assert_eq!(plan.incoming.len(), 1, "{line}");
            assert_eq!(plan.incoming, now.check(&show, osc).unwrap().incoming, "{line}");
            assert!(!plan.edits && plan.edit.is_none() && plan.cues.is_empty(), "{line}");
            assert_eq!(plan.bus.as_ref(), Some(&show.busses[0]), "{line}: the first of that name");
        }
    }
    let of = |line: &str| playing().check(&show, line).unwrap().bus.unwrap().id;
    assert_eq!(of("bus 'foyer \"left\"' reset"), "b2");
    assert_eq!(of("bus \"Foyer \\\"left\\\"\" reset"), "b2");
    assert_eq!(of("bus 'stage/1' mute"), "b3", "which no address can name");
    assert_eq!(of("bus 'b4' mute"), "b4");
    let limited = |line: &str| editing().check(&show, line).unwrap().limited;
    assert_eq!(limited("bus 'main' live volume 90"), Some(show.level_limits.max_db));
    assert_eq!(limited("bus 'main' live volume 0"), None);
}

/// The saved level of a bus is an edit and nothing else.
#[test]
fn the_level_of_a_bus_is_set_in_the_show() {
    let mut show = show();
    show.level_limits.max_db = -10.0;
    show.busses[0].level_db = -20.0;
    let set = |show: &Show, line: &str| {
        let plan = editing().check(show, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        assert!(plan.edits && plan.incoming.is_empty() && plan.cues.is_empty(), "{line}");
        let Some(Edit::Bus { bus, level_db: Some(level_db), effects: None }) = plan.edit else {
            panic!("{line}")
        };
        assert_eq!(bus, "main");
        (level_db, plan.limited, plan.changes)
    };
    let number = |db| Some(Given::Number(db));
    let min = show.level_limits.min_db;
    for (line, level, limited) in [
        ("bus 'Main' set volume -3", -3.0, None),
        ("bus 'Main' set volume by 2.5", -17.5, None),
        ("bus 'Main' set volume 5", 0.0, Some(0.0)),
        ("bus 'Main' set volume by 50", 0.0, None),
        ("bus 'Main' set volume -inf", jq_show::SILENCE_DB, None),
        ("bus 'Main' set volume -500", jq_show::SILENCE_DB, None),
    ] {
        let (db, limit, changes) = set(&show, line);
        assert_eq!((db, limit), (level, limited), "{line}: within the limits of busses");
        let to = if level <= min { f64::NEG_INFINITY } else { level };
        assert_eq!((&changes[0].from, &changes[0].to), (&number(-20.0), &number(to)), "{line}");
    }
    show.busses[0].level_db = jq_show::SILENCE_DB;
    let (db, _, changes) = set(&show, "bus 'Main' set volume by 10");
    assert_eq!((db, &changes[0].from), (min + 10.0, &number(f64::NEG_INFINITY)), "from the minimum");
    assert_eq!(playing().check(&show, "bus 'Main' set volume -3"), Err(Problem::ShowMode));
    let present = |line: &str| {
        let found = editing().with(&show, |scene| present(line, scene)).unwrap();
        (found.bus.unwrap().id, found.live, found.now)
    };
    assert_eq!(present("bus 'main' set volume "), ("main".into(), false, number(f64::NEG_INFINITY)));
    assert!(present("bus 'main' live volume by").1);
}

#[test]
fn wrong_lines_about_busses_are_refused() {
    let show = all_types();
    let word = |word: &str| word.to_owned();
    for (line, problem) in [
        ("bus", Problem::Incomplete { expects: Expect::Bus }),
        ("bus 'Main'", Problem::Incomplete { expects: Expect::Action }),
        ("bus Main mute", Problem::Quotes { word: word("Main") }),
        ("bus 'Main' live", Problem::Incomplete { expects: Expect::Property }),
        ("bus 'Main' live volume", Problem::Incomplete { expects: Expect::Value(Field::Volume) }),
        ("bus 'Main' live volume by", Problem::Incomplete { expects: Expect::Step(Field::Volume) }),
        ("bus 'Main' live volume -3 over", Problem::Incomplete { expects: Expect::Time }),
        ("bus 'Main' live pan 3", Problem::Value { word: word("pan"), expects: Expect::Property }),
        (
            "bus 'Main' live volume loud",
            Problem::Value { word: word("loud"), expects: Expect::Value(Field::Volume) },
        ),
        ("bus 'Main' live volume - 3", Problem::StepSign { down: true }),
        ("bus 'Main' live volume -3 over -1", Problem::BelowZero),
        ("bus 'Main' live volume -3 and volume -6", Problem::Twice { name: "volume" }),
        ("bus 'Main' live volume -3 over 2 and volume -6", Problem::OverLast),
        ("bus 'Main' set volume -3 over 2", Problem::SetOver),
        ("bus 'Main' mute 1", Problem::Value { word: word("1"), expects: Expect::Mute }),
        ("bus 'Main' mute togle", Problem::Unknown { word: word("togle"), similar: Some("toggle") }),
        ("bus 'Main' mute and reset", Problem::AndCommands),
        ("bus 'Main' reset over 3", Problem::Unexpected { word: word("over") }),
        ("bus 'Foyr' mute", Problem::NoBus { name: word("Foyr") }),
        ("bus 'Foyr' live volume -3", Problem::NoBus { name: word("Foyr") }),
        ("bus 'Foyr' reset", Problem::NoBus { name: word("Foyr") }),
        ("bus 'Foyr' set volume -3", Problem::NoBus { name: word("Foyr") }),
        ("cue sound set bus 'Foyr'", Problem::NoBus { name: word("Foyr") }),
        ("cue sound add bus 'Main' + 'Foyr'", Problem::NoBus { name: word("Foyr") }),
        ("cue fade set targets bus 'Foyr'", Problem::NoBus { name: word("Foyr") }),
        ("cue fade set targets bus-fader 'Foyr'", Problem::NoBus { name: word("Foyr") }),
        ("cue sound set bus Main", Problem::Quotes { word: word("Main") }),
        ("cue sound add bus 'Main' at", Problem::Incomplete { expects: Expect::SendLevel }),
        (
            "cue sound add bus 'Main' at loud",
            Problem::Value { word: word("loud"), expects: Expect::SendLevel },
        ),
        (
            "cue sound add bus 'Main' at 12.5",
            Problem::Bounds { field: Field::Bus, min: jq_show::SILENCE_DB, max: BusSend::MAX_DB },
        ),
        ("cue sound remove bus 'Main' at -3", Problem::Unexpected { word: word("at") }),
        ("cue sound set bus none", Problem::LastBus),
        ("cue sound remove bus 'Main'", Problem::LastBus),
        ("cue sound remove bus 'Main' + 'Foyer'", Problem::LastBus),
        ("cue sound + list remove bus 'Foyer'", Problem::NotAmong { field: Field::Bus }),
        ("cue group set bus 'Foyer'", Problem::NoneHas { field: Field::Bus }),
        ("cue wait add bus 'Foyer'", Problem::NoneHas { field: Field::Bus }),
        // One that fades out and stops, and those that move no level.
        ("cue fade set targets bus-fader 'Main'", Problem::NoFader),
        ("cue pan set targets bus-fader 'Main'", Problem::NoFader),
        ("cue start set targets bus-fader 'Main'", Problem::NoFader),
        ("cue goto set targets bus-fader 'Main'", Problem::NoFader),
        ("cue start set targets bus 'Main'", Problem::CannotBe { field: Field::Targets }),
    ] {
        assert_eq!(with_scene().check(&show, line), Err(problem), "{line}");
    }
    for line in ["cue sound set bus 'Main'", "cue sound add bus 'Main'", "cue fade set targets bus 'Main'"] {
        assert_eq!(playing().check(&show, line), Err(Problem::ShowMode), "{line}");
    }
}

/// Cues are sent to busses, taken off them and put on others: sounds and playlists, one or several.
#[test]
fn cues_are_sent_to_busses() {
    let mut show = all_types();
    show.busses.push(Bus::new("o3", "Bar + \"Grill\""));
    let send = |bus: &str, level_db| BusSend { bus: bus.into(), level_db };
    let sends = |show: &Show, cue: &str| numbered(show, cue).kind.busses().unwrap().to_vec();
    for (line, are) in [
        ("add bus 'Foyer' at -6", vec![send("main", 0.0), send("o2", -6.0)]),
        // Without a level one that is there keeps its own.
        ("add bus 'Foyer'", vec![send("main", 0.0), send("o2", -6.0)]),
        ("add bus 'Foyer' at -3 dB", vec![send("main", 0.0), send("o2", -3.0)]),
        (
            "add bus 'Main' at -1.5 + 'bar + \"grill\"'",
            vec![send("main", -1.5), send("o2", -3.0), send("o3", 0.0)],
        ),
        ("remove bus 'main' + 'Bar + \"Grill\"'", vec![send("o2", -3.0)]),
        ("add bus 'Main' at -inf", vec![send("o2", -3.0), send("main", jq_show::SILENCE_DB)]),
        ("set bus 'Main'", vec![send("main", 0.0)]),
        ("set bus 'Foyer' at 12 + 'Main'", vec![send("o2", 12.0), send("main", 0.0)]),
        ("set bus 'Foyer' + 'foyer' at -900", vec![send("o2", jq_show::SILENCE_DB)]),
        ("set bus 'Main' and volume -3", vec![send("main", 0.0)]),
    ] {
        let plan = done(&mut show, &format!("cue sound + list + wait {line}")).unwrap();
        assert!(plan.changes[0].skipped == [numbered(&show, "wait").id], "{line}");
        for cue in ["sound", "list"] {
            assert_eq!(sends(&show, cue), are, "{line}");
        }
    }
    // Of several cues none loses its last one: it is left out.
    done(&mut show, "cue sound add bus 'Foyer'").unwrap();
    let plan = done(&mut show, "cue sound + list remove bus 'Main'").unwrap();
    assert_eq!(plan.changes[0].skipped, [numbered(&show, "list").id]);
    assert_eq!(
        (sends(&show, "sound"), sends(&show, "list")),
        (vec![send("o2", 0.0)], vec![send("main", 0.0)])
    );
}

/// What the busses of a cue are is offered as it is typed, and means the same.
#[test]
fn the_busses_of_a_cue_are_typed_as_they_are_read() {
    let mut show = all_types();
    let edit = editing();
    assert_eq!(edit.next(&show, "cue sound set bus "), ["\"Main\"", "\"Foyer\""], "the one it has once");
    done(&mut show, "cue sound set bus 'Main' at -4.25 + 'Foyer' at -inf").unwrap();
    let typed = "\"Main\" at -4.25 + \"Foyer\" at -inf";
    assert_eq!(edit.next(&show, "cue sound set bus "), ["\"Main\"", "\"Foyer\"", typed]);
    let before = numbered(&show, "sound").clone();
    done(&mut show, &format!("cue sound set bus {typed}")).unwrap();
    assert_eq!(numbered(&show, "sound"), &before);
    for (line, words) in [
        ("cue sound add bus ", &["\"Main\"", "\"Foyer\""][..]),
        ("cue sound remove bus ", &["\"Main\"", "\"Foyer\""]),
        ("cue sound set bus \"fo", &["\"Foyer\""]),
        ("cue sound set bus 'Main' ", &["at", "+", "and"]),
        ("cue sound remove bus 'Main' ", &["+", "and"]),
        ("cue sound set bus 'Main' + ", &["\"Main\"", "\"Foyer\""]),
        ("cue sound set bus 'Main' at ", &["-inf"]),
        ("bus ", &["\"Main\"", "\"Foyer\""]),
        ("bus \"m", &["\"Main\""]),
        ("bus 'Main' ", &["live", "mute", "reset", "set", "add", "remove"]),
        ("bus 'Main' live ", &["volume"]),
        ("bus 'Main' live volume ", &["by", "-inf"]),
        ("bus 'Main' live volume 5 ", &["over"]),
        ("bus 'Main' set volume 5 ", &["and"]),
        ("bus 'Main' mute ", &["on", "off", "toggle"]),
        ("cue sound set others-scope ", &["all", "bus", "board"]),
        ("cue fade set targets b", &["bus"]),
        ("cue fade set action fade-to and targets b", &["bus", "bus-fader"]),
        ("cue pan set targets bus", &["bus"]),
        ("cue start set targets b", &[]),
        ("cue goto set targets b", &[]),
        ("cue fade set targets bus-fader ", &["\"Main\"", "\"Foyer\""]),
        ("settings b", &["busses"]),
    ] {
        assert_eq!(edit.next(&show, line), *words, "{line}");
    }
    // Not where the names would mean others.
    show.busses.push(Bus::new("o3", "foyer"));
    *show.cue_mut(before.id).unwrap().kind.busses_mut().unwrap() =
        vec![BusSend::new("o3"), BusSend::new("main")];
    assert_eq!(edit.next(&show, "cue sound set bus ").len(), 3, "the names only");
    *show.cue_mut(before.id).unwrap().kind.busses_mut().unwrap() = vec![BusSend::new("gone")];
    assert_eq!(edit.next(&show, "cue sound set bus ").len(), 3);
}

/// [`all_types`] with a volume cue `fade` that goes to −10 dB and one, `step`, that goes by 0 dB.
fn with_fades() -> Show {
    let mut show = all_types();
    let mut step = numbered(&show, "fade").clone();
    (step.id, step.number) = (CueId::new(), "step".into());
    show.cues.push(step);
    done(&mut show, "cue fade set volume -10").unwrap();
    done(&mut show, "cue step set action fade-by").unwrap();
    show
}

/// A volume cue has the sends it fades as `bus`, at levels or by steps as it goes, and its targets' level as `volume`.
#[test]
fn volume_cues_fade_sends() {
    let mut show = with_fades();
    let silence = jq_show::SILENCE_DB;
    for (line, sends, level) in [
        ("cue fade add bus 'Foyer' at -6", &[("o2", -6.0)][..], true),
        ("cue fade add bus 'Foyer' + 'Main' at -inf", &[("o2", -6.0), ("main", silence)], true),
        ("cue fade add bus 'Foyer' at -3", &[("o2", -3.0), ("main", silence)], true),
        ("cue fade remove bus 'Main'", &[("o2", -3.0)], true),
        ("cue fade set volume none", &[("o2", -3.0)], false),
        ("cue fade set bus 'Main' + 'Foyer' at 12", &[("main", 0.0), ("o2", 12.0)], false),
        ("cue fade set volume -inf", &[("main", 0.0), ("o2", 12.0)], true),
        ("cue fade set bus none", &[], true),
        // Whichever comes first in the line.
        ("cue fade set bus 'Foyer' at -10 and volume none", &[("o2", -10.0)], false),
        ("cue fade set bus none and volume -6", &[], true),
        ("cue fade set volume none and duration 3 and bus 'Foyer' at -900", &[("o2", silence)], false),
        ("cue fade set volume -6 and bus none", &[], true),
        ("cue step set bus 'Foyer' at 100 + 'Main' at -124", &[("o2", 100.0), ("main", -124.0)], true),
        ("cue step set volume none", &[("o2", 100.0), ("main", -124.0)], false),
        ("cue step set volume by 3", &[("o2", 100.0), ("main", -124.0)], true),
        ("cue step add bus 'Main' at 3", &[("o2", 100.0), ("main", 3.0)], true),
        // A level is no step: they start again, unless the line says to which level.
        ("cue step set action fade-to", &[("o2", 0.0), ("main", 0.0)], true),
        ("cue step set action fade-by and bus 'Foyer' at 20", &[("o2", 20.0)], true),
        ("cue step set bus 'Foyer' at -10 and volume -6", &[("o2", -10.0)], true),
        // Neither the fader of a bus nor fading out leaves any.
        ("cue step set volume none and targets bus-fader 'Main'", &[], false),
        ("cue step set targets all and bus 'Main' and volume none", &[("main", 0.0)], false),
        ("cue step set action fade-out", &[], true),
        ("cue step set action fade-to and bus 'Foyer' at -10 and volume none", &[("o2", -10.0)], false),
    ] {
        done(&mut show, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        let number = line.split(' ').nth(1).unwrap();
        let sends = sends.iter().map(|(bus, db)| ((*bus).to_owned(), *db)).collect();
        assert_eq!(fades(&show, number), (sends, level), "{line}");
    }
    let mut volume = volume_cue(&show, "step").clone();
    assert_eq!(volume.action, jq_show::VolumeAction::FadeTo);
    // From the level it had.
    volume.volume_db = Some(-20.0);
    show.cues.last_mut().unwrap().kind = CueKind::Volume(volume);
    done(&mut show, "cue step set volume by 5").unwrap();
    assert_eq!((volume_cue(&show, "step").volume_db, fades(&show, "step").1), (Some(-15.0), true));
}

/// What it fades is read as it is typed, and is the same when it is set to that.
#[test]
fn what_a_volume_cue_fades_is_read_as_it_is_typed() {
    let mut show = with_fades();
    let none = Some(Given::Word("none"));
    let read =
        |show: &Show, cue: &str| [Field::Volume, Field::Bus].map(|f| now(f, numbered(show, cue), show));
    assert_eq!(read(&show, "fade"), [Some(Given::Number(-10.0)), none.clone()]);
    assert_eq!(read(&show, "step"), [Some(Given::Step(0.0)), none.clone()]);
    let edit = editing();
    for (cue, typed) in
        [("fade", "\"Main\" at -4.25 + \"Foyer\" at -inf"), ("step", "\"Main\" at -121 + \"Foyer\" at 20")]
    {
        done(&mut show, &format!("cue {cue} set bus {typed} and volume none")).unwrap();
        assert_eq!(read(&show, cue)[0], none);
        let Some(Given::Sends(sends)) = &read(&show, cue)[1] else { panic!("{cue}") };
        assert!(sends.len() == 2 && sends.iter().all(|send| send.step == (cue == "step")), "{cue}");
        let line = format!("cue {cue} set bus ");
        assert_eq!(edit.next(&show, &line), ["\"Main\"", "\"Foyer\"", typed], "none would leave nothing");
        let before = numbered(&show, cue).clone();
        done(&mut show, &format!("{line}{typed} and volume none")).unwrap();
        assert_eq!(numbered(&show, cue), &before);
        for (field, to) in [Field::Volume, Field::Bus].into_iter().zip(read(&show, cue)) {
            let after = Setting { field, to: to.unwrap() }.on(&before, &show, &|_, _| None);
            assert_eq!(after.as_ref(), Some(&before), "{field:?} of {cue}");
        }
    }
}

/// A volume cue keeps something to fade, within what it can, and has no sends where it fades out or moves a fader.
#[test]
fn volume_cues_refuse_what_they_cannot_fade() {
    let mut show = with_fades();
    let step = jq_show::VolumeCue::STEP_DB;
    let by_step = Problem::Bounds { field: Field::Bus, min: -step, max: step };
    let to_level = Problem::Bounds { field: Field::Bus, min: jq_show::SILENCE_DB, max: BusSend::MAX_DB };
    let wrong = |show: &Show, line: &str| with_scene().check(show, line).expect_err(line);
    for (line, problem) in [
        ("cue fade set volume none", Problem::FadesNothing),
        ("cue fade set volume none and duration 3", Problem::FadesNothing),
        ("cue fade set bus none and volume none", Problem::FadesNothing),
        ("cue fade remove bus 'Main'", Problem::NotAmong { field: Field::Bus }),
        ("cue fade set bus 'Main' at 12.5", to_level.clone()),
        ("cue fade add bus 'Main' at 13", to_level.clone()),
        ("cue sound + fade set bus 'Main' at 13", to_level),
        ("cue step add bus 'Main' at 125", by_step.clone()),
        ("cue step set bus 'Main' at -125", by_step.clone()),
        ("cue step set bus 'Main' at -inf", by_step),
        ("cue fade add bus 'Foyr'", Problem::NoBus { name: "Foyr".into() }),
        ("cue sound set volume none", Problem::CannotBe { field: Field::Volume }),
        ("cue fade set action fade-out and bus 'Main'", Problem::NoneHas { field: Field::Bus }),
        ("cue fade set targets bus-fader 'Main' and bus 'Main'", Problem::NoneHas { field: Field::Bus }),
        ("cue fade set action fade-out and volume none", Problem::CannotBe { field: Field::Volume }),
        ("cue fade set targets bus-fader 'Main' and volume none", Problem::CannotBe { field: Field::Volume }),
    ] {
        assert_eq!(wrong(&show, line), problem, "{line}");
    }
    done(&mut show, "cue fade + step set bus 'Main' + 'Foyer' and volume none").unwrap();
    for line in ["cue fade set bus none", "cue fade + step remove bus 'Main' + 'Foyer'"] {
        assert_eq!(wrong(&show, line), Problem::FadesNothing, "{line}");
    }
    done(&mut show, "cue fade remove bus 'Main'").unwrap();
    assert_eq!(wrong(&show, "cue fade remove bus 'Foyer'"), Problem::FadesNothing);
    assert_eq!(wrong(&show, "cue sound + fade remove bus 'Main' + 'Foyer'"), Problem::LastBus);
    let parsed = parse("bus 'Main' set volume none").unwrap();
    assert!(parsed.is_err(), "a bus has a level");
}

/// With a sound or playlist among the cues `bus` is where these play, and volume cues are left out of it, as a range
/// of the list has them; `volume` is for all. Without one it is what the volume cues fade, each to it or by it.
#[test]
fn busses_of_sounds_come_before_what_volume_cues_fade() {
    let mut show = with_fades();
    done(&mut show, "cue fade + step set bus 'Foyer' at -6").unwrap();
    let id = |show: &Show, number: &str| numbered(show, number).id;
    let volumes = |show: &Show| ["fade", "step"].map(|number| volume_cue(show, number).clone());
    let left = |plan: &Plan, at: usize, show: &Show| {
        ["fade", "step"].map(|number| plan.changes[at].skipped.contains(&id(show, number)))
    };
    let sends = |show: &Show, cue: &str| {
        let sends = numbered(show, cue).kind.busses().unwrap().iter();
        sends.map(|send| (send.bus.clone(), send.level_db)).collect::<Vec<_>>()
    };
    let (main, foyer) = (|db: f64| ("main".to_owned(), db), |db: f64| ("o2".to_owned(), db));
    let before = volumes(&show);
    for (line, are) in [
        ("cue sound thru step set bus 'Main' at -1", vec![main(-1.0)]),
        ("cue sound thru step add bus 'Foyer' at -3", vec![main(-1.0), foyer(-3.0)]),
        ("cue sound thru step remove bus 'Foyer'", vec![main(-1.0)]),
        ("cue fade + step + sound + list set bus 'Foyer'", vec![foyer(0.0)]),
        // They take the rest of the line.
        ("cue sound thru step set bus 'Main' and duration 3", vec![main(0.0)]),
    ] {
        let plan = done(&mut show, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        assert_eq!(left(&plan, 0, &show), [true; 2], "{line}");
        assert_eq!((sends(&show, "sound"), sends(&show, "list")), (are.clone(), are), "{line}");
        let same = volumes(&show).into_iter().zip(&before).all(|(now, before)| now.sends == before.sends);
        assert!(same, "{line}");
    }
    assert_eq!(volume_cue(&show, "fade").duration, Some(3.0));
    let plan = done(&mut show, "cue sound + fade set bus 'Foyer' at -2 and volume -4").unwrap();
    assert_eq!((plan.changes[0].setting.field, left(&plan, 0, &show)[0]), (Field::Volume, false));
    assert!(left(&plan, 1, &show)[0] && plan.cues.contains(&id(&show, "fade")));
    assert_eq!((sends(&show, "sound"), fades(&show, "fade")), (vec![foyer(-2.0)], (vec![foyer(-6.0)], true)));
    assert_eq!(volume_cue(&show, "fade").volume_db, Some(-4.0));
    // Why it is refused is about the sounds, whatever the volume cues could have.
    let to_level = Problem::Bounds { field: Field::Bus, min: jq_show::SILENCE_DB, max: BusSend::MAX_DB };
    for (line, problem) in [
        ("cue step + sound set bus 'Foyer' at 20", to_level),
        ("cue sound + fade set bus none", Problem::LastBus),
        ("cue fade + sound remove bus 'Foyer'", Problem::LastBus),
        ("cue list + fade remove bus 'Foyer'", Problem::NotAmong { field: Field::Bus }),
    ] {
        assert_eq!(with_scene().check(&show, line), Err(problem), "{line}");
    }
    let present = |line: &str| editing().with(&show, |scene| present(line, scene)).unwrap();
    let both = present("cue fade + sound set bus");
    assert_eq!((both.cues, both.now), (vec![id(&show, "sound")], present("cue sound set bus").now));
    for (line, words) in [
        ("cue sound + fade set bus ", &["\"Main\"", "\"Foyer\""][..]),
        ("cue step + sound set bus 'Main' at ", &["-inf"]),
        ("cue sound + fade set volume ", &["none", "by", "-inf"]),
    ] {
        assert_eq!(editing().next(&show, line), *words, "{line}");
    }

    let plan = done(&mut show, "cue fade + step + wait set bus 'Foyer' at -7").unwrap();
    assert_eq!(plan.changes[0].skipped, [id(&show, "wait")]);
    assert_eq!(plan.changes[0].to, Some(Given::Unset), "a step is no level");
    assert_eq!((fades(&show, "fade").0, fades(&show, "step").0), (vec![foyer(-7.0)], vec![foyer(-7.0)]));
    let plan = done(&mut show, "cue fade + step set bus 'Foyer' at 20").unwrap();
    assert_eq!((plan.cues, fades(&show, "step").0), (vec![id(&show, "step")], vec![foyer(20.0)]));
    done(&mut show, "cue fade set volume none").unwrap();
    let plan = done(&mut show, "cue fade + step remove bus 'Foyer'").unwrap();
    assert_eq!(plan.changes[0].skipped, [id(&show, "fade")], "it has nothing else");
}

/// `none`, `-inf` and `bus` are suggested where the cue can have them.
#[test]
fn sends_of_volume_cues_are_suggested() {
    let mut show = with_fades();
    done(&mut show, "cue step add bus 'Main' at 3").unwrap();
    for (line, words) in [
        ("cue fade set volume ", &["by", "-inf"][..]),
        ("cue step set volume ", &["none", "by", "-inf"]),
        ("cue fade + step set volume ", &["none", "by", "-inf"]),
        ("cue sound set volume ", &["by", "-inf"]),
        ("cue list item 1 set volume ", &["none", "by"]),
        ("bus 'Main' set volume ", &["by", "-inf"]),
        ("cue fade set bus ", &["\"Main\"", "\"Foyer\"", "none"]),
        ("cue step set bus ", &["\"Main\"", "\"Foyer\"", "\"Main\" at 3", "none"]),
        ("cue fade set b", &["bus"]),
        ("cue fade set action fade-out and b", &[]),
        ("cue fade set targets bus-fader 'Main' and b", &[]),
        ("cue fade set bus 'Main' at ", &["-inf"]),
        ("cue step set bus 'Main' at ", &[]),
        ("cue fade set bus 'Main' and volume ", &["none", "by", "-inf"]),
        ("cue step remove bus ", &["\"Main\"", "\"Foyer\""]),
    ] {
        assert_eq!(editing().next(&show, line), *words, "{line}");
    }
    for (line, offered) in [
        ("cue 5 set bus Foyer by -3", &["cue 5 set bus \"Foyer\" at -3"][..]),
        ("cue 5 add bus 'Main' by 3 and volume none", &[]),
        ("cue 5 set bus 'Main' by 3 and volume none", &["cue 5 set bus 'Main' at 3 and volume none"]),
        ("cue 5 bus none", &["cue 5 set bus none"]),
        ("cue 5 set send Great hall at -3", &["cue 5 set bus \"Great hall\" at -3"]),
        ("cue 5 add sends 'Main'", &["cue 5 add bus 'Main'"]),
    ] {
        assert_eq!(corrections(line), *offered, "{line}");
    }
}

#[test]
fn wrong_lines_about_busses_are_corrected() {
    for (line, offered) in [
        ("cue 1 set output \"Main\"", &["cue 1 set bus \"Main\""][..]),
        ("cue 1 set output Main", &["cue 1 set bus \"Main\""]),
        ("cue 1 output 'Main'", &["cue 1 set bus 'Main'"]),
        ("set OUTPUT 'Main' and volume -3", &["set bus 'Main' and volume -3"]),
        ("cue 1 add outputs 'Main'", &["cue 1 add bus 'Main'"]),
        // Not in a text.
        ("cue 1 set title output level", &["cue 1 set title \"output level\""]),
        ("cue 1 set title Rain and output", &["cue 1 set title \"Rain and output\""]),
        // Quotes and other words.
        ("bus Main mute", &["bus \"Main\" mute"]),
        ("bus Great hall live volume -6 over 2", &["bus \"Great hall\" live volume -6 over 2"]),
        ("bus 'Main' unmute", &["bus 'Main' mute off"]),
        ("bus 'Main' volume -6", &["bus 'Main' set volume -6"]),
        ("bus 'Main' volume -6 2", &["bus 'Main' live volume -6 over 2"]),
        ("bus 'Main' live volume - 3", &["bus 'Main' live volume by -3"]),
        ("bus 'Main' set volume -6 over 2", &["bus 'Main' live volume -6 over 2"]),
        ("cue 1 add bus Foyer at -6", &["cue 1 add bus \"Foyer\" at -6"]),
        ("cue 1 set bus Main + Foyer at -6", &["cue 1 set bus \"Main\" + \"Foyer\" at -6"]),
        ("cue 1 bus Foyer", &["cue 1 set bus \"Foyer\""]),
        ("cue 1 remove bus Foyer", &["cue 1 remove bus \"Foyer\""]),
        ("cue 4 set targets bus-fader Main", &["cue 4 set targets bus-fader \"Main\""]),
        ("bus", &[]),
        ("bus 'Main'", &[]),
        ("cue 1 set bus", &[]),
        ("cue 1 set output", &[]),
    ] {
        assert_eq!(corrections(line), *offered, "{line}");
        assert!(offered.iter().all(|line| matches!(parse(line), Some(Ok(_)))), "{line}");
    }
}
