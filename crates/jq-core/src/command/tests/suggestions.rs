//! What is suggested while a line is typed, and the help.

use jq_show::{CueStart, Mark};

use super::*;

#[test]
fn suggestions_fit_what_is_typed() {
    let show = show();
    let edit = Now {
        edit: true,
        running: vec![3],
        selected: vec![0],
        playhead: Some(1),
        clipboard: true,
        ..Now::default()
    };
    let next = |line: &str| edit.next(&show, line);
    let has = |line: &str, word: &str| next(line).iter().any(|other| other == word);
    assert!(next("").starts_with(&["go".into(), "cue".into(), "selected".into()]), "{:?}", next(""));
    assert!(has("", "set") && has("", "stop-all") && !has("", "stop"));
    assert_eq!(next("got"), ["goto"]);
    assert_eq!(next("cue 1 set vol"), ["volume"]);
    assert_eq!(next("cue 1 set fadeo"), ["fade-out", "fade-out-curve"], "hyphens do not matter");
    assert_eq!(next("cue 1 set fade-"), ["fade-in", "fade-out", "fade-in-curve", "fade-out-curve"]);
    assert_eq!(next("cue 1 sto"), ["stop"]);
    assert!(next("go").is_empty() || next("go") == ["go", "goto"]);
    // The running cue, then those from the playhead on.
    assert_eq!(next("cue "), ["10", "2", "3", "3.1", "1", "*"]);
    assert_eq!(next("cue 1"), ["1", "10"]);
    assert!(has("cue 1 + ", "selected") && has("playhead + ", "selected"));
    assert!(!has("playhead + cue ", "selected") && has("playhead + cue ", "10"), "it stands without `cue`");
    assert_eq!(next("cue rain"), ["1", "10"], "by title");
    assert_eq!(next("goto cue 3"), ["3", "3.1"], "also one in a group");
    assert_eq!(next("insert wait af"), ["after"]);
    assert_eq!(next("insert wait after "), ["cue", "selected", "playhead", "running"]);
    // What fits the cue.
    assert!(has("cue 1 set ", "volume") && !has("cue 2 set ", "volume") && has("cue 3 set ", "volume"));
    assert!(!has("cue 1 set volume 5 and ", "volume") && has("cue 1 set volume 5 and ", "pan"));
    assert!(has("cue 1 ", "item") && !has("cue 2 ", "item"));
    assert!(next("cue 1 ").ends_with(&["thru".into(), "+".into(), "-".into()]));
    assert_eq!(next("cue 1 live "), ["volume", "pan", "rate", "transpose"]);
    assert_eq!(next("cue 1 set volume "), ["by", "-inf"]);
    assert_eq!(next("cue 1 set pan "), ["by", "left", "center", "right"]);
    assert_eq!(next("cue 1 armed "), ["on", "off", "toggle"]);
    assert_eq!(next("cue 1 flag "), ["on", "off", "toggle"]);
    assert!(!has("cue 1 set ", "flag") && !has("cue 1 set ", "armed") && has("cue 1 ", "armed"));
    assert_eq!(next("cue 1 set preserve-pitch "), ["on", "off", "toggle"]);
    assert_eq!(next("cue 1 set volume 5 "), ["and"]);
    assert_eq!(next("cue 1 live volume 5 "), ["over", "and"]);
    assert!(next("cue 1 set volume by ").is_empty() && next("cue 1 set volume 5").is_empty());
    assert_eq!(next("cue 1 item "), ["1"]);
    assert_eq!(next("stopwatch "), ["\"Act 1/2\""]);
    assert_eq!(next("stopwatch \"ac"), ["\"Act 1/2\""]);
    assert_eq!(next("stopwatch \"Act 1/2\" re"), ["reset", "restart"]);
    assert_eq!(next("page "), ["next", "previous", "\"Act 1\"", "\"Act 2\""]);
    assert_eq!(next("cue 10 set title "), ["\"Storm, rain\"", "none"], "the title as it is");
    assert_eq!(next("cue 10 set title \"st"), ["\"Storm, rain\""]);
    assert_eq!(next("cue 1 + 10 set title "), ["none"]);
    assert_eq!(next("cue 1 th"), ["thru"]);
    assert!(!has("cue 1 thru 3 ", "thru") && has("cue 1 thru ", "10"));
    assert_eq!(next("help volu"), ["volume"]);
    let expects = |line: &str| edit.with(&show, |scene| complete(line, scene)).expects;
    assert_eq!(expects("cue 1 set volume "), Some(Expect::Value(Field::Volume)));
    assert_eq!(expects("fade-all over "), Some(Expect::Time));
    let completion = edit.with(&show, |scene| complete("cue 1 set vo", scene));
    assert_eq!((completion.start, completion.cues), (10, vec![show.cues[0].id]));
    let goes_on = |line: &str| {
        let completion = edit.with(&show, |scene| complete(line, scene));
        completion.suggestions.into_iter().map(|one| (one.insert, one.goes_on)).collect::<Vec<_>>()
    };
    assert_eq!(goes_on("cue 1 fad"), [("fade".into(), false)]);
    assert_eq!(goes_on("cue 1 loa"), [("load".into(), true)]);
}

/// What would be refused at the moment comes last, with the reason.
#[test]
fn what_is_off_is_suggested_last() {
    let show = show();
    let off = |now: &Now, line: &str| {
        let completion = now.with(&show, |scene| complete(line, scene));
        completion.suggestions.into_iter().map(|one| (one.insert, one.off)).collect::<Vec<_>>()
    };
    assert_eq!(off(&editing(), "und"), [("undo".into(), Some(Problem::NothingToUndo))]);
    assert!(!off(&editing(), "").iter().any(|(word, _)| word == "set"), "nothing is selected");
    assert_eq!(off(&editing(), "set vol"), [("volume".into(), Some(Problem::NoneSelected))]);
    let shown = off(&playing(), "cue 1 ");
    assert!(shown.contains(&("flag".into(), None)));
    assert!(shown.contains(&("set".into(), Some(Problem::ShowMode))));
    assert!(shown.contains(&("delete".into(), Some(Problem::ShowMode))));
    assert!(shown.iter().skip_while(|(_, off)| off.is_none()).all(|(_, off)| off.is_some()), "at the end");
    let fields = off(&playing(), "cue 1 set ");
    assert!(fields.contains(&("title".into(), Some(Problem::ShowMode))));
}

/// Whatever is suggested fits there.
#[test]
fn suggestions_are_understood() {
    let show = all_types();
    let now = Now {
        edit: true,
        selected: vec![2],
        running: vec![2],
        undo: true,
        clipboard: true,
        playhead: Some(1),
        curves: library_curves(),
        chains: Vec::new(),
    };
    let mut lines: Vec<String> = vec![String::new()];
    for (_, line) in LINES {
        let ends = line.match_indices(' ').map(|(at, _)| line[..=at].to_owned());
        lines.extend(ends.chain([format!("{line} ")]));
    }
    lines.extend(Verb::Set.fields().map(|field| format!("set {} ", field.name())));
    for line in lines {
        let completion = now.with(&show, |scene| complete(&line, scene));
        for Suggestion { insert, goes_on, .. } in completion.suggestions {
            let line = format!("{}{insert}", &line[..completion.start]);
            match parse(&line) {
                Some(Ok(_)) => assert!(!goes_on, "{line}"),
                Some(Err((Problem::Incomplete { .. } | Problem::MoveItself, _))) => {
                    assert!(goes_on, "{line}")
                }
                other => panic!("{line}: {other:?}"),
            }
        }
    }
}

/// The present value is there as soon as the property is typed.
#[test]
fn the_present_value_is_known() {
    let mut show = all_types();
    done(&mut show, "cue sound set volume -3").unwrap();
    let now = Now { edit: true, selected: vec![1], ..Now::default() };
    let present = |line: &str| now.with(&show, |scene| present(line, scene));
    for line in ["cue sound set volume", "set volume ", "set pan 5 and volume by"] {
        let found = present(line).unwrap_or_else(|| panic!("{line}"));
        assert_eq!((found.field, found.now), (Field::Volume, Some(Given::Number(-3.0))), "{line}");
        assert!(!found.live && found.cues == [show.cues[1].id]);
    }
    assert!(present("live volume").unwrap().live);
    assert_eq!(present("cue sound + list set volume").unwrap().now, Some(Given::Unset));
    assert_eq!(present("cue sound + wait set volume").unwrap().cues, [show.cues[1].id]);
    assert_eq!(present("cue list item 1 set pan").unwrap().now, Some(Given::Word("none")));
    for line in ["cue wait set volume", "cue sound set", "set volume 5", "set volume x", "cue 99 set volume"]
    {
        assert_eq!(present(line), None, "{line}");
    }
}

/// The own cues of triggers are neither suggested nor meant, and have none of the settings only a cue of the list has.
#[test]
fn own_cues_of_triggers_are_not_for_commands() {
    let mut show = show();
    let bell = Cue { title: "Rain bell".into(), ..Cue::new(CueKind::Sound(SoundCue::new("bell.wav"))) };
    let own = bell.id;
    let mut music = SoundCue::new("music.wav");
    music.marks = vec![Mark::trigger(1.0, Some(CueStart::Own(Box::new(bell))))];
    show.cues.push(Cue { number: "11".into(), title: "Music".into(), ..Cue::new(CueKind::Sound(music)) });
    assert_eq!(editing().next(&show, "cue rain"), ["1", "10"]);
    assert_eq!(editing().next(&show, "cue bell"), [""; 0]);
    let set = |scene: &Scene| match parse("selected set volume 1").expect("a line") {
        Ok(command) => command.check(&Scene { selected: &[own], ..*scene }),
        Err((problem, _)) => Err(problem),
    };
    assert_eq!(editing().with(&show, set), Err(Problem::OwnCue));

    let bell = show.cue(own).unwrap();
    for field in [Field::Follow, Field::Repeat, Field::Hotkey, Field::Midi] {
        assert_eq!(setting::now(field, bell, &show), None, "{field:?}");
        assert!(setting::now(field, &show.cues[4], &show).is_some(), "{field:?}");
    }
    assert!(setting::now(Field::Volume, bell, &show).is_some());
}

#[test]
fn help_shows_how_commands_are_typed() {
    assert_eq!(help(None).len(), TOPICS.len() + 1, "the topics first");
    let all = help(Some(ALL)).len();
    assert_eq!(all, FORMS.len() + TYPES.len() + Verb::Set.fields().count() + SYNTAX.len());
    for (topic, _) in TOPICS {
        assert!(!help(Some(topic)).is_empty(), "{topic}");
    }
    for (typed, key) in
        [("thru", "syntax.thru"), ("+", "syntax.plus"), ("LIVE", "cue.live"), ("stopall", "stop_all")]
    {
        let Some(Ok(Command(What::Form { typed: found, .. }))) = parse(&format!("help {typed}")) else {
            panic!("{typed}")
        };
        assert!(help(found.topic).iter().any(|(_, of)| *of == About::Key(key)), "{typed}");
    }
    let rows = help(Some("volume"));
    let volume = Piece::Value(Expect::Value(Field::Volume));
    let pieces = vec![Piece::Word("set"), Piece::Word("volume"), volume];
    assert!(rows.contains(&(pieces, About::Field(Field::Volume))));
    assert!(rows.iter().any(|(_, of)| *of == About::Key("insert.volume")), "the cue of that type");
}
