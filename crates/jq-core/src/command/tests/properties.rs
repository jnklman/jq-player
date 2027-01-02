//! The properties of cues, set and read back.

use super::*;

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
    let file = |from: f64, to: f64, times: u32| Part::file(from, to).times(times).material;
    let silence = |silence: f64| jq_show::Material::Silence { silence };
    let cues = |show: &Show, numbers: &[&str]| {
        Given::Cues(numbers.iter().map(|number| numbered(show, number).id).collect())
    };
    let two = cues(&show, &["sound", "list"]);
    let one = cues(&show, &["sound"]);
    let wait = cues(&show, &["wait"]);
    use FadeShape as S;
    use Field as F;
    use jq_show::Part;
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
        ("sound", "set ignore-others on", F::IgnoreOthers, word("on")),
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
        (
            "sound",
            "set parts 2 thru 4 reversed + 5 thru 6 reversed x2",
            F::Parts,
            Given::Parts(
                [Part::file(2.0, 4.0), Part::file(5.0, 6.0).times(2)]
                    .map(|p| p.reversed(true).material)
                    .into(),
            ),
        ),
        ("sound", "set end-fade on", F::EndFade, word("on")),
        ("sound", "set reversed on", F::Reversed, word("on")),
        ("sound", "set reversed toggle", F::Reversed, word("off")),
        ("sound", "set curve db", F::Curve, curve(DB, S::Linear)),
        ("sound", "set curve db", F::FadeOutCurve, curve(DB, S::Linear)),
        ("sound", "set curve db s-curve", F::Curve, curve(DB, S::SCurve)),
        ("sound", "set curve s-curve", F::Curve, curve(AMPLITUDE, S::SCurve)),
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

/// A point the cue does not have is read, and switched on, as the inspector shows it.
#[test]
fn a_point_a_cue_does_not_have_is_the_one_shown_for_it() {
    use jq_show::{Follow, FollowWhen};

    let mut show = all_types();
    for (cue, stored, shown) in [
        ("wait", FollowWhen::BeforeFadeOut, "end"),
        ("wait", FollowWhen::AfterFadeIn, "start"),
        ("pause", FollowWhen::End, "start"),
    ] {
        let id = numbered(&show, cue).id;
        show.cue_mut(id).unwrap().follow = Follow::new(stored);
        assert_eq!(now(Field::Follow, numbered(&show, cue), &show), Some(Given::Word(shown)));
        show.cue_mut(id).unwrap().follow.active = false;
        done(&mut show, &format!("cue {cue} set follow on")).unwrap();
        let follow = numbered(&show, cue).follow;
        assert_eq!(follow, Follow::new(numbered(&show, cue).effective_follow()));
        assert_eq!(now(Field::Follow, numbered(&show, cue), &show), Some(Given::Word(shown)));
    }
    assert!(done(&mut show, "cue pause set follow end").is_err());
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

/// A cue that gets the fader of a bus as target has a time from then on, as when it is picked in the inspector.
#[test]
fn a_cue_set_to_fade_a_bus_gets_a_time() {
    let mut show = all_types();
    let secs = |show: &Show| match &numbered(show, "fade").kind {
        CueKind::Volume(volume) => volume.duration,
        _ => unreachable!(),
    };
    done(&mut show, "cue fade set duration none and volume -6 and targets bus-fader 'foyer'").unwrap();
    assert_eq!(secs(&show), Some(3.0));
    done(&mut show, "cue fade set duration none").unwrap();
    done(&mut show, "cue fade set targets bus-fader 'Main'").unwrap();
    assert_eq!(secs(&show), None, "one that faded a bus already keeps its own");
    done(&mut show, "cue fade set targets all and duration 1").unwrap();
    done(&mut show, "cue fade set targets bus-fader 'Main'").unwrap();
    assert_eq!(secs(&show), Some(1.0));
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
    let line = "0 thru 16 + 24 thru 40 x2 + silence 1.5 + 50.125 thru 52 reversed";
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
    assert_eq!(edit.next(&show, "cue sound set parts 1 thru 2 "), ["reversed", "x", "+", "and"]);
    assert_eq!(edit.next(&show, "cue sound set parts 1 thru 2 reversed "), ["x", "+", "and"]);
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
        (s.start, s.end, s.jump_marks()),
        (0.0, None, vec![1.0, 17.0]),
        "taken in, as by the first cut"
    );
    assert_eq!((s.vamps[0].start, s.vamps[0].end), (6.0, 10.0));
    // Played once: the marks of both passes come to the one.
    editor.set_part_times(0, 1, FILE_SECS);
    done(&mut show, "cue sound set parts 24 thru 40 + 0 thru 16").unwrap();
    assert_eq!(sound(&show), editor);
    assert_eq!(sound(&show).jump_marks(), [1.0]);
    // Without parts: the file from where the cue began to where it ended.
    done(&mut show, "cue sound set parts 24 thru 40 + 50 thru 60 and start-point 2 and end-point 20")
        .unwrap();
    assert_eq!((sound(&show).start, sound(&show).end), (2.0, Some(20.0)));
    done(&mut show, "cue sound set parts none").unwrap();
    let s = sound(&show);
    assert!(s.parts.is_empty());
    assert_eq!((s.start, s.end, s.jump_marks()), (26.0, Some(54.0), vec![25.0]));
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

/// A playlist item's parts are typed as a sound cue's; its start, end and triggers move with their material.
#[test]
fn an_items_parts_are_typed_as_a_sound_cues() {
    use jq_show::Part;

    let mut show = all_types();
    let mut list = PlaylistCue::new(vec!["a".into(), "b".into()]);
    list.items[1].marks = vec![jq_show::Mark::trigger(30.0, None)];
    show.cues[2].kind = CueKind::Playlist(list);
    let items = |show: &Show| match &show.cues[2].kind {
        CueKind::Playlist(playlist) => playlist.items.clone(),
        _ => unreachable!(),
    };
    let trigger = |show: &Show| items(show)[1].marks[0].at;
    done(&mut show, "cue list item 2 set start-point 26").unwrap();
    done(&mut show, "cue list item 2 set parts 24 thru 40 + 0 thru 16").unwrap();
    let two = &items(&show)[1];
    assert_eq!(two.parts, [Part::file(24.0, 40.0), Part::file(0.0, 16.0)]);
    assert_eq!(two.overrides.start, 0.0, "taken in, as by the first cut");
    assert_eq!(trigger(&show), 6.0);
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
    assert_eq!(trigger(&show), 30.0);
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
    assert_eq!(wrong("cue b set volume 1"), Problem::OwnCue, "not that of a button");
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

/// `marks` are those to jump to: triggers are neither read nor changed by them.
#[test]
fn marks_leave_triggers_alone() {
    use jq_show::{CueStart, Mark};
    let mut show = all_types();
    let triggers = [Mark::trigger(3.0, None), Mark::trigger(9.0, Some(CueStart::Link(CueId::new())))];
    let found = show.cues.iter_mut().find_map(|cue| match &mut cue.kind {
        CueKind::Sound(sound) => Some((cue.id, sound)),
        _ => None,
    });
    let (id, sound) = found.unwrap();
    sound.marks = triggers.to_vec();
    let line = |show: &mut Show, line: &str| {
        done(show, &format!("cue sound {line}")).unwrap();
        let Some(CueKind::Sound(sound)) = show.cue(id).map(|cue| &cue.kind) else { panic!("a sound cue") };
        let left: Vec<Mark> = sound.marks.iter().filter(|mark| !mark.is_jump()).cloned().collect();
        assert_eq!(left, triggers, "{line}");
        sound.jump_marks()
    };
    assert_eq!(line(&mut show, "set marks 12 + 3"), [3.0, 12.0]);
    assert_eq!(line(&mut show, "add marks 9"), [3.0, 9.0, 12.0]);
    assert_eq!(line(&mut show, "remove marks 3 + 9"), [12.0]);
    assert!(line(&mut show, "set marks none").is_empty());
    // One of a trigger is none.
    assert!(done(&mut show, "cue sound remove marks 3").is_err());
}
