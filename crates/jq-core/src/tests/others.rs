//! What a cue does to the others: exclusive cues and ducking.

use super::*;

#[test]
fn exclusive_mode_fades_earlier_cues_but_layers_its_own_chain() {
    let mut rig = Rig::new(vec![
        sound("1", "len2000.wav"),
        with_follow(sound("2", "len2000.wav"), FollowWhen::Start),
        sound("3", "len2000.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.exclusive = Exclusive { on: true, fade: 0.1, ..Default::default() };
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    let mut active = rig.active();
    active.sort();
    assert_eq!(active, ["2", "3"], "cue 1 faded out, 2 and 3 started together");
}

#[test]
fn the_shows_exclusive_mode_acts_only_while_on() {
    for on in [false, true] {
        let mut rig = Rig::new(vec![sound("1", "len2000.wav"), sound("2", "len2000.wav")]);
        let mut show = rig.runner.show().clone();
        show.exclusive = Exclusive { on, fade: 0.1, ..Default::default() };
        rig.runner.set_show(show);
        rig.act(Action::Go);
        rig.run(50);
        rig.act(Action::Go);
        rig.run(200);
        let playing: &[&str] = if on { &["2"] } else { &["1", "2"] };
        assert_eq!(sorted(rig.active()), playing, "on: {on}");
    }
}

#[test]
fn a_cue_of_its_own_overrides_the_shows_exclusive_mode() {
    let mut rig = Rig::new(vec![
        sound("1", "len2000.wav"),
        with_others(sound("2", "len2000.wav"), effect(OthersAction::None, 0.1)),
        sound("3", "len2000.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.exclusive = Exclusive { on: true, fade: 0.1, ..Default::default() };
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(sorted(rig.active()), ["1", "2"], "cue 2 layers");
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(rig.active(), ["3"]);
}

#[test]
fn exclusive_cue_acts_when_it_starts_and_on_its_bus_only() {
    let mut late = with_others(
        sound("3", "len2000.wav"),
        OthersEffect { scope: OthersScope::Bus, ..effect(OthersAction::FadeOut, 0.1) },
    );
    late.pre_wait = 0.3;
    let mut aux = sound("2", "len2000.wav");
    if let CueKind::Sound(s) = &mut aux.kind {
        s.busses = vec![BusSend::new("aux")];
    }
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), aux, late]);
    rig.add_busses(&["aux"]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(250);
    assert_eq!(sorted(rig.active()), ["1", "2"], "nothing before the pre-wait");
    rig.run(250);
    assert_eq!(sorted(rig.active()), ["2", "3"], "cue 1 on the same bus faded out");
}

#[test]
fn ducking_lowers_the_others_strongest_wins_and_comes_back() {
    let duck = |n: &str, file: &str, db: f64| {
        with_others(sound(n, file), OthersEffect { duck_db: db, ..effect(OthersAction::Duck, 0.05) })
    };
    let mut rig = Rig::new(vec![
        sound("1", "len3000.wav"),
        duck("2", "len1000.wav", -6.0),
        duck("3", "len400.wav", -12.0),
        sound("4", "len1000.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_of(&rig, "1") + 6.0).abs() < 0.1, "{}", level_of(&rig, "1"));
    assert!(level_of(&rig, "2").abs() < 0.1, "the ducking cue itself plays on");
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_of(&rig, "1") + 12.0).abs() < 0.1, "strongest wins");
    assert!((level_of(&rig, "2") + 12.0).abs() < 0.1, "2 runs, so 3 ducks it too");
    assert!(level_of(&rig, "3").abs() < 0.1, "but not the other way round");
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_of(&rig, "4") + 12.0).abs() < 0.1, "a cue started later is ducked as well");
    rig.run(300);
    assert!((level_of(&rig, "1") + 6.0).abs() < 0.1, "3 ended: back to 2's duck");
    assert!((level_of(&rig, "4") + 6.0).abs() < 0.1);
    rig.run(700);
    assert!(level_of(&rig, "1").abs() < 0.1, "all ducks ended");
}

#[test]
fn ducking_moves_by_its_curve_and_comes_back_the_same_way() {
    let curve = Some(FadeCurve::new(FadeDomain::Decibel, FadeShape::EaseIn));
    let others = OthersEffect { duck_db: -20.0, curve, ..effect(OthersAction::Duck, 0.4) };
    let mut rig = Rig::new(vec![sound("1", "len5000.wav"), with_others(sound("2", "len1000.wav"), others)]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    let down = level_of(&rig, "1");
    assert!((down + 5.0).abs() < 0.5, "a quarter of the way after half the time: {down}");
    rig.run(1000);
    let up = level_of(&rig, "1");
    assert!((up + 5.0).abs() < 1.0, "and back through the same level: {up}");
    rig.run(400);
    assert!(level_of(&rig, "1").abs() < 0.1);
}

#[test]
fn a_fade_to_on_a_ducked_cue_keeps_the_duck() {
    let target = sound("1", "len3000.wav");
    let mut to = fade("3", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(f) = &mut to.kind {
        f.volume_db = Some(-3.0);
    }
    let ducker = with_others(
        sound("2", "len2000.wav"),
        OthersEffect { duck_db: -10.0, ..effect(OthersAction::Duck, 0.05) },
    );
    let mut rig = Rig::new(vec![target, ducker, to]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_of(&rig, "1") + 13.0).abs() < 0.1, "{}", level_of(&rig, "1"));
}

#[test]
fn a_cue_kept_from_an_exclusive_one_fades_out_for_the_next() {
    // By the fade button, or by stopping a volume cue that took the fade over.
    for by_volume_cue in [false, true] {
        let first = sound("1", "len5000.wav");
        let out = fade("3", Targets::Cues(vec![first.id]), VolumeAction::FadeOut, Some(0.4));
        let exclusive =
            |number| with_others(sound(number, "len5000.wav"), effect(OthersAction::FadeOut, 0.4));
        let mut rig = Rig::new(vec![first, exclusive("2"), out, exclusive("4")]);
        rig.act(Action::Go);
        rig.run(50);
        rig.act(Action::Go);
        rig.run(100);
        if by_volume_cue {
            rig.act(Action::Go);
            rig.run(100);
            rig.act(Action::StopCue(id_of(&rig, "3")));
        } else {
            rig.act(Action::KeepCue(id_of(&rig, "1")));
            rig.act(Action::PlayheadNext);
        }
        rig.run(600);
        assert!(active_state(&rig, "1").is_some());
        rig.act(Action::Go);
        rig.run(600);
        assert_eq!(rig.active(), ["4"], "by the volume cue: {by_volume_cue}");
    }
}

#[test]
fn an_exclusive_go_to_target_spares_the_cues_of_the_same_go() {
    let mut rig = Rig::new(vec![
        with_follow(sound("1", "len2000.wav"), FollowWhen::Start),
        go_to("2", None, true),
        sound("3", "len2000.wav"),
        sound("4", "len2000.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.exclusive = Exclusive { on: true, fade: 0.1, ..Default::default() };
    show.cues[1].kind = CueKind::GoTo(GoToCue { target: Some(show.cues[3].id), start: true });
    rig.runner.set_show(show);
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(sorted(rig.active()), ["1", "4"]);
}

#[test]
fn a_cue_fading_out_for_an_exclusive_one_can_be_started_again() {
    let mut rig = Rig::new(vec![
        sound("1", "len5000.wav"),
        with_others(sound("2", "len5000.wav"), effect(OthersAction::FadeOut, 0.5)),
    ]);
    let one = id_of(&rig, "1");
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::FadeCue(one));
    assert!(rig.runner.take_notices().contains(&Notice::AlreadyFading { cue: number("1") }));
    rig.act(Action::StartCue(one));
    rig.run(1000);
    assert_eq!(rig.active(), ["2", "1"]);
    assert!((elapsed(&rig, "1") - 1.0).abs() < 0.05, "from the top: {}", elapsed(&rig, "1"));
}

fn ignoring(mut cue: Cue) -> Cue {
    cue.ignore_others = true;
    cue
}

/// By the show's exclusive mode or by a cue's own effect; for a group it counts for what is in it, and a stop still
/// reaches it.
#[test]
fn a_cue_that_ignores_the_others_plays_on_past_an_exclusive_one() {
    for by_show in [false, true] {
        let group =
            group_of("2", GroupMode::All, vec![sound("2.1", "len5000.wav"), sound("2.2", "len5000.wav")]);
        let mut last = sound("4", "len5000.wav");
        if !by_show {
            last = with_others(last, effect(OthersAction::FadeOut, 0.1));
        }
        let first = ignoring(sound("1", "len5000.wav"));
        let mut rig = Rig::new(vec![first, ignoring(group), sound("3", "len5000.wav"), last]);
        for number in ["1", "2", "3"] {
            let id = id_of(&rig, number);
            rig.act(Action::StartCue(id));
            rig.run(50);
        }
        let mut show = rig.runner.show().clone();
        show.exclusive = Exclusive { on: by_show, fade: 0.1, ..Default::default() };
        rig.runner.set_show(show);
        let id = id_of(&rig, "4");
        rig.act(Action::StartCue(id));
        rig.run(300);
        assert_eq!(sorted(rig.active()), ["1", "2.1", "2.2", "4"], "by the show: {by_show}");
        let id = id_of(&rig, "1");
        rig.act(Action::StopCue(id));
        rig.run(100);
        assert_eq!(sorted(rig.active()), ["2.1", "2.2", "4"]);
    }
}

/// Ducked neither from its start nor by one that starts later, while the rest is; switched while they run, it follows.
#[test]
fn a_cue_that_ignores_the_others_is_not_ducked() {
    let duck = OthersEffect { duck_db: -12.0, ..effect(OthersAction::Duck, 0.05) };
    // The first ducks too: as nothing lowers it, it does not give way to the second.
    let mut rig = Rig::new(vec![
        ignoring(with_others(sound("1", "len5000.wav"), OthersEffect { duck_db: -6.0, ..duck.clone() })),
        with_others(sound("2", "len5000.wav"), duck),
        sound("3", "len5000.wav"),
        ignoring(sound("4", "len5000.wav")),
    ]);
    for _ in 0..4 {
        rig.act(Action::Go);
        rig.run(100);
    }
    let levels = |rig: &Rig| ["1", "2", "3", "4"].map(|number| level_of(rig, number).round() as i32);
    assert_eq!(levels(&rig), [0, -6, -12, 0]);
    for (ignores, level) in [(false, -12), (true, 0)] {
        let mut cue = rig.runner.show().cue(id_of(&rig, "4")).unwrap().clone();
        cue.ignore_others = ignores;
        assert!(rig.runner.live_edit(cue));
        rig.run(200);
        assert_eq!(levels(&rig), [0, -6, -12, level]);
    }
}
