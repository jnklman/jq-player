//! Cues that fade a bus: by the samples that come out, and by what the state says of cue and bus.

use super::live::{by, control, fade_to, failed, heard, mute, reset, save, states, to};
use super::*;

/// A cue that fades `bus` over `secs` (0: at once) in a straight line.
fn fades(number: &str, bus: &str, action: VolumeAction, db: f64, secs: f64) -> Cue {
    let mut cue = fade(number, Targets::BusFader { bus_fader: bus.into() }, action, Some(secs));
    if let CueKind::Volume(volume) = &mut cue.kind {
        volume.volume_db = Some(db);
        volume.duration = volume.duration.filter(|secs| *secs > 0.0);
    }
    cue
}

fn fade_cue(number: &str, bus: &str, db: f64, secs: f64) -> Cue {
    fades(number, bus, VolumeAction::FadeTo, db, secs)
}

fn step_cue(number: &str, bus: &str, db: f64, secs: f64) -> Cue {
    fades(number, bus, VolumeAction::FadeBy, db, secs)
}

fn silent(number: &str, bus: &str, secs: f64) -> Cue {
    fade_cue(number, bus, SILENCE_DB, secs)
}

/// Cue 1 plays on the main bus (channels 1/2) and the foyer (3/4), which `cues` fade.
pub(super) fn with(cues: Vec<Cue>) -> Rig {
    let mut rig = idle(cues);
    start(&mut rig, "1");
    assert_eq!(heard(&mut rig, 50), [0.0, 0.0]);
    rig
}

/// The same before cue 1 is started.
pub(super) fn idle(cues: Vec<Cue>) -> Rig {
    let first = on_busses("1", &[send("main", 0.0), send("foyer", 0.0)]);
    let show = show_of(std::iter::once(first).chain(cues).collect(), &[("main", 0.0), ("foyer", 0.0)]);
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
    rig.runner.set_file_lengths(HashMap::from([(PathBuf::from("media").join("len60000.wav"), 60.0)]));
    rig
}

pub(super) fn start(rig: &mut Rig, number: &str) {
    let id = id_of(rig, number);
    rig.act(Action::StartCue(id));
}

pub(super) fn with_cue(rig: &mut Rig, number: &str, action: impl Fn(CueId) -> Action) {
    let id = id_of(rig, number);
    rig.act(action(id));
}

/// The gain of the foyer (or `channel`) on the last frame of `ms` more.
pub(super) fn gain_on(rig: &mut Rig, channel: usize, ms: u64) -> f32 {
    let heard = rig.render(ms);
    heard[heard.len() - 4 + channel] / FILE
}

fn gain(rig: &mut Rig, ms: u64) -> f32 {
    gain_on(rig, 2, ms)
}

#[track_caller]
pub(super) fn near(got: f32, want: f32) {
    assert!((got - want).abs() < 0.012, "{got}, not {want}");
}

fn hundredths(secs: f64) -> f64 {
    (secs * 100.0).round() / 100.0
}

/// The cues that fade, with the seconds they have left (to a hundredth) and whether they are paused.
pub(super) fn fading(rig: &Rig) -> Vec<(String, f64, bool)> {
    let state = rig.runner.state(rig.now());
    let number = |id| rig.runner.show().cue(id).unwrap().number.clone();
    (state.fading.iter()).map(|f| (number(f.cue), hundredths(f.remaining), f.paused)).collect()
}

pub(super) fn left(number: &str, secs: f64) -> Vec<(String, f64, bool)> {
    vec![(number.into(), secs, false)]
}

pub(super) fn paused(number: &str, secs: f64) -> Vec<(String, f64, bool)> {
    vec![(number.into(), secs, true)]
}

pub(super) fn no_trouble(rig: &mut Rig) {
    let mut notices = rig.runner.take_notices();
    // (The loader's thread is not waited for.)
    notices.retain(|notice| !matches!(notice, Notice::NotPreloaded { .. }));
    assert!(notices.is_empty(), "{notices:?}");
}

#[test]
fn a_cue_fades_a_bus_over_its_time_and_saves_nothing() {
    let mut rig = with(vec![silent("2", "foyer", 1.0)]);
    let before = rig.runner.show().clone();
    start(&mut rig, "2");
    for step in 1..=9 {
        near(gain(&mut rig, 100), 1.0 - step as f32 / 10.0);
        assert_eq!(fading(&rig), left("2", hundredths(1.0 - f64::from(step) / 10.0)));
        assert!(rig.runner.is_lively());
    }
    rig.run(100);
    assert_eq!((heard(&mut rig, 20), fading(&rig)), ([0.0, OFF], vec![]));
    assert_eq!(states(&rig), [(0.0, false, false), (SILENCE_DB, false, true)]);
    assert_eq!(rig.runner.show(), &before);
    assert_eq!(rig.active(), ["1"], "the cues on it play on");
    no_trouble(&mut rig);
}

/// Sample by sample as the engine's ramp with the cue's curve.
#[test]
fn a_bus_goes_along_the_curve_of_the_cue() {
    let mut cue = silent("2", "foyer", 0.5);
    let CueKind::Volume(volume) = &mut cue.kind else { panic!() };
    volume.curve = FadeCurve::default();
    let mut way = jq_engine::Ramp::constant(1.0);
    let min = Show::default().level_limits.min_db;
    way.start(0.0, 500, crate::runner::curve_from(&volume.curve, min));
    let mut rig = with(vec![cue]);
    start(&mut rig, "2");
    for (i, frame) in rig.render(600).chunks(4).enumerate() {
        let want = way.tick();
        assert!((frame[2] / FILE - want).abs() < 1e-3, "frame {i}: {} for {want}", frame[2] / FILE);
        assert_eq!(frame[0], FILE);
    }
}

#[test]
fn without_a_time_it_is_done_at_once_but_smoothly() {
    let next = with_follow(fade_cue("2", "foyer", -10.0, 0.0), FollowWhen::End);
    let mut rig = with(vec![next, fade_cue("3", "main", -6.0, 0.0)]);
    start(&mut rig, "2");
    let steps: Vec<f32> = rig.render(50).chunks(4).map(|frame| frame[2]).collect();
    assert!(steps.windows(2).all(|s| s[1] <= s[0] && s[0] - s[1] < 0.03), "{steps:?}");
    assert_eq!((heard(&mut rig, 30), fading(&rig)), ([-6.0, -10.0], vec![]), "and what follows it is done");
}

#[test]
fn a_step_counts_from_where_the_fader_is_going_within_the_limits() {
    let mut rig = with(vec![
        fade_cue("2", "foyer", -20.0, 1.0),
        step_cue("3", "foyer", 5.0, 0.0),
        step_cue("4", "foyer", 50.0, 0.1),
        step_cue("5", "foyer", -200.0, 0.0),
    ]);
    start(&mut rig, "2");
    rig.run(300);
    start(&mut rig, "3");
    assert_eq!((heard(&mut rig, 50)[1], fading(&rig)), (-15.0, vec![]), "the fade was taken over");
    start(&mut rig, "4");
    assert_eq!(heard(&mut rig, 150)[1], 6.0);
    start(&mut rig, "5");
    assert_eq!(heard(&mut rig, 50)[1], OFF);
    start(&mut rig, "3");
    assert_eq!(heard(&mut rig, 50)[1], -55.0, "up from the minimum");
}

#[test]
fn a_paused_cue_lets_the_bus_stand() {
    let mut rig = with(vec![silent("2", "foyer", 1.0)]);
    start(&mut rig, "2");
    near(gain(&mut rig, 300), 0.7);
    with_cue(&mut rig, "2", Action::PauseCue);
    let stands = gain(&mut rig, 10);
    near(stands, 0.7);
    assert_eq!(gain(&mut rig, 2000), stands);
    assert_eq!((fading(&rig), rig.active()), (paused("2", 0.7), vec!["1".to_owned()]));
    assert!(!rig.runner.is_lively());
    let (level, _, differs) = states(&rig)[1];
    assert!((level + 3.1).abs() < 0.2 && differs, "{level}");
    // An edit of something else, and a mute, leave it standing.
    save(&mut rig, 0, -3.0);
    mute(&mut rig, "foyer", Some(true));
    assert_eq!(heard(&mut rig, 100), [-3.0, OFF]);
    mute(&mut rig, "foyer", Some(false));
    assert_eq!(gain(&mut rig, 100), stands);

    with_cue(&mut rig, "2", Action::ResumeCue);
    near(gain(&mut rig, 300), 0.4);
    // Everything paused: the bus stands as well, though nothing is heard.
    rig.act(Action::PauseAll);
    rig.run(500);
    rig.act(Action::ResumeAll);
    near(gain(&mut rig, 200), 0.2);
    assert_eq!(fading(&rig), left("2", 0.2));
    assert_eq!(heard(&mut rig, 250)[1], OFF);
}

/// Stopped in whatever way, the bus stays where it stands, held or moving, and what follows does not come.
#[test]
fn a_stopped_cue_leaves_the_bus_where_it_is() {
    let stops: [fn(CueId) -> Action; 3] = [Action::StopCue, Action::FadeCue, |_| Action::Oops];
    for (i, stop) in stops.into_iter().enumerate() {
        for first_paused in [false, true] {
            let next = with_follow(silent("2", "foyer", 1.0), FollowWhen::End);
            let mut rig = with(vec![next, fade_cue("3", "main", -20.0, 0.0)]);
            with_cue(&mut rig, "2", Action::SetPlayhead);
            rig.act(Action::Go);
            near(gain(&mut rig, 400), 0.6);
            if first_paused {
                with_cue(&mut rig, "2", Action::PauseCue);
                rig.run(100);
            }
            with_cue(&mut rig, "2", stop);
            assert_eq!(fading(&rig), []);
            let stands = gain(&mut rig, 10);
            near(stands, 0.6);
            assert_eq!(gain(&mut rig, 1500), stands, "stop {i}");
            assert_eq!(gain_on(&mut rig, 0, 10), 1.0, "the chain ended");
            // The level is known as it is in the engine, and holds for steps.
            let state = rig.runner.state(rig.now()).busses[1].level_db;
            assert!((state - 20.0 * f64::from(stands).log10()).abs() < 1e-3, "{state}");
            by(&mut rig, "foyer", -6.0);
            near(gain(&mut rig, 50), stands * db_to_gain(-6.0));
            assert!(!rig.runner.is_lively());
            no_trouble(&mut rig);
        }
    }
}

#[test]
fn fade_all_panic_and_stop_all_end_the_cue_where_the_bus_stands() {
    for action in [Action::StopAll, Action::FadeAll, Action::Panic] {
        let mut rig = with(vec![silent("2", "foyer", 1.0), silent("3", "main", 1.0)]);
        start(&mut rig, "2");
        start(&mut rig, "3");
        rig.run(200);
        with_cue(&mut rig, "3", Action::PauseCue);
        rig.run(200);
        rig.act(action);
        assert_eq!(fading(&rig), []);
        rig.run(50);
        let stands = states(&rig);
        near(db_to_gain(stands[0].0 as f32), 0.8);
        near(db_to_gain(stands[1].0 as f32), 0.6);
        rig.run(10_000);
        assert_eq!((states(&rig), rig.active()), (stands.clone(), vec![]), "{action:?}");
        // The next cue is heard at these levels.
        start(&mut rig, "1");
        assert_eq!(heard(&mut rig, 50), [stands[0].0, stands[1].0]);
    }
}

/// A fade of the fader itself belongs to no cue: a stop of everything lets it go on.
#[test]
fn stop_all_leaves_a_fade_by_remote_alone() {
    let mut rig = with(vec![]);
    fade_to(&mut rig, "foyer", -20.0, 0.5);
    rig.run(100);
    rig.act(Action::StopAll);
    rig.run(500);
    assert_eq!(states(&rig)[1], (-20.0, false, true));
}

/// Whoever touches the fader last has it; the cue it was taken from ends, what follows it keeps its time.
#[test]
fn the_last_to_touch_the_fader_wins() {
    type Touch = fn(&mut Rig);
    let touches: [(Touch, f64); 6] = [
        (|rig| to(rig, "foyer", -3.0), -3.0),
        (|rig| fade_to(rig, "foyer", -30.0, 0.1), -30.0),
        (|rig| start(rig, "3"), -12.0),
        (|rig| reset(rig, Some("foyer")), 0.0),
        (|rig| save(rig, 1, -9.0), -9.0),
        (|rig| rig.runner.follow_saved_level("foyer"), 0.0),
    ];
    for (i, (touch, level)) in touches.into_iter().enumerate() {
        for first_paused in [false, true] {
            let next = with_follow(silent("2", "foyer", 1.0), FollowWhen::End);
            // (The one that follows is cue 3 as well.)
            let mut rig = with(vec![next, fade_cue("3", "foyer", -12.0, 0.0)]);
            start(&mut rig, "2");
            rig.run(400);
            if first_paused {
                with_cue(&mut rig, "2", Action::PauseCue);
                rig.run(50);
            }
            touch(&mut rig);
            rig.run(10);
            assert_eq!(fading(&rig), [], "touch {i}");
            assert_eq!(heard(&mut rig, 150)[1], level, "touch {i}, paused {first_paused}");
            // Whatever is done to the cue that had it does nothing to the bus.
            with_cue(&mut rig, "2", Action::PauseCue);
            with_cue(&mut rig, "2", Action::ResumeCue);
            assert_eq!(heard(&mut rig, 50)[1], level);
            let at_end = if first_paused { level } else { -12.0 };
            if !first_paused {
                assert_eq!(heard(&mut rig, 500)[1], at_end, "touch {i}: what follows keeps its time");
            }
        }
    }
}

#[test]
fn of_two_cues_on_one_bus_the_later_has_it_and_each_bus_is_its_own() {
    let together = with_follow(silent("2", "foyer", 1.0), FollowWhen::Start);
    let mut rig = with(vec![together, fade_cue("3", "foyer", -6.0, 0.5), silent("4", "main", 1.0)]);
    start(&mut rig, "4");
    start(&mut rig, "2");
    rig.run(10);
    assert_eq!(fading(&rig).iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["4", "3"]);
    near(gain_on(&mut rig, 0, 490), 0.5);
    assert_eq!(heard(&mut rig, 50)[1], -6.0);
    // Stopping the one that lost it does nothing.
    start(&mut rig, "2");
    rig.run(100);
    start(&mut rig, "3");
    with_cue(&mut rig, "2", Action::StopCue);
    assert_eq!(heard(&mut rig, 550)[1], -6.0);
}

#[test]
fn a_restart_goes_from_where_the_bus_stands() {
    let mut rig = with(vec![silent("2", "foyer", 1.0), step_cue("3", "main", -20.0, 1.0)]);
    start(&mut rig, "2");
    rig.run(500);
    with_cue(&mut rig, "2", Action::RestartCue);
    assert_eq!(fading(&rig), left("2", 1.0));
    near(gain(&mut rig, 500), 0.25);
    assert_eq!(heard(&mut rig, 550)[1], OFF);
}

/// The fader is the bus's own: it takes its time with nothing playing, and the cues in the chain theirs.
#[test]
fn it_runs_its_time_with_nothing_playing() {
    let before_end = with_follow(silent("2", "foyer", 1.0), FollowWhen::BeforeEnd { secs: 0.4 });
    let at_end = with_follow(fade_cue("3", "main", -20.0, 1.0), FollowWhen::End);
    let mut rig = idle(vec![before_end, at_end, sound("4", "len200.wav")]);
    start(&mut rig, "2");
    rig.run(500);
    assert_eq!(fading(&rig), left("2", 0.5));
    let (level, _, differs) = states(&rig)[1];
    assert!((level + 6.0).abs() < 0.3 && differs, "{level}");
    rig.run(200);
    assert_eq!(fading(&rig).len(), 2);
    rig.run(850);
    assert_eq!((fading(&rig).len(), rig.active()), (1, vec![]));
    rig.run(100);
    assert_eq!((fading(&rig).len(), rig.active()), (0, vec!["4".to_owned()]));
    assert_eq!(states(&rig), [(-20.0, false, true), (SILENCE_DB, false, true)]);
}

#[test]
fn a_group_lasts_as_long_as_the_bus_it_fades() {
    let group = CueKind::Group(GroupCue { cues: vec![silent("2", "foyer", 0.5)], ..GroupCue::default() });
    let mut group = with_follow(Cue::new(group), FollowWhen::End);
    group.number = "G".into();
    let mut rig = with(vec![group, fade_cue("3", "main", -20.0, 0.0)]);
    start(&mut rig, "G");
    assert_eq!(heard(&mut rig, 450)[0], 0.0);
    assert_eq!(heard(&mut rig, 150), [-20.0, OFF]);
}

#[test]
fn a_muted_bus_stays_muted() {
    let mut rig = with(vec![silent("2", "foyer", 0.2), fade_cue("3", "foyer", -6.0, 0.2)]);
    mute(&mut rig, "foyer", Some(true));
    start(&mut rig, "2");
    rig.run(300);
    start(&mut rig, "3");
    assert!(rig.render(300).chunks(4).skip(1).all(|frame| frame[2] == 0.0));
    assert_eq!(states(&rig)[1], (-6.0, true, true));
    mute(&mut rig, "foyer", Some(false));
    assert_eq!(heard(&mut rig, 50)[1], -6.0);
}

#[test]
fn a_show_reset_takes_the_busses_back_from_the_cues() {
    let mut rig = with(vec![silent("2", "foyer", 1.0), silent("3", "main", 1.0)]);
    start(&mut rig, "2");
    start(&mut rig, "3");
    with_cue(&mut rig, "3", Action::PauseCue);
    rig.run(500);
    rig.act(Action::ResetShow);
    rig.run(200);
    assert_eq!((states(&rig), fading(&rig)), (vec![(0.0, false, false); 2], vec![]));
    start(&mut rig, "1");
    assert_eq!(heard(&mut rig, 50), [0.0, 0.0]);
}

#[test]
fn edits_of_the_cue_and_of_the_limits_leave_the_fade_its_time() {
    let mut rig = with(vec![fade_cue("2", "foyer", 6.0, 1.0)]);
    start(&mut rig, "2");
    rig.run(300);
    edit_show(&mut rig, |show| {
        let CueKind::Volume(volume) = &mut show.cues[1].kind else { panic!() };
        (volume.volume_db, volume.targets) = (Some(-40.0), Targets::BusFader { bus_fader: "main".into() });
    });
    with_cue(&mut rig, "2", Action::PauseCue);
    rig.run(100);
    // New limits release nothing.
    edit_show(&mut rig, |show| show.level_limits.max_db = 3.0);
    let stands = gain(&mut rig, 50);
    assert_eq!(gain(&mut rig, 500), stands);
    with_cue(&mut rig, "2", Action::ResumeCue);
    assert_eq!(fading(&rig), left("2", 0.7));
    assert!(gain(&mut rig, 600) < db_to_gain(3.0) - 0.005, "still on its way");
    assert_eq!(heard(&mut rig, 150), [0.0, 3.0]);
}

#[test]
fn a_removed_bus_ends_the_cue_and_an_unknown_one_takes_no_time() {
    for first_paused in [false, true] {
        let next = with_follow(silent("2", "foyer", 1.0), FollowWhen::End);
        let mut rig = with(vec![next, fade_cue("3", "main", -20.0, 0.0)]);
        start(&mut rig, "2");
        rig.run(300);
        if first_paused {
            with_cue(&mut rig, "2", Action::PauseCue);
        }
        let undo = rig.runner.show().clone();
        edit_show(&mut rig, |show| show.busses.truncate(1));
        rig.run(20);
        assert_eq!(fading(&rig), []);
        with_cue(&mut rig, "2", Action::StopCue);
        // It comes back as it is saved.
        rig.runner.set_show(undo);
        assert_eq!(heard(&mut rig, 100), [0.0, 0.0]);
        edit_show(&mut rig, |show| show.busses.truncate(1));
        rig.run(20);
        start(&mut rig, "2");
        assert_eq!((heard(&mut rig, 50)[0], fading(&rig)), (-20.0, vec![]), "the chain goes on");
        no_trouble(&mut rig);
    }
}

#[test]
fn a_cue_started_with_the_fade_in_of_its_bus_is_heard() {
    let first = with_follow(on_busses("1", &[send("foyer", 0.0)]), FollowWhen::Start);
    let show =
        show_of(vec![first, fade_cue("2", "foyer", 0.0, 1.0)], &[("main", 0.0), ("foyer", SILENCE_DB)]);
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
    rig.act(Action::Go);
    rig.run(500);
    no_trouble(&mut rig);
    let mut show = rig.runner.show().clone();
    show.cues.truncate(1);
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
    rig.act(Action::Go);
    assert_eq!(unheard(&mut rig), [("1".to_owned(), 0)]);
}

/// The device stands still and the queue is full: what is done to the cue is made up for.
#[test]
fn a_full_queue_loses_no_pause_stop_or_fade() {
    let jam = |rig: &mut Rig| {
        let id = id_of(rig, "1");
        for i in 0..3000 {
            rig.act(if i % 2 == 0 { Action::PauseCue(id) } else { Action::ResumeCue(id) });
        }
        rig.runner.take_notices();
    };
    // (Cue 1 may have been left paused or not.)
    let go_on = |rig: &mut Rig| {
        rig.run(20);
        with_cue(rig, "1", Action::PauseCue);
        with_cue(rig, "1", Action::ResumeCue);
        rig.run(20);
    };
    let mut rig = with(vec![silent("2", "foyer", 1.0)]);
    start(&mut rig, "2");
    rig.run(300);
    jam(&mut rig);
    with_cue(&mut rig, "2", Action::PauseCue);
    assert_eq!(failed(&mut rig), 1, "said once");
    go_on(&mut rig);
    let stands = gain(&mut rig, 10);
    near(stands, 0.68);
    assert_eq!(gain(&mut rig, 300), stands);

    jam(&mut rig);
    with_cue(&mut rig, "2", Action::ResumeCue);
    go_on(&mut rig);
    let moves = gain(&mut rig, 200);
    assert!(moves < stands - 0.15 && moves > stands - 0.3, "{moves}");

    jam(&mut rig);
    with_cue(&mut rig, "2", Action::StopCue);
    go_on(&mut rig);
    let stands = gain(&mut rig, 10);
    assert_eq!(gain(&mut rig, 300), stands);
    let state = rig.runner.state(rig.now()).busses[1].level_db;
    assert!((state - 20.0 * f64::from(stands).log10()).abs() < 1e-3, "{state}");

    jam(&mut rig);
    start(&mut rig, "2");
    go_on(&mut rig);
    assert_eq!(heard(&mut rig, 1100)[1], OFF);
}

#[test]
fn a_reopened_device_goes_on_with_the_cue() {
    let reopen = |old: &mut Rig, show: Show| {
        let mut new = rig_with(show, old.runner.settings().clone(), 4);
        old.runner.carry_over(&mut new.runner);
        new
    };
    for first_paused in [false, true] {
        let mut old = idle(vec![silent("2", "foyer", 1.0), silent("3", "main", 1.0)]);
        start(&mut old, "3");
        start(&mut old, "2");
        old.run(400);
        to(&mut old, "main", -6.0);
        if first_paused {
            with_cue(&mut old, "2", Action::PauseCue);
        }
        let show = old.runner.show().clone();
        let mut new = reopen(&mut old, show);
        assert_eq!(fading(&old), []);
        let [(number, secs, is_paused)] = &fading(&new)[..] else { panic!("{:?}", fading(&new)) };
        assert_eq!((number.as_str(), *is_paused), ("2", first_paused), "cue 3 has lost its bus");
        assert!((secs - 0.6).abs() < 0.02, "{secs}");
        start(&mut new, "1");
        if first_paused {
            let stands = gain(&mut new, 20);
            near(stands, 0.6);
            assert_eq!(gain(&mut new, 500), stands);
            with_cue(&mut new, "2", Action::ResumeCue);
        }
        near(gain(&mut new, 300), 0.3);
        assert_eq!(gain_on(&mut new, 0, 10), db_to_gain(-6.0));
        // The cue still has the bus: a stop leaves it there.
        with_cue(&mut new, "2", Action::StopCue);
        let stands = gain(&mut new, 20);
        near(stands, 0.29);
        assert_eq!(gain(&mut new, 500), stands);
        no_trouble(&mut new);
    }
    // Another show, or one without the cue.
    let mut old = idle(vec![silent("2", "foyer", 1.0)]);
    start(&mut old, "2");
    old.run(400);
    let show = Show { id: Show::default().id, ..old.runner.show().clone() };
    let new = reopen(&mut old, show);
    assert_eq!((fading(&new), states(&new)), (vec![], vec![(0.0, false, false); 2]));
}

/// A list that fades the foyer out from 1 s to 2 s and lowers the main bus at 3 s, under cue 5, which plays on neither
/// bus's fader until then.
fn list() -> Rig {
    let first = with_follow(
        on_busses("5", &[send("main", 0.0), send("foyer", 0.0)]),
        FollowWhen::After { secs: 1.0 },
    );
    let out = with_follow(silent("6", "foyer", 1.0), FollowWhen::AfterEnd { secs: 1.0 });
    let mut rig = idle(vec![first, out, step_cue("7", "main", -6.0, 0.0)]);
    edit_show(&mut rig, |show| show.cues.iter_mut().for_each(|cue| cue.others = None));
    rig
}

#[test]
fn a_start_at_a_time_finds_the_busses_as_they_are_by_then() {
    for (secs, main, foyer) in [(0.5, 1.0, 1.0), (1.4, 1.0, 0.6), (2.5, 1.0, 0.0), (3.5, 0.5012, 0.0)] {
        let mut rig = list();
        let id = id_of(&rig, "5");
        control(&mut rig, Control::StartAt { cue: Some(id), secs });
        let first: Vec<f32> = rig.render(10)[..4].iter().map(|s| s / FILE).collect();
        near(first[0], main);
        near(first[2], foyer);
        // It goes on in its time.
        rig.run(200);
        let expect = if secs == 1.4 { 0.38 } else { foyer };
        near(gain(&mut rig, 10), expect);
        rig.run(4000);
        assert_eq!(heard(&mut rig, 10), [-6.0, OFF], "from {secs}");
        no_trouble(&mut rig);
    }
}

#[test]
fn a_loaded_cue_moves_the_bus_only_once_it_plays() {
    for (secs, main, foyer) in [(0.5, 1.0, 1.0), (1.4, 1.0, 0.6), (2.5, 1.0, 0.0), (3.5, 0.5012, 0.0)] {
        let mut rig = list();
        load_at(&mut rig, "5", secs, false);
        rig.run(500);
        assert_eq!(states(&rig), [(0.0, false, false); 2], "loaded at {secs}");
        if secs == 1.4 {
            assert_eq!(fading(&rig), paused("6", 0.6));
        }
        // Others may use it meanwhile.
        start(&mut rig, "1");
        assert_eq!(heard(&mut rig, 50), [0.0, 0.0]);
        with_cue(&mut rig, "1", Action::StopCue);
        rig.run(50);

        rig.act(Action::Go);
        // (The cue itself comes back smoothly.)
        let first: Vec<f32> = rig.render(10)[20..24].iter().map(|s| s / FILE).collect();
        let last = heard(&mut rig, 10);
        assert_eq!(first[0] > 0.0, main > 0.0);
        assert!((first[2] / first[0] - foyer / main).abs() < 0.02, "loaded at {secs}: {first:?}");
        near(db_to_gain(last[0] as f32), main);
        if secs == 1.4 {
            near(gain(&mut rig, 280), 0.3);
            // The cue has the bus.
            with_cue(&mut rig, "6", Action::PauseCue);
            let stands = gain(&mut rig, 20);
            assert_eq!(gain(&mut rig, 200), stands);
            with_cue(&mut rig, "6", Action::ResumeCue);
        }
        rig.run(4000);
        assert_eq!(heard(&mut rig, 10), [-6.0, OFF], "loaded at {secs}");
        no_trouble(&mut rig);
    }
}

/// A step on the way counts from where the fader is when the load plays, and what sounds on the bus does not click.
#[test]
fn a_load_goes_from_the_levels_of_when_it_plays() {
    let mut rig = list();
    start(&mut rig, "1");
    load_at(&mut rig, "5", 3.5, false);
    to(&mut rig, "main", -10.0);
    rig.run(50);
    with_cue(&mut rig, "5", Action::ResumeCue);
    let steps: Vec<f32> = rig.render(50).chunks(4).map(|frame| frame[2]).collect();
    let jumps = steps.windows(2).map(|s| (s[1] - s[0]).abs()).filter(|d| *d > 0.06);
    assert!(jumps.count() <= 1, "but for the cue that starts: {steps:?}");
    assert_eq!(states(&rig), [(-16.0, false, true), (SILENCE_DB, false, true)]);

    // A fade part-way: there smoothly, then on in time.
    let mut rig = list();
    start(&mut rig, "1");
    rig.run(50);
    load_at(&mut rig, "5", 1.4, false);
    with_cue(&mut rig, "5", Action::ResumeCue);
    // Its cue is still paused: the bus stands where the fade was by then.
    rig.run(500);
    near(db_to_gain(states(&rig)[1].0 as f32), 0.6);
    near(gain(&mut rig, 10) / 2.0, 0.6);
    with_cue(&mut rig, "6", Action::ResumeCue);
    rig.run(100);
    let level = states(&rig)[1].0;
    near(db_to_gain(level as f32), 0.5);
    assert_eq!(fading(&rig), left("6", 0.5));
    rig.run(300);
    near(db_to_gain(states(&rig)[1].0 as f32), 0.2);
    rig.run(250);
    assert_eq!(states(&rig)[1], (SILENCE_DB, false, true));

    // The same resumed as a whole.
    let mut rig = list();
    start(&mut rig, "1");
    rig.run(50);
    load_at(&mut rig, "5", 1.4, false);
    rig.act(Action::Go);
    for (ms, want) in [(50, 0.55), (250, 0.3), (250, 0.05)] {
        near(gain(&mut rig, ms) / 2.0, want);
    }
    rig.run(100);
    assert_eq!((states(&rig)[1], fading(&rig)), ((SILENCE_DB, false, true), vec![]));
}

#[test]
fn an_abandoned_load_leaves_no_trace_on_the_busses() {
    let drops: [fn(&mut Rig); 5] = [
        |rig| rig.act(Action::StopAll),
        |rig| rig.act(Action::Panic),
        |rig| {
            with_cue(rig, "5", Action::StopCue);
            with_cue(rig, "6", Action::StopCue);
        },
        |rig| load_at(rig, "1", 1.0, false),
        |rig| rig.act(Action::ResetShow),
    ];
    for (i, abandon) in drops.into_iter().enumerate() {
        for secs in [1.4, 2.5, 3.5] {
            let mut rig = list();
            load_at(&mut rig, "5", secs, false);
            abandon(&mut rig);
            rig.run(200);
            assert!(fading(&rig).is_empty(), "{i}");
            with_cue(&mut rig, "1", Action::StopCue);
            start(&mut rig, "1");
            assert_eq!(heard(&mut rig, 100), [0.0, 0.0], "{i} at {secs}");
            rig.run(2000);
            assert_eq!(states(&rig), [(0.0, false, false); 2], "{i} at {secs}");
        }
    }
    // Refused: the cue runs already.
    let mut rig = list();
    start(&mut rig, "6");
    rig.run(500);
    load_at(&mut rig, "5", 1.4, false);
    assert_eq!(rig.runner.take_notices().len(), 1);
    assert_eq!(fading(&rig), left("6", 0.48));
    near(db_to_gain(states(&rig)[1].0 as f32), 0.48);
}

/// The fade of a load stopped before it plays: the bus stays where that had it by then.
#[test]
fn a_fade_stopped_while_loaded_stays_where_it_was_loaded() {
    let mut rig = list();
    load_at(&mut rig, "5", 1.4, false);
    with_cue(&mut rig, "6", Action::StopCue);
    rig.run(100);
    assert_eq!(states(&rig)[1], (0.0, false, false));
    with_cue(&mut rig, "5", Action::ResumeCue);
    near(gain(&mut rig, 100), 0.6);
    near(gain(&mut rig, 1000), 0.6);
}

/// What the cues on the way do to each other's fades: the last has the bus, a pause holds it, a stop ends it.
#[test]
fn cues_on_the_way_pause_stop_and_take_over_each_other() {
    let on = |number: &str, kind: CueKind| {
        let mut cue = Cue::new(kind);
        cue.number = number.into();
        cue
    };
    let play = |kind: fn(CueId) -> CueKind, secs: f64, start: bool| {
        let first = with_follow(on_busses("5", &[send("foyer", 0.0)]), FollowWhen::Start);
        let out = with_follow(silent("6", "foyer", 1.0), FollowWhen::After { secs: 0.3 });
        let act = on("7", kind(out.id));
        let mut rig = idle(vec![first, out, act]);
        load_at(&mut rig, "5", secs, start);
        rig
    };
    let stop = |id| CueKind::StartStop(StartStopCue::new(Targets::Cues(vec![id]), StartStopAction::Stop));
    let pause =
        |id| CueKind::Pause(PauseCue { targets: Targets::Cues(vec![id]), action: PauseAction::Pause });
    let take = |_| fade_cue("", "foyer", -6.0, 0.0).kind;
    for start in [true, false] {
        for (kind, level) in [(stop as fn(CueId) -> CueKind, 0.7), (take, 0.5012)] {
            let mut rig = play(kind, 0.6, start);
            assert!(fading(&rig).is_empty());
            if !start {
                rig.act(Action::Go);
            }
            near(gain(&mut rig, 50), level);
            near(gain(&mut rig, 1000), level);
        }
        let mut rig = play(pause, 0.6, start);
        assert_eq!(fading(&rig), paused("6", 0.7));
        if start {
            near(gain(&mut rig, 50), 0.7);
            near(gain(&mut rig, 1000), 0.7);
            with_cue(&mut rig, "6", Action::ResumeCue);
        } else {
            // (A GO on a load resumes all it holds.)
            rig.act(Action::Go);
        }
        near(gain(&mut rig, 200), 0.5);
    }
}
