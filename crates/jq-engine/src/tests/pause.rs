//! Pausing and resuming, and what is changed while a voice stands still.

use super::*;

#[test]
fn pause_blends_out_holds_the_position_and_resume_plays_on() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(ramp_buffer(100))).unwrap();
    assert_eq!(played_frames(&mut mix, 5), [0, 1, 2, 3, 4]);
    ctl.pause(id).unwrap();
    // PAUSE_FADE is 10 frames at 1 kHz: frame 5 at full level, then down.
    let blend = left(&mut mix, 10);
    assert!(
        close(blend[0], 0.005) && close(blend[1], 0.006 * 0.9) && close(blend[9], 0.014 * 0.1),
        "{blend:?}"
    );
    assert!(left(&mut mix, 50).iter().all(|&s| s == 0.0));
    assert!(left(&mut mix, 50).iter().all(|&s| s == 0.0));
    assert_eq!(mix.active_voices(), 1);
    ctl.resume(id).unwrap();
    let resumed = played_frames(&mut mix, 20);
    assert_eq!(resumed[10..], [25, 26, 27, 28, 29, 30, 31, 32, 33, 34]);
}

#[test]
fn a_voice_started_paused_is_silent_from_its_first_frame_until_resumed() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(100));
    (p.start, p.paused) = (20, true);
    let id = ctl.play(p).unwrap();
    assert!(left(&mut mix, 30).iter().all(|&s| s == 0.0), "no pause blend");
    assert_eq!(mix.active_voices(), 1);
    ctl.resume(id).unwrap();
    // Blends in over PAUSE_FADE (10 frames) from its start.
    let resumed = left(&mut mix, 15);
    assert!(close(resumed[0], 0.0) && close(resumed[5], 0.025 * 0.5), "{resumed:?}");
    assert!(close(resumed[14], 0.034), "{resumed:?}");
}

/// Though nothing of it is read yet.
#[test]
fn a_voice_started_paused_in_its_fade_in_tells_the_level_there() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 2) });
    let mut p = VoiceParams::new(ramp_buffer(1000));
    (p.start, p.paused, p.fade_in_frames) = (25, true, 100);
    ctl.play(p).unwrap();
    left(&mut mix, 30);
    let told = ctl.poll_events().find_map(|event| match event {
        Event::Position { frame, gain, .. } => Some((frame, gain)),
        _ => None,
    });
    assert!(matches!(told, Some((25, gain)) if close(gain, 0.25)), "{told:?}");
}

#[test]
fn a_voice_started_paused_stops_at_once() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(100));
    p.paused = true;
    let id = ctl.play(p).unwrap();
    left(&mut mix, 5);
    ctl.stop(id).unwrap();
    left(&mut mix, 1);
    assert_eq!(mix.active_voices(), 0);
}

#[test]
fn pause_keeps_the_position_and_the_reported_level() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 2) });
    let id = ctl.play(VoiceParams::new(ramp_buffer(1000))).unwrap();
    played_frames(&mut mix, 5);
    ctl.pause(id).unwrap();
    played_frames(&mut mix, 30);
    ctl.poll_events().for_each(drop);
    played_frames(&mut mix, 30);
    let pos = ctl.poll_events().find_map(|e| match e {
        Event::Position { frame, gain, .. } => Some((frame, gain)),
        _ => None,
    });
    assert_eq!(pos, Some((15, 1.0)));
}

#[test]
fn resume_during_the_pause_blend_turns_it_around() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(100, 1.0))).unwrap();
    ctl.pause(id).unwrap();
    let down = left(&mut mix, 4);
    assert!(close(down[3], 0.7), "{down:?}");
    ctl.resume(id).unwrap();
    let up = left(&mut mix, 6);
    assert!(close(up[0], 0.6) && up.windows(2).all(|w| w[1] >= w[0]), "{up:?}");
    left(&mut mix, 4);
    assert!(close(left(&mut mix, 1)[0], 1.0));
}

#[test]
fn pause_freezes_a_running_fade() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(1000, 1.0));
    p.fade_in_frames = 100;
    let id = ctl.play(p).unwrap();
    left(&mut mix, 5);
    ctl.pause(id).unwrap();
    left(&mut mix, 10);
    left(&mut mix, 300);
    ctl.resume(id).unwrap();
    left(&mut mix, 10);
    // 25 frames rendered into the fade-in, whatever the pause lasted.
    assert!(close(left(&mut mix, 1)[0], 0.25));
}

#[test]
fn loops_go_on_after_a_pause_at_the_same_sample() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [vamp(2, 5)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 3), [0, 1, 2]);
    ctl.pause(id).unwrap();
    // Blend over 3 4 2 3 4 2 3 4 2 3, then nothing.
    played_frames(&mut mix, 10);
    assert!(played_frames(&mut mix, 7).iter().all(|&s| s == 0));
    ctl.resume(id).unwrap();
    // Blend over 4 2 3 4 2 3 4 2 3 4.
    played_frames(&mut mix, 10);
    assert_eq!(played_frames(&mut mix, 6), [2, 3, 4, 2, 3, 4]);
}

#[test]
fn stops_and_fades_end_a_paused_voice_at_once() {
    let (mut ctl, mut mix) = setup(2);
    let ids: Vec<VoiceId> =
        (0..3).map(|_| ctl.play(VoiceParams::new(constant_buffer(1000, 0.1))).unwrap()).collect();
    played_frames(&mut mix, 1);
    ids.iter().for_each(|&id| ctl.pause(id).unwrap());
    played_frames(&mut mix, 20);
    finished(&mut ctl);

    ctl.fade_out(ids[0], Duration::from_secs(5), Curve::LINEAR).unwrap();
    played_frames(&mut mix, 1);
    assert_eq!(finished(&mut ctl), [ids[0]]);
    ctl.fade_all(Duration::from_secs(5), Curve::S).unwrap();
    played_frames(&mut mix, 1);
    let mut done = finished(&mut ctl);
    done.sort();
    assert_eq!(done, ids[1..]);
    assert_eq!(mix.active_voices(), 0);
}

#[test]
fn changes_to_a_paused_voice_apply_at_once() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(1000, 1.0))).unwrap();
    ctl.pause(id).unwrap();
    left(&mut mix, 20);
    ctl.ramp(id, 0.5, Duration::from_secs(5), Curve::LINEAR, false).unwrap();
    ctl.set_trim(id, 0.5).unwrap();
    ctl.resume(id).unwrap();
    left(&mut mix, 10);
    assert!(close(left(&mut mix, 1)[0], 0.25));
}

#[test]
fn a_stop_during_the_pause_blend_blends_on_down() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(100, 1.0))).unwrap();
    left(&mut mix, 2);
    ctl.pause(id).unwrap();
    let blend = left(&mut mix, 3);
    ctl.stop(id).unwrap();
    let stop = left(&mut mix, 12);
    // From where the pause blend stood (0.7) down over STOP_FADE (10 frames).
    assert!(close(blend[2], 0.8) && close(stop[0], 0.7) && close(stop[9], 0.07), "{blend:?} {stop:?}");
    assert!(stop.windows(2).all(|w| w[1] <= w[0]) && stop[10..] == [0.0, 0.0], "{stop:?}");
    assert_eq!(finished(&mut ctl), [id]);
}

#[test]
fn changes_during_the_pause_blend_do_not_jump_and_are_done_with_it() {
    let changes: [fn(&mut Controller, VoiceId); 3] = [
        |ctl, id| ctl.set_trim(id, 0.0).unwrap(),
        |ctl, id| ctl.set_pan(id, 1.0).unwrap(),
        |ctl, id| ctl.set_duck(id, 0.0, Duration::from_millis(500), Curve::LINEAR).unwrap(),
    ];
    for change in changes {
        let (mut ctl, mut mix) = setup(2);
        let id = ctl.play(VoiceParams::new(constant_buffer(500, 0.5))).unwrap();
        let mut out = left(&mut mix, 10);
        ctl.pause(id).unwrap();
        out.extend(left(&mut mix, 2));
        change(&mut ctl, id);
        out.extend(left(&mut mix, 20));
        assert!(out.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 0.12), "{out:?}");
        ctl.resume(id).unwrap();
        assert!(left(&mut mix, 20).iter().all(|&x| x == 0.0));
    }
}
