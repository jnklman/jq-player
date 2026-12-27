//! Levels: envelopes, end fades and blends, trim, pan, a voice's own duck, and moves held or frozen on their way.

use super::*;

#[test]
fn fade_out_stops_voice() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(100, 1.0))).unwrap();
    played_frames(&mut mix, 1);
    ctl.fade_out(id, Duration::from_millis(4), Curve::LINEAR).unwrap();
    let mut out = vec![0.0; 6 * 2];
    mix.process(&mut out);
    let left: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
    assert_eq!(left, [1.0, 0.75, 0.5, 0.25, 0.0, 0.0]);
    assert_eq!(finished(&mut ctl), [id]);
}

#[test]
fn fade_in_reaches_gain() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(10, 1.0));
    p.gain = 0.5;
    p.fade_in_frames = 2;
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 4 * 2];
    mix.process(&mut out);
    let left: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
    assert_eq!(left, [0.0, 0.25, 0.5, 0.5]);
}

/// A fade handed over part-way through goes on from there on its own curve, sample for sample as the whole fade,
/// and ends the voice with it if it is one to a stop.
#[test]
fn an_envelope_part_way_through_a_fade_goes_on_from_there() {
    for curve in [Curve::LINEAR, Curve::S, Curve::decibel(-60.0, Shape::SlowTop)] {
        let whole = {
            let (mut ctl, mut mix) = setup(2);
            let id = ctl.play(VoiceParams::new(constant_buffer(40, 1.0))).unwrap();
            ctl.ramp(id, 0.0, Duration::from_millis(20), curve, true).unwrap();
            let mut out = vec![0.0; 30 * 2];
            mix.process(&mut out);
            out.chunks(2).map(|f| f[0]).skip(8).collect::<Vec<f32>>()
        };
        let (mut ctl, mut mix) = setup(2);
        let id = ctl.play(VoiceParams::new(constant_buffer(40, 1.0))).unwrap();
        let mut ramp = Ramp::constant(1.0);
        ramp.start(0.0, 20, curve);
        ramp.skip(8);
        assert_eq!(ramp.left(), 12);
        ctl.set_envelope(id, ramp, true).unwrap();
        let mut out = vec![0.0; 22 * 2];
        mix.process(&mut out);
        let rest: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
        assert_eq!(rest, whole, "{curve:?}");
        assert_eq!(finished(&mut ctl), [id], "ended with the fade");
    }
}

/// The stretcher takes a while until its voice is heard, which must not end a voice that begins in the middle of a fade to
/// a stop.
#[test]
fn a_stretched_voice_can_start_within_a_fade_to_a_stop() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(4000, 1.0));
    (p.start, p.rate) = (1000, 0.5);
    let id = ctl.play(p).unwrap();
    let mut ramp = Ramp::constant(1.0);
    ramp.start(0.0, 1000, Curve::LINEAR);
    ramp.skip(400);
    ctl.set_envelope(id, ramp, true).unwrap();
    let mut out = vec![0.0; 2000 * 2];
    mix.process(&mut out);
    let heard = out.chunks(2).filter(|frame| frame[0].abs() > 1e-3).count();
    assert!((560..=605).contains(&heard), "{heard}");
    assert!(out.iter().all(|sample| sample.abs() < 0.8));
    assert_eq!(finished(&mut ctl), [id]);
}

#[test]
fn stop_all_and_fade_all() {
    let (mut ctl, mut mix) = setup(2);
    let a = ctl.play(VoiceParams::new(constant_buffer(100, 0.1))).unwrap();
    let b = ctl.play(VoiceParams::new(constant_buffer(100, 0.1))).unwrap();
    played_frames(&mut mix, 1);
    ctl.fade_all(Duration::from_millis(10), Curve::S).unwrap();
    played_frames(&mut mix, 20);
    let mut done = finished(&mut ctl);
    done.sort();
    assert_eq!(done, [a, b]);

    ctl.play(VoiceParams::new(constant_buffer(100, 0.1))).unwrap();
    played_frames(&mut mix, 1);
    ctl.stop_all().unwrap();
    // STOP_FADE is 10 frames at 1 kHz.
    played_frames(&mut mix, 10);
    assert!(played_frames(&mut mix, 3).iter().all(|&s| s == 0));
    assert_eq!(mix.active_voices(), 0);
}

#[test]
fn stop_blends_out_quickly_instead_of_cutting() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(100, 1.0))).unwrap();
    left(&mut mix, 2);
    ctl.stop(id).unwrap();
    let out = left(&mut mix, 12);
    assert!(close(out[0], 1.0) && close(out[5], 0.5) && close(out[9], 0.1), "{out:?}");
    assert_eq!(out[10..], [0.0, 0.0]);
    assert_eq!(finished(&mut ctl), [id]);
    // A fade of 0 s stops the same way.
    let id = ctl.play(VoiceParams::new(constant_buffer(100, 1.0))).unwrap();
    left(&mut mix, 1);
    ctl.fade_out(id, Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(close(left(&mut mix, 6)[5], 0.5));
    left(&mut mix, 5);
    assert_eq!(finished(&mut ctl), [id]);
}

#[test]
fn end_fade_reaches_silence_at_end() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(8, 1.0));
    p.end_fade_frames = 4;
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 9 * 2];
    mix.process(&mut out);
    let left: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
    assert_eq!(left, [1.0, 1.0, 1.0, 1.0, 1.0, 0.75, 0.5, 0.25, 0.0]);
}

#[test]
fn decibel_end_fade_falls_evenly_in_db() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(8, 1.0));
    p.end_fade_frames = 4;
    p.end_fade_curve = Curve::decibel(-60.0, Shape::Linear);
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 9 * 2];
    mix.process(&mut out);
    let db: Vec<f32> = out.chunks(2).skip(4).map(|f| gain_to_db(f[0])).collect();
    for (got, want) in db.iter().zip([0.0, -15.0, -30.0, -45.0, f32::NEG_INFINITY]) {
        assert!(got == &want || (got - want).abs() < 1e-3, "{db:?}");
    }
}

/// Fade-in and end fade each follow a curve of their own, also a fader's and a drawn one, for the level the voice
/// plays at: exactly silent at their outer ends and exactly at that level between them.
#[test]
fn the_fade_in_and_the_end_fade_have_curves_of_their_own() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(12, 1.0));
    // −10 dB: halfway up the fader, so each of two frames is a quarter of its travel.
    p.gain = db_to_gain(-10.0);
    (p.fade_in_frames, p.end_fade_frames) = (2, 4);
    p.fade_in_curve = Curve::fader(-60.0, Shape::Linear);
    p.end_fade_curve = Curve::amplitude(Shape::custom(|t| if t < 0.5 { t / 2.0 } else { 1.5 * t - 0.5 }));
    ctl.play(p).unwrap();
    let out = left(&mut mix, 13);
    assert!((gain_to_db(out[0]) + 60.0).abs() < 1e-3 && (gain_to_db(out[1]) + 30.0).abs() < 1e-3, "{out:?}");
    let level = db_to_gain(-10.0);
    assert!(out[2..9].iter().all(|v| (v - level).abs() < 1e-6), "{out:?}");
    for (got, want) in out[9..].iter().zip([0.875, 0.75, 0.375, 0.0]) {
        assert!((got - want * level).abs() < 1e-3, "{out:?}");
    }
    assert_eq!(out[12], 0.0);
}

#[test]
fn end_fade_waits_for_last_loop_pass() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(4, 1.0));
    p.loops = [LoopRegion { start: 0, end: 4, repeats: Some(1), delay: 0 }].into();
    p.end_fade_frames = 2;
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 9 * 2];
    mix.process(&mut out);
    let left: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
    assert_eq!(left, [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5, 0.0]);
}

#[test]
fn end_blend_ramps_out_at_an_end_mark() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(10, 1.0));
    p.end = Some(6);
    p.end_blend_frames = 4;
    ctl.play(p).unwrap();
    assert_eq!(left(&mut mix, 8), [1.0, 1.0, 1.0, 0.75, 0.5, 0.25, 0.0, 0.0]);
}

#[test]
fn end_blend_waits_for_last_loop_pass() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(4, 1.0));
    p.loops = [LoopRegion { start: 0, end: 4, repeats: Some(1), delay: 0 }].into();
    p.end_blend_frames = 2;
    ctl.play(p).unwrap();
    assert_eq!(left(&mut mix, 9), [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5, 0.0]);
}

#[test]
fn end_blend_is_independent_of_the_envelope() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(20, 1.0));
    p.end_blend_frames = 4;
    let id = ctl.play(p).unwrap();
    left(&mut mix, 2);
    ctl.ramp(id, 0.5, Duration::from_millis(100), Curve::LINEAR, false).unwrap();
    left(&mut mix, 2);
    ctl.hold_fade(id, true).unwrap();
    let out = left(&mut mix, 17);
    let held = out[0];
    assert!(held < 1.0 && out[..12].iter().all(|&s| s == held), "{out:?}");
    assert!(close(out[13], held * 0.75) && close(out[15], held * 0.25), "{out:?}");
    assert_eq!(out[16], 0.0);
}

#[test]
fn end_blend_follows_a_seek_back() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.end_blend_frames = 10;
    let id = ctl.play(p).unwrap();
    assert!(left(&mut mix, 95)[94] < 0.5, "end blend running");
    ctl.seek(id, 20, 0).unwrap();
    assert_eq!(left(&mut mix, 2), [0.5, 0.5], "full level again");
}

#[test]
fn end_blend_ramps_out_at_another_rate() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(40, 1.0));
    p.end = Some(20);
    (p.rate, p.pitch) = (0.5, 0.5);
    p.end_blend_frames = 8;
    ctl.play(p).unwrap();
    let out = left(&mut mix, 60);
    let last = out.iter().rposition(|&s| s != 0.0).unwrap();
    // 8 output frames are 4 file frames at half speed.
    assert!(out[last] < 0.2 && out[last - 5..=last].iter().all(|&s| s <= 0.75), "{out:?}");
    assert!(out[last - 12..last - 6].iter().all(|&s| s > 0.9), "{out:?}");
}

#[test]
fn pan_attenuates_opposite_side() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(1, 1.0));
    p.pan = 0.5;
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 2];
    mix.process(&mut out);
    assert_eq!(out, [0.5, 1.0]);
}

#[test]
fn trim_ramps_without_disturbing_fade_out() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(100, 1.0))).unwrap();
    played_frames(&mut mix, 1);
    ctl.fade_out(id, Duration::from_millis(40), Curve::LINEAR).unwrap();
    // 20 ms smoothing = 20 frames at the test rate.
    ctl.set_trim(id, 0.5).unwrap();
    let mut out = vec![0.0; 50 * 2];
    mix.process(&mut out);
    let left: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
    let expect = |i: usize| (1.0 - i as f32 / 40.0).max(0.0) * (1.0 - 0.5 * (i.min(20) as f32 / 20.0));
    for (i, &v) in left.iter().enumerate() {
        assert!((v - expect(i)).abs() < 1e-6, "frame {i}: {v} != {}", expect(i));
    }
    assert_eq!(finished(&mut ctl), [id]);
}

#[test]
fn a_voice_starts_with_its_trim() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 1.0));
    (p.gain, p.trim) = (0.5, 0.5);
    let id = ctl.play(p).unwrap();
    let mut out = vec![0.0; 2];
    mix.process(&mut out);
    assert_eq!(out, [0.25, 0.25], "from the first frame");
    ctl.set_trim(id, 1.0).unwrap();
    let mut out = vec![0.0; 22 * 2];
    mix.process(&mut out);
    assert!((out[10 * 2] - 0.375).abs() < 1e-6, "{}", out[10 * 2]);
    assert_eq!(out[21 * 2], 0.5);
}

#[test]
fn trim_is_reported_in_position_gain() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(5000, 1.0));
    p.gain = 0.5;
    let id = ctl.play(p).unwrap();
    ctl.set_trim(id, 0.5).unwrap();
    played_frames(&mut mix, 1000);
    let gain = ctl.poll_events().find_map(|e| match e {
        Event::Position { gain, .. } => Some(gain),
        _ => None,
    });
    assert_eq!(gain, Some(0.25));
}

#[test]
fn trim_rejects_nonsense() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(100, 0.01))).unwrap();
    ctl.set_trim(id, f32::NAN).unwrap();
    played_frames(&mut mix, 30);
    assert!(played_frames(&mut mix, 1).iter().all(|&s| s == 0));
    ctl.set_trim(id, f32::INFINITY).unwrap();
    let mut out = vec![0.0; 30 * 2];
    mix.process(&mut out);
    assert!((out[58] - 0.16).abs() < 1e-6, "{}", out[58]);
}

#[test]
fn pan_moves_smoothly_while_playing() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(100, 1.0))).unwrap();
    played_frames(&mut mix, 1);
    ctl.set_pan(id, -1.0).unwrap();
    let mut out = vec![0.0; 22 * 2];
    mix.process(&mut out);
    let right: Vec<f32> = out.chunks(2).map(|f| f[1]).collect();
    for (i, &v) in right.iter().enumerate() {
        let expect = 1.0 - i.min(20) as f32 / 20.0;
        assert!((v - expect).abs() < 1e-6, "frame {i}: {v} != {expect}");
    }
    assert!(out.chunks(2).all(|f| f[0] == 1.0));
}

#[test]
fn seek_back_undoes_a_started_end_fade() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.end_fade_frames = 10;
    let id = ctl.play(p).unwrap();
    let mut out = vec![0.0; 95 * 2];
    mix.process(&mut out);
    assert!(out[94 * 2] < 0.5, "end fade running");
    ctl.seek(id, 20, 0).unwrap();
    let mut out = vec![0.0; 2 * 2];
    mix.process(&mut out);
    assert_eq!(out[2], 0.5, "level restored");
}

/// The fade-in and end fade are part of the file: a voice started inside one (a load at a time) is heard at its
/// level there, sample for sample as one that played from the start, on every curve.
#[test]
fn a_start_inside_a_fade_is_heard_at_its_level_there() {
    let drawn = Shape::custom(|t| t.powf(1.5));
    for curve in [
        Curve::LINEAR,
        Curve::S,
        Curve::decibel(-60.0, Shape::SlowTop),
        Curve::fader(-60.0, Shape::EaseIn),
        Curve::fader(-60.0, drawn),
    ] {
        let params = |start: usize| {
            let mut p = VoiceParams::new(constant_buffer(100, 0.5));
            (p.fade_in_frames, p.end_fade_frames, p.start) = (20, 20, start);
            (p.fade_in_curve, p.end_fade_curve) = (curve, curve);
            p
        };
        let (mut ctl, mut mix) = setup(2);
        ctl.play(params(0)).unwrap();
        let whole = left(&mut mix, 100);
        assert_eq!(whole[0], if curve == Curve::LINEAR { 0.0 } else { whole[0] }, "from silence");
        assert!(whole[5] < whole[10] && whole[10] < whole[15] && whole[19] < 0.5, "{curve:?}: {whole:?}");
        assert_eq!(whole[50], 0.5);
        assert!(whole[85] > whole[90] && whole[90] > whole[99], "{curve:?}");
        for start in [8, 88] {
            let (mut ctl, mut mix) = setup(2);
            ctl.play(params(start)).unwrap();
            let rest = left(&mut mix, 100 - start);
            assert!(same(&rest, &whole[start..]), "{curve:?} from {start}: {rest:?}");
        }
    }
}

/// A seek is heard at the fades' level where it lands: back into the fade-in, out of it, into the end fade and
/// back out of that.
#[test]
fn a_seek_is_heard_at_the_fades_level_where_it_lands() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    (p.fade_in_frames, p.end_fade_frames) = (20, 10);
    let id = ctl.play(p).unwrap();
    assert!(same(&left(&mut mix, 2), &[0.0, 0.025]));
    ctl.seek(id, 50, 0).unwrap();
    assert!(same(&left(&mut mix, 1), &[0.5]), "out of the fade-in: full level");
    ctl.seek(id, 10, 0).unwrap();
    assert!(same(&left(&mut mix, 2), &[0.25, 0.275]), "back into it");
    ctl.seek(id, 95, 0).unwrap();
    assert!(same(&left(&mut mix, 2), &[0.25, 0.2]), "into the end fade");
    ctl.seek(id, 20, 0).unwrap();
    assert!(same(&left(&mut mix, 1), &[0.5]), "back out of it");
}

/// The fade-in is the first pass's: a loop over the cue's start does not fade in again; the end fade is the last
/// pass's.
#[test]
fn the_fade_in_is_the_first_pass_and_the_end_fade_the_last() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(20, 0.5));
    (p.fade_in_frames, p.end_fade_frames) = (4, 4);
    p.loops = Arc::from([LoopRegion { start: 0, end: 20, repeats: Some(1), delay: 0 }]);
    ctl.play(p).unwrap();
    let out = left(&mut mix, 40);
    assert!(same(&out[..5], &[0.0, 0.125, 0.25, 0.375, 0.5]), "fades in: {:?}", &out[..5]);
    assert!(out[16..24].iter().all(|&s| s == 0.5), "no end fade, no fade-in at the jump: {:?}", &out[16..24]);
    assert!(same(&out[36..], &[0.5, 0.375, 0.25, 0.125]), "the last pass fades out: {:?}", &out[36..]);
}

/// A vamp released inside the end fade fades from full level there to the end, without a step down.
#[test]
fn a_vamp_released_inside_the_end_fade_fades_from_there() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.end_fade_frames = 40;
    p.loops = Arc::from([LoopRegion { start: 80, end: 90, repeats: None, delay: 0 }]);
    p.start = 85;
    let id = ctl.play(p).unwrap();
    assert!(left(&mut mix, 3).iter().all(|&s| s == 0.5), "vamping: no end fade");
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 0 }, false, false).unwrap();
    let out = left(&mut mix, 10);
    assert!(same(&out, &[0.5, 0.45, 0.4, 0.35, 0.3, 0.25, 0.2, 0.15, 0.1, 0.05]), "{out:?}");
}

/// At another rate the fades span the file frames they would at it from the start: a fade-in of 10 output frames
/// at rate 2 covers 20 file frames, and a start halfway into those is heard at half level.
#[test]
fn the_fades_span_file_frames_at_the_voices_rate() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(200, 0.5));
    (p.fade_in_frames, p.rate, p.pitch, p.start) = (10, 2.0, 2.0, 10);
    ctl.play(p).unwrap();
    let out = left(&mut mix, 20);
    // Output frame 3 reads file frame 16 (past the interpolation's first frames).
    assert!((out[3] - 0.4).abs() < 0.03, "16 of 20 frames in: {}", out[3]);
    assert!((out[15] - 0.5).abs() < 1e-3, "done: {}", out[15]);
}

/// A fade cue during the fade-in or end fade moves the level; the fades go on as they are, on top of it.
#[test]
fn a_fade_during_the_fades_moves_the_level_beneath_them() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 1.0));
    (p.fade_in_frames, p.end_fade_frames) = (20, 20);
    let id = ctl.play(p).unwrap();
    left(&mut mix, 10);
    ctl.ramp(id, 0.5, Duration::ZERO, Curve::LINEAR, false).unwrap();
    assert!(same(&left(&mut mix, 1), &[0.25]), "half the fade-in's half");
    ctl.seek(id, 90, 0).unwrap();
    assert!(same(&left(&mut mix, 1), &[0.25]), "half the end fade's half");
}

#[test]
fn duck_lowers_on_top_of_fades_and_trim() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(1000, 1.0))).unwrap();
    ctl.set_duck(id, 0.5, Duration::from_millis(4), Curve::LINEAR).unwrap();
    let ducked = left(&mut mix, 6);
    assert!(close(ducked[1], 0.875) && close(ducked[5], 0.5), "{ducked:?}");
    // A fade to a level and a trim keep the duck.
    ctl.ramp(id, 0.8, Duration::ZERO, Curve::LINEAR, false).unwrap();
    assert!(close(left(&mut mix, 1)[0], 0.4));
    ctl.set_duck(id, 1.0, Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(close(left(&mut mix, 1)[0], 0.8));
}

#[test]
fn a_voice_starts_at_its_duck() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(1000, 1.0));
    p.duck = 0.25;
    let id = ctl.play(p).unwrap();
    assert!(all_close(&left(&mut mix, 10), |_| 0.25));
    ctl.set_duck(id, 1.0, Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(all_close(&left(&mut mix, 10), |_| 1.0));
}

#[test]
fn duck_in_db_s_curve_eases_into_its_level() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(1000, 1.0))).unwrap();
    ctl.set_duck(id, 0.1, Duration::from_millis(4), Curve::decibel(-60.0, Shape::S)).unwrap();
    let db: Vec<f32> = left(&mut mix, 5).into_iter().map(gain_to_db).collect();
    // Smoothstep of −20 dB at 1/4, 1/2, 3/4.
    for (got, want) in db.iter().zip([0.0, -3.125, -10.0, -16.875, -20.0]) {
        assert!((got - want).abs() < 1e-3, "{db:?}");
    }
}

#[test]
fn a_held_fade_stands_still_while_the_voice_plays_on() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(ramp_buffer(100))).unwrap();
    ctl.fade_out(id, Duration::from_millis(10), Curve::LINEAR).unwrap();
    left(&mut mix, 4);
    ctl.hold_fade(id, true).unwrap();
    // Level held at 0.6 while playback goes on (frames 4, 5, …).
    let held = left(&mut mix, 20);
    assert!(close(held[0], 0.004 * 0.6) && close(held[19], 0.023 * 0.6), "{held:?}");
    assert!(finished(&mut ctl).is_empty());
    ctl.hold_fade(id, false).unwrap();
    left(&mut mix, 6);
    assert_eq!(finished(&mut ctl), [id], "the fade goes on and stops the voice");
}

#[test]
fn a_new_fade_releases_a_held_one() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(100, 1.0))).unwrap();
    ctl.fade_out(id, Duration::from_millis(10), Curve::LINEAR).unwrap();
    left(&mut mix, 5);
    ctl.hold_fade(id, true).unwrap();
    ctl.ramp(id, 1.0, Duration::from_millis(5), Curve::LINEAR, false).unwrap();
    left(&mut mix, 5);
    assert!(close(left(&mut mix, 1)[0], 1.0));
}

#[test]
fn a_frozen_fade_to_a_stop_plays_on_at_its_level_without_a_jump() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(100, 1.0))).unwrap();
    ctl.fade_out(id, Duration::from_millis(10), Curve::LINEAR).unwrap();
    assert!(close(left(&mut mix, 4)[3], 0.7));
    ctl.freeze(id, Held::Gain).unwrap();
    // The value the fade had for the next frame, from then on.
    let held = left(&mut mix, 30);
    assert!(held.iter().all(|s| close(*s, 0.6)), "{held:?}");
    assert!(matches!(frozen(&mut ctl)[..], [(Held::Gain, level, ..)] if close(level, 0.6)));
    // Nothing is left to go on.
    ctl.hold_fade(id, false).unwrap();
    assert!(close(left(&mut mix, 20)[19], 0.6));
}

/// Freezing ends a fade of the level; the end fade is the file's and goes on.
#[test]
fn freezing_leaves_the_end_fade_alone() {
    for rate in [1.0, 0.5] {
        let (mut ctl, mut mix) = setup(2);
        let mut p = VoiceParams::new(constant_buffer(100, 1.0));
        (p.end_fade_frames, p.rate, p.pitch) = (20, rate, rate);
        let id = ctl.play(p).unwrap();
        left(&mut mix, (95.0 / rate) as usize);
        ctl.freeze(id, Held::Gain).unwrap();
        let rest = left(&mut mix, 30);
        assert!(rest[19] < 0.1, "{rate}: {rest:?}");
        assert!(
            matches!(frozen(&mut ctl)[..], [(Held::Gain, level, ..)] if level == 1.0),
            "the level, unfaded"
        );
    }
}

#[test]
fn a_frozen_level_is_where_the_end_fade_starts() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 1.0));
    p.end_fade_frames = 20;
    let id = ctl.play(p).unwrap();
    ctl.ramp(id, 0.0, Duration::from_millis(40), Curve::LINEAR, false).unwrap();
    left(&mut mix, 20);
    ctl.freeze(id, Held::Gain).unwrap();
    let rest = left(&mut mix, 70);
    assert!(close(rest[59], 0.5) && close(rest[69], 0.275), "{rest:?}");
    // Back before the end fade: at the level held again.
    ctl.seek(id, 10, 0).unwrap();
    assert!(close(left(&mut mix, 5)[4], 0.5));
}

#[test]
fn frozen_pan_and_speed_moves_stay_where_they_are() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(1000, 1.0))).unwrap();
    ctl.pan_to(id, -1.0, Duration::from_millis(100), Curve::LINEAR).unwrap();
    ctl.speed_to(id, 0.5, 0.5, Duration::from_millis(100), Curve::LINEAR).unwrap();
    right(&mut mix, 50);
    ctl.freeze(id, Held::Pan).unwrap();
    ctl.freeze(id, Held::Speed).unwrap();
    let held = right(&mut mix, 200);
    assert!(held.iter().all(|s| close(*s, 0.5)), "{held:?}");
    let events = frozen(&mut ctl);
    assert!(
        matches!(events[..], [(Held::Pan, _, pan, _), (Held::Speed, _, _, rate)]
            if close(pan, -0.5) && close(rate, 0.75)),
        "{events:?}"
    );
}

#[test]
fn a_speed_move_frozen_before_the_stretcher_takes_over_never_begins() {
    let (mut ctl, mut mix) = setup_hz(1);
    let id = ctl.play(VoiceParams::new(sine_buffer(440.0, 2.0))).unwrap();
    let mut out = vec![0.0; 256 * 2];
    mix.process(&mut out);
    ctl.speed_to(id, 0.5, 1.0, Duration::from_millis(100), Curve::LINEAR).unwrap();
    mix.process(&mut out);
    ctl.freeze(id, Held::Speed).unwrap();
    for _ in 0..100 {
        mix.process(&mut out);
    }
    let rates = ctl.poll_events().filter_map(|e| match e {
        Event::Position { rate, .. } => Some(rate),
        _ => None,
    });
    assert_eq!(rates.last(), Some(1.0));
}

#[test]
fn a_pan_move_reaches_its_target_after_its_time() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(1000, 1.0))).unwrap();
    right(&mut mix, 1);
    ctl.pan_to(id, -1.0, Duration::from_millis(100), Curve::LINEAR).unwrap();
    let r = right(&mut mix, 101);
    assert!(close(r[0], 1.0) && close(r[50], 0.5) && close(r[100], 0.0), "{r:?}");
}

#[test]
fn an_s_curve_pan_move_is_halfway_in_the_middle_and_slow_at_the_ends() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(1000, 1.0))).unwrap();
    right(&mut mix, 1);
    ctl.pan_to(id, -1.0, Duration::from_millis(100), Curve::S).unwrap();
    let r = right(&mut mix, 101);
    assert!(close(r[50], 0.5), "{}", r[50]);
    assert!(r[10] > 0.9 && r[90] < 0.1, "{} {}", r[10], r[90]);
}

#[test]
fn a_held_pan_move_stands_still_while_a_fade_goes_on() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(constant_buffer(1000, 1.0))).unwrap();
    ctl.pan_to(id, -1.0, Duration::from_millis(100), Curve::LINEAR).unwrap();
    ctl.ramp(id, 0.0, Duration::from_millis(100), Curve::LINEAR, false).unwrap();
    right(&mut mix, 50);
    ctl.hold_pan(id, true).unwrap();
    let mut out = vec![0.0; 2 * 2];
    mix.process(&mut out);
    // Pan held at −0.5 (right × 0.5), gain goes on from 0.5 down.
    assert!(close(out[1], 0.5 * 0.5) && close(out[3], 0.49 * 0.5), "{out:?}");
    right(&mut mix, 20);
    ctl.hold_pan(id, false).unwrap();
    let mut out = vec![0.0; 2];
    mix.process(&mut out);
    let gain = 0.28;
    assert!(close(out[1], gain * 0.5), "the move goes on from where it stood: {out:?}");
}

#[test]
fn positions_report_the_pan_as_it_moves() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 2) });
    let id = ctl.play(VoiceParams::new(constant_buffer(1000, 1.0))).unwrap();
    ctl.pan_to(id, -1.0, Duration::from_millis(100), Curve::LINEAR).unwrap();
    played_frames(&mut mix, 50);
    let pans: Vec<f32> = ctl
        .poll_events()
        .filter_map(|e| match e {
            Event::Position { pan, .. } => Some(pan),
            _ => None,
        })
        .collect();
    assert!(close(*pans.last().unwrap(), -0.5), "{pans:?}");
}

/// A second fade of all does not start those under way anew; what was started meanwhile gets the whole time, and a
/// longer fade-out is cut short.
#[test]
fn a_fade_of_all_keeps_the_fades_that_end_sooner() {
    let (mut ctl, mut mix) = setup(2);
    let play = |ctl: &mut Controller| ctl.play(VoiceParams::new(constant_buffer(5000, 0.1))).unwrap();
    let (first, slow) = (play(&mut ctl), play(&mut ctl));
    played_frames(&mut mix, 1);
    ctl.fade_out(slow, Duration::from_millis(900), Curve::LINEAR).unwrap();
    ctl.fade_all(Duration::from_millis(100), Curve::LINEAR).unwrap();
    played_frames(&mut mix, 60);
    let late = play(&mut ctl);
    played_frames(&mut mix, 1);
    ctl.fade_all(Duration::from_millis(100), Curve::LINEAR).unwrap();
    played_frames(&mut mix, 42);
    let mut done = finished(&mut ctl);
    done.sort();
    assert_eq!(done, [first, slow]);
    played_frames(&mut mix, 50);
    assert_eq!(finished(&mut ctl), []);
    played_frames(&mut mix, 10);
    assert_eq!(finished(&mut ctl), [late]);
}
