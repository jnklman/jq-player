//! Loads and starts at a time in the middle of fades of single sends: by the samples that come out.

use super::fades::{fading, idle, left, near, no_trouble, paused, start, with_cue};
use super::live::{control, failed, heard};
use super::sends::{all, foyer, gains, out, stands_still, to};
use super::*;

/// Cue 5 plays on the main bus and the foyer; `cues` follow 1 s after it started. Cue 1 stands before it, on both too.
fn list(cues: Vec<Cue>) -> Rig {
    let first = with_follow(
        on_busses("5", &[send("main", 0.0), send("foyer", 0.0)]),
        FollowWhen::After { secs: 1.0 },
    );
    let mut rig = idle(std::iter::once(first).chain(cues).collect());
    edit_show(&mut rig, |show| show.cues.iter_mut().for_each(|cue| cue.others = None));
    rig
}

/// Cue 5 whose foyer cue 6 fades out from 1 s to 2 s.
fn fade_out() -> Rig {
    list(vec![out("6", 1.0)])
}

fn on(number: &str, kind: CueKind) -> Cue {
    Cue { number: number.into(), ..Cue::new(kind) }
}

fn reset(number: &str, secs: f64) -> Cue {
    let mut cue = on(number, CueKind::control(ControlKind::Reset, all()));
    let CueKind::Reset(reset) = &mut cue.kind else { panic!() };
    reset.duration = secs;
    cue
}

/// The index of cue `number` in the list.
fn index(rig: &Rig, number: &str) -> usize {
    rig.runner.show().cues.iter().position(|cue| cue.number == number).unwrap()
}

/// Plays a load on, over the short blend of the resume.
fn go(rig: &mut Rig) {
    rig.act(Action::Go);
    rig.run(20);
}

#[test]
fn a_start_in_a_fade_goes_on_with_it() {
    for (secs, level) in [(0.5, 1.0), (1.4, 0.6), (2.5, 0.0)] {
        let mut rig = fade_out();
        let cue = Some(id_of(&rig, "5"));
        control(&mut rig, Control::StartAt { cue, secs });
        let first: Vec<f32> = rig.render(10)[..4].iter().map(|s| s / FILE).collect();
        assert_eq!(first[0], 1.0);
        near(first[2], level);
        if secs == 1.4 {
            assert_eq!(fading(&rig), left("6", 0.59));
            near(foyer(&mut rig, 290), 0.3);
        }
        rig.run(2000);
        assert_eq!((heard(&mut rig, 10), fading(&rig)), ([0.0, OFF], vec![]), "from {secs}");
        stands_still(&mut rig);
        no_trouble(&mut rig);
    }
}

#[test]
fn a_load_in_a_fade_goes_on_with_it_once_it_plays() {
    for (secs, level) in [(0.5, 1.0), (1.4, 0.6), (2.5, 0.0)] {
        let mut rig = fade_out();
        load_at(&mut rig, "5", secs, false);
        assert_eq!(gains(&mut rig, 700), [0.0, 0.0]);
        if secs == 1.4 {
            assert_eq!(fading(&rig), paused("6", 0.6));
        }
        go(&mut rig);
        near(foyer(&mut rig, 10), if secs == 1.4 { 0.57 } else { level });
        if secs == 1.4 {
            assert_eq!(fading(&rig), left("6", 0.57));
            near(foyer(&mut rig, 270), 0.3);
            // The cue has the send.
            with_cue(&mut rig, "6", Action::PauseCue);
            let stands = foyer(&mut rig, 20);
            assert_eq!(foyer(&mut rig, 300), stands);
            with_cue(&mut rig, "6", Action::ResumeCue);
        }
        rig.run(2000);
        assert_eq!((heard(&mut rig, 10), fading(&rig)), ([0.0, OFF], vec![]), "loaded at {secs}");
        stands_still(&mut rig);
        no_trouble(&mut rig);
    }
}

/// The rest of a curve, not the whole of it over the rest of the way.
#[test]
fn the_rest_of_a_fade_stays_on_its_curve() {
    let mut cue = out("6", 1.0);
    let CueKind::Volume(volume) = &mut cue.kind else { panic!() };
    volume.curve = FadeCurve::default();
    let mut way = jq_engine::Ramp::constant(1.0);
    way.start(0.0, 1000, crate::runner::curve_from(&volume.curve, Show::default().level_limits.min_db));
    way.skip(600);
    for start in [true, false] {
        let mut rig = list(vec![cue.clone()]);
        let id = Some(id_of(&rig, "5"));
        if start {
            control(&mut rig, Control::StartAt { cue: id, secs: 1.6 });
        } else {
            load_at(&mut rig, "5", 1.6, false);
            rig.act(Action::Go);
        }
        let mut way = way;
        for (i, frame) in rig.render(500).chunks(4).enumerate() {
            let want = way.tick();
            // (Heard in full after the blend of the resume.)
            if start || i > 30 {
                let got = frame[2] / FILE;
                assert!((got - want).abs() < 2e-3, "frame {i}: {got}, not {want}");
            }
        }
    }
}

/// What the cues on the way do to the fade of a send: a pause holds it, a resume lets it go on, a stop ends it.
#[test]
fn cues_on_the_way_pause_resume_and_stop_a_fade() {
    let play = |acts: &[&str], secs: f64, start: bool| {
        let fade = with_follow(out("6", 1.0), FollowWhen::After { secs: 0.3 });
        let targets = Targets::Cues(vec![fade.id]);
        let kind = |act: &str| match act {
            "stop" => CueKind::StartStop(StartStopCue::new(targets.clone(), StartStopAction::Stop)),
            "pause" => CueKind::Pause(PauseCue { targets: targets.clone(), action: PauseAction::Pause }),
            _ => CueKind::Pause(PauseCue { targets: targets.clone(), action: PauseAction::Resume }),
        };
        let acts = acts.iter().zip(["7", "8"]);
        let acts =
            acts.map(|(act, number)| with_follow(on(number, kind(act)), FollowWhen::After { secs: 0.5 }));
        let mut rig = list(std::iter::once(fade).chain(acts).collect());
        load_at(&mut rig, "5", secs, start);
        rig
    };
    for start in [true, false] {
        // Stopped at 1.3 s.
        let mut rig = play(&["stop"], 1.6, start);
        assert!(fading(&rig).is_empty());
        if !start {
            go(&mut rig);
        }
        near(foyer(&mut rig, 10), 0.7);
        near(foyer(&mut rig, 1000), 0.7);
        stands_still(&mut rig);

        // Paused then; a GO on a load resumes all it holds.
        let mut rig = play(&["pause"], 1.6, start);
        assert_eq!(fading(&rig), paused("6", 0.7));
        if start {
            near(foyer(&mut rig, 500), 0.7);
            stands_still(&mut rig);
            with_cue(&mut rig, "6", Action::ResumeCue);
        } else {
            rig.act(Action::Go);
        }
        near(foyer(&mut rig, 200), 0.5);
        assert_eq!(fading(&rig), left("6", 0.5));

        // Resumed at 1.8 s.
        let mut rig = play(&["pause", "resume"], 2.0, start);
        if !start {
            rig.act(Action::Go);
        }
        near(foyer(&mut rig, 100), if start { 0.38 } else { 0.4 });
        rig.run(500);
        assert_eq!(heard(&mut rig, 10)[1], OFF);
        no_trouble(&mut rig);
    }
}

/// The voice of a load plays on while its volume cue stays paused: the send stands where the load has it.
#[test]
fn a_send_of_a_load_stands_until_its_cue_goes_on() {
    let mut rig = fade_out();
    load_at(&mut rig, "5", 1.4, false);
    with_cue(&mut rig, "5", Action::ResumeCue);
    near(foyer(&mut rig, 500), 0.6);
    stands_still(&mut rig);
    assert_eq!(fading(&rig), paused("6", 0.6));
    with_cue(&mut rig, "6", Action::ResumeCue);
    near(foyer(&mut rig, 300), 0.3);
    assert_eq!(fading(&rig), left("6", 0.3));
}

#[test]
fn a_fade_stopped_or_taken_over_while_loaded_leaves_the_send_there() {
    let mut rig = fade_out();
    load_at(&mut rig, "5", 1.4, false);
    with_cue(&mut rig, "6", Action::StopCue);
    // Also with an edit before the engine told where it stands.
    edit_show(&mut rig, |show| show.level_limits.max_db = 5.0);
    rig.run(50);
    assert!(rig.runner.sends_known());
    go(&mut rig);
    near(foyer(&mut rig, 10), 0.6);
    near(foyer(&mut rig, 1000), 0.6);
    stands_still(&mut rig);

    let mut rig = list(vec![out("6", 1.0), to("8", 1.0, &[send("foyer", -6.0)])]);
    load_at(&mut rig, "5", 1.4, false);
    start(&mut rig, "8");
    rig.run(10);
    assert_eq!(fading(&rig), [], "the older has nothing left, and the newer was done at once");
    with_cue(&mut rig, "5", Action::ResumeCue);
    assert_eq!(heard(&mut rig, 50), [0.0, -6.0]);
    stands_still(&mut rig);
}

#[test]
fn an_edit_while_loaded_moves_only_the_send_it_is_about() {
    let loaded = || {
        let mut rig = fade_out();
        load_at(&mut rig, "5", 1.4, false);
        rig
    };
    let edit = |rig: &mut Rig, sends: Vec<BusSend>| {
        let index = index(rig, "5");
        set_sends(rig, index, sends);
        rig.run(50);
    };
    // Of the other send, of the show's maximum, of a bus: the fade is as it was.
    let mut rig = loaded();
    edit(&mut rig, vec![send("main", -6.0), send("foyer", 0.0)]);
    edit_show(&mut rig, |show| show.level_limits.max_db = 3.0);
    edit_show(&mut rig, |show| show.busses.insert(1, Bus::new("side", "Side")));
    edit(&mut rig, vec![send("main", -6.0), send("side", 0.0), send("foyer", 0.0)]);
    assert_eq!(fading(&rig), paused("6", 0.6));
    go(&mut rig);
    let [main, foyer_now] = gains(&mut rig, 30);
    // (The new bus plays on the main one's channels.)
    assert!(main > db_to_gain(-6.0) - 0.01);
    near(foyer_now, 0.55);
    near(foyer(&mut rig, 250), 0.3);
    assert_eq!(heard(&mut rig, 400)[1], OFF);

    // Of the send itself, also to just where the fade goes.
    for level in [-10.0, SILENCE_DB] {
        let mut rig = loaded();
        edit(&mut rig, vec![send("main", 0.0), send("foyer", level)]);
        go(&mut rig);
        let want = if level == SILENCE_DB { OFF } else { level };
        assert_eq!((heard(&mut rig, 10), fading(&rig)), ([0.0, want], vec![]));
        assert_eq!(heard(&mut rig, 700), [0.0, want]);
        stands_still(&mut rig);
    }

    // Removed, and as the cue has it when it comes back.
    let mut rig = loaded();
    edit(&mut rig, vec![send("main", 0.0)]);
    go(&mut rig);
    assert_eq!(heard(&mut rig, 10), [0.0, OFF]);
    edit(&mut rig, vec![send("main", 0.0), send("foyer", -2.0)]);
    assert_eq!(heard(&mut rig, 700), [0.0, -2.0]);

    // Its bus is gone, and another gets the slot.
    let mut rig = loaded();
    edit_show(&mut rig, |show| show.busses.retain(|bus| bus.id != "foyer"));
    rig.run(50);
    edit_show(&mut rig, |show| show.busses.push(Bus::new("side", "Side")));
    route(&mut rig, |settings| settings.set_pair("side", 3));
    rig.run(50);
    go(&mut rig);
    assert_eq!((heard(&mut rig, 10), fading(&rig)), ([0.0, OFF], vec![]));
    assert_eq!(heard(&mut rig, 700), [0.0, OFF]);
    no_trouble(&mut rig);
}

/// The next item a fast-forward comes to starts at the sends, also while the fade was still under way.
#[test]
fn a_playlist_carries_a_send_over_on_the_way() {
    let play = |secs: f64, start: bool| {
        let mut items = playlist("5", &["len1000.wav", "len1000.wav", "len60000.wav"], 0.1, false);
        *items.kind.busses_mut().unwrap() = vec![send("main", 0.0), send("foyer", 0.0)];
        let items = with_follow(items, FollowWhen::After { secs: 0.5 });
        let mut rig = idle(vec![items, to("6", 1.0, &[send("foyer", -20.0)])]);
        know_lengths(&mut rig, &["len1000.wav", "len60000.wav"]);
        load_at(&mut rig, "5", secs, start);
        if !start {
            go(&mut rig);
        }
        rig
    };
    for start in [true, false] {
        // In the first item, half through the fade.
        let mut rig = play(0.9, start);
        near(foyer(&mut rig, 10), 1.0 - 0.9 * 0.43);
        // In the second and the third the send is where the fade was going.
        rig.run(200);
        assert_eq!(heard(&mut rig, 50), [0.0, -20.0]);
        for secs in [1.3, 3.0] {
            let mut rig = play(secs, start);
            assert_eq!((heard(&mut rig, 10), fading(&rig)), ([0.0, -20.0], vec![]), "at {secs}");
            stands_still(&mut rig);
        }
    }
}

/// Whole passes of a repeating list are jumped over with a send that was moved in the first.
#[test]
fn a_jump_over_a_playlists_passes_keeps_the_send() {
    let mut items = playlist("5", &["len1000.wav"], 0.0, true);
    *items.kind.busses_mut().unwrap() = vec![send("main", 0.0), send("foyer", 0.0)];
    let items = with_follow(items, FollowWhen::After { secs: 0.5 });
    let mut rig = idle(vec![items, to("6", 0.2, &[send("foyer", -20.0)]), out("7", 1.0)]);
    know_lengths(&mut rig, &["len1000.wav"]);
    load_at(&mut rig, "5", 5000.3, false);
    go(&mut rig);
    assert_eq!(heard(&mut rig, 10), [0.0, -20.0]);
    start(&mut rig, "7");
    near(foyer(&mut rig, 200), 0.08);
    no_trouble(&mut rig);
}

/// The cues on the way do to the sends of a cue that ran already what they would have done by now.
#[test]
fn a_start_acts_on_the_sends_of_the_cues_that_run_already() {
    let running = |cues: Vec<Cue>, secs: f64| {
        let mut rig = list(cues);
        // Cue 5 plays on the main bus alone, so the foyer is cue 1's.
        edit_show(&mut rig, |show| show.cues[1].kind.busses_mut().unwrap().truncate(1));
        start(&mut rig, "1");
        assert_eq!(heard(&mut rig, 50), [0.0, 0.0]);
        load_at(&mut rig, "5", secs, true);
        rig
    };
    // Over by now: at once. Part-way: for the rest of its time.
    let mut rig = running(vec![to("6", 1.0, &[send("foyer", -20.0)])], 2.5);
    assert_eq!(heard(&mut rig, 20)[1], -20.0);
    stands_still(&mut rig);
    let mut rig = running(vec![out("6", 1.0)], 1.6);
    near(foyer(&mut rig, 180), 0.5);
    assert_eq!(fading(&rig), left("6", 0.2));
    with_cue(&mut rig, "6", Action::PauseCue);
    let stands = foyer(&mut rig, 20);
    assert_eq!(foyer(&mut rig, 300), stands);
    with_cue(&mut rig, "6", Action::ResumeCue);
    assert_eq!(heard(&mut rig, 250)[1], OFF);
    // A reset brings back what the cue before it moved.
    let faded = with_follow(to("6", 0.0, &[send("foyer", -20.0)]), FollowWhen::After { secs: 0.5 });
    let mut rig = running(vec![faded, reset("7", 0.4)], 3.0);
    assert_eq!(heard(&mut rig, 50)[1], 0.0);
    stands_still(&mut rig);
    no_trouble(&mut rig);
}

/// What the full queue had no room for still reaches the running cue when a fast-forward comes in between.
#[test]
fn a_fast_forward_leaves_what_is_still_to_be_sent_alone() {
    for begin in [true, false] {
        let mut rig = list(vec![out("6", 1.0), out("9", 1.0)]);
        start(&mut rig, "1");
        rig.run(50);
        for i in 0..3000 {
            with_cue(&mut rig, "1", if i % 2 == 0 { Action::PauseCue } else { Action::ResumeCue });
        }
        rig.runner.take_notices();
        start(&mut rig, "9");
        assert_eq!(failed(&mut rig), 1);
        // The device takes what is in the queue; nothing was made up for yet.
        rig.mixer.process(&mut [0.0; 4]);
        with_cue(&mut rig, "1", Action::PauseCue);
        with_cue(&mut rig, "1", Action::ResumeCue);
        let cue = Some(id_of(&rig, "5"));
        let secs = 1.4;
        control(&mut rig, if begin { Control::StartAt { cue, secs } } else { Control::LoadAt { cue, secs } });
        if begin {
            // Cue 6 takes the send of cue 1 over, for the 0.6 s it has left; both cues fade alike.
            near(foyer(&mut rig, 300), 0.5 + 0.3);
            assert_eq!(heard(&mut rig, 400)[1], OFF);
        } else {
            near(foyer(&mut rig, 300), 0.7);
            go(&mut rig);
            near(foyer(&mut rig, 180), 0.5 + 0.4);
            assert_eq!(heard(&mut rig, 600)[1], OFF);
        }
        no_trouble(&mut rig);
    }
}
