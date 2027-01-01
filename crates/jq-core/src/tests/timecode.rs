//! Timecode of cues: which address is sent when, and of which cue. How it is written on the line is tested in jq-engine.

use ltc::read;

use super::*;

#[path = "../../../jq-engine/src/tests/timecode/ltc.rs"]
#[expect(dead_code, reason = "the engine's tests read more of it")]
mod ltc;

/// A sound cue with timecode from 01:00:00:00.
pub(super) fn with_timecode(cue: Cue, on_pass: OnPass) -> Cue {
    with_sound(cue, |sound| sound.timecode = Some(SoundTimecode { on_pass, ..SoundTimecode::default() }))
}

pub(super) fn timecode_cue(number: &str, start: &str, duration: Option<f64>) -> Cue {
    control(number, CueKind::Timecode(TimecodeCue { start: start.parse().unwrap(), duration }))
}

/// Of which cue the timecode is that is sent, and the seconds (of the show's rate) since 00:00:00:00.
pub(super) fn sent(rig: &Rig) -> Option<(String, f64)> {
    let now = rig.runner.timecode(rig.now())?;
    assert!(now.sends);
    let number = now.cue.map_or("test".into(), |id| rig.runner.show().cue(id).unwrap().number.clone());
    Some((number, now.frame / rig.runner.show().timecode_rate.per_second()))
}

const HOUR: f64 = 3600.0;

#[track_caller]
fn sends(rig: &Rig, number: &str, secs: f64) {
    let (cue, now) = sent(rig).expect("something is sent");
    assert_eq!(cue, number);
    assert!((now - secs).abs() < 0.03, "{now}, not {secs}");
}

/// `show` with timecode of some of its sounds and two cues that send nothing else, also among the targets of others.
pub(super) fn sprinkled(mut show: Show, seed: u64) -> Show {
    let mut rng = fastrand::Rng::with_seed(seed ^ 0x5eed);
    let mut sprinkle = |cue: &mut Cue| {
        let on_pass = if rng.bool() { OnPass::RunOn } else { OnPass::JumpBack };
        match &mut cue.kind {
            CueKind::Sound(sound) if rng.u8(0..3) == 0 => {
                sound.timecode = Some(SoundTimecode { on_pass, ..SoundTimecode::default() });
            }
            CueKind::Wait(_) if rng.bool() => {
                let duration = rng.bool().then(|| f64::from(rng.u8(10..200)) / 100.0);
                let start = if rng.bool() { "time_of_day" } else { "10:00:00:00" };
                cue.kind = timecode_cue("", start, duration).kind;
            }
            _ => {}
        }
    };
    show.change_roots(|cue| cue.visit_mut(&mut sprinkle));
    for (number, start, duration) in [("tc1", "23:59:59:00", Some(1.5)), ("tc2", "time_of_day", None)] {
        show.cues.push(timecode_cue(number, start, duration));
    }
    show.timecode_rate = FrameRate::ALL[(seed % 8) as usize];
    show
}

/// A pretended clock that shows `time` of the day at the start of the test.
pub(super) fn clock(rig: &mut Rig, time: f64) {
    rig.runner.pretend_time(rig.t0, time, 0.0);
}

#[test]
fn a_sound_cue_sends_the_place_it_is_at() {
    let cue = with_speed(sound("1", "len9000.wav"), 100.0, false, 0.0);
    let cue = with_sound(with_timecode(cue, OnPass::JumpBack), |sound| {
        sound.start = 2.0;
    });
    let mut rig = Rig::new(vec![cue]);
    assert_eq!(sent(&rig), None);
    go_on(&mut rig, "1");
    rig.run(500);
    sends(&rig, "1", HOUR + 0.5);
    let cue = id_of(&rig, "1");
    // With its speed.
    let now = rig.now();
    let to = Control::Rate { cue, rate: Some(125.0), transpose: None, relative: false, fade: 0.0 };
    rig.runner.control(to, now);
    rig.run(500);
    sends(&rig, "1", HOUR + 1.125);
    rig.act(Action::PauseCue(cue));
    rig.run(300);
    let (_, stands) = sent(&rig).unwrap();
    rig.run(300);
    sends(&rig, "1", stands);
    assert_eq!(rig.runner.timecode(rig.now()).unwrap().per_sec, 0.0);
    rig.act(Action::ResumeCue(cue));
    rig.run(100);
    let now = rig.now();
    rig.runner.control(Control::Position { cue, to: PositionTo::Absolute { secs: 5.0 } }, now);
    // (It stands at the new place until the jump is heard, for 50 ms.)
    rig.run(450);
    sends(&rig, "1", HOUR + 3.5);
    rig.act(Action::StopAll);
    rig.run(50);
    assert_eq!(sent(&rig), None);
}

#[test]
fn a_loop_jumps_back_or_runs_on() {
    for (on_pass, after) in [(OnPass::JumpBack, 0.5), (OnPass::RunOn, 2.5)] {
        let mut rig = Rig::new(vec![with_timecode(counted("1", 5), on_pass)]);
        go_on(&mut rig, "1");
        rig.run(2500);
        sends(&rig, "1", HOUR + after);
        // Loaded at a time, the passes before that count as played.
        rig.act(Action::StopAll);
        rig.run(50);
        know_lengths(&mut rig, &["len1000.wav"]);
        load_at(&mut rig, "1", 2.5, false);
        rig.runner.finish_loading();
        rig.run(20);
        assert_eq!(sent(&rig), None, "it does not play yet");
        rig.act(Action::Go);
        rig.run(20);
        sends(&rig, "1", HOUR + after + 0.02);
    }
}

/// The one started last sends; what it has taken over goes on beneath it.
#[test]
fn the_last_to_start_sends_until_it_is_over() {
    let first = with_timecode(sound("1", "len9000.wav"), OnPass::JumpBack);
    let mut rig =
        Rig::new(vec![first, timecode_cue("2", "10:00:00:00", Some(1.0)), sound("3", "len500.wav")]);
    go_on(&mut rig, "1");
    rig.run(1000);
    go_on(&mut rig, "2");
    rig.run(500);
    sends(&rig, "2", 10.0 * HOUR + 0.5);
    let of = |rig: &Rig, number: &str| active_state(rig, number).unwrap().timecode.unwrap();
    assert!(!of(&rig, "1").sends && of(&rig, "2").sends);
    // Without timecode it takes nothing over.
    go_on(&mut rig, "3");
    rig.run(200);
    sends(&rig, "2", 10.0 * HOUR + 0.7);
    // Paused it keeps it.
    rig.act(Action::PauseCue(id_of(&rig, "2")));
    rig.run(1000);
    sends(&rig, "2", 10.0 * HOUR + 0.7);
    rig.act(Action::ResumeAll);
    rig.run(400);
    sends(&rig, "1", HOUR + 3.1);
    assert_eq!(rig.active(), ["1"]);
}

/// It has no level, and ends with a fade only once that is over.
#[test]
fn a_timecode_cue_is_stopped_as_others_are() {
    let mut out = fade("3", Targets::All(AllKeyword::All), VolumeAction::FadeOut, Some(0.5));
    out.follow = Follow::default();
    let level = fade("2", Targets::All(AllKeyword::All), VolumeAction::FadeTo, Some(0.5));
    let mut rig = Rig::new(vec![timecode_cue("1", "00:00:00:00", None), level, out]);
    go_on(&mut rig, "1");
    rig.run(300);
    let state = active_state(&rig, "1").unwrap();
    assert!(state.remaining.is_none() && state.timecode.is_some(), "{state:?}");
    go_on(&mut rig, "2");
    rig.run(1000);
    assert_eq!(level_of(&rig, "1"), 0.0);
    go_on(&mut rig, "3");
    rig.run(400);
    sends(&rig, "1", 1.7);
    rig.run(200);
    assert_eq!((sent(&rig), rig.active()), (None, vec![]));
}

#[test]
fn a_timecode_cue_has_follow_points() {
    let first = with_follow(timecode_cue("1", "02:00:00:00", Some(1.0)), FollowWhen::BeforeEnd { secs: 0.3 });
    let mut rig = Rig::new(vec![first, sound("2", "len1000.wav")]);
    go_on(&mut rig, "1");
    rig.run(650);
    assert!((remaining(&rig).unwrap() - 0.35).abs() < 0.03);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(rig.active(), ["1", "2"]);
    rig.run(300);
    assert_eq!(rig.active(), ["2"]);
    // Loaded part-way.
    rig.act(Action::StopAll);
    load_at(&mut rig, "1", 0.5, true);
    rig.run(100);
    sends(&rig, "1", 2.0 * HOUR + 0.6);
}

#[test]
fn the_time_of_day_is_sent() {
    let noon = 12.0 * HOUR;
    let mut rig = Rig::new(vec![timecode_cue("1", "time_of_day", Some(5.0))]);
    clock(&mut rig, noon);
    rig.run(1000);
    go_on(&mut rig, "1");
    rig.run(500);
    sends(&rig, "1", noon + 1.5);
    // It goes on at the time of then.
    rig.act(Action::PauseAll);
    rig.run(1000);
    sends(&rig, "1", noon + 1.5);
    rig.act(Action::ResumeAll);
    rig.run(500);
    sends(&rig, "1", noon + 3.0);
    // An hour more in summer: what runs keeps to what it has begun with, what starts goes by the new one.
    rig.runner.pretend_time(rig.t0, noon, HOUR);
    rig.run(1500);
    sends(&rig, "1", noon + 4.5);
    rig.act(Action::StopAll);
    rig.run(50);
    // A load changes only how much is left.
    load_at(&mut rig, "1", 4.0, true);
    rig.run(480);
    sends(&rig, "1", noon + HOUR + f64::from(rig.ms as u32) / 1000.0);
    rig.run(600);
    assert_eq!(sent(&rig), None);
}

/// Counted slower than the time passes, it starts at the time and falls behind.
#[test]
fn a_rate_that_drifts_starts_at_the_time() {
    let show = Show {
        cues: vec![timecode_cue("1", "time_of_day", None)],
        timecode_rate: FrameRate::F23_976,
        ..Show::default()
    };
    let mut rig = Rig::with(show, EngineConfig::new(RATE, 2));
    clock(&mut rig, 12.0 * HOUR);
    go_on(&mut rig, "1");
    rig.run(100);
    let frame = |rig: &Rig| rig.runner.timecode(rig.now()).unwrap().frame;
    let first = frame(&rig);
    assert!((first - 24.0 * 12.0 * HOUR - 2.4).abs() < 1.0, "{first}");
    rig.run(60_000);
    let gone = frame(&rig) - first;
    assert!((gone - 60.0 * 24.0 / 1.001).abs() < 0.1, "{gone}");
}

/// Edits reach what runs, which keeps its place.
#[test]
fn edits_are_followed() {
    let mut rig = Rig::new(vec![sound("1", "len9000.wav"), timecode_cue("2", "10:00:00:00", None)]);
    go_on(&mut rig, "1");
    rig.run(500);
    edit_sound(&mut rig, "1", |sound| sound.timecode = Some(SoundTimecode::default()));
    rig.run(100);
    sends(&rig, "1", HOUR + 0.6);
    edit_sound(&mut rig, "1", |sound| {
        sound.timecode.as_mut().unwrap().start = "03:00:00:00".parse().unwrap()
    });
    rig.run(100);
    sends(&rig, "1", 3.0 * HOUR + 0.7);
    edit_sound(&mut rig, "1", |sound| sound.timecode = None);
    rig.run(100);
    assert_eq!(sent(&rig), None);
    // The time of day instead of an address, and back.
    clock(&mut rig, 5.0 * HOUR);
    go_on(&mut rig, "2");
    rig.run(200);
    for (start, secs) in [("time_of_day", 5.0 * HOUR + 1.2), ("20:00:00:00", 20.0 * HOUR + 0.6)] {
        let mut show = rig.runner.show().clone();
        show.cues[1].kind = timecode_cue("2", start, None).kind;
        rig.runner.set_show(show);
        rig.run(200);
        sends(&rig, "2", secs);
    }
    // At another rate the address is that of the same place.
    let mut show = rig.runner.show().clone();
    show.timecode_rate = FrameRate::F30;
    rig.runner.set_show(show);
    rig.run(200);
    sends(&rig, "2", 20.0 * HOUR + 0.8);
}

#[test]
fn a_fade_in_group_and_all_stops_reach_it() {
    let inside = vec![timecode_cue("1.1", "01:00:00:00", None), sound("1.2", "len9000.wav")];
    for (stop, ms) in [(Action::StopAll, 50), (Action::Panic, 2500), (Action::FadeAll, 5500)] {
        let mut rig = Rig::new(vec![group_of("1", GroupMode::All, inside.clone())]);
        go_on(&mut rig, "1");
        rig.run(200);
        sends(&rig, "1.1", HOUR + 0.2);
        rig.act(stop);
        rig.run(ms);
        assert!(rig.runner.is_quiet() && sent(&rig).is_none(), "{stop:?}");
        assert_eq!(rig.mixer.active_voices(), 0);
    }
}

/// An oops brings back what the GO has taken the timecode from, with the passes it has run through.
#[test]
fn an_oops_gives_the_timecode_back() {
    let looped = with_timecode(counted("1", 5), OnPass::RunOn);
    let id = looped.id;
    let stop = stop_cue("2", Targets::Cues(vec![id]));
    let mut rig = Rig::new(vec![looped, stop, timecode_cue("3", "10:00:00:00", None)]);
    rig.runner.set_settings(LocalSettings { panic_fade: 0.2, ..rig.runner.settings().clone() });
    go_on(&mut rig, "1");
    rig.run(2500);
    go_on(&mut rig, "2");
    rig.run(200);
    assert_eq!(sent(&rig), None);
    rig.act(Action::Oops);
    rig.run(300);
    sends(&rig, "1", HOUR + 2.8);
    go_on(&mut rig, "3");
    rig.run(100);
    sends(&rig, "3", 10.0 * HOUR + 0.1);
    rig.act(Action::Oops);
    rig.run(300);
    sends(&rig, "1", HOUR + 3.2);
}

#[test]
fn the_test_signal_gives_way_to_cues() {
    let out = LtcOut { channel: Some(2), ..LtcOut::default() };
    let mut rig = Rig::new(vec![timecode_cue("1", "10:00:00:00", None)]);
    let test = |rig: &mut Rig, out| {
        let now = rig.now();
        rig.runner.test_timecode(out, now);
    };
    test(&mut rig, Some(out));
    rig.run(500);
    assert!(rig.runner.tests_timecode() && !rig.runner.is_quiet());
    sends(&rig, "test", HOUR + 0.5);
    // (Another output is tried meanwhile.)
    test(&mut rig, Some(LtcOut { level_db: -6.0, ..out }));
    rig.run(500);
    sends(&rig, "test", HOUR + 1.0);
    go_on(&mut rig, "1");
    rig.run(100);
    sends(&rig, "1", 10.0 * HOUR + 0.1);
    assert!(!rig.runner.tests_timecode());
    test(&mut rig, Some(out));
    assert!(!rig.runner.tests_timecode(), "a cue sends");
    for stop in [Action::StopAll, Action::FadeAll, Action::Panic] {
        rig.act(Action::StopAll);
        rig.run(50);
        test(&mut rig, Some(out));
        rig.run(100);
        rig.act(stop);
        rig.run(50);
        assert!(!rig.runner.tests_timecode() && rig.runner.is_quiet(), "{stop:?}");
    }
    test(&mut rig, Some(out));
    test(&mut rig, None);
    rig.run(50);
    assert!(!rig.runner.tests_timecode() && rig.mixer.active_voices() == 0);
}

/// What the state says is what is on the line: a run through loops, the time of day, a takeover and its end.
#[test]
fn the_line_has_what_is_shown() {
    const HZ: u32 = 48_000;
    let looped = with_timecode(
        with_sound(sound("1", "len96000.wav"), |sound| sound.loop_mode = Repeat::Forever),
        OnPass::RunOn,
    );
    let cues = vec![looped, timecode_cue("2", "time_of_day", Some(3.0))];
    let mut rig = Rig::with(Show { cues, ..Show::default() }, EngineConfig::new(HZ, 4));
    let mut settings = rig.runner.settings().clone();
    settings.ltc = LtcOut { channel: Some(3), level_db: -12.0 };
    rig.runner.set_settings(settings);
    clock(&mut rig, 12.0 * HOUR);
    let mut line = Vec::new();
    // What is said of it at each tick.
    let mut shown = Vec::new();
    for tick in 0..900 {
        match tick {
            10 => go_on(&mut rig, "1"),
            500 => go_on(&mut rig, "2"),
            _ => {}
        }
        let mut out = vec![0.0; 480 * 4];
        rig.mixer.process(&mut out);
        line.extend(out.iter().skip(2).step_by(4));
        rig.ms += 10;
        let now = rig.now();
        rig.runner.tick(now);
        shown.push(rig.runner.timecode(now).filter(|now| now.per_sec > 0.0));
    }
    let words = read(&line, f64::from(HZ) / 25.0 / 80.0);
    assert!(words.len() > 210, "{}", words.len());
    for word in &words {
        // At the next tick after the word has begun.
        let tick = (word.from / 480.0).ceil() as usize;
        let Some(Some(now)) = tick.checked_sub(1).and_then(|tick| shown.get(tick)) else { continue };
        let since = (tick as f64 * 480.0 - word.from) / f64::from(HZ) * 25.0;
        let frame = FrameRate::F25.frame_of(word.address) as f64;
        // (Just at a start or an end the two are a block apart.)
        let changes = [10, 500, 800].iter().any(|at| tick.abs_diff(*at) < 6);
        assert!(
            changes || (now.frame - since - frame).abs() < 0.3,
            "{tick}: {frame}, not {}",
            now.frame - since
        );
    }
    let noons = words.iter().filter(|word| word.address.hours() == 12).count();
    assert!((70..=75).contains(&noons), "{noons}");
}

/// The channel is nobody else's, and the setting is one of the show.
#[test]
fn a_channel_with_ltc_has_nothing_else() {
    let mut rig = Rig::new(vec![sound("1", "len9000.wav")]);
    let mut settings = rig.runner.settings().clone();
    settings.ltc.channel = Some(2);
    rig.runner.set_settings(settings);
    go_on(&mut rig, "1");
    rig.run(500);
    assert_eq!(frame(&mut rig), [0.5, 0.0]);
    let mut settings = rig.runner.settings().clone();
    settings.ltc.channel = None;
    rig.runner.set_settings(settings);
    rig.run(500);
    assert_eq!(frame(&mut rig), [0.5, 0.5]);
}

/// What a fast-forward passes sends nothing, and of two that run after it the later one sends.
#[test]
fn a_load_leaves_the_order_as_played() {
    let first = with_follow(timecode_cue("1", "01:00:00:00", Some(9.0)), FollowWhen::After { secs: 1.0 });
    let second = with_follow(timecode_cue("2", "02:00:00:00", Some(1.0)), FollowWhen::Start);
    let third = with_timecode(sound("3", "len9000.wav"), OnPass::JumpBack);
    for (at, number, secs) in [(1.5, "3", HOUR + 0.5), (0.5, "1", HOUR + 0.5)] {
        let mut rig = Rig::new(vec![first.clone(), second.clone(), third.clone()]);
        know_lengths(&mut rig, &["len9000.wav"]);
        load_at(&mut rig, "1", at, false);
        assert_eq!(sent(&rig), None);
        rig.act(Action::Go);
        rig.run(10);
        sends(&rig, number, secs);
    }
}

/// Once it plays, a load is a cue as any other, which keeps its turn while it is paused.
#[test]
fn a_load_that_was_resumed_sends_while_it_is_paused() {
    let mut rig = Rig::new(vec![timecode_cue("1", "01:00:00:00", Some(9.0))]);
    load_at(&mut rig, "1", 1.0, false);
    assert_eq!(sent(&rig), None);
    rig.act(Action::ResumeAll);
    rig.run(500);
    rig.act(Action::PauseAll);
    rig.run(500);
    sends(&rig, "1", HOUR + 1.5);
}
