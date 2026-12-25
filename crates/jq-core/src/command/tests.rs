use jq_show::{
    Bus, BusSend, CurveRef, DuckKey, FadeCurve, FadeDomain, FadeShape, GoToCue, GroupCue, NetDevice,
    PlaylistCue, PlaylistItem, SoundCue, StartStopAction, Stopwatch, Targets, WaitCue,
};

use super::*;
use crate::runner::{Action, Control};

/// Cue 1 "Rain" and 10 "Storm, rain" sound, 2 waits, 3 is a group with 3.1 in it.
fn show() -> Show {
    let cue = |number: &str, title: &str, kind: CueKind| Cue {
        number: number.into(),
        title: title.into(),
        ..Cue::new(kind)
    };
    let sound = || CueKind::Playlist(PlaylistCue::new(vec!["a.wav".into()]));
    let inner = cue("3.1", "Inside", sound());
    Show {
        cues: vec![
            cue("1", "Rain", sound()),
            cue("2", "Break", CueKind::Wait(WaitCue { duration: 1.0 })),
            cue("3", "Both", CueKind::Group(GroupCue { cues: vec![inner], ..GroupCue::default() })),
            cue("10", "Storm, rain", sound()),
        ],
        stopwatches: vec![Stopwatch { id: "a".into(), name: "Act 1/2".into(), countdown: None }],
        soundboard: vec![jq_show::BoardPage::new("Act 1".into()), jq_show::BoardPage::new("Act 2".into())],
        ..Show::default()
    }
}

/// How long the file of every sound cue is.
const FILE_SECS: f64 = 100.0;

/// What the tests change of a [`Scene`]: the cues by their place in the list.
#[derive(Clone, Default)]
struct Now {
    running: Vec<usize>,
    selected: Vec<usize>,
    playhead: Option<usize>,
    edit: bool,
    undo: bool,
    clipboard: bool,
    curves: Vec<LibraryCurve>,
}

impl Now {
    fn with<T>(&self, show: &Show, f: impl FnOnce(&Scene) -> T) -> T {
        let ids = |places: &[usize]| places.iter().map(|at| show.cues[*at].id).collect::<Vec<_>>();
        let (running, selected) = (ids(&self.running), ids(&self.selected));
        f(&Scene {
            show,
            playhead: self.playhead.map(|at| show.cues[at].id),
            selected: &selected,
            active: &|| running.clone(),
            runs: &|id| running.contains(&id),
            lengths: &|_, _| Some(FILE_SECS),
            edit: self.edit,
            undo: self.undo,
            redo: false,
            clipboard: self.clipboard,
            curves: &self.curves,
        })
    }

    fn check(&self, show: &Show, line: &str) -> Result<Plan, Problem> {
        match parse(line).expect("a line") {
            Ok(command) => self.with(show, |scene| command.check(scene)),
            Err((problem, _)) => Err(problem),
        }
    }

    /// The words suggested after `line`.
    fn next(&self, show: &Show, line: &str) -> Vec<String> {
        let completion = self.with(show, |scene| complete(line, scene));
        completion.suggestions.into_iter().map(|suggestion| suggestion.insert).collect()
    }
}

/// Everything runs, as the show plays.
fn playing() -> Now {
    Now { running: vec![0, 1, 2, 3], ..Now::default() }
}

fn editing() -> Now {
    Now { edit: true, ..Now::default() }
}

/// The key of the form `line` is.
fn key(line: &str) -> &'static str {
    match parse(line) {
        Some(Ok(Command(What::Form { form, .. }))) => form.key,
        other => panic!("{line}: {other:?}"),
    }
}

fn wrong(line: &str) -> Problem {
    parse(line).unwrap().expect_err(line).0
}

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
        let Some(Edit::BusLevel { bus, level_db }) = plan.edit else { panic!("{line}") };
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
        ("bus 'Main' live volume -3 and volume -6", Problem::AndCommands),
        ("bus 'Main' live volume -3 over 2 and volume -6", Problem::AndCommands),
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
        ("bus 'Main' ", &["live", "mute", "reset", "set"]),
        ("bus 'Main' live ", &["volume"]),
        ("bus 'Main' live volume ", &["by", "-inf"]),
        ("bus 'Main' live volume 5 ", &["over"]),
        ("bus 'Main' set volume 5 ", &[]),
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

fn volume_cue<'a>(show: &'a Show, number: &str) -> &'a jq_show::VolumeCue {
    let CueKind::Volume(volume) = &numbered(show, number).kind else { panic!("{number}") };
    volume
}

/// The sends a volume cue fades, and whether it fades the level of its targets.
fn fades(show: &Show, number: &str) -> (Vec<(String, f64)>, bool) {
    let volume = volume_cue(show, number);
    let sends = volume.faded_sends().iter().map(|send| (send.bus.clone(), send.level_db));
    (sends.collect(), volume.fades_level())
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

/// Whoever types the old word is offered the new one.
#[test]
fn output_is_called_bus_now() {
    for (line, offered) in [
        ("cue 1 set output \"Main\"", &["cue 1 set bus \"Main\""][..]),
        ("cue 1 set output Main", &["cue 1 set bus \"Main\""]),
        ("cue 1 output 'Main'", &["cue 1 set bus 'Main'"]),
        ("set OUTPUT 'Main' and volume -3", &["set bus 'Main' and volume -3"]),
        ("cue 1 set volume -3 and output 'Main'", &["cue 1 set volume -3 and bus 'Main'"]),
        ("cue 4 set targets output \"Main\"", &["cue 4 set targets bus \"Main\""]),
        ("cue 4 set targets output Great hall", &["cue 4 set targets bus \"Great hall\""]),
        ("cue 4 targets output 'Main'", &["cue 4 set targets bus 'Main'"]),
        ("cue 1 set others-scope output", &["cue 1 set others-scope bus"]),
        ("settings outputs open", &["settings busses open"]),
        ("settings outputs", &["settings busses open"]),
        ("help output", &["help bus"]),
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

/// The lines of the design: the key of each command and how it is typed.
const LINES: &[(&str, &str)] = &[
    ("go", "go"),
    ("cue.go", "cue 12 go"),
    ("cue.start", "cue 1 start"),
    ("cue.start", "cue 1 start at 5"),
    ("cue.start", "playhead start at 5"),
    ("cue.load", "cue 1 load at 5"),
    ("cue.load", "playhead load at 5"),
    ("cue.stop", "cue 1 stop"),
    ("cue.fade", "cue 1 fade"),
    ("cue.fade", "cue 1 fade over 3"),
    ("cue.pause", "cue 1 pause"),
    ("cue.resume", "cue 1 resume"),
    ("cue.toggle_pause", "cue 1 toggle-pause"),
    ("cue.restart", "cue 1 restart"),
    ("cue.restart", "selected restart"),
    ("cue.exit_loop", "cue 1 exit-loop"),
    ("cue.cancel_fade", "cue 1 cancel fade"),
    ("cue.cancel_follow", "cue 1 cancel follow"),
    ("cue.jump", "cue 1 jump to 1:30"),
    ("cue.jump", "cue 1 jump by 5"),
    ("cue.jump", "cue 1 jump to mark 2"),
    ("cue.jump", "cue 1 jump by -5"),
    ("cue.jump", "cue 1 jump to end"),
    ("cue.jump", "cue 1 jump to next-item"),
    ("cue.live", "cue 1 live volume -6 over 3"),
    ("cue.live", "cue 1 live volume by 3"),
    ("cue.live", "cue 1 thru 5 live volume by -3 and pan -10 over 2"),
    ("cue.reset", "cue 1 reset"),
    ("cue.reset", "cue 1 reset over 3"),
    ("cue.preview", "cue 1 preview"),
    ("preview.stop", "preview stop"),
    ("goto.cue", "goto cue 12"),
    ("goto.cue", "goto selected"),
    ("goto.next", "goto next"),
    ("goto.previous", "goto previous"),
    ("goto.next_scene", "goto next-scene"),
    ("goto.previous_scene", "goto previous-scene"),
    ("goto.running", "goto running"),
    ("stop_all", "stop-all"),
    ("fade_all", "fade-all"),
    ("fade_all", "fade-all over 3"),
    ("pause_all", "pause-all"),
    ("resume_all", "resume-all"),
    ("toggle_pause_all", "toggle-pause-all"),
    ("panic", "panic"),
    ("oops", "oops"),
    ("stopwatch.start", "stopwatch \"Act 1\" start"),
    ("stopwatch.stop", "stopwatch \"Act 1\" stop"),
    ("stopwatch.reset", "stopwatch \"Act 1\" reset"),
    ("stopwatch.restart", "stopwatch \"Act 1\" restart"),
    ("bus.live", "bus \"Main\" live volume -6 over 2"),
    ("bus.live", "bus \"Main\" live volume by -3"),
    ("bus.mute", "bus \"Main\" mute on"),
    ("bus.mute", "bus \"Main\" mute off"),
    ("bus.mute", "bus \"Main\" mute toggle"),
    ("bus.reset", "bus \"Main\" reset"),
    ("bus.set", "bus \"Main\" set volume -3"),
    ("cue.set", "cue 1 set bus \"Main\""),
    ("cue.add", "cue 1 add bus \"Foyer\" at -6"),
    ("cue.remove", "cue 1 remove bus \"Foyer\""),
    ("board.fade", "board fade"),
    ("board.stop", "board stop"),
    ("page.open", "page 2 open"),
    ("page.open", "page next open"),
    ("page.open", "page previous open"),
    ("cue.set", "cue 1 set volume -6 and pan left"),
    ("cue.set", "cue 1 set volume -6"),
    ("cue.set", "set volume by -3"),
    ("cue.armed", "cue 1 armed"),
    ("cue.armed", "cue 1 thru 3 armed toggle"),
    ("cue.armed", "armed off"),
    ("cue.flag", "cue 1 flag"),
    ("cue.flag", "cue 1 flag on"),
    ("cue.flag", "cue 1 flag \"check level\""),
    ("cue.set", "cue 1 set pan -50"),
    ("cue.set", "cue 4 set targets cue 5 + 6"),
    ("cue.set", "cue 9 set jump to mark next"),
    ("cue.set", "cue 1 set curve slow-top"),
    ("cue.set", "cue 1 set second-trigger exit-loop"),
    ("cue.set", "cue 7 set messages '/light/go 1' + '/haze 0.5'"),
    ("cue.flag", "cue 1 flag off"),
    ("cue.flag", "cue 1 flag toggle"),
    ("cue.set", "cue 1 set title \"Heavy rain\""),
    ("cue.set", "cue 1 set notes none"),
    ("cue.add", "cue 1 add marks 12.5"),
    ("cue.remove", "cue 1 remove vamps 10 thru 20"),
    ("cue.add", "cue 4 add targets cue 6"),
    ("cue.set", "cue 4 set targets previous"),
    ("cue.set", "cue 4 set targets bus \"Main\""),
    ("cue.set", "cue 4 set targets bus-fader \"Main\""),
    ("cue.set", "cue 9 set jump to 1:30"),
    ("cue.set", "cue 9 set jump by -5"),
    ("cue.set", "cue 1 set follow start by 2.5"),
    ("cue.set", "cue 1 set follow end by 1"),
    ("cue.set", "cue 1 set normalized off"),
    ("cue.delete", "cue 1 delete"),
    ("cue.duplicate", "cue 1 duplicate after cue 5"),
    ("cue.duplicate", "cue 1 duplicate linked"),
    ("cue.duplicate", "cue 1 duplicate before linked"),
    ("cue.move", "cue 1 move after cue 5"),
    ("cue.move", "cue 1 move before cue 5"),
    ("cue.move", "cue 1 move after"),
    ("cue.link", "cue 1 link to cue 5"),
    ("cue.unlink", "cue 1 unlink"),
    ("cue.group", "cue 1 thru 3 group"),
    ("cue.ungroup", "cue 4 ungroup"),
    ("cue.copy", "cue 1 copy"),
    ("cue.cut", "cue 1 cut"),
    ("paste", "paste after cue 1"),
    ("paste", "paste linked after cue 1"),
    ("paste", "paste"),
    ("paste", "paste linked"),
    ("cue.replace", "cue 1 replace"),
    ("cue.swap", "cue 1 swap"),
    ("cue.restore_preset", "cue 1 restore preset"),
    ("cue.detach_preset", "cue 1 detach preset"),
    ("cue.choose_file", "cue 1 choose file"),
    ("cue.waveform", "cue 1 open waveform"),
    ("cue.select", "cue 1 thru 5 select"),
    ("cue.select", "cue * select"),
    ("cue.deselect", "cue * deselect"),
    ("cue.deselect", "deselect"),
    ("cue.select_targets", "cue 4 select targets"),
    ("cue.select_targets", "select targets"),
    ("insert", "insert wait after cue 5"),
    ("insert", "insert placeholder after"),
    ("item.set", "cue 8 item 3 set volume -3"),
    ("item.set", "item 3 set pan none"),
    ("item.delete", "cue 8 item 2 thru 4 + 6 - 3 delete"),
    ("item.move", "cue 8 item 3 move before item 1"),
    ("item.choose_file", "cue 8 item 3 choose file"),
    ("item.insert", "cue 8 insert item after item 3"),
    ("item.insert", "insert item"),
    ("undo", "undo"),
    ("undo", "undo 3"),
    ("redo", "redo"),
    ("redo", "redo 3"),
    ("show.save", "show save"),
    ("show.save_as", "show save-as"),
    ("show.new", "show new"),
    ("show.open", "show open"),
    ("show.close", "show close"),
    ("show.renumber", "show renumber"),
    ("show.reset", "show reset"),
    ("show.revert", "show revert"),
    ("show.set", "show set mode show"),
    ("show.set", "show set mode edit"),
    ("show.set", "show set mode toggle"),
    ("show.set", "show set locked on"),
    ("show.set", "show set locked off and mode edit"),
    ("panel.open", "panel inspector open"),
    ("panel.close", "panel transport close"),
    ("panel.toggle", "panel cues toggle"),
    ("panel.toggle", "panel running toggle"),
    ("panel.toggle", "panel playhead toggle"),
    ("panel.toggle", "panel stopwatches toggle"),
    ("panel.toggle", "panel soundboard toggle"),
    ("panel.toggle", "panel commands toggle"),
    ("groups.open", "groups open"),
    ("groups.close", "groups close"),
    ("fullscreen", "fullscreen toggle"),
    ("settings.open", "settings open"),
    ("settings.inputs", "settings inputs open"),
    ("settings.output_routing", "settings output-routing open"),
    ("settings.input_routing", "settings input-routing open"),
    ("settings.busses", "settings busses open"),
    ("settings.devices", "settings devices open"),
    ("settings.stopwatches", "settings stopwatches open"),
    ("find", "find"),
    ("clear", "clear"),
    ("help", "help"),
    ("help", "help volume"),
];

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
    "normalized on",
    "bus \"Main\" + \"Foyer\" at -6",
    "input \"Mic 1\"",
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
    for (at, field) in Field::all().enumerate() {
        assert_eq!(field as usize, at, "{}", field.name());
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

/// A show with a cue of every type, numbered by its name, a button's own cue `b` and what settings can name.
fn all_types() -> Show {
    let mut show = Show::default();
    let previous = || Targets::Previous(jq_show::PreviousKeyword::Previous);
    let control = |kind| CueKind::control(kind, previous());
    let inner = Cue { number: "inner".into(), ..Cue::new(CueKind::Sound(SoundCue::new("c.wav"))) };
    let kinds = [
        ("scene", CueKind::Scene(jq_show::SceneCue {})),
        ("sound", CueKind::Sound(SoundCue::new("a.wav"))),
        ("list", CueKind::Playlist(PlaylistCue::new(vec!["a.wav".into()]))),
        ("group", CueKind::Group(GroupCue { cues: vec![inner], ..GroupCue::default() })),
        ("wait", CueKind::Wait(WaitCue { duration: 1.0 })),
        ("fade", control(ControlKind::Volume)),
        ("start", control(ControlKind::StartStop)),
        ("pause", control(ControlKind::Pause)),
        ("pan", control(ControlKind::Pan)),
        ("rate", control(ControlKind::Rate)),
        ("jump", control(ControlKind::Position)),
        ("exit", control(ControlKind::ExitLoop)),
        ("reset", control(ControlKind::Reset)),
        ("watch", control(ControlKind::Stopwatch)),
        ("osc", CueKind::Osc(jq_show::OscCue::default())),
        ("midi", CueKind::Midi(jq_show::MidiCue::default())),
        ("goto", CueKind::GoTo(GoToCue::default())),
        ("live", CueKind::Live(jq_show::LiveCue::new("i1"))),
    ];
    show.cues =
        kinds.into_iter().map(|(number, kind)| Cue { number: number.into(), ..Cue::new(kind) }).collect();
    let cell = jq_show::Cell { column: 0, row: 0 };
    let own = Cue { number: "b".into(), ..Cue::new(CueKind::Sound(SoundCue::new("b.wav"))) };
    let mut page = jq_show::BoardPage::new("Page".into());
    let content = jq_show::ButtonContent::Cue(Box::new(own));
    page.buttons.push(jq_show::BoardButton { id: jq_show::ButtonId::new(), cell, content });
    show.soundboard.push(page);
    show.busses.push(Bus::new("o2", "Foyer"));
    let (id, name) = ("d1".to_owned(), "Light desk".to_owned());
    show.devices.push(NetDevice { id, name, host: "10.0.0.1".into(), port: 8000, template: None });
    show.stopwatches.push(Stopwatch { id: "a".into(), name: "Act 1".into(), countdown: None });
    show.inputs = vec![jq_show::Input::new("i1", "Mic 1"), jq_show::Input::new("i2", "Player")];
    show
}

/// Edit mode with the first cue selected: the scene of [`all_types`], which no number stands for.
fn with_scene() -> Now {
    Now { selected: vec![0], ..editing() }
}

/// Does `line` to `show` as the show thread does.
fn done(show: &mut Show, line: &str) -> Result<Plan, Problem> {
    let plan = with_scene().check(show, line)?;
    assert!(plan.edits && plan.incoming.is_empty(), "{line}");
    let cues = match &plan.edit {
        Some(Edit::Set(settings)) => changed(settings, &plan.cues, show, &|_, _| Some(FILE_SECS)),
        Some(Edit::Items(cue)) => vec![(**cue).clone()],
        other => panic!("{line}: {other:?}"),
    };
    for cue in cues {
        let id = cue.id;
        *show.cue_mut(id).unwrap() = cue;
    }
    Ok(plan)
}

fn numbered<'a>(show: &'a Show, number: &str) -> &'a Cue {
    show.all().into_iter().find(|cue| cue.number == number).unwrap()
}

/// "Slow burn" in two libraries, "Snap" in one.
fn library_curves() -> Vec<LibraryCurve> {
    let curve = |library: &str, name: &str, domain, shape| LibraryCurve {
        library: library.into(),
        curve: FadeCurve {
            preset: Some(CurveRef {
                library: uuid::Uuid::from_u128(library.len() as u128),
                preset: name.to_lowercase(),
                name: name.into(),
            }),
            ..FadeCurve::new(domain, shape)
        },
    };
    let drawn = FadeShape::Custom(FadeShape::SCurve.points(true));
    vec![
        curve("House", "Slow burn", FadeDomain::Fader, drawn),
        curve("Mine", "Slow burn", FadeDomain::Decibel, FadeShape::EaseIn),
        curve("Mine", "Snap", FadeDomain::Fader, FadeShape::EaseOut),
    ]
}

#[test]
fn curves_of_libraries_are_taken_by_name() {
    let show = all_types();
    let curves = library_curves();
    let now = Now { curves: curves.clone(), ..with_scene() };
    let set = |line: &str| {
        let plan = now.check(&show, line)?;
        let [change] = &plan.changes[..] else { panic!("{line}") };
        Ok(change.to.clone().unwrap())
    };
    let given = |at: usize, domain: bool| {
        let FadeCurve { domain: own, shape, preset } = curves[at].curve.clone();
        Given::Curve { domain: domain.then_some(own), shape, preset }
    };
    assert_eq!(set("cue sound set fade-in-curve 'snap'"), Ok(given(2, true)));
    assert_eq!(set("cue sound set curve 'mine/slow burn'"), Ok(given(1, true)), "for both");
    assert_eq!(set("cue pan set curve 'House/Slow burn'"), Ok(given(0, false)), "only its shape");
    let name = || "Slow burn".to_owned();
    let several = Problem::SeveralCurves { name: name(), typed: "House/Slow burn".into() };
    assert_eq!(set("cue sound set curve 'slow burn'"), Err(several));
    assert_eq!(set("cue sound set curve 'slow'"), Err(Problem::NoCurve { name: "slow".into() }));
    let next = |line: &str| now.next(&show, line);
    let names = ["\"House/Slow burn\"", "\"Mine/Slow burn\"", "\"Snap\""];
    let fade = ["fader", "db", "amplitude", "linear", "s-curve", "ease-in", "ease-out"];
    assert_eq!(next("cue sound set fade-in-curve "), [&fade[..], &names].concat());
    assert_eq!(next("cue pan set curve "), [&fade[3..], &names].concat());
    assert_eq!(next("cue sound set curve db s"), ["s-curve", "slow-top"]);
}

/// Every property is read back as it was written.
#[test]
fn properties_are_set_and_read_back() {
    let mut show = all_types();
    let word = Given::Word;
    let named = |id: &str, name: &str| Given::Named { id: id.into(), name: name.into() };
    let fader = Given::Fader { id: "o2".into(), name: "Foyer".into() };
    let send = |id: &str, name: &str, db| SendTo {
        id: id.into(),
        name: name.into(),
        level_db: Some(db),
        step: false,
    };
    let sends = |foyer: f64| Given::Sends(vec![send("main", "Main", 0.0), send("o2", "Foyer", foyer)]);
    let text = |text: &str| Given::Text(text.into());
    let texts = |texts: &[&str]| Given::Texts(texts.iter().map(|text| (*text).to_owned()).collect());
    let number = Given::Number;
    let file = |from: f64, to: f64, times: u32| jq_show::Material::File { from, to, times, gain_db: 0.0 };
    let silence = |silence: f64| jq_show::Material::Silence { silence };
    let cues = |show: &Show, numbers: &[&str]| {
        Given::Cues(numbers.iter().map(|number| numbered(show, number).id).collect())
    };
    let two = cues(&show, &["sound", "list"]);
    let one = cues(&show, &["sound"]);
    let wait = cues(&show, &["wait"]);
    use FadeShape as S;
    use Field as F;
    const FADER: Option<FadeDomain> = Some(FadeDomain::Fader);
    const DB: Option<FadeDomain> = Some(FadeDomain::Decibel);
    const AMPLITUDE: Option<FadeDomain> = Some(FadeDomain::Amplitude);
    let curve = |domain, shape| Given::Curve { domain, shape, preset: None };
    let lines = [
        ("scene", "set title 'Act 1'", F::Title, text("Act 1")),
        ("scene", "set title none", F::Title, word("none")),
        ("scene", "set color #ABC", F::Color, text("#aabbcc")),
        ("scene", "set color none", F::Color, word("none")),
        ("wait", "set notes \"none\"", F::Notes, text("none")),
        ("wait", "set script 'p. 12 top'", F::Script, text("p. 12 top")),
        ("wait", "flag", F::Flag, word("on")),
        ("wait", "flag toggle", F::Flag, word("off")),
        ("wait", "flag 'loud'", F::Flag, word("on")),
        ("wait", "flag", F::FlagNote, text("loud")),
        ("wait", "flag \"\"", F::FlagNote, word("none")),
        ("wait", "flag on", F::Flag, word("on")),
        ("wait", "flag off", F::Flag, word("off")),
        ("scene", "flag 'check'", F::FlagNote, text("check")),
        ("wait", "armed toggle", F::Armed, word("off")),
        ("wait", "armed", F::Armed, word("on")),
        ("wait", "set pre-wait 1:30", F::PreWait, number(90.0)),
        ("wait", "set pre-wait by -100", F::PreWait, number(0.0)),
        ("sound", "set follow start by 1:30", F::Follow, Given::By("start", 90.0)),
        ("sound", "set follow end by -2", F::Follow, Given::By("end", -2.0)),
        ("sound", "set follow end by 2", F::Follow, Given::By("end", 2.0)),
        ("sound", "set follow end by 0", F::Follow, word("end")),
        ("sound", "set follow fade-out", F::Follow, word("fade-out")),
        ("exit", "set follow loop-exit", F::Follow, word("loop-exit")),
        ("sound", "set follow off", F::Follow, word("off")),
        ("sound", "set follow on", F::Follow, word("fade-out")),
        ("sound", "set repeat 3", F::Repeat, number(3.0)),
        ("sound", "set repeat 1", F::Repeat, word("off")),
        ("sound", "set repeat forever", F::Repeat, word("forever")),
        ("sound", "set midi 'note 1 60'", F::Midi, text("note 1 60")),
        ("wait", "set midi 'program 16 0'", F::Midi, text("program 16 0")),
        ("sound", "set midi none", F::Midi, word("none")),
        ("sound", "set hotkey none", F::Hotkey, word("none")),
        ("sound", "set volume -6", F::Volume, number(-6.0)),
        ("sound", "set volume by 0.1", F::Volume, number(-5.9)),
        ("sound", "set volume -inf", F::Volume, number(f64::NEG_INFINITY)),
        ("sound", "set volume by 10", F::Volume, number(show.level_limits.min_db + 10.0)),
        ("sound", "set volume 100", F::Volume, number(show.level_limits.max_db)),
        ("group", "set volume -3", F::Volume, number(-3.0)),
        ("inner", "set pan 0", F::Volume, number(-3.0)),
        ("sound", "set pan -10", F::Pan, number(-10.0)),
        ("sound", "set pan by -200", F::Pan, number(-100.0)),
        ("list", "set rate 95", F::Rate, number(95.0)),
        ("group", "set transpose -2", F::Transpose, number(-2.0)),
        ("fade", "set volume -6", F::Action, word("fade-to")),
        ("fade", "set volume by -3", F::Volume, number(-9.0)),
        ("fade", "set action fade-by", F::Volume, Given::Step(0.0)),
        ("fade", "set volume by -3", F::Volume, Given::Step(-3.0)),
        ("fade", "set volume by 2", F::Volume, Given::Step(2.0)),
        ("fade", "set volume -6", F::Action, word("fade-to")),
        ("pan", "set pan right", F::Pan, number(100.0)),
        ("pan", "set action step and pan by -10", F::Pan, Given::Step(-10.0)),
        ("pan", "set pan left", F::Action, word("set")),
        ("rate", "set rate 90", F::Rate, number(90.0)),
        ("rate", "set transpose 2", F::Transpose, number(2.0)),
        ("rate", "set action step and rate by 5", F::Rate, Given::Step(5.0)),
        ("rate", "set transpose by -200", F::Transpose, Given::Step(-12.0)),
        ("rate", "set rate 80", F::Action, word("set")),
        ("rate", "set action step", F::Rate, Given::Step(0.0)),
        ("group", "set fade-in 2", F::FadeIn, number(2.0)),
        ("list", "set fade-out by 1.5", F::FadeOut, number(1.5)),
        ("list", "set second-trigger next-item", F::SecondTrigger, word("next-item")),
        ("sound", "set second-trigger exit-loop", F::SecondTrigger, word("exit-loop")),
        ("sound", "set exit now", F::Exit, word("now")),
        ("sound", "set second-trigger exit-loop", F::Exit, word("now")),
        ("sound", "set release-trigger on", F::ReleaseTrigger, word("on")),
        ("sound", "set keep-loaded on", F::KeepLoaded, word("on")),
        ("sound", "set others duck", F::Others, word("duck")),
        ("sound", "set others-reduction -6 dB", F::OthersReduction, number(-6.0)),
        ("sound", "set others-fade by 0.5", F::OthersFade, number(show.exclusive.fade + 0.5)),
        ("sound", "set others-scope board", F::OthersScope, word("board")),
        ("sound", "set others default", F::Others, word("default")),
        ("sound", "set others-mode level", F::OthersMode, word("level")),
        ("sound", "set others-threshold by -5", F::OthersThreshold, number(-45.0)),
        ("sound", "set others-hysteresis by 30", F::OthersHysteresis, number(24.0)),
        ("sound", "set others-attack 200ms", F::OthersAttack, number(0.2)),
        ("sound", "set others-hold 0:45", F::OthersHold, number(45.0)),
        ("sound", "set others-release by 0.5", F::OthersRelease, number(1.5)),
        ("sound", "set others-low-cut off", F::OthersLowCut, word("off")),
        ("sound", "set others-mode static", F::OthersThreshold, Given::Unset),
        ("sound", "set others default", F::Others, word("default")),
        ("sound", "set bus 'foyer'", F::Bus, Given::Sends(vec![send("o2", "Foyer", 0.0)])),
        ("list", "add bus 'foyer' at -6", F::Bus, sends(-6.0)),
        ("list", "remove bus 'Main'", F::Bus, Given::Sends(vec![send("o2", "Foyer", -6.0)])),
        ("list", "set bus 'Main' + 'foyer' at 3", F::Bus, sends(3.0)),
        ("sound", "set others-scope bus", F::OthersScope, word("bus")),
        ("sound", "set start-point 10", F::StartPoint, number(10.0)),
        ("sound", "set start-point by -12", F::StartPoint, number(0.0)),
        ("sound", "set end-point 1:00", F::EndPoint, number(60.0)),
        ("sound", "set end-point by 5", F::EndPoint, number(65.0)),
        ("sound", "set end-point none", F::EndPoint, word("none")),
        ("sound", "set loop 5", F::Loop, number(5.0)),
        ("list", "set loop forever", F::Loop, word("forever")),
        ("sound", "set loop-gap -0.5", F::LoopGap, number(-0.5)),
        (
            "sound",
            "set vamps 30 thru 40 + 1:00 thru 1:10 + 10 thru 20s",
            F::Vamps,
            Given::Ranges(vec![(10.0, 20.0), (30.0, 40.0), (60.0, 70.0)]),
        ),
        ("sound", "remove vamps 10 thru 20 + 1:00 thru 1:10", F::Vamps, Given::Ranges(vec![(30.0, 40.0)])),
        ("sound", "set marks 4 + 2 + 2 + 1:00", F::Marks, Given::Times(vec![2.0, 4.0, 60.0])),
        ("sound", "add marks 3", F::Marks, Given::Times(vec![2.0, 3.0, 4.0, 60.0])),
        ("sound", "remove marks 2 + 3", F::Marks, Given::Times(vec![4.0, 60.0])),
        ("sound", "set marks none", F::Marks, word("none")),
        (
            "sound",
            "set parts 0 thru 16 + 40 thru 24 x2 + silence 1.5 + 1:00 thru 1:02.5 x 3",
            F::Parts,
            Given::Parts(vec![file(0.0, 16.0, 1), file(24.0, 40.0, 2), silence(1.5), file(60.0, 62.5, 3)]),
        ),
        ("sound", "set parts none", F::Parts, word("none")),
        ("sound", "set parts 2 thru 4", F::Parts, Given::Parts(vec![file(2.0, 4.0, 1)])),
        ("sound", "set end-fade on", F::EndFade, word("on")),
        ("sound", "set curve db", F::Curve, curve(DB, S::Linear)),
        ("sound", "set curve db", F::FadeOutCurve, curve(DB, S::Linear)),
        ("sound", "set curve db-s", F::Curve, curve(DB, S::SCurve)),
        ("sound", "set curve s", F::Curve, curve(AMPLITUDE, S::SCurve)),
        ("sound", "set curve linear", F::Curve, curve(AMPLITUDE, S::Linear)),
        ("sound", "set curve slow-top", F::Curve, curve(DB, S::SlowTop)),
        ("sound", "set curve slow-top", F::FadeInCurve, curve(DB, S::EaseOut)),
        ("sound", "set fade-in-curve fader ease-in", F::FadeInCurve, curve(FADER, S::EaseIn)),
        ("sound", "set fade-in-curve fader ease-in", F::Curve, Given::Unset),
        ("list", "set fade-out-curve ease-out", F::FadeOutCurve, curve(DB, S::EaseOut)),
        ("group", "set fade-out-curve fader", F::FadeOutCurve, curve(FADER, S::Linear)),
        ("sound", "set others-curve amplitude s-curve", F::OthersCurve, curve(AMPLITUDE, S::SCurve)),
        ("fade", "set curve db slow-top", F::Curve, curve(DB, S::SlowTop)),
        ("pan", "set curve linear", F::Curve, curve(None, S::Linear)),
        ("rate", "set curve ease-in", F::Curve, curve(None, S::EaseIn)),
        ("list", "set preserve-pitch off", F::PreservePitch, word("off")),
        ("list", "set normalized off", F::Normalized, word("off")),
        ("list", "set gap 1.5", F::Gap, number(1.5)),
        ("list", "set shuffle pass", F::Shuffle, word("pass")),
        ("wait", "set duration 4 s", F::Duration, number(4.0)),
        ("fade", "set duration 3", F::Duration, number(3.0)),
        ("fade", "set duration none", F::Duration, word("none")),
        ("fade", "set targets all", F::Targets, word("all")),
        ("fade", "set targets bus 'Foyer'", F::Targets, named("o2", "Foyer")),
        ("fade", "set volume -6 and targets bus-fader 'foyer'", F::Targets, fader.clone()),
        ("fade", "set action fade-by", F::Targets, fader),
        ("fade", "set action fade-out", F::Targets, named("o2", "Foyer")),
        ("fade", "set targets cue sound + list", F::Targets, two.clone()),
        ("fade", "remove targets cue list", F::Targets, one),
        ("fade", "add targets cue list", F::Targets, two),
        ("fade", "set targets none", F::Targets, word("none")),
        ("goto", "set targets cue wait", F::Targets, wait),
        ("goto", "set action go", F::Action, word("go")),
        ("goto", "set action move", F::Action, word("move")),
        ("pause", "set action toggle", F::Action, word("toggle")),
        ("start", "set start-point 5", F::StartPoint, number(5.0)),
        ("jump", "set jump to 1:00", F::Jump, Given::Jump(Leap::To(60.0))),
        ("jump", "set jump by -5", F::Jump, Given::Jump(Leap::By(-5.0))),
        ("jump", "set jump to mark 2", F::Jump, Given::Jump(Leap::Mark(2))),
        ("jump", "set jump to mark next", F::Jump, Given::Jump(Leap::NextMark)),
        ("jump", "set crossfade 50ms", F::Crossfade, number(0.05)),
        ("jump", "set crossfade by 0.1", F::Crossfade, number(0.15)),
        ("exit", "set exit mark", F::Exit, word("mark")),
        ("exit", "set exit-level all", F::ExitLevel, word("all")),
        ("exit", "set exit-stop on", F::ExitStop, word("on")),
        ("watch", "set stopwatch \"act 1\"", F::Stopwatch, named("a", "Act 1")),
        ("watch", "set action restart", F::Action, word("restart")),
        ("osc", "set device \"light desk\"", F::Device, named("d1", "Light desk")),
        (
            "osc",
            "set messages '/go 1 2.0 \"a + b\"' + '/x'",
            F::Messages,
            texts(&["/go 1 2.0 \"a + b\"", "/x"]),
        ),
        ("osc", "remove messages '/x'", F::Messages, texts(&["/go 1 2.0 \"a + b\""])),
        (
            "midi",
            "set messages 'note 1 60' + 'cc 2 7 100' + 'program 3 5' + 'noteoff 1 60'",
            F::Messages,
            texts(&["note 1 60 127", "cc 2 7 100", "program 3 5", "noteoff 1 60"]),
        ),
        ("midi", "set messages 'msc go 12.5'", F::Messages, texts(&["msc go \"12.5\" \"\" 127"])),
        (
            "midi",
            "add messages 'note 1 60'",
            F::Messages,
            texts(&["msc go \"12.5\" \"\" 127", "note 1 60 127"]),
        ),
        ("midi", "set messages none", F::Messages, word("none")),
        ("group", "set group-mode sequence", F::GroupMode, word("sequence")),
        (
            "sound",
            "set parts 1 thru 2 x2 + silence 3",
            F::Parts,
            Given::Parts(vec![file(1.0, 2.0, 2), silence(3.0)]),
        ),
        ("group", "set number 99", F::GroupMode, word("sequence")),
    ];
    for (cue, rest, field, is) in lines {
        let line = if cue == "scene" { format!("selected {rest}") } else { format!("cue {cue} {rest}") };
        done(&mut show, &line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        let cue = if rest == "set number 99" { "99" } else { cue };
        assert_eq!(now(field, numbered(&show, cue), &show), Some(is), "{line}");
    }
    done(&mut show, "cue fade set type pan").unwrap();
    assert!(matches!(show.cues[5].kind, CueKind::Pan(_)));
    // What a property is can be set again and changes nothing.
    for field in Field::all() {
        for cue in show.all() {
            let Some(to) = now(field, cue, &show) else { continue };
            if let Some(after) = (Setting { field, to }).on(cue, &show, &|_, _| Some(FILE_SECS)) {
                assert!(after == *cue || field == F::Others, "{field:?} of {}", cue.number);
            }
        }
    }
}

/// Level-controlled ducking: a setting of it makes a duck such a one, "static" takes all of them away.
#[test]
fn a_setting_of_a_level_controlled_duck_makes_it_one() {
    let mut show = all_types();
    let key = |show: &Show| numbered(show, "sound").others.as_ref().and_then(|others| others.key);
    done(&mut show, "cue sound set others duck").unwrap();
    assert_eq!(key(&show), None);
    assert_eq!(now(Field::OthersAttack, numbered(&show, "sound"), &show), Some(Given::Unset));
    assert!(done(&mut show, "cue sound set others-threshold by 3").is_err(), "no step from nothing");
    done(&mut show, "cue sound set others-threshold -40").unwrap();
    assert_eq!(key(&show), Some(DuckKey::default()), "also with what it has anyway");
    done(&mut show, "cue sound set others-hold 2 and others-low-cut toggle").unwrap();
    assert_eq!(key(&show), Some(DuckKey { hold: 2.0, low_cut: false, ..DuckKey::default() }));
    done(&mut show, "cue sound set others-mode level").unwrap();
    assert_eq!(key(&show).map(|key| key.hold), Some(2.0), "kept");
    done(&mut show, "cue sound set others-mode static").unwrap();
    assert_eq!(key(&show), None);
}

/// The fader of a bus is told apart from the cues on it, and has the limits of busses.
#[test]
fn a_cue_that_fades_a_bus_can_be_read_and_set() {
    let mut show = all_types();
    show.level_limits.max_db = -10.0;
    let id = numbered(&show, "fade").id;
    let CueKind::Volume(volume) = &mut show.cue_mut(id).unwrap().kind else { panic!() };
    volume.set_action(jq_show::VolumeAction::FadeTo);
    (volume.volume_db, volume.targets) = (Some(-20.0), Targets::BusFader { bus_fader: "o2".into() });
    let is = Given::Fader { id: "o2".into(), name: "Foyer".into() };
    assert_eq!(now(Field::Targets, numbered(&show, "fade"), &show), Some(is));
    // The limits are those of busses, not of cues.
    done(&mut show, "cue fade set volume -3").unwrap();
    assert_eq!(numbered(&show, "fade").levels()[0].1, -3.0);
    assert_eq!(numbered(&show, "fade").kind.targets().and_then(Targets::bus), Some("o2"));
    let limited = |line: &str| with_scene().check(&show, line).unwrap().limited;
    assert_eq!(limited("cue fade set volume -3"), None);
    assert_eq!(limited("cue fade set volume 5"), Some(0.0));
    assert_eq!(limited("cue sound set volume -3"), Some(-10.0));
    assert_eq!(limited("cue fade set targets all and volume -3"), Some(-10.0), "as the line leaves it");
    assert_eq!(limited("cue fade set targets bus-fader 'Main' and volume -3"), None);
    // A target like any other for what adds cues to some.
    assert_eq!(with_scene().check(&show, "cue fade add targets cue sound"), Err(Problem::NoTarget));
    done(&mut show, "cue fade set targets all").unwrap();
    assert!(matches!(numbered(&show, "fade").kind.targets(), Some(Targets::All(_))));
}

/// A sound cue's parts are typed as ranges of the file with how often each plays, and silences; read back, they are
/// typed the same way, without the levels and fades of the parts (the waveform's), which a command does not set.
#[test]
fn parts_are_typed_as_ranges_and_silences() {
    use jq_show::Part;

    let mut show = all_types();
    let sound = |show: &Show| match &numbered(show, "sound").kind {
        CueKind::Sound(sound) => sound.clone(),
        _ => unreachable!(),
    };
    let line = "0 thru 16 + 24 thru 40 x2 + silence 1.5 + 50.125 thru 52";
    done(&mut show, &format!("cue sound set parts {line}")).unwrap();
    let parts = |sound: &SoundCue| sound.parts.iter().map(|s| s.material).collect::<Vec<_>>();
    assert_eq!(sound(&show).cue_length(100.0), 16.0 + 32.0 + 1.5 + 1.875);
    let Some(Given::Parts(typed)) = now(Field::Parts, numbered(&show, "sound"), &show) else { panic!() };
    assert_eq!(value::parts_typed(&typed), line, "read back as typed");
    assert_eq!(typed, parts(&sound(&show)));

    // A part's level and fade are not typed: read back without them, set again it plays plain.
    let id = numbered(&show, "sound").id;
    if let CueKind::Sound(s) = &mut show.cue_mut(id).unwrap().kind {
        s.parts[1] = s.parts[1].gain(-6.0).fade(Some(1.0), Some(0.5));
    }
    let Some(Given::Parts(read)) = now(Field::Parts, numbered(&show, "sound"), &show) else { panic!() };
    assert_eq!(read, typed, "without the level");
    let edit = with_scene();
    assert_eq!(edit.next(&show, "cue sound set parts "), [line, "none", "silence"], "the parts as they are");
    assert_eq!(edit.next(&show, "cue sound set parts 1 thru 2 "), ["x", "+", "and"]);
    done(&mut show, &format!("cue sound set parts {line}")).unwrap();
    assert_eq!(sound(&show).parts[1], Part::file(24.0, 40.0).times(2), "plain again");

    // Start, end, vamps and marks move with their material, as the waveform's edits move them.
    done(&mut show, "cue sound set parts none").unwrap();
    done(
        &mut show,
        "cue sound set start-point 20 and end-point 45 and vamps 30 thru 34 and marks 18 + 25 + 47",
    )
    .unwrap();
    let mut editor = sound(&show);
    editor.first_cut(FILE_SECS);
    editor.trim_part(0, 24.0, 40.0, FILE_SECS);
    editor.set_part_times(0, 2, FILE_SECS);
    editor.insert_part(32.0, 0.0, 16.0, FILE_SECS);
    done(&mut show, "cue sound set parts 24 thru 40 x2 + 0 thru 16").unwrap();
    let s = sound(&show);
    assert_eq!(s, editor);
    assert_eq!(
        (s.start, s.end, s.marks.clone()),
        (0.0, None, vec![1.0, 17.0]),
        "taken in, as by the first cut"
    );
    assert_eq!((s.vamps[0].start, s.vamps[0].end), (6.0, 10.0));
    // Played once: the marks of both passes come to the one.
    editor.set_part_times(0, 1, FILE_SECS);
    done(&mut show, "cue sound set parts 24 thru 40 + 0 thru 16").unwrap();
    assert_eq!(sound(&show), editor);
    assert_eq!(sound(&show).marks, [1.0]);
    // Without parts: the file from where the cue began to where it ended.
    done(&mut show, "cue sound set parts 24 thru 40 + 50 thru 60 and start-point 2 and end-point 20")
        .unwrap();
    assert_eq!((sound(&show).start, sound(&show).end), (2.0, Some(20.0)));
    done(&mut show, "cue sound set parts none").unwrap();
    let s = sound(&show);
    assert!(s.parts.is_empty());
    assert_eq!((s.start, s.end, s.marks.clone()), (26.0, Some(54.0), vec![25.0]));
    assert_eq!((s.vamps[0].start, s.vamps[0].end), (30.0, 34.0));

    // What can't be.
    let wrong = |line: &str| with_scene().check(&show, line).unwrap_err();
    for value in [
        "10 thru 10",
        "10 thru 20 x0",
        "10 thru 20 x",
        "10 thru 20 x1000",
        "silence 0",
        "silence",
        "10",
        "10 thru 20 +",
    ] {
        let line = format!("cue sound set parts {value}");
        assert!(
            matches!(wrong(&line), Problem::Value { .. } | Problem::Incomplete { .. }),
            "{line}: {:?}",
            wrong(&line)
        );
    }
    assert!(!matches!(wrong("cue sound add parts 1 thru 2"), Problem::NoneHas { .. }), "no list to add to");
    assert!(matches!(
        wrong("cue sound live parts 1 thru 2"),
        Problem::Value { .. } | Problem::Unknown { .. }
    ));
    assert_eq!(wrong("cue list set parts 1 thru 2"), Problem::NoneHas { field: Field::Parts });
    assert_eq!(wrong("cue wait set parts none"), Problem::NoneHas { field: Field::Parts });
}

/// A playlist item's parts are typed as a sound cue's; its start and end move with their material.
#[test]
fn an_items_parts_are_typed_as_a_sound_cues() {
    use jq_show::Part;

    let mut show = all_types();
    show.cues[2].kind = CueKind::Playlist(PlaylistCue::new(vec!["a".into(), "b".into()]));
    let items = |show: &Show| match &show.cues[2].kind {
        CueKind::Playlist(playlist) => playlist.items.clone(),
        _ => unreachable!(),
    };
    done(&mut show, "cue list item 2 set start-point 26").unwrap();
    done(&mut show, "cue list item 2 set parts 24 thru 40 + 0 thru 16").unwrap();
    let two = &items(&show)[1];
    assert_eq!(two.parts, [Part::file(24.0, 40.0), Part::file(0.0, 16.0)]);
    assert_eq!(two.overrides.start, 0.0, "taken in, as by the first cut");
    assert!(items(&show)[0].parts.is_empty(), "the other item keeps the whole file");
    let now = Now { edit: true, ..Now::default() };
    let present = |show: &Show, line: &str| now.with(show, |scene| present(line, scene)).unwrap().now;
    let typed = vec![Part::file(24.0, 40.0).material, Part::file(0.0, 16.0).material];
    assert_eq!(present(&show, "cue list item 2 set parts"), Some(Given::Parts(typed)));
    done(&mut show, "cue list item 2 set start-point 2").unwrap();
    done(&mut show, "cue list item 2 set parts none").unwrap();
    let two = &items(&show)[1];
    assert!(two.parts.is_empty());
    // It began at 26 s of the file and ended at 16 s, before that: to the file's end.
    assert_eq!((two.overrides.start, two.overrides.end), (26.0, None), "where it began in the file");
    assert_eq!(present(&show, "cue list item 1 + 2 set parts"), Some(Given::Word("none")));
}

#[test]
fn properties_that_do_not_fit_are_refused() {
    let show = all_types();
    let wrong = |line: &str| with_scene().check(&show, line).unwrap_err();
    for (line, field) in [
        ("selected set follow end", Field::Follow),
        ("selected set number 5", Field::Number),
        ("cue wait set second-trigger stop", Field::SecondTrigger),
        ("cue sound set exit now", Field::Exit),
        ("cue list set end-point 1", Field::EndPoint),
        ("cue pan set volume 3", Field::Volume),
        ("cue inner set repeat 2", Field::Repeat),
        ("cue list add marks 3", Field::Marks),
    ] {
        assert_eq!(wrong(line), Problem::NoneHas { field }, "{line}");
    }
    for (line, field) in [
        ("cue sound set second-trigger next-item", Field::SecondTrigger),
        ("cue osc set follow end", Field::Follow),
        ("cue group set follow end by -1", Field::Follow),
        ("cue pan set curve db", Field::Curve),
        ("cue pan set curve slow-top", Field::Curve),
        ("cue fade set action pause", Field::Action),
        ("cue sound set end-point by 1", Field::EndPoint),
        ("cue fade set volume by 3", Field::Volume),
        ("cue list set loop 3", Field::Loop),
        ("cue wait set duration none", Field::Duration),
        ("cue start set targets all", Field::Targets),
    ] {
        assert_eq!(wrong(line), Problem::CannotBe { field }, "{line}");
    }
    for line in [
        "cue sound unlink",
        "cue sound ungroup",
        "cue sound restore preset",
        "cue group link to cue sound",
        "cue list open waveform",
        "cue sound item 1 delete",
        "cue sound select targets",
    ] {
        assert_eq!(wrong(line), Problem::NotTheirs, "{line}");
    }
    for line in [
        "cue exit set targets cue list",
        "cue fade set targets cue fade",
        "cue goto set targets cue sound + list",
        "cue goto set targets selected",
    ] {
        assert_eq!(wrong(line), Problem::NoTarget, "{line}");
    }
    assert_eq!(wrong("cue osc set messages 'note 1 60'"), Problem::NoMessage);
    assert_eq!(wrong("cue midi add messages 'note 17 60'"), Problem::NoMessage);
    assert_eq!(wrong("cue sound remove marks 5"), Problem::NotAmong { field: Field::Marks });
    assert_eq!(wrong("cue sound set bus 'bar'"), Problem::NoBus { name: "bar".into() });
    assert_eq!(wrong("cue osc set device 'bar'"), Problem::NoDevice { name: "bar".into() });
    assert_eq!(wrong("cue b set volume 1"), Problem::OnBoard, "not those of the soundboard");
}

/// Several properties in one line: from left to right, each cue what it has, and nothing if one of them is wrong.
#[test]
fn and_joins_properties() {
    let mut show = all_types();
    let before = show.clone();
    let plan =
        done(&mut show, "cue sound + list + wait set volume -6 and pre-wait 2 and end-point 5").unwrap();
    let id = |number: &str| numbered(&before, number).id;
    let skipped: Vec<&[CueId]> = plan.changes.iter().map(|change| &change.skipped[..]).collect();
    assert_eq!(skipped, [&[id("wait")][..], &[], &[id("list"), id("wait")]]);
    assert_eq!(plan.cues, [id("sound"), id("list"), id("wait")]);
    let change = &plan.changes[0];
    assert_eq!((&change.from, &change.to), (&Some(Given::Number(0.0)), &Some(Given::Number(-6.0))));
    // What comes before counts for what comes after.
    done(&mut show, "cue sound set second-trigger exit-loop and exit now").unwrap();
    assert_eq!(now(Field::Exit, numbered(&show, "sound"), &show), Some(Given::Word("now")));
    done(&mut show, "cue start set action stop and targets all").unwrap();
    let CueKind::StartStop(stop) = &numbered(&show, "start").kind else { unreachable!() };
    assert!(stop.action == StartStopAction::Stop && matches!(stop.targets, Targets::All(_)));
    assert_eq!(
        editing().check(&show, "cue sound set volume 5 and gap 3"),
        Err(Problem::NoneHas { field: Field::Gap }),
        "all or nothing"
    );
    let plan = editing().check(&show, "cue osc + sound set volume 5").unwrap();
    assert_eq!((plan.cues, &plan.changes[0].skipped[..]), (vec![id("sound")], &[id("osc")][..]));
    // Where the cues differ, nothing is said about what they have in common.
    let plan = editing().check(&show, "cue sound + group set volume by 1").unwrap();
    assert_eq!(plan.changes[0].from, Some(Given::Unset));
}

/// With several cues `toggle` makes them alike: off if all are on, otherwise on.
#[test]
fn toggle_makes_cues_alike() {
    let mut show = all_types();
    let flagged = |show: &Show| ["sound", "wait"].map(|cue| numbered(show, cue).flag.is_some());
    let line = "cue sound + wait flag toggle";
    done(&mut show, "cue wait flag").unwrap();
    for expected in [[true, true], [false, false], [true, true]] {
        done(&mut show, line).unwrap();
        assert_eq!(flagged(&show), expected);
    }
}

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

#[test]
fn items_of_a_playlist_are_edited() {
    let mut show = all_types();
    let files = ["a", "b", "c", "d"];
    let playlist = PlaylistCue { pan: -0.5, ..PlaylistCue::new(files.map(Into::into).to_vec()) };
    show.cues[2].kind = CueKind::Playlist(playlist);
    let items = |show: &Show| match &show.cues[2].kind {
        CueKind::Playlist(playlist) => playlist.items.clone(),
        _ => unreachable!(),
    };
    let order = |show: &Show| items(show).into_iter().map(|item| item.file).collect::<String>();
    let own = |show: &Show, at: usize| -> PlaylistItem { items(show)[at].clone() };
    let plan = done(&mut show, "cue list item 2 thru 3 set volume -3 and pan by 10 and fade-in 2").unwrap();
    assert_eq!((plan.items, plan.changes.len()), (vec![1, 2], 3));
    let two = own(&show, 1).overrides;
    assert_eq!((two.gain_db, two.pan, two.fade_in), (-3.0, Some(-0.4), Some(2.0)), "from the playlist's pan");
    assert_eq!(own(&show, 0).overrides, jq_show::ItemOverrides::default());
    done(&mut show, "cue list item 2 set pan none and volume none and preserve-pitch toggle").unwrap();
    let two = own(&show, 1).overrides;
    let pitch = PlaylistCue::new(Vec::new()).speed.preserve_pitch;
    assert_eq!((two.gain_db, two.pan, two.preserve_pitch), (0.0, None, Some(!pitch)));
    for (line, after) in [
        ("cue list item 3 move before item 1", "cabd"),
        ("cue list item 1 move after item 3", "abcd"),
        ("cue list item 1 + 3 move after item 4", "bdac"),
        ("cue list item 1 thru 9 - 2 delete", "d"),
    ] {
        done(&mut show, line).unwrap();
        assert_eq!(order(&show), after, "{line}");
    }
    let edit = |line: &str| editing().check(&show, line).map(|plan| (plan.edit.unwrap(), plan.edits));
    assert_eq!(edit("cue list item 1 choose file"), Ok((Edit::Ui(Ui::ItemFile(0)), true)));
    assert_eq!(edit("cue list insert item"), Ok((Edit::Ui(Ui::AddItems(None)), true)));
    assert_eq!(edit("cue list insert item before item 1"), Ok((Edit::Ui(Ui::AddItems(Some(0))), true)));
    assert_eq!(edit("cue list item 2 delete"), Err(Problem::NoItem { item: 2, count: 1 }));
    assert_eq!(edit("cue list insert item after item 2"), Err(Problem::NoItem { item: 2, count: 1 }));
    assert_eq!(edit("cue list item 1 move after item 1"), Err(Problem::MoveItself));
    assert_eq!(edit("cue list + sound item 1 delete"), Err(Problem::OneCue { count: 2 }));
}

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
