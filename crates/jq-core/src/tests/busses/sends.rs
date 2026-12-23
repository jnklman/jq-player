//! Volume cues that fade how loud running cues go to single busses: by the samples that come out.

use super::fades::{fading, idle, left, near, no_trouble, paused, start, with, with_cue};
use super::live::{control, failed, heard};
use super::*;

/// A volume cue that fades only `sends`, of `targets`, in a straight line.
fn moves(number: &str, targets: Targets, action: VolumeAction, secs: Option<f64>, sends: &[BusSend]) -> Cue {
    let mut cue = fade(number, targets, action, secs);
    if let CueKind::Volume(volume) = &mut cue.kind {
        (volume.sends, volume.keep_level) = (sends.to_vec(), true);
    }
    cue
}

pub(super) fn all() -> Targets {
    Targets::All(AllKeyword::All)
}

pub(super) fn to(number: &str, secs: f64, sends: &[BusSend]) -> Cue {
    moves(number, all(), VolumeAction::FadeTo, Some(secs), sends)
}

pub(super) fn by(number: &str, secs: f64, sends: &[BusSend]) -> Cue {
    moves(number, all(), VolumeAction::FadeBy, Some(secs), sends)
}

/// Takes the foyer to silence.
pub(super) fn out(number: &str, secs: f64) -> Cue {
    to(number, secs, &[send("foyer", SILENCE_DB)])
}

/// `cue` fades the level of its targets as well.
fn with_level(mut cue: Cue, db: f64) -> Cue {
    if let CueKind::Volume(volume) = &mut cue.kind {
        (volume.volume_db, volume.keep_level) = (Some(db), false);
    }
    cue
}

/// The gains of the main bus and the foyer on the last frame of `ms` more.
pub(super) fn gains(rig: &mut Rig, ms: u64) -> [f32; 2] {
    let heard = rig.render(ms);
    let last = &heard[heard.len() - 4..];
    [last[0] / FILE, last[2] / FILE]
}

pub(super) fn foyer(rig: &mut Rig, ms: u64) -> f32 {
    gains(rig, ms)[1]
}

/// The runner knows the engine's sends: an edit that has nothing to do with them moves nothing.
#[track_caller]
pub(super) fn stands_still(rig: &mut Rig) {
    let stands = gains(rig, 30);
    edit_show(rig, |show| show.name.push('x'));
    for _ in 0..10 {
        assert_eq!(gains(rig, 10), stands);
    }
}

#[test]
fn a_cue_fades_one_send_and_saves_nothing() {
    let mut rig = with(vec![to("2", 1.0, &[send("foyer", -20.0)])]);
    let before = rig.runner.show().clone();
    start(&mut rig, "2");
    for step in 1..=9 {
        let [main, foyer] = gains(&mut rig, 100);
        assert_eq!(main, 1.0);
        near(foyer, 1.0 - 0.09 * step as f32);
        assert_eq!(fading(&rig), left("2", f64::from(10 - step) / 10.0));
    }
    rig.run(100);
    assert_eq!((heard(&mut rig, 20), fading(&rig)), ([0.0, -20.0], vec![]));
    assert_eq!(rig.runner.show(), &before);
    stands_still(&mut rig);
    no_trouble(&mut rig);
}

#[test]
fn a_send_goes_along_the_curve_of_the_cue() {
    let mut cue = out("2", 0.5);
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
fn a_step_counts_from_where_the_send_is_going_between_silence_and_the_maximum() {
    let step = |number, db| by(number, 0.0, &[send("foyer", db)]);
    let mut rig = with(vec![
        to("2", 1.0, &[send("foyer", -20.0)]),
        step("3", 5.0),
        step("4", -45.0),
        step("5", 50.0),
        step("6", 0.0),
        to("7", 0.0, &[send("foyer", 40.0)]),
        step("8", -4.0),
    ]);
    // From the cue's own, and from the level a fade is going to, which it takes over.
    start(&mut rig, "8");
    assert_eq!(heard(&mut rig, 50), [0.0, -4.0]);
    start(&mut rig, "2");
    rig.run(300);
    start(&mut rig, "3");
    assert_eq!((heard(&mut rig, 50), fading(&rig)), ([0.0, -15.0], vec![]));
    // Down to the show's minimum (−60 dB) is silence, from where steps up start at that.
    start(&mut rig, "4");
    assert_eq!(heard(&mut rig, 50)[1], OFF);
    start(&mut rig, "6");
    start(&mut rig, "8");
    assert_eq!(heard(&mut rig, 50)[1], OFF);
    start(&mut rig, "3");
    assert_eq!(heard(&mut rig, 50)[1], -55.0);
    // At most at +12 dB; the show's maximum (+6 dB) is that of what is heard.
    start(&mut rig, "5");
    start(&mut rig, "5");
    start(&mut rig, "8");
    start(&mut rig, "8");
    assert_eq!(heard(&mut rig, 50)[1], 4.0);
    start(&mut rig, "7");
    start(&mut rig, "8");
    start(&mut rig, "8");
    assert_eq!(heard(&mut rig, 50)[1], 4.0);
    stands_still(&mut rig);
}

/// It neither takes a fade over nor has anything to do itself.
#[test]
fn a_step_of_nothing_leaves_a_send_as_it_is_going() {
    let next = with_follow(by("3", 5.0, &[send("foyer", 0.0)]), FollowWhen::End);
    let mut rig = with(vec![out("2", 1.0), next, to("4", 0.0, &[send("main", -6.0)])]);
    start(&mut rig, "2");
    rig.run(300);
    start(&mut rig, "3");
    assert_eq!(fading(&rig), left("2", 0.7));
    let [main, foyer] = gains(&mut rig, 200);
    near(foyer, 0.5);
    near(main, db_to_gain(-6.0));
}

#[test]
fn a_target_without_the_send_is_skipped() {
    let cues = vec![
        on_busses("1", &[send("main", 0.0), send("foyer", 0.0)]),
        on_busses("2", &[send("main", 0.0)]),
        to("3", 0.5, &[send("foyer", -20.0), send("side", 0.0), send("unknown", -40.0)]),
    ];
    let show = show_of(cues, &[("main", 0.0), ("foyer", 0.0), ("side", 0.0)]);
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3), ("side", 5)]), 6);
    start(&mut rig, "1");
    start(&mut rig, "2");
    start(&mut rig, "3");
    assert_eq!(levels(&mut rig, 600), [6.0, 6.0, -20.0, -20.0, OFF, OFF], "none is added");
    with_cue(&mut rig, "1", Action::StopCue);
    assert_eq!(levels(&mut rig, 50), [0.0, 0.0, OFF, OFF, OFF, OFF]);
    start(&mut rig, "3");
    assert!(fading(&rig).is_empty(), "nothing left to move");
}

#[test]
fn level_and_sends_move_together_or_the_level_alone_stays() {
    let both = with_level(to("2", 0.5, &[send("foyer", -10.0)]), -6.0);
    let only = to("3", 0.5, &[send("main", -20.0)]);
    let mut rig = with(vec![both, only]);
    start(&mut rig, "2");
    let [main, foyer] = gains(&mut rig, 250);
    near(main, (1.0 + db_to_gain(-6.0)) / 2.0);
    near(foyer, main * (1.0 + db_to_gain(-10.0)) / 2.0);
    assert_eq!(heard(&mut rig, 300), [-6.0, -16.0]);
    start(&mut rig, "3");
    assert_eq!(heard(&mut rig, 550), [-26.0, -16.0]);
}

#[test]
fn with_nothing_to_move_the_chain_goes_on_at_once() {
    let next = with_follow(to("2", 5.0, &[send("side", -10.0)]), FollowWhen::End);
    let mut rig = with(vec![next, to("3", 0.0, &[send("main", -6.0)])]);
    start(&mut rig, "2");
    assert_eq!((heard(&mut rig, 50), fading(&rig)), ([-6.0, 0.0], vec![]));
    // With one it runs for its time.
    edit_show(&mut rig, |show| {
        let CueKind::Volume(volume) = &mut show.cues[1].kind else { panic!() };
        volume.sends = vec![send("side", -10.0), send("foyer", -10.0)];
        let CueKind::Volume(volume) = &mut show.cues[2].kind else { panic!() };
        volume.sends = vec![send("main", -12.0)];
    });
    start(&mut rig, "2");
    assert_eq!(heard(&mut rig, 4900)[0], -6.0);
    assert_eq!(heard(&mut rig, 200), [-12.0, -10.0]);
}

/// Without a duration each target takes its own; those with nothing to move do not count.
#[test]
fn each_target_takes_its_own_time() {
    let own = |cue, secs| with_sound(cue, |s| s.fade_out = secs);
    let cues = vec![
        own(on_busses("1", &[send("main", 0.0)]), 0.2),
        own(on_busses("2", &[send("foyer", 0.0)]), 0.6),
        own(on_busses("3", &[send("side", 0.0)]), 5.0),
        moves("4", all(), VolumeAction::FadeTo, None, &[send("main", SILENCE_DB), send("foyer", SILENCE_DB)]),
    ];
    let show = show_of(cues, &[("main", 0.0), ("foyer", 0.0), ("side", 0.0)]);
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3), ("side", 3)]), 4);
    ["1", "2", "4"].iter().for_each(|number| start(&mut rig, number));
    start(&mut rig, "3");
    with_cue(&mut rig, "4", Action::RestartCue);
    assert_eq!(fading(&rig), left("4", 0.6));
    near(gains(&mut rig, 100)[0], 0.5);
    let [main, foyer] = gains(&mut rig, 200);
    assert_eq!(main, 0.0);
    near(foyer, 1.5);
}

#[test]
fn fades_of_different_sends_and_the_level_leave_each_other_alone() {
    let level = with_level(to("4", 0.4, &[]), -20.0);
    let mut rig = with(vec![out("2", 1.0), to("3", 0.5, &[send("main", SILENCE_DB)]), level]);
    start(&mut rig, "2");
    rig.run(200);
    start(&mut rig, "3");
    let [main, foyer] = gains(&mut rig, 250);
    near(main, 0.5);
    near(foyer, 0.55);
    assert_eq!(fading(&rig).len(), 2);
    start(&mut rig, "4");
    let [main, foyer] = gains(&mut rig, 200);
    near(main, 0.1 * 0.55);
    near(foyer, 0.35 * 0.55);
    assert_eq!(fading(&rig).len(), 3);
    assert_eq!(heard(&mut rig, 500), [OFF, OFF]);
}

#[test]
fn a_newer_fade_of_the_same_send_takes_over() {
    for first_paused in [false, true] {
        let mut rig = with(vec![out("2", 1.0), to("3", 0.5, &[send("foyer", 0.0)])]);
        start(&mut rig, "2");
        near(foyer(&mut rig, 400), 0.6);
        if first_paused {
            with_cue(&mut rig, "2", Action::PauseCue);
            rig.run(50);
        }
        let from = foyer(&mut rig, 10);
        start(&mut rig, "3");
        near(foyer(&mut rig, 250), (from + 1.0) / 2.0);
        assert_eq!(fading(&rig), left("3", 0.25), "the older has nothing left");
        with_cue(&mut rig, "2", Action::PauseCue);
        with_cue(&mut rig, "2", Action::StopCue);
        assert_eq!(heard(&mut rig, 300), [0.0, 0.0]);
        stands_still(&mut rig);
    }
}

/// Of a cue that moves two sends one may be taken over: it still holds and ends the other.
#[test]
fn a_cue_keeps_the_sends_nothing_newer_moves() {
    let two = to("2", 1.0, &[send("main", SILENCE_DB), send("foyer", SILENCE_DB)]);
    let mut rig = with(vec![two, to("3", 1.0, &[send("main", 0.0)])]);
    start(&mut rig, "2");
    rig.run(500);
    start(&mut rig, "3");
    with_cue(&mut rig, "2", Action::PauseCue);
    let [main, foyer] = gains(&mut rig, 500);
    near(main, 0.75);
    near(foyer, 0.5);
    with_cue(&mut rig, "2", Action::StopCue);
    let [main, foyer] = gains(&mut rig, 550);
    assert_eq!(main, 1.0);
    near(foyer, 0.5);
}

#[test]
fn a_paused_cue_holds_the_send_and_a_stopped_one_leaves_it_there() {
    let mut rig = with(vec![out("2", 1.0), by("3", 0.0, &[send("foyer", -6.0)])]);
    start(&mut rig, "2");
    rig.run(300);
    with_cue(&mut rig, "2", Action::PauseCue);
    let stands = foyer(&mut rig, 10);
    near(stands, 0.7);
    stands_still(&mut rig);
    assert_eq!((foyer(&mut rig, 2000), fading(&rig)), (stands, paused("2", 0.7)));
    with_cue(&mut rig, "2", Action::ResumeCue);
    near(foyer(&mut rig, 300), 0.4);
    // Also with the cue that is heard paused meanwhile.
    rig.act(Action::PauseAll);
    rig.run(500);
    rig.act(Action::ResumeAll);
    near(foyer(&mut rig, 100), 0.3);

    with_cue(&mut rig, "2", Action::StopCue);
    let stands = foyer(&mut rig, 10);
    near(stands, 0.3);
    stands_still(&mut rig);
    assert_eq!((foyer(&mut rig, 1500), fading(&rig)), (stands, vec![]));
    start(&mut rig, "3");
    near(foyer(&mut rig, 50), stands * db_to_gain(-6.0));
    no_trouble(&mut rig);
}

/// An edit before the engine told where a stopped cue left the send does not let it go on.
#[test]
fn a_stopped_send_stands_also_through_an_edit_at_once() {
    let mut rig = with(vec![out("2", 1.0)]);
    start(&mut rig, "2");
    rig.run(400);
    with_cue(&mut rig, "2", Action::StopCue);
    edit_show(&mut rig, |show| show.level_limits.max_db = 5.0);
    near(foyer(&mut rig, 10), 0.6);
    let stands = foyer(&mut rig, 10);
    assert_eq!(foyer(&mut rig, 500), stands);
    stands_still(&mut rig);
}

#[test]
fn a_reset_brings_the_sends_back_that_were_moved() {
    let back = |number: &str, secs| {
        let mut cue = Cue::new(CueKind::control(ControlKind::Reset, all()));
        let CueKind::Reset(reset) = &mut cue.kind else { panic!() };
        reset.duration = secs;
        Cue { number: number.into(), ..cue }
    };
    let cues = vec![out("2", 1.0), back("3", 0.5), back("4", 0.0)];
    for first in [2000, 500] {
        let mut rig = with(cues.clone());
        start(&mut rig, "2");
        rig.run(first);
        start(&mut rig, "3");
        let [main, foyer] = gains(&mut rig, 200);
        assert_eq!(fading(&rig), left("3", 0.3));
        assert_eq!(main, 1.0);
        assert!(foyer > 0.001 && foyer < 0.95, "{foyer}");
        // Held and ended like those of a volume cue.
        with_cue(&mut rig, "3", Action::PauseCue);
        let stands = gains(&mut rig, 10)[1];
        assert_eq!(gains(&mut rig, 500)[1], stands);
        with_cue(&mut rig, "3", Action::StopCue);
        assert_eq!(gains(&mut rig, 500)[1], stands);
        start(&mut rig, "4");
        assert_eq!(heard(&mut rig, 50), [0.0, 0.0]);
        stands_still(&mut rig);

        start(&mut rig, "2");
        rig.run(first);
        let cue = id_of(&rig, "1");
        control(&mut rig, Control::Reset { cue, fade: 0.0 });
        assert_eq!((heard(&mut rig, 50), fading(&rig)), ([0.0, 0.0], vec![]));
    }
}

#[test]
fn the_next_item_of_a_playlist_starts_at_the_sends() {
    for gap in [0.0, 0.1] {
        let mut list = playlist("1", &["len1000.wav", "len1000.wav", "len60000.wav"], gap, false);
        *list.kind.busses_mut().unwrap() = vec![send("main", 0.0), send("foyer", -3.0)];
        let show =
            show_of(vec![list, to("2", 0.2, &[send("foyer", -20.0)])], &[("main", 0.0), ("foyer", 0.0)]);
        let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
        rig.act(Action::Go);
        rig.run(200);
        start(&mut rig, "2");
        assert_eq!(heard(&mut rig, 300), [0.0, -20.0]);
        let heard_on = rig.render(1000);
        let loudest = heard_on.chunks(4).map(|frame| frame[2]).fold(0.0, f32::max);
        assert!(loudest <= FILE * db_to_gain(-20.0) * 1.001, "from its first sample: {loudest}");
        assert_eq!(heard(&mut rig, 50), [0.0, -20.0]);
        // One edited meanwhile, if only in the gap, starts as the cue has it.
        rig.run(if gap > 0.0 { 550 } else { 100 });
        set_sends(&mut rig, 0, vec![send("main", 0.0), send("foyer", -9.0)]);
        rig.run(700);
        assert_eq!(heard(&mut rig, 50), [0.0, -9.0]);
    }
}

#[test]
fn an_edited_send_replaces_the_live_one_and_no_other() {
    let own = |foyer: f64| vec![send("main", 0.0), send("foyer", foyer)];
    let cues = || vec![out("2", 1.0), to("3", 1.0, &[send("main", -20.0)])];
    let half = || {
        let mut rig = with(cues());
        start(&mut rig, "2");
        start(&mut rig, "3");
        near(foyer(&mut rig, 500), 0.5);
        rig
    };
    // An edit of something else, or of the other send, leaves a fade its time.
    let mut rig = half();
    edit_show(&mut rig, |show| show.level_limits.max_db = 3.0);
    edit_sound(&mut rig, "1", |s| s.pan = 0.0);
    set_sends(&mut rig, 0, own(-10.0));
    assert_eq!(heard(&mut rig, 50)[1], -10.0);
    assert_eq!(fading(&rig), left("3", 0.45));
    near(gains(&mut rig, 50)[0], 1.0 - 0.9 * 0.6);
    assert_eq!(heard(&mut rig, 450), [-20.0, -10.0]);
    // A live level that stands is replaced as well, also by a slider being dragged.
    let mut dragged = rig.runner.show().cues[0].clone();
    *dragged.kind.busses_mut().unwrap() = vec![send("main", -1.0), send("foyer", -10.0)];
    assert!(rig.runner.live_edit(dragged));
    assert_eq!(heard(&mut rig, 50), [-1.0, -10.0]);

    // To just where the fade is going: at once.
    let mut rig = half();
    set_sends(&mut rig, 0, own(SILENCE_DB));
    assert_eq!(heard(&mut rig, 50)[1], OFF);
    // Removed, it is silent at once, and as the cue has it when it comes back.
    let mut rig = half();
    set_sends(&mut rig, 0, vec![send("main", 0.0)]);
    assert_eq!(heard(&mut rig, 50)[1], OFF);
    near(gains(&mut rig, 50)[0], 1.0 - 0.9 * 0.6);
    set_sends(&mut rig, 0, own(-2.0));
    assert_eq!(heard(&mut rig, 500), [-20.0, -2.0]);
    // Paused, it is let go.
    let mut rig = half();
    with_cue(&mut rig, "2", Action::PauseCue);
    set_sends(&mut rig, 0, own(-4.0));
    assert_eq!(heard(&mut rig, 50)[1], -4.0);
    with_cue(&mut rig, "2", Action::StopCue);
    assert_eq!(heard(&mut rig, 500)[1], -4.0);
    no_trouble(&mut rig);
}

/// What was live on a removed bus does not come to the main one, where the cue plays then.
#[test]
fn a_removed_bus_takes_its_live_send_along() {
    let cues = vec![on_busses("1", &[send("foyer", -3.0)]), to("2", 1.0, &[send("foyer", -30.0)])];
    let mut rig = rig_with(show_of(cues, &[("main", 0.0), ("foyer", 0.0)]), on_pairs(&[("foyer", 3)]), 4);
    start(&mut rig, "1");
    start(&mut rig, "2");
    rig.run(500);
    let undo = rig.runner.show().clone();
    edit_show(&mut rig, |show| show.busses.truncate(1));
    assert_eq!((heard(&mut rig, 100), fading(&rig)), ([-3.0, OFF], vec![]));
    rig.runner.set_show(undo);
    assert_eq!(heard(&mut rig, 100), [OFF, -3.0]);
    stands_still(&mut rig);
}

/// The slot of a removed bus is not given on while a deleted cue still fades out of it, and is right after.
#[test]
fn a_slot_is_kept_until_the_send_has_faded_out() {
    let names: Vec<String> = (1..64).map(|i| format!("b{i}")).collect();
    let mut busses = vec![("main", 0.0)];
    busses.extend(names.iter().map(|id| (id.as_str(), 0.0)));
    let cues = vec![
        on_busses("1", &[send("b5", 0.0)]),
        on_busses("2", &[send("new", 0.0)]),
        to("3", 1.0, &[send("b5", SILENCE_DB)]),
    ];
    let mut rig = rig_with(show_of(cues, &busses), on_pairs(&[("b5", 3), ("new", 5)]), 6);
    start(&mut rig, "1");
    start(&mut rig, "3");
    rig.run(200);
    edit_show(&mut rig, |show| {
        show.cues.remove(0);
        show.busses.retain(|bus| bus.id != "b5");
        show.busses.push(Bus::new("new", "New"));
    });
    start(&mut rig, "2");
    with_cue(&mut rig, "3", Action::PauseCue);
    let heard = rig.render(1000);
    near(heard[heard.len() - 4] / FILE, 0.8);
    with_cue(&mut rig, "3", Action::ResumeCue);
    let heard = rig.render(500);
    near(heard[heard.len() - 4] / FILE, 0.3);
    assert_eq!(heard[heard.len() - 2], 0.0);
    // Cue 1 plays on, silent.
    assert_eq!(levels(&mut rig, 400), [OFF, OFF, OFF, OFF, 0.0, 0.0]);
}

#[test]
fn a_target_on_its_way_to_a_stop_is_left_alone() {
    let mut rig = idle(vec![to("2", 1.0, &[send("foyer", -20.0)])]);
    let id = id_of(&rig, "1");
    edit_show(&mut rig, |show| {
        let CueKind::Volume(volume) = &mut show.cues[1].kind else { panic!() };
        volume.targets = Targets::Cues(vec![id]);
    });
    start(&mut rig, "1");
    rig.run(50);
    rig.runner.take_notices();
    control(&mut rig, Control::FadeCue { cue: id, time: 1.0 });
    start(&mut rig, "2");
    let [main, foyer] = gains(&mut rig, 300);
    assert_eq!((main, fading(&rig)), (foyer, vec![]));
    let notices = rig.runner.take_notices();
    let ignored = |n: &Notice| {
        matches!(n, Notice::FadingNoEffect { ignores: crate::notice::FadingIgnores::FadeToLevel, .. })
    };
    assert_eq!(notices.iter().filter(|n| ignored(n)).count(), 1, "{notices:?}");
}

#[test]
fn a_paused_target_has_it_at_once() {
    let next = with_follow(to("2", 5.0, &[send("foyer", -10.0)]), FollowWhen::End);
    let mut rig = with(vec![next, to("3", 0.0, &[send("main", -6.0)])]);
    with_cue(&mut rig, "1", Action::PauseCue);
    rig.run(50);
    start(&mut rig, "2");
    assert_eq!(fading(&rig), []);
    with_cue(&mut rig, "1", Action::ResumeCue);
    assert_eq!(heard(&mut rig, 50), [-6.0, -10.0]);
    stands_still(&mut rig);
}

/// "Nothing is heard" is not said of a cue whose silent send is faded in, or that fades out, by the same GO.
#[test]
fn a_chain_that_fades_a_send_is_heard() {
    let on_foyer = Targets::Bus { bus: "foyer".into() };
    let of = |own, action, level, secs| {
        let first = with_follow(on_busses("1", &[send("foyer", own)]), FollowWhen::Start);
        let second = moves("2", on_foyer.clone(), action, Some(secs), &[send("foyer", level)]);
        let show = show_of(vec![first, second], &[("main", 0.0), ("foyer", 0.0)]);
        let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
        rig.act(Action::Go);
        rig.run(50);
        unheard(&mut rig).len()
    };
    assert_eq!(of(SILENCE_DB, VolumeAction::FadeTo, 0.0, 1.0), 0);
    assert_eq!(of(SILENCE_DB, VolumeAction::FadeBy, 20.0, 1.0), 0);
    assert_eq!(of(0.0, VolumeAction::FadeTo, SILENCE_DB, 1.0), 0);
    assert_eq!(of(0.0, VolumeAction::FadeTo, SILENCE_DB, 0.0), 1);
    assert_eq!(of(SILENCE_DB, VolumeAction::FadeBy, 0.0, 1.0), 1);
}

/// The device stands still and the queue is full: what is done to the sends is made up for.
#[test]
fn a_full_queue_loses_no_fade_pause_or_stop_of_a_send() {
    let jam = |rig: &mut Rig| {
        for i in 0..3000 {
            with_cue(rig, "1", if i % 2 == 0 { Action::PauseCue } else { Action::ResumeCue });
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
    let mut rig = with(vec![out("2", 1.0), out("3", 1.0)]);
    jam(&mut rig);
    start(&mut rig, "2");
    assert_eq!(failed(&mut rig), 1, "said once");
    go_on(&mut rig);
    let moves = foyer(&mut rig, 200);
    assert!(moves < 0.85 && moves > 0.7, "{moves}");

    jam(&mut rig);
    with_cue(&mut rig, "2", Action::PauseCue);
    go_on(&mut rig);
    let stands = foyer(&mut rig, 10);
    assert!(stands > 0.6);
    assert_eq!(foyer(&mut rig, 300), stands);
    jam(&mut rig);
    with_cue(&mut rig, "2", Action::ResumeCue);
    go_on(&mut rig);
    assert!(foyer(&mut rig, 200) < stands - 0.15);

    jam(&mut rig);
    with_cue(&mut rig, "2", Action::StopCue);
    go_on(&mut rig);
    let stands = foyer(&mut rig, 10);
    assert!(stands > 0.2);
    stands_still(&mut rig);
    assert_eq!(foyer(&mut rig, 300), stands);

    // An edit after a fade that is still to be sent counts.
    jam(&mut rig);
    start(&mut rig, "3");
    set_sends(&mut rig, 0, vec![send("main", -2.0), send("foyer", -7.0)]);
    go_on(&mut rig);
    assert_eq!(heard(&mut rig, 100), [-2.0, -7.0]);
    stands_still(&mut rig);
}

/// Nobody took the engine's reports, so where the stopped send stands was lost: it is asked again.
#[test]
fn a_lost_answer_is_asked_for_again() {
    let mut rig = with(vec![out("2", 40.0)]);
    start(&mut rig, "2");
    let mut block = vec![0.0; 40];
    (0..2000).for_each(|_| rig.mixer.process(&mut block));
    rig.ms += 20_000;
    with_cue(&mut rig, "2", Action::StopCue);
    rig.mixer.process(&mut block);
    near(foyer(&mut rig, 10), 0.5);
    assert!(!rig.runner.sends_known(), "no answer yet");
    rig.run(1500);
    assert!(rig.runner.sends_known());
    stands_still(&mut rig);
    near(foyer(&mut rig, 10), 0.5);
}

/// A start at a time after the fade is over finds the send where it went.
#[test]
fn a_start_after_the_fade_has_the_send_where_it_went() {
    let first = with_follow(on_busses("1", &[send("main", 0.0), send("foyer", 0.0)]), FollowWhen::Start);
    let mut rig = idle(vec![to("2", 0.5, &[send("foyer", -10.0)]), by("3", 0.0, &[send("foyer", -5.0)])]);
    let id = id_of(&rig, "1");
    edit_show(&mut rig, |show| show.cues[0] = Cue { id, ..first });
    load_at(&mut rig, "1", 3.0, true);
    assert_eq!(heard(&mut rig, 50), [0.0, -10.0]);
    stands_still(&mut rig);
    start(&mut rig, "3");
    assert_eq!(heard(&mut rig, 50), [0.0, -15.0]);
}
