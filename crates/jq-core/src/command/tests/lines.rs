//! The grammar: what is understood, what is refused where, and what a wrong line is corrected to.

use super::*;

/// A typed line does what its OSC message does.
#[test]
fn lines_do_what_their_osc_messages_do() {
    let show = show();
    for (line, osc) in [
        ("go", "/go"),
        ("cue 10 go", "/go/10"),
        ("CUE 10 GO", "/go \"10\""),
        ("stop-all", "/stop"),
        ("stopall", "/stop"),
        ("fade-all", "/fade"),
        ("fade-all over 3", "/fade/3"),
        ("fade-all over 1:30", "/fade/90"),
        ("pause-all", "/pause"),
        ("resume-all", "/resume"),
        ("toggle-pause-all", "/pausetoggle"),
        ("panic", "/panic"),
        ("oops", "/oops"),
        ("show reset", "/reset"),
        ("take-over", "/takeOver"),
        ("show revert", "/reset/edits"),
        ("goto next", "/playhead/next"),
        ("goto previous", "/playhead/previous"),
        ("goto next-scene", "/playhead/nextscene"),
        ("goto previous-scene", "/playhead/previousscene"),
        ("goto cue 10", "/playhead/10"),
        ("board stop", "/board/stop"),
        ("board fade", "/board/fade"),
        ("cue 1 live volume 5", "/cue/1/volume 5"),
        ("cue 1 live volume -10dB over 3", "/cue/1/volume -10 3"),
        ("cue 1 live volume -7.5 dB", "/cue/1/volume -7.5"),
        ("cue 1 live volume -inf over 2 s", "/cue/1/volume -inf 2"),
        ("cue 1 live volume by 3", "/cue/1/volume/+ 3"),
        ("cue 1 live volume by -3 over 500ms", "/cue/1/volume/- 3 0.5"),
        ("cue 1 live pan -50", "/cue/1/pan -0.5"),
        ("cue 1 live pan left", "/cue/1/pan -1"),
        ("cue 1 live pan by 25%", "/cue/1/pan/+ 0.25"),
        ("cue 1 live rate 90 % over 2", "/cue/1/rate 90 2"),
        ("cue 1 live transpose -2st", "/cue/1/transpose -2"),
        ("cue 1 jump to 1:05", "/cue/1/position 65"),
        ("cue 1 jump by -5", "/cue/1/position/- 5"),
        ("cue 1 jump to mark 2", "/cue/1/mark 2"),
        ("cue 1 fade over 3", "/cue/1/fade/3"),
        ("cue 1 fade", "/cue/1/fade"),
        ("cue 1 reset over 3", "/cue/1/reset 3"),
        ("cue 1 reset", "/cue/1/reset"),
        ("cue 1? start", "/cue/1?/start"),
        ("running stop", "/cue/running/stop"),
        ("cue 1 start at 4", "/cue/1/startAt 4"),
        ("cue 1 load at 4", "/cue/1/loadAt 4"),
        ("cue 1 restart", "/cue/1/restart"),
        ("cue 1 pause", "/cue/1/pause"),
        ("cue 1 resume", "/cue/1/resume"),
        ("cue 1 toggle-pause", "/cue/1/pausetoggle"),
        ("cue 1 exit-loop", "/cue/1/exitloop"),
        ("cue 1 cancel fade", "/cue/1/keep"),
        ("cue 1 cancel follow", "/cue/1/cancelfollow"),
        ("cue 1 jump to end", "/cue/1/jumpend"),
        ("cue 1 jump to next-item", "/cue/1/nextitem"),
        ("preview stop", "/preview/stop"),
    ] {
        let typed = playing().check(&show, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        assert!(!typed.incoming.is_empty() && !typed.edits && typed.edit.is_none(), "{line}");
        assert_eq!(typed.incoming, playing().check(&show, osc).unwrap().incoming, "{line}");
    }
    let does = |line: &str| playing().check(&show, line).unwrap().incoming;
    let cue = show.cues[0].id;
    let act = Incoming::Action;
    assert_eq!(does("cue 1 jump to end"), [act(Action::JumpEnd(cue))]);
    assert_eq!(does("cue 1 jump to next-item"), [act(Action::NextItem(cue))]);
    let to = jq_show::PositionTo::PreviousMark;
    assert_eq!(does("cue 1 jump to mark previous"), [Incoming::Control(Control::Position { cue, to })]);
    assert_eq!(
        does("cue 1 preview"),
        [act(Action::StopPreview), act(Action::Preview(cue))],
        "never stops it"
    );
    assert_eq!(does("page next open"), [act(Action::PageNext)]);
    let page = show.soundboard[1].id;
    assert_eq!(does("page 2 open"), [act(Action::OpenPage(page))]);
    assert_eq!(does("page 'act 2' open"), [act(Action::OpenPage(page))]);
    let watch = "a".to_owned();
    let action = jq_show::StopwatchAction::Start;
    assert_eq!(
        does("stopwatch \"act 1/2\" start"),
        [Incoming::Control(Control::Stopwatch { watch, action })]
    );
}

/// Each property and a value as the design has it.
const VALUES: &[&str] = &[
    "title \"Heavy rain\"",
    "number 12.5",
    "notes \"wait for the door\"",
    "script \"p. 14\"",
    "color #336699",
    "pre-wait 2",
    "follow end by -3",
    "repeat 3",
    "hotkey none",
    "midi \"note 1 60\"",
    "volume -6",
    "pan -10",
    "rate 95",
    "transpose -2",
    "preserve-pitch on",
    "reversed on",
    "normalized on",
    "bus \"Main\" + \"Foyer\" at -6",
    "effects eq + telephone + \"Cave\"",
    "eq on",
    "delay off",
    "reverb toggle",
    "compressor 2 on",
    "gate on",
    "limiter on",
    "lofi on",
    "stereo on",
    "input \"Mic 1\"",
    "timecode 10:00:00:00",
    "timecode-pass run-on",
    "start-point 1:30",
    "start-fade file",
    "start-fade-time none",
    "end-point none",
    "fade-in 1.5",
    "fade-out 3",
    "end-fade on",
    "curve linear",
    "fade-in-curve fader ease-out",
    "fade-out-curve \"Slow burn\"",
    "loop 3",
    "loop-gap -0.5",
    "vamps 10 thru 20 + 1:00 thru 1:15",
    "marks 4 + 8.5",
    "parts 0 thru 16 + 24 thru 40 x2 + silence 1.5",
    "gap 2",
    "shuffle pass",
    "second-trigger fade",
    "release-trigger on",
    "keep-loaded on",
    "others duck",
    "others-fade 2",
    "others-reduction -12",
    "others-scope bus",
    "others-curve db s-curve",
    "others-mode level",
    "others-threshold -30",
    "others-attack 0.2",
    "others-hold 1",
    "others-release 2",
    "others-hysteresis 6",
    "others-low-cut off",
    "ignore-others on",
    "type pan",
    "targets cue 5 + 6",
    "action fade-to",
    "duration 5",
    "jump to mark next",
    "crossfade 20ms",
    "exit mark",
    "exit-level all",
    "exit-stop on",
    "stopwatch \"Act 1\"",
    "device \"Desk\"",
    "messages '/light/go 1' + '/haze 0.5'",
    "group-mode sequence",
];

#[test]
fn every_line_of_the_design_is_understood() {
    let mut seen = std::collections::HashSet::new();
    for (form, line) in LINES {
        assert_eq!(key(line), *form, "{line}");
        seen.insert(*form);
    }
    for form in FORMS {
        assert!(seen.contains(form.key), "no line for {}", form.key);
    }
    assert_eq!(VALUES.len(), Verb::Set.fields().count());
    for (field, value) in Verb::Set.fields().zip(VALUES) {
        assert!(value.starts_with(field.name()), "{value}");
        assert_eq!(key(&format!("cue 1 set {value}")), "cue.set");
    }
    for (word, ..) in TYPES {
        assert_eq!(key(&format!("insert {word}")), "insert");
    }
}

/// The tables agree: a property's place in its table, the words of its values, the keys.
#[test]
fn the_tables_are_consistent() {
    let mut seen = std::collections::HashSet::new();
    assert!(keys().all(|key| seen.insert(key)));
    let mut names = std::collections::HashSet::new();
    for field in Field::all() {
        assert!(names.insert(field.name()) && Field::all().filter(|other| *other == field).count() == 1);
    }
    let show = all_types();
    for field in Field::all() {
        let Kind::Words(words) = field.kind() else { continue };
        for word in words {
            let is = |cue: &&Cue| {
                Setting { field, to: Given::Word(word) }.on(cue, &show, &|_, _| Some(FILE_SECS)).is_some()
            };
            let mut kinds = show.all().into_iter().cloned().collect::<Vec<_>>();
            let exits = jq_show::SecondTrigger::ExitLoop { exit: jq_show::ExitLoop::default() };
            kinds[1].second_trigger = exits;
            let CueKind::Sound(sound) = &mut kinds[1].kind else { unreachable!() };
            sound.timecode = Some(jq_show::SoundTimecode::default());
            assert!(kinds.iter().any(|cue| is(&cue)), "{} {word}", field.name());
        }
    }
}

#[test]
fn spelling_is_forgiving_where_it_means_the_same() {
    let show = all_types();
    let set = |line: &str| match parse(line) {
        Some(Ok(Command(What::Form { typed, .. }))) => typed.settings[0].to.clone(),
        other => panic!("{line}: {other:?}"),
    };
    let same = |lines: &[&str]| {
        let all: Vec<Given> = lines.iter().map(|value| set(&format!("set {value}"))).collect();
        assert!(all.windows(2).all(|two| two[0] == two[1]), "{lines:?}: {all:?}");
    };
    same(&["volume -6", "VOLUME -6dB", "volume -6 dB", "volume -6.0 db"]);
    same(&[
        "fade-in 90",
        "fadein 1:30",
        "Fade-In 90s",
        "fade-in 90 s",
        "fade-in 0:01:30",
        "fade-in 90000 ms",
    ]);
    same(&["pan -100", "pan left", "pan -100%", "pan -100 %"]);
    same(&["crossfade 0.02", "crossfade 20ms", "crossfade 20 ms"]);
    same(&["title 'It'", "title \"It\""]);
    same(&["title 'say \"go\"'", "title \"say \\\"go\\\"\""]);
    same(&["title \"open", "title \"open\""]);
    same(&["notes none", "notes \"\""]);
    same(&["vamps 10 thru 20", "vamps 20 thru 10"]);
    assert_eq!(set("set title \"none\""), Given::Text("none".into()), "in quotes a word like others");
    assert_eq!(set("set color #ABC"), Given::Text("#aabbcc".into()));
    assert_eq!(set("set volume by -3"), Given::Step(-3.0));
    assert_eq!(set("set loop-gap by -0.5"), Given::Step(-0.5));
    let plan = editing().check(&show, "cue SOUND set title 'x'").unwrap();
    assert_eq!(plan.cues, [show.cues[1].id], "the case of numbers does not matter either");
}

#[test]
fn what_is_wrong_is_said_where_it_is() {
    let wrong = |line: &str| parse(line).unwrap().unwrap_err();
    assert!(parse("").is_none() && parse("  ").is_none());
    let similar = Some("volume");
    assert_eq!(wrong("cue 1 set volme 5"), (Problem::Unknown { word: "volme".into(), similar }, 10..15));
    let similar = Some("delete");
    assert_eq!(wrong("cue 1 delte"), (Problem::Unknown { word: "delte".into(), similar }, 6..11));
    assert_eq!(wrong("delte"), (Problem::Unknown { word: "delte".into(), similar }, 0..5));
    assert_eq!(wrong("xyz"), (Problem::Unknown { word: "xyz".into(), similar: None }, 0..3));
    let missing = |line: &str, expects: Expect| {
        assert_eq!(wrong(line), (Problem::Incomplete { expects }, line.len()..line.len()), "{line}");
    };
    missing("cue 1", Expect::Action);
    missing("cue", Expect::Cue);
    missing("cue 1 thru", Expect::Cue);
    missing("cue 1 thru 3", Expect::Action);
    missing("cue 1 set", Expect::Property);
    missing("cue 1 set volume 5 and", Expect::Property);
    missing("cue 1 set volume", Expect::Value(Field::Volume));
    missing("cue 1 set volume by", Expect::Step(Field::Volume));
    missing("cue 1 set follow end by", Expect::Time);
    missing("cue 1 set vamps 10", Expect::Action);
    missing("cue 1 fade over", Expect::Time);
    missing("cue 1 jump to mark", Expect::Mark);
    missing("cue 4 set targets bus", Expect::Bus);
    missing("cue 4 set targets bus-fader", Expect::Bus);
    missing("cue 8 item", Expect::Item);
    missing("stopwatch", Expect::Watch);
    missing("goto cue", Expect::Cue);
    let value = |line: &str, word: &str, expects: Expect| {
        let at = line.rfind(word).unwrap();
        let word = word.to_owned();
        assert_eq!(
            wrong(line),
            (Problem::Value { word: word.clone(), expects }, at..at + word.len()),
            "{line}"
        );
    };
    value("cue 1 set volume loud", "loud", Expect::Value(Field::Volume));
    value("cue 1 set volume 1e5", "1e5", Expect::Value(Field::Volume));
    value("cue 1 set loop 1.5", "1.5", Expect::Value(Field::Loop));
    value("cue 1 set color 336699", "336699", Expect::Value(Field::Color));
    value("cue 1 set fade-in 1:5", "1:5", Expect::Value(Field::FadeIn));
    value("cue 1 set others-reduction -inf", "-inf", Expect::Value(Field::OthersReduction));
    value("cue 8 item 1 set volume -inf", "-inf", Expect::Value(Field::Volume));
    value("fade-all over ä", "ä", Expect::Time);
    value("cue 8 item 0 delete", "0", Expect::Item);
    let over = |line: &str, word: &str| {
        let at = line.rfind(word).unwrap();
        assert_eq!(wrong(line), (Problem::Unexpected { word: word.into() }, at..at + word.len()), "{line}");
    };
    over("cue 1 go now", "now");
    over("cue 1 set volume 5 2", "2");
    over("go 12", "12");
    over("cue 1 stop over 3", "over");
    over("cue 1 start at 5 at 6", "at");
}

/// What a line lacks or has too much is told apart.
#[test]
fn rules_of_the_grammar_are_named() {
    let word = |word: &str| word.to_owned();
    let cases = [
        ("stop", Problem::WithoutCue { verb: "stop" }),
        ("reset", Problem::WithoutCue { verb: "reset" }),
        ("select", Problem::Incomplete { expects: Expect::Action }),
        ("jump to 5", Problem::WithoutCue { verb: "jump" }),
        ("1 stop", Problem::NeedsCue { word: word("1") }),
        ("running - 3 stop", Problem::NeedsCue { word: word("3") }),
        ("cue 1 move after 5", Problem::NeedsCue { word: word("5") }),
        ("goto 12", Problem::NeedsCue { word: word("12") }),
        ("cue 1 link to 5", Problem::NeedsCue { word: word("5") }),
        ("cue 1 + cue 2 stop", Problem::CueTwice),
        ("cue selected stop", Problem::StandsAlone { word: "selected" }),
        ("cue 1 set title Rain", Problem::Quotes { word: word("Rain") }),
        ("stopwatch Act start", Problem::Quotes { word: word("Act") }),
        ("page Act open", Problem::Quotes { word: word("Act") }),
        ("cue 1 set volume 5 and volume 6", Problem::Twice { name: "volume" }),
        ("show set mode edit and mode show", Problem::Twice { name: "mode" }),
        ("cue 1 set volume 5 and set pan -10", Problem::VerbAgain { verb: "set" }),
        ("cue 1 stop and cue 2 go", Problem::AndCommands),
        ("cue 1 live volume 5 over 3 and pan 1", Problem::OverLast),
        ("cue 1 set volume -6 over 3", Problem::SetOver),
        ("cue 1 set volume + 3", Problem::StepSign { down: false }),
        ("cue 1 live pan - 3", Problem::StepSign { down: true }),
        ("cue 1 set fade-in -1", Problem::BelowZero),
        ("cue 1 start at -1", Problem::BelowZero),
        ("cue 1 set pre-wait 101:00:00", Problem::TooLong),
        ("cue 1 set follow start by -1", Problem::BeforeStart),
        ("cue 1 set midi \"note 17 60\"", Problem::NoTrigger),
        ("cue 1 set pan 101", Problem::Bounds { field: Field::Pan, min: -100.0, max: 100.0 }),
        ("cue 1 live rate 200", Problem::Bounds { field: Field::Rate, min: 50.0, max: 150.0 }),
        ("item 1 set volume 30", Problem::Bounds { field: Field::Volume, min: -60.0, max: 24.0 }),
        ("cue 1 2 stop", Problem::AnotherCue { word: word("2") }),
        ("cue 1-3 stop", Problem::Several { name: word("1-3"), typed: word("1 thru 3") }),
        ("cue 1,2 stop", Problem::Several { name: word("1,2"), typed: word("1 + 2") }),
        ("move after", Problem::MoveItself),
    ];
    for (line, problem) in cases {
        assert_eq!(wrong(line), problem, "{line}");
    }
}

/// Each is offered for a wrong line, the likeliest first; all of them are commands.
#[test]
fn wrong_lines_are_corrected() {
    let cases: &[(&str, &[&str])] = &[
        ("stop", &["stop-all", "selected stop"]),
        ("fade", &["fade-all", "selected fade"]),
        ("fade 3", &["cue 3 fade", "fade-all over 3"]),
        ("stop all", &["stop-all"]),
        ("reset", &["selected reset", "show reset"]),
        ("start", &["selected start"]),
        ("go 12", &["cue 12 go"]),
        ("start 5", &["cue 5 start", "playhead start at 5"]),
        ("delete 1 thru 3", &["cue 1 thru 3 delete"]),
        ("goto 12", &["goto cue 12"]),
        ("playhead goto cue 12", &["goto cue 12"]),
        ("playhead move to 12", &["goto cue 12"]),
        ("save", &["show save"]),
        ("saveas", &["show save-as"]),
        ("volume -6", &["set volume -6"]),
        ("volume - 3", &["set volume by -3"]),
        ("cue 1 volume -6", &["cue 1 set volume -6"]),
        ("cue 1 volume -6 3", &["cue 1 live volume -6 over 3"]),
        ("cue 1 set volume -6 over 3", &["cue 1 live volume -6 over 3"]),
        ("cue 1 set volume + 3", &["cue 1 set volume by 3"]),
        ("cue 1 live volume - 3", &["cue 1 live volume by -3"]),
        ("cue 1 set title Heavy rain", &["cue 1 set title \"Heavy rain\""]),
        ("cue 1 name Heavy rain", &["cue 1 set title \"Heavy rain\""]),
        ("cue 1 notes Heavy rain", &["cue 1 set notes \"Heavy rain\""]),
        ("cue 1 set bus Main", &["cue 1 set bus \"Main\""]),
        ("cue selected stop", &["selected stop"]),
        ("cue 1 set volume 5 and set pan -10", &["cue 1 set volume 5 and pan -10"]),
        ("cue 1-3 stop", &["cue 1 thru 3 stop"]),
        ("cue 1+2 stop", &["cue 1 + 2 stop"]),
        ("cue 1 move after 5", &["cue 1 move after cue 5"]),
        ("cue 1 link to 5", &["cue 1 link to cue 5"]),
        ("add wait after 5", &["insert wait after cue 5"]),
        ("insert wait before 5", &["insert wait before cue 5"]),
        ("cue 1 fade 3", &["cue 1 fade over 3"]),
        ("cue 1 reset 3", &["cue 1 reset over 3"]),
        ("cue 1 set armed on", &["cue 1 armed on"]),
        ("set armed off", &["armed off"]),
        ("cue 1 disarm", &["cue 1 armed off"]),
        ("cue 1 set flag on", &["cue 1 flag on"]),
        ("cue 1 set flag-note 'too loud'", &["cue 1 flag 'too loud'"]),
        ("cue 1 flag check level", &["cue 1 flag \"check level\""]),
        ("cue 1 unflag", &["cue 1 flag off"]),
        ("flag 1", &["cue 1 flag", "flag \"1\""]),
        ("arm 1", &["cue 1 armed on"]),
        ("disarm", &["armed off"]),
        ("cue 1 startat 5", &["cue 1 start at 5"]),
        ("cue 1 position 1:30", &["cue 1 jump to 1:30"]),
        ("fullscreen", &["fullscreen toggle"]),
        ("settings busses", &["settings busses open"]),
        ("settings inputs", &["settings inputs open"]),
        ("settings output-routing", &["settings output-routing open"]),
        ("settings input-routing", &["settings input-routing open"]),
        ("add live after 5", &["insert live after cue 5"]),
        ("add timecode", &["insert timecode"]),
        ("cue 1 set input Mic 1", &["cue 1 set input \"Mic 1\""]),
        ("cue 1 input Mic 1", &["cue 1 set input \"Mic 1\""]),
        ("cue 1 set source Mic 1 and volume 3", &["cue 1 set input \"Mic 1 and volume 3\""]),
        ("cue 1 set duration endless", &["cue 1 set duration forever"]),
        ("cue 1 set loop infinite", &["cue 1 set loop forever"]),
        ("panel inspector", &["panel inspector open", "panel inspector toggle"]),
    ];
    for (line, offered) in cases {
        assert_eq!(corrections(line), *offered, "{line}");
        for line in *offered {
            assert!(matches!(parse(line), Some(Ok(_))), "{line}");
        }
    }
    for line in ["", "xyz", "cue 1 stop", "/cue/1/nothing", "select", "move after"] {
        assert!(corrections(line).is_empty(), "{line}: {:?}", corrections(line));
    }
    let pasted = "cue 1 stop now ".repeat(3000);
    let start = std::time::Instant::now();
    assert!(corrections(&pasted).is_empty());
    assert!(start.elapsed().as_secs() < 2, "{:?}", start.elapsed());
}

/// A number is one in single precision as well, in which what plays is told.
#[test]
fn a_number_without_end_is_none() {
    let show = show();
    for digits in [40, 400] {
        let number = "9".repeat(digits);
        for line in ["cue 1 live volume by", "cue 1 set volume by -", "bus \"Main\" live volume"] {
            let line =
                if line.ends_with('-') { format!("{line}{number}") } else { format!("{line} {number}") };
            let problem =
                playing().check(&show, &line).or_else(|_| editing().check(&show, &line)).unwrap_err();
            assert!(matches!(problem, Problem::Value { .. }), "{line}: {problem:?}");
        }
    }
}

#[test]
fn what_is_not_there_is_refused() {
    let show = show();
    let now = editing();
    let wrong = |line: &str| now.check(&show, line).unwrap_err();
    assert_eq!(wrong("cue 12 start"), Problem::NoCue { name: "12".into() });
    assert_eq!(wrong("cue 3.1 start"), Problem::NotListed { name: "3.1".into() });
    let inner = show.cue(show.cues[2].descendants()[0]).unwrap().id;
    let on_inner = |line: &str| match parse(line).unwrap() {
        Ok(command) => now.with(&show, |scene| command.check(&Scene { selected: &[inner], ..*scene })),
        Err((problem, _)) => Err(problem),
    };
    assert_eq!(
        on_inner("selected start").unwrap().cues,
        [inner],
        "the selected ones start wherever they are"
    );
    assert_eq!(on_inner("selected restart").unwrap().cues, [inner]);
    assert_eq!(on_inner("selected start at 5"), Err(Problem::NotListed { name: "selected".into() }));
    assert_eq!(wrong("cue 1* go"), Problem::OneCue { count: 2 });
    assert_eq!(wrong("cue 1* start at 5"), Problem::OneCue { count: 2 });
    assert!(now.check(&show, "cue 1* start").is_ok());
    assert_eq!(wrong("goto cue 1 thru 3"), Problem::OneCue { count: 3 });
    assert_eq!(wrong("selected stop"), Problem::NoneSelected);
    assert_eq!(wrong("set volume 5"), Problem::NoneSelected);
    assert_eq!(wrong("running stop"), Problem::NoneRuns);
    assert_eq!(wrong("playhead start"), Problem::NoPlayhead);
    assert_eq!(wrong("cue 1 stop"), Problem::NotRunning { cues: vec![show.cues[0].id] });
    assert_eq!(wrong("cue 1 live volume 5"), Problem::NotRunning { cues: vec![show.cues[0].id] });
    assert_eq!(wrong("cue 2 live volume 5"), Problem::NoLevel);
    assert_eq!(wrong("cue 2 set volume 5"), Problem::NoneHas { field: Field::Volume });
    assert_eq!(wrong("stopwatch 'b' stop"), Problem::NoStopwatch { name: "b".into() });
    assert_eq!(wrong("page 3 open"), Problem::NoPage { name: "3".into() });
    assert_eq!(wrong("/nothing"), Problem::Osc { address: "/nothing".into() });
    assert_eq!(wrong("undo"), Problem::NothingToUndo);
    assert_eq!(wrong("paste"), Problem::ClipboardEmpty);
    assert_eq!(playing().check(&show, "/cue/1/armed 1"), Err(Problem::ShowMode));
}
