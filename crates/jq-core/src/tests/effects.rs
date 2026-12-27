//! Cues through effects, and what rings on of them, through the real mixer.

use super::*;

/// Echoes for about 4.5 s after the sound has ended.
fn echoes() -> Effect {
    Effect::new(EffectKind::Delay(Delay { time: 0.1, feedback: 0.8, wet: 1.0, ..Delay::default() }))
}

fn echoing(mut cue: Cue) -> Cue {
    *cue.kind.effects_mut().unwrap() = vec![echoes()].into();
    cue
}

fn start(rig: &mut Rig, number: &str) {
    let id = id_of(rig, number);
    rig.act(Action::StartCue(id));
}

/// The numbers of the cues that ring on.
fn ringing(rig: &Rig) -> Vec<String> {
    let show = rig.runner.show();
    let tails = rig.runner.state(rig.now()).tails;
    tails.iter().map(|tail| show.cue(tail.cue).unwrap().number.clone()).collect()
}

/// The one cue that rings on.
fn tail(rig: &Rig) -> TailState {
    let mut tails = rig.runner.state(rig.now()).tails;
    assert_eq!(tails.len(), 1, "{tails:?}");
    tails.remove(0)
}

/// The loudest of `ms` more.
fn peak(rig: &mut Rig, ms: u64) -> f32 {
    rig.render(ms).iter().fold(0.0, |peak, sample| sample.abs().max(peak))
}

fn chain(rig: &mut Rig, number: &str, change: impl FnOnce(&mut Vec<Effect>)) {
    let mut cue = rig.runner.show().cue(id_of(rig, number)).unwrap().clone();
    change(cue.kind.effects_mut().unwrap());
    assert!(rig.runner.live_edit(cue));
}

/// What runs after each 10 ms, with what is lowered by a duck, while `cues` play from a GO.
fn course(cues: Vec<Cue>, ms: u64) -> Vec<Vec<(String, i32)>> {
    let mut rig = Rig::new(cues);
    rig.act(Action::Go);
    let course = (0..ms / 10).map(|_| {
        rig.run(10);
        let states = rig.runner.state(rig.now());
        let show = rig.runner.show();
        let number = |id| show.cue(id).unwrap().number.clone();
        (states.active.iter().map(|a| (number(a.cue), a.item.map_or(-1, |item| item.index as i32))))
            .chain(states.waiting.iter().map(|w| (number(w.cue), -2)))
            .chain(states.fading.iter().map(|f| (number(f.cue), -3)))
            .chain(states.gaps.iter().map(|g| (number(g.cue), -4)))
            .chain(states.following.iter().map(|f| (number(f.cue), -5)))
            .collect()
    });
    course.collect()
}

#[test]
fn what_follows_a_cue_comes_when_its_sound_is_over() {
    let long = || sound("2", "len200.wav");
    let echo_all = |cues: &[Cue]| -> Vec<Cue> {
        let echo = |cue: &Cue| match cue.kind.can_have_effects() {
            true => echoing(cue.clone()),
            false => cue.clone(),
        };
        cues.iter().map(echo).collect()
    };
    let fade_first = |first: &Cue| {
        with_follow(
            fade("2", Targets::Cues(vec![first.id]), VolumeAction::FadeTo, Some(0.6)),
            FollowWhen::End,
        )
    };
    let first = sound("1", "len300.wav");
    let scenes: Vec<(&str, Vec<Cue>)> = vec![
        ("end", vec![with_follow(sound("1", "len300.wav"), FollowWhen::End), long()]),
        ("after", vec![with_follow(sound("1", "len300.wav"), FollowWhen::AfterEnd { secs: 0.2 }), long()]),
        ("before", vec![with_follow(sound("1", "len300.wav"), FollowWhen::BeforeEnd { secs: 0.1 }), long()]),
        (
            "playlist",
            vec![
                with_follow(playlist("1", &["len200.wav", "len100.wav"], 0.0, false), FollowWhen::End),
                long(),
            ],
        ),
        ("gap", vec![playlist("1", &["len200.wav", "len100.wav"], 0.1, true)]),
        (
            "fade",
            vec![with_follow(first.clone(), FollowWhen::Start), fade_first(&first), sound("3", "len100.wav")],
        ),
    ];
    for (name, cues) in scenes {
        assert_eq!(course(echo_all(&cues), 1200), course(cues, 1200), "{name}");
    }
    // A group is over with its last sound.
    let group = |cues: Vec<Cue>| with_follow(group_of("1", GroupMode::All, cues), FollowWhen::End);
    let inside = [sound("1.1", "len300.wav"), sound("1.2", "len200.wav")];
    let with = course(vec![group(echo_all(&inside)), long()], 1000);
    assert_eq!(with, course(vec![group(inside.to_vec()), long()], 1000), "group");
}

#[test]
fn a_cue_whose_effects_ring_on_no_longer_runs() {
    let mut rig = Rig::new(vec![echoing(sound("1", "len300.wav")), sound("2", "len300.wav")]);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!((rig.active(), ringing(&rig)), (vec!["1".to_owned()], vec![]));
    rig.run(150);
    assert!(rig.active().is_empty() && rig.runner.is_idle() && !rig.runner.is_quiet());
    assert_eq!(ringing(&rig), ["1"]);
    assert!(rig.runner.running_roots().is_empty());
    assert!(peak(&mut rig, 100) > 0.1);
    rig.run(6000);
    assert!(ringing(&rig).is_empty() && rig.runner.is_quiet());
    assert_eq!(peak(&mut rig, 100), 0.0);
    assert!(rig.runner.take_notices().iter().all(|notice| matches!(notice, Notice::NotPreloaded { .. })));
}

/// Echoes that would go on for minutes: they are over 30 s after the end of the cue, not counting a pause.
#[test]
fn a_cue_rings_on_for_30_s_at_most() {
    let mut cue = sound("1", "len300.wav");
    let endless = Delay { time: 0.5, feedback: 0.95, wet: 1.0, ..Delay::default() };
    *cue.kind.effects_mut().unwrap() = vec![Effect::new(EffectKind::Delay(endless))].into();
    let mut rig = Rig::new(vec![cue]);
    rig.act(Action::Go);
    rig.run(300 + 27_000);
    assert_eq!(ringing(&rig), ["1"]);
    let id = id_of(&rig, "1");
    rig.act(Action::TogglePauseCue(id));
    rig.run(20_000);
    assert!(tail(&rig).paused);
    rig.act(Action::TogglePauseCue(id));
    rig.run(2800);
    assert_eq!(ringing(&rig), ["1"]);
    rig.run(300);
    assert!(ringing(&rig).is_empty() && rig.runner.is_quiet());
}

#[test]
fn a_cue_starts_again_over_its_own_tail() {
    let cue = with_second(echoing(sound("1", "len300.wav")), SecondTrigger::Stop);
    let mut rig = Rig::new(vec![cue]);
    start(&mut rig, "1");
    rig.run(350);
    assert_eq!(ringing(&rig), ["1"]);
    start(&mut rig, "1");
    rig.run(100);
    assert_eq!((rig.active(), ringing(&rig)), (vec!["1".to_owned()], vec!["1".to_owned()]));
    // Running now, it takes its second trigger, which ends both.
    start(&mut rig, "1");
    rig.run(50);
    assert!(rig.active().is_empty() && ringing(&rig).is_empty());
    assert_eq!(peak(&mut rig, 50), 0.0);

    start(&mut rig, "1");
    rig.run(350);
    let id = id_of(&rig, "1");
    rig.act(Action::RestartCue(id));
    rig.run(50);
    assert_eq!((rig.active().len(), ringing(&rig).len()), (1, 0), "a restart begins without it");
}

#[test]
fn stops_and_fades_reach_what_rings_on() {
    let rings = || {
        let mut rig = Rig::new(vec![echoing(sound("1", "len300.wav")), sound("2", "len20000.wav")]);
        start(&mut rig, "1");
        rig.run(350);
        rig
    };
    let id = |rig: &Rig| id_of(rig, "1");
    // A stop cuts it at once, as do those of all.
    let stops: [fn(CueId) -> Action; 3] = [Action::StopCue, |_| Action::StopAll, |_| Action::ResetShow];
    for stop in stops {
        let mut rig = rings();
        let action = stop(id(&rig));
        rig.act(action);
        assert!(ringing(&rig).is_empty());
        rig.run(20);
        assert_eq!(peak(&mut rig, 100), 0.0, "{action:?}");
        assert!(rig.runner.is_quiet());
    }
    // A fade takes its time, and a second one leaves it.
    let mut rig = rings();
    let action = Action::FadeCue(id(&rig));
    rig.act(action);
    let left = tail(&rig).fading_out.unwrap();
    assert!((left - rig.runner.settings().fade_all).abs() < 0.01, "{left}");
    rig.run(500);
    rig.act(action);
    assert!((tail(&rig).fading_out.unwrap() - (left - 0.5)).abs() < 0.02);
    assert!(matches!(rig.runner.take_notices().last(), Some(Notice::AlreadyFading { .. })));
    // Broken off, it rings on.
    let keep = Action::KeepCue(id(&rig));
    rig.act(keep);
    assert_eq!(tail(&rig).fading_out, None);
    // Fade all, and the panic's.
    for action in [Action::FadeAll, Action::Panic] {
        let mut rig = rings();
        rig.act(action);
        assert!(tail(&rig).fading_out.is_some());
        rig.run(6000);
        assert!(rig.runner.is_quiet());
    }
    // An exclusive cue fades it with the others.
    let mut rig = rings();
    let mut cue = rig.runner.show().cues[1].clone();
    cue.others = Some(effect(OthersAction::FadeOut, 0.5));
    rig.runner.live_edit(cue);
    start(&mut rig, "2");
    assert!((tail(&rig).fading_out.unwrap() - 0.5).abs() < 0.01);
    rig.run(600);
    assert_eq!((rig.active(), ringing(&rig).len()), (vec!["2".to_owned()], 0));
}

#[test]
fn an_oops_fades_what_rings_on_of_its_go_only() {
    let cues = vec![echoing(sound("1", "len300.wav")), echoing(sound("2", "len300.wav"))];
    let mut rig = Rig::new(cues);
    rig.act(Action::Go);
    rig.run(350);
    rig.act(Action::Go);
    rig.run(350);
    assert_eq!(ringing(&rig), ["1", "2"]);
    rig.act(Action::Oops);
    let fading = |rig: &Rig| -> Vec<bool> {
        rig.runner.state(rig.now()).tails.iter().map(|tail| tail.fading_out.is_some()).collect()
    };
    assert_eq!(fading(&rig), [false, true]);
    rig.act(Action::Oops);
    assert_eq!(ringing(&rig), ["1"], "again: at once");
}

#[test]
fn a_pause_holds_the_tail_with_its_cue() {
    let mut rig = Rig::new(vec![echoing(sound("1", "len300.wav")), sound("2", "len20000.wav")]);
    let id = id_of(&rig, "1");
    start(&mut rig, "1");
    rig.run(350);
    rig.act(Action::TogglePauseCue(id));
    assert!(tail(&rig).paused && rig.runner.state(rig.now()).any_paused);
    rig.run(20);
    assert_eq!(peak(&mut rig, 6000), 0.0);
    assert!(tail(&rig).paused, "still there");
    // A GO on the cue starts it, whatever is left of it.
    start(&mut rig, "1");
    rig.run(100);
    assert!(!active_state(&rig, "1").unwrap().paused);
    rig.act(Action::StopAll);
    rig.run(50);
    assert!(rig.runner.is_quiet());

    start(&mut rig, "1");
    rig.run(350);
    start(&mut rig, "2");
    rig.act(Action::TogglePauseAll);
    rig.run(50);
    assert!(tail(&rig).paused && paused(&rig) == [true]);
    rig.act(Action::TogglePauseAll);
    assert!(!tail(&rig).paused && paused(&rig) == [false]);
    // With only a tail left, the toggle is about that.
    rig.act(Action::StopCue(id_of(&rig, "2")));
    rig.run(50);
    rig.act(Action::TogglePauseAll);
    assert!(tail(&rig).paused);
    rig.act(Action::TogglePauseAll);
    assert!(!tail(&rig).paused);
    assert!(peak(&mut rig, 200) > 0.05);
}

#[test]
fn a_tail_follows_the_live_level_but_takes_no_cue_time() {
    let first = echoing(sound("1", "len300.wav"));
    let down = with_follow(
        fade("2", Targets::Cues(vec![first.id]), VolumeAction::FadeTo, Some(1.0)),
        FollowWhen::End,
    );
    let down = match down.kind {
        CueKind::Volume(volume) => {
            Cue { kind: CueKind::Volume(VolumeCue { volume_db: Some(-60.0), ..volume }), ..down }
        }
        _ => unreachable!(),
    };
    let mut rig = Rig::new(vec![first, down, sound("3", "len20000.wav")]);
    rig.act(Action::Go);
    rig.run(350);
    let before = peak(&mut rig, 100);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["3"], "nothing that runs is faded: the chain goes on at once");
    let id = id_of(&rig, "3");
    rig.act(Action::StopCue(id));
    rig.run(1000);
    assert!(peak(&mut rig, 100) < before * 0.02);
    assert!(tail(&rig).level_db < -50.0);
}

#[test]
fn a_tail_takes_no_part_in_ducking_the_others_but_is_ducked() {
    let key = DuckKey { threshold_db: -40.0, hold: 0.1, release: 0.1, attack: 0.01, ..DuckKey::default() };
    let speaks = with_others(
        echoing(sound("1", "len1000.wav")),
        OthersEffect { duck_db: -12.0, key: Some(key), ..effect(OthersAction::Duck, 0.05) },
    );
    let mut rig = Rig::new(vec![
        speaks,
        sound("2", "len20000.wav"),
        with_others(
            sound("3", "len20000.wav"),
            OthersEffect { duck_db: -20.0, ..effect(OthersAction::Duck, 0.05) },
        ),
    ]);
    start(&mut rig, "2");
    start(&mut rig, "1");
    rig.run(800);
    assert_eq!(level_of(&rig, "2").round(), -12.0);
    rig.run(1500);
    assert_eq!(ringing(&rig), ["1"]);
    assert_eq!(level_of(&rig, "2").round(), 0.0, "its echoes lower nothing");
    let id = id_of(&rig, "2");
    rig.act(Action::StopCue(id));
    rig.run(20);
    let before = peak(&mut rig, 100);
    start(&mut rig, "3");
    let cue = rig.runner.show().cue(id_of(&rig, "3")).unwrap().clone();
    rig.runner.live_edit(with_sound(cue, |s| s.volume_db = -100.0));
    rig.run(300);
    assert!(peak(&mut rig, 100) < before * 0.15);
}

#[test]
fn edits_of_a_chain_are_heard_at_once() {
    let mut rig = Rig::new(vec![sound("1", "len2000.wav"), wait("2", 1.0)]);
    start(&mut rig, "1");
    rig.run(500);
    chain(&mut rig, "1", |effects| effects.push(echoes()));
    rig.run(500);
    assert!(peak(&mut rig, 100) > 0.6, "with its echoes");
    chain(&mut rig, "1", |effects| effects[0].off = true);
    rig.run(200);
    assert!((peak(&mut rig, 100) - 0.5).abs() < 0.01);
    chain(&mut rig, "1", |effects| effects[0].off = false);
    rig.run(1000);
    assert_eq!(ringing(&rig), ["1"]);
    assert!(peak(&mut rig, 50) > 0.05);
    // That of a deleted cue rings on; taken out of the chain, the tail is over.
    let mut deleted = rig.runner.show().clone();
    let show = deleted.clone();
    deleted.cues.remove(0);
    rig.runner.set_show(deleted);
    rig.run(100);
    assert_eq!(rig.runner.state(rig.now()).tails.len(), 1);
    rig.runner.set_show(show);
    chain(&mut rig, "1", Vec::clear);
    rig.run(100);
    assert!(rig.runner.is_quiet());
}

#[test]
fn a_linked_cue_follows_edits_of_the_chain() {
    let link = Some(LinkId::new());
    let mut cues = vec![sound("1", "len300.wav"), sound("2", "len300.wav")];
    cues.iter_mut().for_each(|cue| cue.link = link);
    let mut rig = Rig::new(cues);
    start(&mut rig, "2");
    rig.run(100);
    chain(&mut rig, "1", |effects| effects.push(echoes()));
    rig.run(300);
    assert_eq!(ringing(&rig), ["2"]);
}

/// The queue has no room for the effects of many voices at once: the rest follows.
#[test]
fn effects_there_was_no_room_for_follow() {
    let cues: Vec<Cue> = (1..=40).map(|i| sound(&i.to_string(), "len60000.wav")).collect();
    let mut rig = Rig::new(cues);
    let ids: Vec<CueId> = rig.runner.show().cues.iter().map(|cue| cue.id).collect();
    for id in ids {
        rig.act(Action::StartCue(id));
        rig.run(10);
    }
    let mut show = rig.runner.show().clone();
    for turn in 0..12 {
        for cue in &mut show.cues {
            *cue.kind.effects_mut().unwrap() =
                if turn % 2 == 0 { vec![echoes()].into() } else { Vec::new().into() };
        }
        // Nobody takes the commands meanwhile.
        rig.runner.set_show(show.clone());
    }
    for cue in &mut show.cues {
        // Nothing passes it: the files are constant.
        let band = EqBand { shape: BandShape::LowCut, freq: 200.0, ..EqBand::default() };
        *cue.kind.effects_mut().unwrap() =
            vec![Effect::new(EffectKind::Eq(Equalizer { bands: vec![band], ..Equalizer::default() }))].into();
    }
    rig.runner.set_show(show);
    rig.run(1000);
    let left = peak(&mut rig, 100);
    assert!(left < 0.1, "{left} is left of some");
}

/// Two cues end in the same callback; the end of one fades all out, that of the other starts a cue. Whether that starts
/// (and is faded), or the fade keeps it from starting, goes by which of the two was started first, not by their effects
/// or by what played before.
#[test]
fn what_ends_together_ends_in_the_order_it_was_started_in() {
    let cues = [
        with_follow(sound("1", "len300.wav"), FollowWhen::End),
        fade("2", Targets::All(AllKeyword::All), VolumeAction::FadeOut, Some(0.2)),
        with_follow(sound("3", "len300.wav"), FollowWhen::End),
        sound("4", "len900.wav"),
        sound("5", "len200.wav"),
        sound("6", "len200.wav"),
    ];
    for (order, plays) in [(["1", "3"], false), (["3", "1"], true)] {
        for (wet, before) in (0..4).flat_map(|wet| (0..3).map(move |before| (wet, before))) {
            let mut cues = cues.clone();
            for (bit, at) in [(1, 0), (2, 2)] {
                if wet & bit != 0 {
                    cues[at] = echoing(cues[at].clone());
                }
            }
            let mut rig = Rig::new(cues.to_vec());
            // Their voices lie before those of the others, and are gone before those end.
            ["5", "6"].into_iter().take(before).for_each(|number| start(&mut rig, number));
            order.into_iter().for_each(|number| start(&mut rig, number));
            rig.run(400);
            let active = rig.active();
            assert_eq!(active.contains(&"4".to_owned()), plays, "{order:?}, {wet}, {before}: {active:?}");
        }
    }
}

#[test]
fn a_tail_gives_its_place_to_a_new_cue() {
    let cues = vec![echoing(sound("1", "len300.wav")), sound("2", "len300.wav"), sound("3", "len300.wav")];
    let mut rig = Rig::with_voices(cues, 2);
    start(&mut rig, "1");
    rig.run(350);
    start(&mut rig, "2");
    start(&mut rig, "3");
    rig.run(50);
    assert_eq!((rig.active(), ringing(&rig).len()), (vec!["2".to_owned(), "3".to_owned()], 0));
}

#[test]
fn a_load_goes_through_cues_with_effects_as_live() {
    let cues = |echo: bool| {
        let first = playlist("1", &["len1000.wav", "len800.wav"], 0.0, false);
        let first = with_follow(if echo { echoing(first) } else { first }, FollowWhen::End);
        let second = sound("2", "len5000.wav");
        vec![first, if echo { echoing(second) } else { second }]
    };
    let files = ["len1000.wav", "len800.wav", "len5000.wav"];
    for secs in [0.5, 1.5, 3.0] {
        let place = |echo| {
            let mut rig = Rig::new(cues(echo));
            know_lengths(&mut rig, &files);
            load_at(&mut rig, "1", secs, true);
            rig.run(100);
            let states = rig.runner.state(rig.now()).active;
            let of = states.iter().map(|a| (a.item.map(|item| item.index), (a.elapsed * 100.0).round()));
            (rig.active(), of.collect::<Vec<_>>(), rig)
        };
        let (plain, echoed) = (place(false), place(true));
        assert_eq!((&plain.0, &plain.1), (&echoed.0, &echoed.1), "{secs}");
        let mut rig = echoed.2;
        assert!(ringing(&rig).is_empty(), "nothing of what was over before");
        rig.run(300);
        assert!(peak(&mut rig, 100) > 0.6, "what was handed over has its effects");
    }
    // What rings on meanwhile is left alone by the fast-forward.
    let mut show = cues(true);
    show.push(echoing(sound("3", "len300.wav")));
    let mut rig = Rig::new(show);
    know_lengths(&mut rig, &files);
    start(&mut rig, "3");
    rig.run(350);
    load_at(&mut rig, "1", 0.5, false);
    rig.run(50);
    assert_eq!(ringing(&rig), ["3"]);
    assert!(!tail(&rig).paused);
}

/// Audible for a good second after the sound has ended.
pub(super) fn reverb() -> Effect {
    Effect::new(EffectKind::Reverb(Reverb { decay: 1.0, wet: 1.0, ..Reverb::default() }))
}

/// Cues of a second each with a reverb, on a machine where one takes `cost` of real time.
fn with_reverbs(cues: usize, cost: f64) -> Rig {
    let cue = |i: usize| {
        let mut cue = sound(&i.to_string(), "len1000.wav");
        *cue.kind.effects_mut().unwrap() = vec![reverb()].into();
        cue
    };
    Rig::on(Show { cues: (1..=cues).map(cue).collect(), ..Show::default() }, cost)
}

const NONE: [&str; 0] = [];

/// The cues told to play without their reverb since the last call.
fn dry(rig: &mut Rig) -> Vec<String> {
    let of = |notice| match notice {
        Notice::TooManyReverbs { cue } => Some(cue.number),
        Notice::EngineFailed { error } => panic!("{error:?}"),
        _ => None,
    };
    rig.runner.take_notices().into_iter().filter_map(of).collect()
}

#[test]
fn a_reverb_too_many_is_left_out_and_told() {
    let mut rig = with_reverbs(4, 0.05);
    for number in ["1", "2", "3", "4"] {
        start(&mut rig, number);
    }
    assert_eq!(rig.active(), ["1", "2", "3", "4"], "all play at once");
    assert_eq!(dry(&mut rig), ["4"]);
    rig.run(1050);
    assert_eq!(ringing(&rig), ["1", "2", "3"]);
    // What rings counts as well.
    start(&mut rig, "4");
    assert_eq!(dry(&mut rig), ["4"]);
    // Not what was cut off; and one refused stays as it began.
    rig.act(Action::StopCue(id_of(&rig, "1")));
    chain(&mut rig, "4", |effects| {
        effects[0].kind.set_value(EffectValue::Wet, 0.4);
    });
    assert_eq!(dry(&mut rig), NONE);
    rig.run(1050);
    assert!(!ringing(&rig).contains(&"4".to_owned()));
    start(&mut rig, "4");
    assert_eq!(dry(&mut rig), NONE);
    rig.run(1050);
    assert!(ringing(&rig).contains(&"4".to_owned()));
}

#[test]
fn reverbs_added_and_switched_on_while_cues_run_need_room_too() {
    let mut rig = with_reverbs(4, 0.05);
    chain(&mut rig, "4", |effects| effects[0].off = true);
    for number in ["1", "2", "3", "4"] {
        start(&mut rig, number);
    }
    assert_eq!(dry(&mut rig), NONE, "one that is off costs nothing");
    chain(&mut rig, "4", |effects| effects[0].off = false);
    assert_eq!(dry(&mut rig), ["4"]);
    chain(&mut rig, "4", |effects| effects.push(reverb()));
    assert_eq!(dry(&mut rig), ["4"]);
    chain(&mut rig, "1", |effects| effects[0].off = true);
    rig.run(100);
    assert_eq!(dry(&mut rig), NONE);
    // Off and on again it has the room.
    chain(&mut rig, "4", |effects| (effects[0].off, effects[1].off) = (true, true));
    chain(&mut rig, "4", |effects| effects[0].off = false);
    assert_eq!(dry(&mut rig), NONE);
    rig.run(1000);
    assert_eq!(ringing(&rig), ["2", "3", "4"]);
}

/// Another computer is to do the same, on which a reverb is dearer.
#[test]
fn as_many_reverbs_as_another_machine_has_room_for() {
    for (other, most) in [(0.075, 2), (0.01, 3), (0.0, 3)] {
        assert_eq!(crate::most_reverbs(f64::max(0.05, other)), Some(most));
        let mut rig = with_reverbs(4, 0.05);
        start(&mut rig, "1");
        start(&mut rig, "2");
        start(&mut rig, "3");
        assert_eq!(dry(&mut rig), NONE);
        // What runs keeps its reverbs.
        rig.runner.set_reverb_cost(Some(other));
        rig.run(1050);
        assert_eq!(ringing(&rig), ["1", "2", "3"]);
        rig.run(2000);
        (1..=4).for_each(|i| start(&mut rig, &i.to_string()));
        assert_eq!(dry(&mut rig).len(), 4 - most);
    }
    assert_eq!((crate::most_reverbs(0.0), crate::most_reverbs(f64::NAN)), (None, None));
}

#[test]
fn reverbs_of_busses_and_machines_without_a_limit() {
    let mut rig = with_reverbs(6, 0.0);
    (1..=6).for_each(|i| start(&mut rig, &i.to_string()));
    assert_eq!(dry(&mut rig), NONE);
    let mut rig = with_reverbs(1, 0.1);
    let mut show = rig.runner.show().clone();
    show.busses[0].effects = vec![reverb(), reverb()].into();
    rig.runner.set_show(show);
    start(&mut rig, "1");
    assert_eq!(dry(&mut rig), NONE, "those of busses do not count");
    let mut rig = with_reverbs(1, 0.2);
    start(&mut rig, "1");
    assert_eq!((rig.active().len(), dry(&mut rig)), (1, vec!["1".to_owned()]));
}

#[test]
fn a_load_keeps_to_the_reverbs_there_may_be() {
    let mut rig = with_reverbs(3, 0.05);
    let mut show = rig.runner.show().clone();
    for cue in &mut show.cues {
        cue.kind.effects_mut().unwrap().push(reverb());
        cue.follow = with_follow(cue.clone(), FollowWhen::Start).follow;
    }
    rig.runner.set_show(show);
    know_lengths(&mut rig, &["len1000.wav"]);
    load_at(&mut rig, "1", 0.5, true);
    assert_eq!(rig.active().len(), 3);
    assert_eq!(dry(&mut rig), ["2", "3"]);
}

#[test]
fn a_preview_plays_the_effects_of_its_cue_and_their_tail() {
    let mut rig = Rig::new(vec![echoing(sound("1", "len300.wav"))]);
    // Those of busses are not part of it.
    let mut show = rig.runner.show().clone();
    let band = EqBand { shape: BandShape::LowCut, freq: 200.0, ..EqBand::default() };
    show.busses[0].effects =
        vec![Effect::new(EffectKind::Eq(Equalizer { bands: vec![band], ..Equalizer::default() }))].into();
    rig.runner.set_show(show);
    preview_on_main_pair(&mut rig);
    let id = id_of(&rig, "1");
    let previews = |rig: &Rig| rig.runner.state(rig.now()).preview.is_some();
    rig.act(Action::Preview(id));
    wait_preview_playing(&mut rig);
    rig.run(200);
    assert!(peak(&mut rig, 50) > 0.6);
    rig.run(150);
    assert!(previews(&rig) && peak(&mut rig, 100) > 0.1, "it rings on");
    assert!(ringing(&rig).is_empty() && rig.runner.is_idle());
    // Edits are heard, down to none.
    chain(&mut rig, "1", |effects| effects[0].off = true);
    rig.run(300);
    assert!(!previews(&rig));
    assert_eq!(peak(&mut rig, 50), 0.0);
    chain(&mut rig, "1", |effects| effects[0].off = false);

    rig.act(Action::Preview(id));
    wait_preview_playing(&mut rig);
    rig.run(6000);
    assert!(!previews(&rig), "it ends with the tail");

    // From a place: moved there while it plays, begun anew once only the tail is left.
    rig.runner.preview_at(id, 0.1, None);
    wait_preview_playing(&mut rig);
    rig.run(300);
    assert!(previews(&rig));
    rig.runner.preview_at(id, 0.0, None);
    wait_preview_playing(&mut rig);
    rig.run(100);
    let state = rig.runner.state(rig.now()).preview.unwrap();
    assert!((0.05..0.2).contains(&state.position), "{state:?}");
    rig.act(Action::StopPreview);
    rig.run(50);
    assert_eq!(peak(&mut rig, 50), 0.0);
    assert!(rig.runner.preview_sound(id).unwrap().tail() > 3.0);
}

/// What each effect took away since the last call, in whole dB, the end after the most of it.
fn reductions(rig: &mut Rig) -> Vec<(MeterOf, i32)> {
    let mut taken = Vec::new();
    while rig.runner.has_meters() {
        let meters = rig.runner.take_meters().into_iter().filter(|meter| meter.of.is_reduction());
        taken.extend(meters.map(|meter| (meter.of, meter.left.round() as i32)));
    }
    taken
}

#[test]
fn what_a_limiter_takes_away_is_metered_until_it_is_gone() {
    // The files are at −6 dB.
    let limit = |ceiling_db| Effect::new(EffectKind::Limiter(Limiter { ceiling_db, release: 0.05 }));
    let with = |mut cue: Cue, effects: Vec<Effect>| {
        *cue.kind.effects_mut().unwrap() = effects.into();
        cue
    };
    let (own, short, of_bus) = (limit(-9.0), limit(-9.0), limit(-15.0));
    let first = with(sound("1", "len20000.wav"), vec![echoes(), own.clone()]);
    let cues = vec![first, with(sound("2", "len300.wav"), vec![short.clone()])];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let mut show = Show { cues, ..Show::default() };
    show.busses[0].effects = vec![of_bus.clone()].into();
    let mut rig = Rig::on(show, 0.0);
    let bus = MeterOf::BusEffect(Bus::MAIN.into(), of_bus.id);
    let cue = MeterOf::CueEffect(ids[0], own.id);
    rig.act(Action::StartCue(ids[0]));
    rig.run(2000);
    reductions(&mut rig);
    rig.run(100);
    let now = reductions(&mut rig);
    assert_eq!(now.len(), 2, "{now:?}");
    assert!(now.contains(&(bus.clone(), 6)), "{now:?}");
    assert!(now.iter().any(|(of, db)| *of == cue && *db > 6), "{now:?}");
    // Switched off, or out of the chain.
    chain(&mut rig, "1", |effects| effects[1].off = true);
    rig.run(300);
    assert_eq!(reductions(&mut rig).iter().rfind(|(of, _)| *of == cue), Some(&(cue.clone(), 0)));
    chain(&mut rig, "1", |effects| effects[1].off = false);
    rig.run(300);
    assert!(reductions(&mut rig).iter().any(|(of, db)| *of == cue && *db > 6));
    chain(&mut rig, "1", |effects| effects.truncate(1));
    assert_eq!(reductions(&mut rig), [(cue.clone(), 0)], "at once");
    // With the voice, which another one of the cue follows.
    chain(&mut rig, "1", |effects| effects.push(own.clone()));
    rig.run(300);
    reductions(&mut rig);
    rig.act(Action::RestartCue(ids[0]));
    rig.run(10);
    let now = reductions(&mut rig);
    assert!(now.iter().any(|(of, _)| *of == cue), "{now:?}");
    rig.act(Action::StopAll);
    // (That of the bus lets go over its release.)
    rig.run(3000);
    let now = reductions(&mut rig);
    assert_eq!(now.iter().rfind(|(of, _)| *of == cue), Some(&(cue, 0)));
    assert_eq!(now.iter().rfind(|(of, _)| *of == bus), Some(&(bus, 0)));
    assert!(!rig.runner.is_metering());
    // That of a preview.
    preview_on_main_pair(&mut rig);
    rig.act(Action::Preview(ids[1]));
    wait_preview_playing(&mut rig);
    rig.run(200);
    let of = MeterOf::CueEffect(ids[1], short.id);
    assert!(reductions(&mut rig).contains(&(of.clone(), 3)));
    rig.run(300);
    assert_eq!(reductions(&mut rig).last(), Some(&(of, 0)));
}

#[test]
fn a_duck_ends_with_the_sound_of_its_cue() {
    let levels = |echo: bool, key: Option<DuckKey>| -> Vec<i32> {
        let over = OthersEffect { duck_db: -12.0, key, ..effect(OthersAction::Duck, 0.1) };
        let cue = with_others(sound("2", "len600.wav"), over);
        let mut rig = Rig::new(vec![sound("1", "len20000.wav"), if echo { echoing(cue) } else { cue }]);
        start(&mut rig, "1");
        rig.run(50);
        start(&mut rig, "2");
        let level = |rig: &mut Rig| {
            rig.run(10);
            (level_of(rig, "1") * 10.0).round() as i32
        };
        (0..150).map(|_| level(&mut rig)).collect()
    };
    let plain = levels(false, None);
    assert_eq!((plain.iter().min(), plain.last()), (Some(&-120), Some(&0)));
    assert_eq!(levels(true, None), plain);
    // By its level it is heard with its effects, but no longer than it plays.
    let key = DuckKey { threshold_db: -20.0, attack: 0.02, hold: 0.0, release: 0.1, ..DuckKey::default() };
    let echoed = levels(true, Some(key));
    assert_eq!((echoed.iter().min(), echoed.last()), (Some(&-120), Some(&0)));
}
