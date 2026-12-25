//! Running cues that duck others, for their whole run or only while they sound, through the real mixer.
//!
//! At this rate a duck slot answers 256 ms after what it hears. `speech.wav` sounds and is silent for a second each in
//! turn: with [`key`] the others are down from 306 ms after a sound begins, and back 556 ms after it ends.

use super::*;

/// Down by 12 dB over 50 ms, held for 100 ms, back over 200 ms.
fn key() -> DuckKey {
    DuckKey { threshold_db: -10.0, hysteresis_db: 2.0, attack: 0.05, hold: 0.1, release: 0.2, low_cut: false }
}

fn ducks(duck_db: f64, key: Option<DuckKey>) -> OthersEffect {
    OthersEffect { duck_db, key, ..effect(OthersAction::Duck, 0.05) }
}

fn always(number: &str, duck_db: f64) -> Cue {
    with_others(sound(number, "len20000.wav"), ducks(duck_db, None))
}

/// Ducks by 12 dB while it speaks.
fn speech(number: &str) -> Cue {
    with_others(sound(number, "speech.wav"), ducks(-12.0, Some(key())))
}

fn music(number: &str) -> Cue {
    sound(number, "len20000.wav")
}

fn start(rig: &mut Rig, number: &str) {
    let id = id_of(rig, number);
    rig.act(Action::StartCue(id));
}

fn stop(rig: &mut Rig, number: &str) {
    let id = id_of(rig, number);
    rig.act(Action::StopCue(id));
}

/// What cues are lowered by, in whole dB.
fn levels(rig: &Rig, numbers: &[&str]) -> Vec<i32> {
    numbers.iter().map(|number| level_of(rig, number).round() as i32).collect()
}

fn edit(rig: &mut Rig, number: &str, change: impl FnOnce(&mut OthersEffect)) {
    let mut cue = rig.runner.show().cue(id_of(rig, number)).unwrap().clone();
    change(cue.others.as_mut().unwrap());
    assert!(rig.runner.live_edit(cue));
}

fn quiet(rig: &mut Rig) {
    let mut notices = rig.runner.take_notices();
    // (The loader's thread is not waited for.)
    notices.retain(|notice| !matches!(notice, Notice::NotPreloaded { .. }));
    assert!(notices.is_empty(), "{notices:?}");
}

/// The keys metered since the last call, the end of a signal after its peak: cue, level in whole dB (of silence −999)
/// and whether it is down.
fn keys(rig: &mut Rig) -> Vec<(CueId, i32, bool)> {
    let db = |level: f32| if level > 0.0 { (20.0 * level.log10()).round() as i32 } else { -999 };
    let of_key = |m: LevelMeter| match m.of {
        MeterOf::Key(cue) => Some((cue, db(m.left), m.down)),
        _ => None,
    };
    let mut keys = Vec::new();
    while rig.runner.has_meters() {
        keys.extend(rig.runner.take_meters().into_iter().filter_map(of_key));
    }
    keys
}

#[test]
fn a_cue_started_later_is_ducked_from_its_first_moment() {
    // Slowly, so a cue that only went there would be heard to.
    let slow = with_others(music("1"), OthersEffect { fade: 5.0, ..ducks(-12.0, None) });
    let mut rig =
        Rig::new(vec![slow, music("2"), playlist("3", &["len100.wav", "len5000.wav"], 0.05, false)]);
    start(&mut rig, "1");
    rig.run(50);
    start(&mut rig, "2");
    start(&mut rig, "3");
    rig.run(10);
    assert_eq!(levels(&rig, &["1", "2", "3"]), [0, -12, -12]);
    rig.run(300);
    assert_eq!(active_state(&rig, "3").unwrap().item.map(|item| item.index), Some(1));
    assert_eq!(levels(&rig, &["3"]), [-12], "its next item too");
    quiet(&mut rig);
}

#[test]
fn a_key_ducks_only_while_it_sounds() {
    let mut rig = Rig::new(vec![music("1"), speech("2"), music("3")]);
    start(&mut rig, "1");
    rig.run(100);
    start(&mut rig, "2");
    rig.run(240);
    assert_eq!(levels(&rig, &["1", "2"]), [0, 0], "not heard yet");
    rig.run(100);
    assert_eq!(levels(&rig, &["1", "2"]), [-12, 0]);
    start(&mut rig, "3");
    rig.run(10);
    assert_eq!(levels(&rig, &["3"]), [-12], "started while it is down");
    rig.run(850); // 1200
    assert_eq!(levels(&rig, &["1", "3"]), [-12, -12], "within the hold");
    rig.run(400); // 1600
    assert_eq!(levels(&rig, &["1", "3"]), [0, 0], "silent");
    rig.run(750); // 2350
    assert_eq!(levels(&rig, &["1", "3"]), [-12, -12], "speaks again");
    stop(&mut rig, "2");
    rig.run(250);
    assert_eq!(levels(&rig, &["1", "3"]), [0, 0], "over, without the hold");
    quiet(&mut rig);
}

/// It does not duck what is its own or was started with it, and hears all that is its own.
#[test]
fn a_ducking_groups_own_cues_and_its_go_are_spared() {
    for key in [None, Some(key())] {
        let mut group = group_of("2", GroupMode::All, vec![sound("2.1", "speech.wav"), music("2.2")]);
        group.others = Some(ducks(-12.0, key));
        group.follow = Follow::new(FollowWhen::After { secs: 0.1 });
        let mut rig = Rig::new(vec![music("1"), group, music("3")]);
        rig.act(Action::Go);
        rig.run(50);
        rig.act(Action::Go);
        rig.run(600);
        assert_eq!(levels(&rig, &["1", "2.1", "2.2", "3"]), [-12, 0, 0, 0], "{key:?}");
        // One of its cues started again by hand is still its own.
        stop(&mut rig, "2.2");
        rig.run(50);
        start(&mut rig, "2.2");
        rig.run(10);
        assert_eq!(levels(&rig, &["1", "2.2"]), [-12, 0], "{key:?}");
        quiet(&mut rig);
    }
}

#[test]
fn a_playlist_feeds_its_key_with_every_item() {
    let mut list = playlist("2", &["len100.wav", "len3000.wav"], 0.0, false);
    list.others = Some(ducks(-12.0, Some(key())));
    let mut rig = Rig::new(vec![music("1"), list]);
    start(&mut rig, "1");
    start(&mut rig, "2");
    rig.run(1500);
    assert_eq!(levels(&rig, &["1", "2"]), [-12, 0]);
}

#[test]
fn of_two_that_duck_each_other_the_later_wins() {
    for with_key in [false, true] {
        let ducker = |number: &str, db: f64| {
            with_others(music(number), ducks(db, with_key.then(|| DuckKey { release: 0.05, ..key() })))
        };
        let mut rig = Rig::new(vec![ducker("1", -6.0), ducker("2", -12.0), music("3")]);
        start(&mut rig, "1");
        rig.run(50);
        start(&mut rig, "3");
        start(&mut rig, "2");
        rig.run(400);
        assert_eq!(levels(&rig, &["1", "2", "3"]), [-12, 0, -12], "strongest on 3; key: {with_key}");
        stop(&mut rig, "2");
        rig.run(200);
        assert_eq!(levels(&rig, &["1", "3"]), [0, -6], "key: {with_key}");
        quiet(&mut rig);
    }
}

#[test]
fn a_key_wins_over_a_duck_without_whichever_is_later() {
    for first in ["1", "2"] {
        let second = if first == "1" { "2" } else { "1" };
        let mut rig = Rig::new(vec![always("1", -20.0), speech("2"), music("3")]);
        start(&mut rig, first);
        rig.run(20);
        start(&mut rig, second);
        start(&mut rig, "3");
        rig.run(500);
        assert_eq!(levels(&rig, &["1", "2", "3"]), [-12, 0, -20], "{first} first");
        rig.run(1200);
        assert_eq!(levels(&rig, &["1", "2"]), [0, 0], "nor does it duck the silent key; {first} first");
        stop(&mut rig, "1");
        rig.run(1200);
        assert_eq!(levels(&rig, &["2", "3"]), [0, -12], "{first} first");
    }
}

#[test]
fn a_key_that_is_paused_lets_the_others_back() {
    let mut rig = Rig::new(vec![music("1"), speech("2"), always("3", -6.0)]);
    start(&mut rig, "1");
    start(&mut rig, "2");
    rig.run(400);
    let id = id_of(&rig, "2");
    rig.act(Action::PauseCue(id));
    rig.run(700);
    assert_eq!(levels(&rig, &["1"]), [0]);
    rig.act(Action::ResumeCue(id));
    rig.run(400);
    assert_eq!(levels(&rig, &["1"]), [-12]);
    stop(&mut rig, "2");
    start(&mut rig, "3");
    let id = id_of(&rig, "3");
    rig.act(Action::PauseCue(id));
    rig.run(400);
    assert_eq!(levels(&rig, &["1"]), [-6], "without a key it runs, so it ducks");
}

#[test]
fn a_cue_started_as_the_ducking_one_is_stopped_is_not_ducked() {
    let list = |stopping: Cue| vec![always("1", -12.0), with_follow(stopping, FollowWhen::Start), music("3")];
    let id = |cues: &[Cue]| cues[0].id;
    let mut stopped = list(Cue::new(CueKind::Scene(SceneCue {})));
    let target = Targets::Cues(vec![id(&stopped)]);
    let mut faded = stopped.clone();
    stopped[1] = with_follow(stop_cue("2", target.clone()), FollowWhen::Start);
    faded[1] = with_follow(fade("2", target, VolumeAction::FadeOut, Some(0.0)), FollowWhen::Start);
    for cues in [stopped, faded] {
        let mut rig = Rig::new(cues);
        rig.act(Action::Go);
        rig.run(100);
        rig.act(Action::Go);
        rig.run(10);
        assert_eq!(levels(&rig, &["3"]), [0]);
    }
    // Nor after everything was stopped.
    for all in [Action::StopAll, Action::ResetShow] {
        let mut rig = Rig::new(vec![always("1", -12.0), music("2")]);
        start(&mut rig, "1");
        rig.run(100);
        rig.act(all);
        start(&mut rig, "2");
        rig.run(10);
        assert_eq!(levels(&rig, &["2"]), [0], "{all:?}");
    }
    // Nor after it was faded out in no time, also of a paused cue, which is over at once whatever the time.
    let fades: [fn(CueId) -> Control; 2] =
        [|cue| Control::FadeCue { cue, time: 0.0 }, |_| Control::FadeAll { time: 0.0 }];
    for (fade, paused) in fades.iter().flat_map(|fade| [(fade, false), (fade, true)]) {
        let mut rig = Rig::new(vec![always("1", -12.0), music("2")]);
        start(&mut rig, "1");
        rig.run(100);
        let id = id_of(&rig, "1");
        if paused {
            rig.act(Action::PauseCue(id));
        }
        let now = rig.now();
        rig.runner.control(fade(id), now);
        start(&mut rig, "2");
        rig.run(10);
        assert_eq!(levels(&rig, &["2"]), [0]);
    }
}

/// What fades out for an exclusive cue ducks no longer, so that cue is at its full level from its first frame; also a
/// playlist that was only waiting in a gap. Kept after all, it ducks again.
#[test]
fn what_an_exclusive_cue_fades_out_ducks_no_longer() {
    let exclusive = || with_others(music("3"), effect(OthersAction::FadeOut, 1.0));
    for ducker in [always("2", -12.0), speech("2")] {
        let key = ducker.others.as_ref().unwrap().key.is_some();
        let mut rig = Rig::new(vec![music("1"), ducker, exclusive()]);
        start(&mut rig, "1");
        start(&mut rig, "2");
        rig.run(400);
        assert_eq!(levels(&rig, &["1"]), [-12], "key: {key}");
        start(&mut rig, "3");
        rig.run(10);
        assert_eq!(levels(&rig, &["3"]), [0], "key: {key}");
        rig.run(200);
        let id = id_of(&rig, "2");
        rig.act(Action::KeepCue(id));
        rig.run(500);
        assert_eq!(levels(&rig, &["2", "3"]), [0, -12], "key: {key}");
        quiet(&mut rig);
    }

    let mut list = playlist("2", &["len100.wav", "len5000.wav"], 0.0, false);
    let CueKind::Playlist(p) = &mut list.kind else { unreachable!() };
    p.gap = 1.0;
    list.others = Some(ducks(-12.0, None));
    let mut rig = Rig::new(vec![list, exclusive()]);
    start(&mut rig, "2");
    rig.run(500);
    assert!(rig.active().is_empty(), "in its gap");
    start(&mut rig, "3");
    rig.run(10);
    assert_eq!(levels(&rig, &["3"]), [0]);
}

/// The same where the duck is that of a group around the cue that is kept.
#[test]
fn a_group_ducks_again_when_what_it_plays_is_kept() {
    let mut group = group_of("2", GroupMode::All, vec![music("2a")]);
    group.others = Some(ducks(-12.0, None));
    let exclusive = with_others(music("3"), effect(OthersAction::FadeOut, 1.0));
    let mut rig = Rig::new(vec![group, exclusive]);
    start(&mut rig, "2");
    rig.run(400);
    start(&mut rig, "3");
    rig.run(200);
    assert_eq!(levels(&rig, &["3"]), [0]);
    let inner = id_of(&rig, "2a");
    rig.act(Action::KeepCue(inner));
    rig.run(500);
    assert_eq!(levels(&rig, &["2a", "3"]), [0, -12]);
    quiet(&mut rig);
}

/// A fade out by a volume cue is no exclusive cue's: the duck goes on until it is over.
#[test]
fn a_cue_faded_out_by_another_ducks_until_its_end() {
    for key in [None, Some(key())] {
        let ducker = with_others(music("2"), ducks(-12.0, key));
        let fades = fade("3", Targets::Cues(vec![ducker.id]), VolumeAction::FadeOut, Some(1.0));
        let mut rig = Rig::new(vec![music("1"), ducker, fades]);
        start(&mut rig, "1");
        start(&mut rig, "2");
        rig.run(400);
        start(&mut rig, "3");
        rig.run(600);
        assert_eq!(levels(&rig, &["1"]), [-12], "still fading; {key:?}");
        rig.run(900);
        assert_eq!(levels(&rig, &["1"]), [0], "{key:?}");
        quiet(&mut rig);
    }
}

/// The group's duck begins before what it plays, and is not over for that.
#[test]
fn a_group_that_begins_with_a_stop_ducks() {
    let target = music("1");
    let stops = stop_cue("2.1", Targets::Cues(vec![target.id]));
    let mut group = group_of("2", GroupMode::All, vec![stops, music("2.2")]);
    group.others = Some(ducks(-12.0, None));
    let mut rig = Rig::new(vec![target, music("3"), group]);
    start(&mut rig, "1");
    start(&mut rig, "3");
    rig.run(50);
    start(&mut rig, "2");
    rig.run(100);
    assert_eq!(levels(&rig, &["3", "2.2"]), [-12, 0]);
}

#[test]
fn panic_and_a_new_run_leave_no_duck() {
    let mut rig = Rig::new(vec![speech("1"), music("2")]);
    for end in [Action::Panic, Action::StopAll, Action::FadeAll, Action::ResetShow] {
        start(&mut rig, "2");
        start(&mut rig, "1");
        rig.run(400);
        assert_eq!(levels(&rig, &["2"]), [-12], "{end:?}");
        rig.act(end);
        rig.run(10_000);
        assert!(rig.active().is_empty(), "{end:?}");
        start(&mut rig, "2");
        rig.run(400);
        assert_eq!(levels(&rig, &["2"]), [0], "{end:?}");
        rig.act(Action::StopAll);
        rig.run(50);
    }
    quiet(&mut rig);
}

#[test]
fn a_key_follows_edits_while_it_runs() {
    let mut rig = Rig::new(vec![music("1"), with_others(music("2"), ducks(-12.0, Some(key())))]);
    start(&mut rig, "1");
    start(&mut rig, "2");
    rig.run(400);
    assert_eq!(levels(&rig, &["1"]), [-12]);
    edit(&mut rig, "2", |others| others.duck_db = -20.0);
    rig.run(50);
    assert_eq!(levels(&rig, &["1"]), [-20]);
    // The file is at −6 dB.
    edit(&mut rig, "2", |others| others.key.as_mut().unwrap().threshold_db = -3.0);
    rig.run(700);
    assert_eq!(levels(&rig, &["1"]), [0]);
    edit(&mut rig, "2", |others| *others.key.as_mut().unwrap() = DuckKey { attack: 1.0, ..key() });
    rig.run(760);
    let on_its_way = level_of(&rig, "1");
    assert!((-19.0..-1.0).contains(&on_its_way), "the new attack: {on_its_way}");
    rig.run(600);
    assert_eq!(levels(&rig, &["1"]), [-20]);
    // Without a key and with one again.
    keys(&mut rig);
    edit(&mut rig, "2", |others| (others.key, others.duck_db) = (None, -6.0));
    rig.run(500);
    assert_eq!((levels(&rig, &["1"]), keys(&mut rig).last().unwrap().2), (vec![-6], false));
    edit(&mut rig, "2", |others| others.key = Some(DuckKey { threshold_db: 0.0, ..key() }));
    rig.run(500);
    assert_eq!(levels(&rig, &["1"]), [0]);
    quiet(&mut rig);
}

#[test]
fn a_duck_is_switched_on_and_off_and_changes_its_reach_while_it_runs() {
    for with_key in [None, Some(key())] {
        let mut rig = Rig::new(vec![music("1"), with_others(music("2"), ducks(-12.0, with_key))]);
        rig.add_busses(&["side"]);
        edit(&mut rig, "2", |others| others.effect = OthersAction::None);
        start(&mut rig, "1");
        start(&mut rig, "2");
        rig.run(400);
        assert_eq!(levels(&rig, &["1", "2"]), [0, 0]);
        let expect = |rig: &mut Rig, level: i32, what: &str| {
            rig.run(700);
            assert_eq!(levels(rig, &["1", "2"]), [level, 0], "{what}; {with_key:?}");
        };
        edit(&mut rig, "2", |others| others.effect = OthersAction::Duck);
        expect(&mut rig, -12, "on");
        edit(&mut rig, "2", |others| others.scope = OthersScope::Board);
        expect(&mut rig, 0, "not on the board");
        edit(&mut rig, "2", |others| others.scope = OthersScope::Bus);
        expect(&mut rig, -12, "on the same bus");
        let to = |rig: &mut Rig, bus: &str| {
            let mut cue = rig.runner.show().cue(id_of(rig, "1")).unwrap().clone();
            *cue.kind.busses_mut().unwrap() = vec![BusSend::new(bus)];
            assert!(rig.runner.live_edit(cue));
        };
        to(&mut rig, "side");
        expect(&mut rig, 0, "on another bus");
        to(&mut rig, "main");
        expect(&mut rig, -12, "back on its bus");
        edit(&mut rig, "2", |others| others.effect = OthersAction::None);
        expect(&mut rig, 0, "off");
        quiet(&mut rig);
    }
}

/// A key is metered for the operator to set its threshold by, as long as its cue runs.
#[test]
fn a_running_key_is_metered() {
    let mut rig = Rig::new(vec![speech("1"), always("2", -6.0)]);
    let id = id_of(&rig, "1");
    start(&mut rig, "1");
    start(&mut rig, "2");
    rig.run(100);
    assert_eq!(keys(&mut rig), [(id, -6, false)], "only one with a key");
    rig.run(300);
    keys(&mut rig);
    rig.run(20);
    assert_eq!(keys(&mut rig), [(id, -6, true)]);
    rig.run(700);
    keys(&mut rig);
    rig.run(50);
    assert!(keys(&mut rig).is_empty(), "silent, but within the hold: told once");
    rig.run(500);
    assert_eq!(keys(&mut rig), [(id, -999, false)]);
    rig.run(700);
    assert!(keys(&mut rig).last().unwrap().2);
    stop(&mut rig, "1");
    rig.run(20);
    assert_eq!(keys(&mut rig), [(id, -999, false)]);
    // The settings' new device gets a runner of its own, once nothing plays.
    start(&mut rig, "1");
    rig.run(400);
    keys(&mut rig);
    rig.act(Action::StopAll);
    rig.run(50);
    let mut next = Rig::new(rig.runner.show().cues.clone());
    rig.runner.carry_over(&mut next.runner);
    keys(&mut next);
    assert!(!next.runner.is_metering());
    start(&mut next, "1");
    start(&mut next, "2");
    next.run(400);
    assert_eq!(levels(&next, &["1", "2"]), [0, -12]);
    quiet(&mut next);
}

/// A slot goes to the next key once it is back; with none left a key ducks all along until it gets one.
#[test]
fn keys_share_the_engines_slots() {
    let mut rig = Rig::new(vec![music("1"), speech("2")]);
    start(&mut rig, "1");
    for _ in 0..150 {
        start(&mut rig, "2");
        rig.run(20);
        stop(&mut rig, "2");
        rig.run(20);
    }
    start(&mut rig, "2");
    rig.run(400);
    assert_eq!(levels(&rig, &["1"]), [-12]);
    quiet(&mut rig);

    // Never loud enough, so with a slot they lower nothing.
    let deaf = DuckKey { threshold_db: 0.0, ..key() };
    let ducker = |i: usize| with_others(music(&format!("k{i}")), ducks(-12.0, Some(deaf)));
    let count = jq_engine::MAX_DUCKS + 1;
    let cues = std::iter::once(music("1")).chain((0..count).map(ducker)).collect();
    let mut rig = Rig::with_voices(cues, 100);
    start(&mut rig, "1");
    for i in 0..count - 1 {
        start(&mut rig, &format!("k{i}"));
    }
    rig.run(400);
    assert_eq!(levels(&rig, &["1", "k0"]), [0, 0]);
    let last = format!("k{}", count - 1);
    start(&mut rig, &last);
    rig.run(400);
    assert_eq!(levels(&rig, &["1", "k0", &last]), [-12, -12, 0], "the one without a slot");
    stop(&mut rig, "k7");
    rig.run(500);
    assert_eq!(levels(&rig, &["1", "k0", &last]), [0, 0, 0], "it has got the slot of the one that ended");
    quiet(&mut rig);
}

fn know_all_lengths(rig: &mut Rig) {
    let path = |file: &str| jq_show::paths::resolve(Path::new("media"), file);
    rig.runner.set_file_lengths([(path("speech.wav"), 10.0), (path("len20000.wav"), 20.0)].into());
}

/// A start at a time is ducked by what runs and ducks it, as if it had just come to where it is.
#[test]
fn a_start_at_a_time_ducks_and_is_ducked() {
    let slow = with_others(music("2"), OthersEffect { fade: 1.0, ..ducks(-12.0, None) });
    let mut rig = Rig::new(vec![music("1"), slow, music("3")]);
    know_all_lengths(&mut rig);
    start(&mut rig, "1");
    rig.run(50);
    load_at(&mut rig, "2", 0.6, true);
    rig.run(130);
    let half = level_of(&rig, "1");
    assert!((-10.0..-2.0).contains(&half), "on its way: {half}");
    rig.run(300);
    assert_eq!(levels(&rig, &["1", "2"]), [-12, 0], "in the time the fade had left");
    load_at(&mut rig, "3", 5.0, true);
    assert_eq!(levels(&rig, &["3"]), [-12]);
    stop(&mut rig, "2");
    rig.run(1100);
    assert_eq!(levels(&rig, &["1", "3"]), [0, 0]);
    quiet(&mut rig);

    // One with a key into its silence: nothing until it speaks again, a second later.
    let mut rig = Rig::new(vec![music("1"), speech("2"), music("3")]);
    know_all_lengths(&mut rig);
    start(&mut rig, "1");
    rig.run(50);
    load_at(&mut rig, "2", 1.0, true);
    rig.run(900);
    assert_eq!(levels(&rig, &["1", "2"]), [0, 0]);
    rig.run(500);
    assert_eq!(levels(&rig, &["1", "2"]), [-12, 0]);
    load_at(&mut rig, "3", 5.0, true);
    assert_eq!(levels(&rig, &["3"]), [-12]);
    quiet(&mut rig);
}

/// A load is silent and ducks nothing until it plays, but is at its own level then.
#[test]
fn a_load_ducks_once_it_plays() {
    for (ducker, after) in [(always("2", -12.0), 100), (speech("2"), 500)] {
        let key = ducker.others.as_ref().unwrap().key.is_some();
        let mut rig = Rig::new(vec![always("1", -6.0), ducker, music("3")]);
        know_all_lengths(&mut rig);
        start(&mut rig, "1");
        start(&mut rig, "3");
        rig.run(100);
        load_at(&mut rig, "2", 2.1, false);
        rig.run(500);
        assert_eq!(levels(&rig, &["1", "3"]), [0, -6], "key: {key}");
        rig.act(Action::Go);
        rig.run(after);
        assert_eq!(levels(&rig, &["1", "2", "3"]), [-12, 0, -12], "key: {key}");
        // The next load takes the place of one that never played.
        stop(&mut rig, "2");
        rig.run(300);
        load_at(&mut rig, "2", 2.0, false);
        load_at(&mut rig, "2", 2.2, false);
        rig.run(200);
        assert_eq!(levels(&rig, &["1", "3"]), [0, -6], "key: {key}");
        rig.act(Action::Go);
        rig.run(after);
        assert_eq!(levels(&rig, &["1", "2", "3"]), [-12, 0, -12], "key: {key}");
        quiet(&mut rig);
    }
}

/// By the samples: the main pair plays the show, the next one the preview.
#[test]
fn previews_neither_duck_nor_are_ducked() {
    let config = EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 4) };
    let (ctl, mixer) = engine(config);
    let loader = Arc::new(FakeLoader::default());
    let settings = LocalSettings { go_lockout: 0.0, preview_channel: Some(3), ..LocalSettings::default() };
    let show = Show { cues: vec![music("1"), always("2", -12.0), speech("3")], ..Show::default() };
    let runner = Runner::new(show, PathBuf::from("media"), settings, ctl, loader.clone());
    let mut rig = Rig { runner, mixer, loader, t0: Instant::now(), ms: 0 };
    let last = |rig: &mut Rig, ms: u64| {
        let heard = rig.render(ms);
        let frame = &heard[heard.len() - 4..];
        [frame[0], frame[2]].map(|s| (s * 100.0).round() / 100.0)
    };
    start(&mut rig, "1");
    for number in ["2", "3"] {
        let id = id_of(&rig, number);
        rig.act(Action::Preview(id));
        wait_preview_playing(&mut rig);
        assert_eq!(last(&mut rig, 400), [0.5, 0.5], "{number} previewed ducks nothing");
        rig.act(Action::StopPreview);
        rig.run(50);
    }
    let id = id_of(&rig, "1");
    stop(&mut rig, "1");
    rig.run(50);
    start(&mut rig, "2");
    rig.act(Action::Preview(id));
    wait_preview_playing(&mut rig);
    assert_eq!(last(&mut rig, 200), [0.5, 0.5]);
}
