use std::sync::Arc;
use std::time::Duration;

use crate::*;

const RATE: u32 = 1000;

/// Buffer whose left sample at frame `i` is `i / 1000`, right is negated, so
/// the output reveals exactly which frame was played.
fn ramp_buffer(frames: usize) -> Arc<AudioBuffer> {
    let samples = (0..frames).flat_map(|i| [i as f32 / 1000.0, -(i as f32) / 1000.0]).collect();
    Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples))
}

fn constant_buffer(frames: usize, value: f32) -> Arc<AudioBuffer> {
    Arc::new(AudioBuffer::from_interleaved_stereo(RATE, vec![value; frames * 2]))
}

fn setup(channels: usize) -> (Controller, Mixer) {
    engine(EngineConfig { report_rate_hz: 1, ..EngineConfig::new(RATE, channels) })
}

/// Renders `frames` frames and returns the left channel as played frame indices.
fn played_frames(mixer: &mut Mixer, frames: usize) -> Vec<i32> {
    let mut out = vec![0.0; frames * mixer.channels()];
    mixer.process(&mut out);
    out.chunks(mixer.channels()).map(|f| (f[0] * 1000.0).round() as i32).collect()
}

fn finished(ctl: &mut Controller) -> Vec<VoiceId> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::Finished { id, .. } => Some(id),
            _ => None,
        })
        .collect()
}

#[test]
fn plays_to_end_and_returns_buffer() {
    let (mut ctl, mut mix) = setup(2);
    let buf = ramp_buffer(5);
    let id = ctl.play(VoiceParams::new(buf.clone())).unwrap();
    assert_eq!(played_frames(&mut mix, 8), [0, 1, 2, 3, 4, 0, 0, 0]);
    let events: Vec<_> = ctl.poll_events().collect();
    assert!(matches!(events[0], Event::Started(i) if i == id));
    let Event::Finished { id: fid, buffer, .. } = &events[1] else { panic!("{events:?}") };
    assert_eq!(*fid, id);
    assert!(Arc::ptr_eq(buffer, &buf));
    assert_eq!(mix.active_voices(), 0);
}

#[test]
fn start_and_end_position() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.start = 3;
    p.end = Some(6);
    ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 5), [3, 4, 5, 0, 0]);
}

#[test]
fn loop_jump_is_sample_exact() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [LoopRegion { start: 2, end: 5, repeats: Some(2), delay: 0 }].into();
    ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 18), [0, 1, 2, 3, 4, 2, 3, 4, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0]);
}

#[test]
fn vamp_runs_until_released_at_loop_end() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(8));
    p.loops = [LoopRegion { start: 2, end: 5, repeats: None, delay: 0 }].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 10), [0, 1, 2, 3, 4, 2, 3, 4, 2, 3]);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 6), [4, 5, 6, 7, 0, 0]);
}

#[test]
fn vamp_exit_immediate_jumps_to_loop_end() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [LoopRegion { start: 2, end: 6, repeats: None, delay: 0 }].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 3), [0, 1, 2]);
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 0 }, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 5), [6, 7, 8, 9, 0]);
}

#[test]
fn loop_crossfade_keeps_level_constant() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.loops = [LoopRegion { start: 10, end: 40, repeats: None, delay: 0 }].into();
    p.loop_crossfade_frames = 8;
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 200 * 2];
    mix.process(&mut out);
    assert!(out.chunks(2).all(|f| (f[0] - 0.5).abs() < 1e-6), "{out:?}");
}

#[test]
fn loop_crossfade_blends_tail_into_loop_start() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(20));
    p.loops = [LoopRegion { start: 2, end: 6, repeats: Some(1), delay: 0 }].into();
    p.loop_crossfade_frames = 2;
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 9 * 2];
    mix.process(&mut out);
    let left: Vec<f32> = out.chunks(2).map(|f| f[0] * 1000.0).collect();
    // Frame 6 jumps to 2: weight 1.0 on tail frame 6, then 0.5/0.5 (7 and 3).
    assert_eq!(left[..6], [0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
    assert!((left[6] - 6.0).abs() < 1e-3);
    assert!((left[7] - 5.0).abs() < 1e-3);
    assert!((left[8] - 4.0).abs() < 1e-3);
}

#[test]
fn layered_voices_are_summed() {
    let (mut ctl, mut mix) = setup(2);
    ctl.play(VoiceParams::new(constant_buffer(10, 0.25))).unwrap();
    ctl.play(VoiceParams::new(constant_buffer(5, 0.5))).unwrap();
    let mut out = vec![0.0; 8 * 2];
    mix.process(&mut out);
    let left: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
    assert_eq!(left, [0.75, 0.75, 0.75, 0.75, 0.75, 0.25, 0.25, 0.25]);
    assert_eq!(mix.active_voices(), 1);
}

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

/// A voice started inside a loop on a later pass counts on from that pass and makes the jumps back it was given.
#[test]
fn a_voice_can_start_on_a_later_pass() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: 1000, ..EngineConfig::new(RATE, 2) });
    let mut p = VoiceParams::new(ramp_buffer(20));
    p.loops = Arc::from([LoopRegion { start: 2, end: 6, repeats: Some(1), delay: 0 }]);
    p.start = 4;
    p.pass = 3;
    ctl.play(p).unwrap();
    let (mut frames, mut passes) = (Vec::new(), Vec::new());
    for _ in 0..10 {
        frames.extend(played_frames(&mut mix, 1));
        passes.extend(ctl.poll_events().filter_map(|e| match e {
            Event::Position { pass, .. } => Some(pass.map(|p| p.pass)),
            _ => None,
        }));
    }
    assert_eq!(frames, [4, 5, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(passes[..6], [Some(3), Some(3), Some(4), Some(4), Some(4), Some(4)], "{passes:?}");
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
fn routes_to_output_channel_pair() {
    let (mut ctl, mut mix) = setup(8);
    let mut p = VoiceParams::new(constant_buffer(1, 0.5));
    p.out = VoiceOut::Direct(2);
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 8];
    mix.process(&mut out);
    assert_eq!(out, [0.0, 0.0, 0.5, 0.5, 0.0, 0.0, 0.0, 0.0]);
}

#[test]
fn rejects_invalid_params() {
    let (mut ctl, _mix) = setup(2);
    let other_rate = Arc::new(AudioBuffer::from_interleaved_stereo(44_100, vec![0.0; 4]));
    assert!(matches!(ctl.play(VoiceParams::new(other_rate)), Err(EngineError::SampleRateMismatch { .. })));
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.out = VoiceOut::Direct(1);
    assert!(matches!(ctl.play(p), Err(EngineError::OutputChannel { .. })));
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [LoopRegion { start: 5, end: 5, repeats: None, delay: 0 }].into();
    assert!(matches!(ctl.play(p), Err(EngineError::InvalidRegion(_))));
    let mut p = VoiceParams::new(ramp_buffer(10));
    let vamp = |start, end| LoopRegion { start, end, repeats: None, delay: 0 };
    p.loops = [vamp(1, 5), vamp(4, 8)].into();
    assert!(matches!(ctl.play(p), Err(EngineError::InvalidRegion(_))), "overlapping loops");
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.marks = [5, 3].into();
    assert!(matches!(ctl.play(p), Err(EngineError::InvalidRegion(_))), "unsorted marks");
}

#[test]
fn voice_limit_rejects_and_returns_buffer() {
    let (mut ctl, mut mix) = engine(EngineConfig { max_voices: 1, ..EngineConfig::new(RATE, 2) });
    ctl.play(VoiceParams::new(constant_buffer(10, 0.1))).unwrap();
    let second = ctl.play(VoiceParams::new(constant_buffer(10, 0.1))).unwrap();
    played_frames(&mut mix, 1);
    assert!(ctl.poll_events().any(|e| matches!(e, Event::Rejected { id, .. } if id == second)));
}

#[test]
fn reports_positions() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(5000));
    p.loops = [LoopRegion { start: 0, end: 4000, repeats: None, delay: 0 }].into();
    let id = ctl.play(p).unwrap();
    played_frames(&mut mix, 1000);
    let pos = ctl.poll_events().find_map(|e| match e {
        Event::Position { id: i, frame, looping, .. } if i == id => Some((frame, looping)),
        _ => None,
    });
    assert_eq!(pos, Some((1000, true)));
}

#[test]
fn reports_the_pass_through_each_loop() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(5000));
    // Vamp-like: frames 1000–2000 three times (two jumps back), then 3000–4000 until released.
    p.loops = [
        LoopRegion { start: 1000, end: 2000, repeats: Some(2), delay: 0 },
        LoopRegion { start: 3000, end: 4000, repeats: None, delay: 0 },
    ]
    .into();
    let id = ctl.play(p).unwrap();
    // Reports come once per 1000 frames (RATE 1000, report rate 1 Hz): the
    // first after 1500 frames, in the middle of the first pass, then one per
    // pass.
    let mut passes = Vec::new();
    for frames in [500, 1000, 1000, 1000, 1000, 1000, 1000] {
        played_frames(&mut mix, frames);
        passes.extend(ctl.poll_events().filter_map(|e| match e {
            Event::Position { id: i, pass, .. } if i == id => Some(pass.map(|p| (p.index, p.pass))),
            _ => None,
        }));
    }
    assert_eq!(
        passes,
        [Some((0, 1)), Some((0, 2)), Some((0, 3)), None, Some((1, 1)), Some((1, 2))],
        "through the first loop, between the loops, then the open loop"
    );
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

fn vamp(start: usize, end: usize) -> LoopRegion {
    LoopRegion { start, end, repeats: None, delay: 0 }
}

#[test]
fn several_vamps_are_left_one_after_the_other() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(12));
    p.loops = [vamp(1, 3), vamp(6, 8)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 5), [0, 1, 2, 1, 2]);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 9), [3, 4, 5, 6, 7, 6, 7, 6, 7]);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 6), [8, 9, 10, 11, 0, 0]);
}

#[test]
fn exit_ahead_releases_the_next_vamp_too() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [vamp(1, 3), vamp(5, 7)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 3), [0, 1, 2]);
    // Two exits while still in vamp 1: both vamps are played through once.
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 0 }, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 8), [3, 4, 5, 6, 7, 8, 9, 0]);
}

#[test]
fn exit_before_reaching_the_vamp_plays_it_once() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(8));
    p.loops = [vamp(4, 6)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 2), [0, 1]);
    // Immediate does not skip material that was never played.
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 0 }, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 8), [2, 3, 4, 5, 6, 7, 0, 0]);
}

#[test]
fn exit_at_next_mark_jumps_to_loop_end() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(14));
    p.loops = [vamp(2, 10)].into();
    p.marks = [0, 4, 6, 8, 12].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 5), [0, 1, 2, 3, 4]);
    ctl.exit_loop(id, LoopExit::AtNextMark { crossfade_frames: 0 }, false, false).unwrap();
    // Position 5: the next mark is 6, from there on the exit at 10.
    assert_eq!(played_frames(&mut mix, 6), [5, 10, 11, 12, 13, 0]);
}

#[test]
fn exit_at_next_mark_without_mark_waits_for_loop_end() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(8));
    p.loops = [vamp(2, 5)].into();
    p.marks = [1, 6].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 4), [0, 1, 2, 3]);
    ctl.exit_loop(id, LoopExit::AtNextMark { crossfade_frames: 0 }, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 5), [4, 5, 6, 7, 0]);
}

#[test]
fn reports_looping_only_inside_an_unreleased_vamp() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: RATE, ..EngineConfig::new(RATE, 2) });
    let mut p = VoiceParams::new(ramp_buffer(8));
    p.loops = [vamp(2, 4)].into();
    ctl.play(p).unwrap();
    let looping: Vec<bool> = (0..6)
        .map(|_| {
            played_frames(&mut mix, 1);
            ctl.poll_events()
                .filter_map(|e| match e {
                    Event::Position { looping, .. } => Some(looping),
                    _ => None,
                })
                .last()
                .unwrap()
        })
        .collect();
    // Positions after each frame: 1, 2, 3, 2 (jump), 3, 2.
    assert_eq!(looping, [false, true, true, true, true, true]);
}

#[test]
fn seek_jumps_and_passes_vamps_behind() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(12));
    p.loops = [vamp(1, 3), vamp(6, 8)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 4), [0, 1, 2, 1]);
    // Over vamp 1 into vamp 2: vamp 1 is passed, vamp 2 still holds.
    ctl.seek(id, 5, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 6), [5, 6, 7, 6, 7, 6]);
    // Back before vamp 1: it was passed, so it plays through once.
    ctl.seek(id, 0, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 9), [0, 1, 2, 3, 4, 5, 6, 7, 6]);
    ctl.seek(id, 100, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 2), [0, 0]);
    assert_eq!(mix.active_voices(), 0, "seek past the end finishes");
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

/// Whether `a` and `b` are the same levels, to rounding.
fn same(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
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

/// A stream of `chunks` chunks whose left sample at frame `i` is `i / 1e6`;
/// only the chunks in `loaded` are present.
fn stream_buffer(chunks: usize, loaded: &[usize]) -> (Arc<AudioBuffer>, Arc<stream::StreamData>) {
    let frames = chunks * stream::CHUNK_FRAMES;
    let data = Arc::new(stream::StreamData::new(frames));
    for &c in loaded {
        let from = c * stream::CHUNK_FRAMES;
        let samples = (from..from + stream::CHUNK_FRAMES).flat_map(|i| [i as f32 / 1e6, 0.0]).collect();
        assert!(data.store(c, samples).is_none());
    }
    (Arc::new(AudioBuffer::streamed(RATE, data.clone())), data)
}

#[test]
fn stream_plays_loaded_chunks_and_fills_gaps_with_silence() {
    let (mut ctl, mut mix) = setup(2);
    let (buf, data) = stream_buffer(3, &[0, 2]);
    let mut p = VoiceParams::new(buf.clone());
    p.start = stream::CHUNK_FRAMES - 2;
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 4 * 2];
    mix.process(&mut out);
    let left: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
    let last = (stream::CHUNK_FRAMES - 1) as f32 / 1e6;
    assert_eq!(left, [last - 1e-6, last, 0.0, 0.0], "chunk 1 is missing");
    assert_eq!(data.underruns(), 2);
    assert_eq!(data.positions().collect::<Vec<_>>(), [stream::CHUNK_FRAMES + 2], "reader can follow");
    assert!(buf.is_ready_at(0) && !buf.is_ready_at(stream::CHUNK_FRAMES));
}

#[test]
fn stream_waits_for_its_start_chunk_instead_of_playing_silence() {
    let (mut ctl, mut mix) = setup(2);
    let (buf, data) = stream_buffer(2, &[0]);
    let start = stream::CHUNK_FRAMES + 5;
    let mut p = VoiceParams::new(buf);
    p.start = start;
    p.wait_frames = 100;
    let id = ctl.play(p).unwrap();
    let mut out = vec![0.0; 10 * 2];
    mix.process(&mut out);
    assert!(out.iter().all(|&s| s == 0.0));
    assert_eq!(data.underruns(), 0, "waits, does not play silence");
    assert_eq!(data.positions().collect::<Vec<_>>(), [start], "stands still where the reader should load");
    assert!(!ctl.poll_events().any(|e| matches!(e, Event::Started(_))), "not started yet");

    let samples =
        (stream::CHUNK_FRAMES..2 * stream::CHUNK_FRAMES).flat_map(|i| [i as f32 / 1e6, 0.0]).collect();
    data.store(1, samples);
    mix.process(&mut out);
    assert_eq!(out[0], start as f32 / 1e6, "starts at its first frame once loaded");
    assert!(ctl.poll_events().any(|e| matches!(e, Event::Started(i) if i == id)));
}

#[test]
fn stream_wait_is_bounded_and_ends_on_a_stop() {
    let (mut ctl, mut mix) = setup(2);
    let (buf, data) = stream_buffer(2, &[0]);
    let mut p = VoiceParams::new(buf.clone());
    p.start = stream::CHUNK_FRAMES;
    p.wait_frames = 20;
    let late = ctl.play(p.clone()).unwrap();
    let mut out = vec![0.0; 10 * 2];
    mix.process(&mut out);
    mix.process(&mut out);
    assert_eq!(data.underruns(), 0);
    mix.process(&mut out);
    assert_eq!(data.underruns(), 10, "plays (silence) once the wait is over");
    assert!(ctl.poll_events().any(|e| matches!(e, Event::Started(i) if i == late)));

    ctl.stop(late).unwrap();
    let waiting = ctl.play(VoiceParams { wait_frames: 1000, ..p }).unwrap();
    mix.process(&mut out);
    ctl.poll_events().for_each(drop);
    ctl.stop(waiting).unwrap();
    mix.process(&mut out);
    let events: Vec<_> = ctl.poll_events().collect();
    assert!(
        matches!(events.as_slice(), [Event::Started(a), Event::Finished { id: b, .. }]
        if *a == waiting && *b == waiting),
        "a stop while waiting ends it at once: {events:?}"
    );
}

#[test]
fn stream_holds_loops_and_ends_where_the_file_really_ends() {
    let (mut ctl, mut mix) = setup(2);
    let (buf, data) = stream_buffer(2, &[0, 1]);
    let mut p = VoiceParams::new(buf);
    p.loops = [LoopRegion { start: 10, end: 20, repeats: Some(1), delay: 0 }].into();
    ctl.play(p).unwrap();
    assert_eq!(data.pins(), vec![(10..20 + 500)], "loop pinned with margin (RATE 1000 → 500 frames)");
    // The reader found the end early.
    data.set_frames(100);
    let mut out = vec![0.0; 200 * 2];
    mix.process(&mut out);
    assert_eq!(mix.active_voices(), 0);
    let finished: Vec<_> = ctl.poll_events().filter(|e| matches!(e, Event::Finished { .. })).collect();
    assert_eq!(finished.len(), 1);
    assert!(data.pins().is_empty(), "pins released with the voice");
    assert_eq!(data.positions().count(), 0);
}

#[test]
fn voices_on_one_stream_keep_their_own_position_and_pins() {
    let (mut ctl, mut mix) = setup(2);
    let (buf, data) = stream_buffer(2, &[0, 1]);
    // More voices than slots, so ids that once shared a slot meet as well.
    let mut ids = Vec::new();
    for i in 0..stream::POSITION_SLOTS + 1 {
        let mut p = VoiceParams::new(buf.clone());
        p.start = i * 100;
        p.end = Some(i * 100 + 50);
        p.loops = [LoopRegion { start: i * 100, end: i * 100 + 10, repeats: Some(1), delay: 0 }].into();
        ids.push(ctl.play(p).unwrap());
    }
    assert_eq!(data.pins().len(), stream::POSITION_SLOTS, "one voice got no slot");
    let mut out = vec![0.0; 10 * 2];
    mix.process(&mut out);
    let positions: Vec<usize> = data.positions().collect();
    assert_eq!(positions.len(), stream::POSITION_SLOTS);

    // The first voice ends; nobody else's position or pins go with it.
    ctl.stop(ids[0]).unwrap();
    mix.process(&mut out);
    assert_eq!(finished(&mut ctl), [ids[0]]);
    assert_eq!(data.pins().len(), stream::POSITION_SLOTS - 1);
    assert_eq!(data.positions().count(), stream::POSITION_SLOTS - 1);
    assert!(!data.positions().any(|p| p < 100), "only the first voice played there");
    // Its slot is free again.
    ctl.play(VoiceParams::new(buf.clone())).unwrap();
    assert_eq!(data.pins().len(), stream::POSITION_SLOTS - 1, "no loops, no pins");
    assert_eq!(data.positions().filter(|&p| p == 0).count(), 1, "start position reported");
}

#[test]
fn positions_never_crowd_out_finished_buffers() {
    let (mut ctl, mut mix) = setup(2);
    let buf = constant_buffer(1000, 0.1);
    let looped = || {
        let mut p = VoiceParams::new(buf.clone());
        p.loops = [LoopRegion { start: 0, end: 1000, repeats: None, delay: 0 }].into();
        p
    };
    let ids: Vec<VoiceId> = (0..4).map(|_| ctl.play(looped()).unwrap()).collect();
    // The control thread does not poll for a long time (report rate 1 Hz).
    let mut out = vec![0.0; 1000 * 2];
    for _ in 0..2000 {
        mix.process(&mut out);
    }
    ids.iter().for_each(|&id| ctl.stop(id).unwrap());
    mix.process(&mut out);
    let mut ended = finished(&mut ctl);
    ended.sort();
    assert_eq!(ended, ids, "every buffer came back");
    assert_eq!(Arc::strong_count(&buf), 1, "and freed on this thread");
}

#[test]
fn bad_levels_are_silenced_or_clamped() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(10, 0.01));
    p.gain = f32::NAN;
    p.pan = f32::NAN;
    let nan = ctl.play(p).unwrap();
    let mut out = vec![0.0; 2 * 2];
    mix.process(&mut out);
    assert_eq!(out, [0.0; 4], "NaN is silence");
    ctl.ramp(nan, 1e9, Duration::ZERO, Curve::LINEAR, false).unwrap();
    mix.process(&mut out);
    assert!(out.iter().all(|s| (s - 0.16).abs() < 1e-6), "at most +24 dB: {out:?}");
}

#[test]
fn dropped_controller_frees_its_stream_slots() {
    let (buf, data) = stream_buffer(2, &[0, 1]);
    let (mut ctl, _mix) = setup(2);
    let mut p = VoiceParams::new(buf.clone());
    p.loops = [LoopRegion { start: 10, end: 20, repeats: None, delay: 0 }].into();
    ctl.play(p).unwrap();
    assert_eq!((data.positions().count(), data.pins().len()), (1, 1));
    // E.g. the preview device is switched while it plays.
    drop(ctl);
    assert_eq!((data.positions().count(), data.pins().len()), (0, 0));
}

fn left(mixer: &mut Mixer, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * mixer.channels()];
    mixer.process(&mut out);
    out.chunks(mixer.channels()).map(|f| f[0]).collect()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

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
fn exit_all_loops_leaves_every_vamp_at_once() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(12));
    p.loops = [vamp(1, 3), vamp(6, 8)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 5), [0, 1, 2, 1, 2]);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, true, false).unwrap();
    assert_eq!(played_frames(&mut mix, 10), [3, 4, 5, 6, 7, 8, 9, 10, 11, 0]);
}

#[test]
fn exit_all_loops_immediately_skips_the_rest_of_the_current_one() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(12));
    p.loops = [vamp(1, 4), vamp(6, 8)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 2), [0, 1]);
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 0 }, true, false).unwrap();
    assert_eq!(played_frames(&mut mix, 9), [4, 5, 6, 7, 8, 9, 10, 11, 0]);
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

/// Envelope, pan and rate of the `Frozen` events among the pending ones.
fn frozen(ctl: &mut Controller) -> Vec<(Held, f32, f32, f32)> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::Frozen { ramp, envelope, pan, rate, .. } => Some((ramp, envelope, pan, rate)),
            _ => None,
        })
        .collect()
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

/// Kinds of the notifications among the pending events, in order: `N` for
/// `NearEnd`, `X` for a loop exit, `L` for the last one, `F` for `Finished`.
fn notifications(ctl: &mut Controller) -> String {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::NearEnd(_) => Some('N'),
            Event::LoopExited { last: false, .. } => Some('X'),
            Event::LoopExited { last: true, .. } => Some('L'),
            Event::Finished { .. } => Some('F'),
            _ => None,
        })
        .collect()
}

#[test]
fn near_end_comes_in_the_block_that_reaches_it() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(100));
    p.notify_before_end = Some(30);
    ctl.play(p).unwrap();
    played_frames(&mut mix, 69);
    assert_eq!(notifications(&mut ctl), "");
    played_frames(&mut mix, 1);
    assert_eq!(notifications(&mut ctl), "N");
    played_frames(&mut mix, 40);
    assert_eq!(notifications(&mut ctl), "F", "once, then the end");
}

#[test]
fn near_end_waits_for_the_last_pass_of_a_loop() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [LoopRegion { start: 0, end: 10, repeats: Some(2), delay: 0 }].into();
    p.notify_before_end = Some(3);
    ctl.play(p).unwrap();
    for _ in 0..2 {
        played_frames(&mut mix, 10);
        assert_eq!(notifications(&mut ctl), "");
    }
    played_frames(&mut mix, 6);
    assert_eq!(notifications(&mut ctl), "");
    played_frames(&mut mix, 1);
    assert_eq!(notifications(&mut ctl), "N");
}

#[test]
fn near_end_waits_for_the_exit() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(20));
    p.loops = [vamp(12, 18)].into();
    p.notify_before_end = Some(10);
    let id = ctl.play(p).unwrap();
    played_frames(&mut mix, 50);
    assert_eq!(notifications(&mut ctl), "");
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 0 }, false, false).unwrap();
    played_frames(&mut mix, 1);
    assert_eq!(notifications(&mut ctl), "LN");
}

#[test]
fn a_seek_past_near_end_reports_at_once_and_only_once() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(100));
    p.notify_before_end = Some(10);
    let id = ctl.play(p).unwrap();
    played_frames(&mut mix, 5);
    ctl.seek(id, 95, 0).unwrap();
    played_frames(&mut mix, 1);
    assert_eq!(notifications(&mut ctl), "N");
    ctl.seek(id, 10, 0).unwrap();
    played_frames(&mut mix, 85);
    assert_eq!(notifications(&mut ctl), "");
}

#[test]
fn a_lead_longer_than_the_cue_reports_at_the_start() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(100));
    p.notify_before_end = Some(500);
    ctl.play(p).unwrap();
    played_frames(&mut mix, 1);
    assert_eq!(notifications(&mut ctl), "N");
}

#[test]
fn no_near_end_while_paused_then_at_the_same_sample() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(100));
    p.notify_before_end = Some(30);
    let id = ctl.play(p).unwrap();
    played_frames(&mut mix, 50);
    ctl.pause(id).unwrap();
    // The blend plays frames 50–59, then the voice stands at 60.
    played_frames(&mut mix, 10);
    // A jump past the mark while paused waits for the resume.
    ctl.seek(id, 80, 0).unwrap();
    played_frames(&mut mix, 100);
    assert_eq!(notifications(&mut ctl), "");
    ctl.resume(id).unwrap();
    played_frames(&mut mix, 1);
    assert_eq!(notifications(&mut ctl), "N");

    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(100));
    p.notify_before_end = Some(30);
    let id = ctl.play(p).unwrap();
    played_frames(&mut mix, 50);
    ctl.pause(id).unwrap();
    played_frames(&mut mix, 300);
    ctl.resume(id).unwrap();
    // From 60 on, the mark at 70 is reached after ten frames as without the pause.
    played_frames(&mut mix, 9);
    assert_eq!(notifications(&mut ctl), "");
    played_frames(&mut mix, 1);
    assert_eq!(notifications(&mut ctl), "N");
}

#[test]
fn near_end_comes_before_a_natural_end_but_never_after_a_stop() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.notify_before_end = Some(0);
    ctl.play(p.clone()).unwrap();
    played_frames(&mut mix, 20);
    assert_eq!(notifications(&mut ctl), "NF");

    p.buffer = ramp_buffer(100);
    p.notify_before_end = Some(10);
    let id = ctl.play(p.clone()).unwrap();
    played_frames(&mut mix, 50);
    ctl.stop(id).unwrap();
    played_frames(&mut mix, 100);
    assert_eq!(notifications(&mut ctl), "F");
    let id = ctl.play(p).unwrap();
    played_frames(&mut mix, 50);
    ctl.fade_out(id, Duration::from_millis(100), Curve::LINEAR).unwrap();
    played_frames(&mut mix, 100);
    assert_eq!(notifications(&mut ctl), "F");
}

#[test]
fn loop_exits_are_reported_in_their_block_for_every_mode() {
    let modes = [
        LoopExit::AtLoopEnd,
        LoopExit::AtNextMark { crossfade_frames: 0 },
        LoopExit::Immediate { crossfade_frames: 0 },
    ];
    // Leaves the vamp 10–20 (mark at 15) after playing 0–11: at frame 20,
    // the mark or right away.
    for (mode, frames_to_exit) in modes.into_iter().zip([9, 4, 1]) {
        let (mut ctl, mut mix) = setup(2);
        let mut p = VoiceParams::new(ramp_buffer(40));
        p.loops = [vamp(10, 20)].into();
        p.marks = [15].into();
        let id = ctl.play(p).unwrap();
        played_frames(&mut mix, 12);
        ctl.exit_loop(id, mode, false, false).unwrap();
        played_frames(&mut mix, frames_to_exit - 1);
        assert_eq!(notifications(&mut ctl), "", "{mode:?}");
        played_frames(&mut mix, 1);
        assert_eq!(notifications(&mut ctl), "L", "{mode:?}");
    }
}

#[test]
fn repeats_running_out_are_no_loop_exit() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [LoopRegion { start: 2, end: 5, repeats: Some(2), delay: 0 }].into();
    ctl.play(p).unwrap();
    played_frames(&mut mix, 30);
    assert_eq!(notifications(&mut ctl), "F");
}

#[test]
fn leaving_all_loops_reports_each_and_marks_the_last() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(20));
    p.loops = [vamp(2, 5), vamp(8, 11)].into();
    let id = ctl.play(p).unwrap();
    played_frames(&mut mix, 3);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, true, false).unwrap();
    played_frames(&mut mix, 30);
    assert_eq!(notifications(&mut ctl), "XLF");
}

#[test]
fn a_loop_exit_with_stop_ends_after_the_stop_blend() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 1.0));
    p.loops = [vamp(10, 20)].into();
    let id = ctl.play(p).unwrap();
    left(&mut mix, 12);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, true).unwrap();
    let out = left(&mut mix, 30);
    // Frames 12–20 at full level, from the exit at 20 STOP_FADE (10 frames).
    assert!(out[..9].iter().all(|&s| close(s, 1.0)), "{out:?}");
    assert!(out[9] < 1.0 && out[17] > 0.0, "{out:?}");
    assert!(out[18..].iter().all(|&s| s == 0.0), "{out:?}");
    assert_eq!(notifications(&mut ctl), "LF");
}

/// Right channel of a constant 1.0 buffer: 1 − pan (for pan ≤ 0).
fn right(mixer: &mut Mixer, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * mixer.channels()];
    mixer.process(&mut out);
    out.chunks(mixer.channels()).map(|f| f[1]).collect()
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
fn a_rearming_seek_back_holds_a_vamp_left_already() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(20));
    p.loops = [vamp(4, 8)].into();
    let id = ctl.play(p).unwrap();
    played_frames(&mut mix, 6);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 4), [6, 7, 8, 9]);
    ctl.seek_rearming(id, 2, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 9), [2, 3, 4, 5, 6, 7, 4, 5, 6], "the vamp holds again");
    // A plain seek back does not.
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 3), [7, 8, 9]);
    ctl.seek(id, 2, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 8), [2, 3, 4, 5, 6, 7, 8, 9]);
}

#[test]
fn a_rearmed_vamp_reports_its_exit_again() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(20));
    p.loops = [vamp(4, 8)].into();
    let id = ctl.play(p).unwrap();
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    played_frames(&mut mix, 10);
    assert_eq!(notifications(&mut ctl), "L");
    ctl.seek_rearming(id, 0, 0).unwrap();
    played_frames(&mut mix, 10);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    played_frames(&mut mix, 6);
    assert_eq!(notifications(&mut ctl), "L");
}

#[test]
fn a_rearming_seek_within_a_counted_loop_keeps_its_pass() {
    // Three passes through 2–5.
    let counted = || {
        let (mut ctl, mix) = setup(2);
        let mut p = VoiceParams::new(ramp_buffer(10));
        p.loops = [LoopRegion { start: 2, end: 5, repeats: Some(2), delay: 0 }].into();
        let id = ctl.play(p).unwrap();
        (ctl, mix, id)
    };
    // On the second pass, a jump back within the loop plays it on.
    let (mut ctl, mut mix, id) = counted();
    assert_eq!(played_frames(&mut mix, 7), [0, 1, 2, 3, 4, 2, 3]);
    ctl.seek_rearming(id, 2, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 9), [2, 3, 4, 2, 3, 4, 5, 6, 7]);
    // So on the last pass: it stays the last, the count does not start again.
    let (mut ctl, mut mix, id) = counted();
    assert_eq!(played_frames(&mut mix, 10), [0, 1, 2, 3, 4, 2, 3, 4, 2, 3]);
    ctl.seek_rearming(id, 2, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 10), [2, 3, 4, 5, 6, 7, 8, 9, 0, 0]);
    assert_eq!(notifications(&mut ctl), "F");
    // A jump back before the loop counts it from the start again.
    let (mut ctl, mut mix, id) = counted();
    played_frames(&mut mix, 10);
    ctl.seek_rearming(id, 0, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 13), [0, 1, 2, 3, 4, 2, 3, 4, 2, 3, 4, 5, 6]);
}

#[test]
fn a_rearming_seek_on_the_last_pass_holds_the_vamps_after_it_again() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(12));
    p.loops = [LoopRegion { start: 2, end: 5, repeats: Some(1), delay: 0 }, vamp(6, 8)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 7), [0, 1, 2, 3, 4, 2, 3]);
    // Released ahead, then back within the counted loop's last pass.
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    ctl.seek_rearming(id, 3, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 7), [3, 4, 5, 6, 7, 6, 7], "the vamp holds again");
    assert_eq!(notifications(&mut ctl), "", "no exit to report");
}

/// Five passes through 2–5 of a ramp of 10 frames.
fn five_passes() -> (Controller, Mixer, VoiceId) {
    let (mut ctl, mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [LoopRegion { start: 2, end: 5, repeats: Some(4), delay: 0 }].into();
    let id = ctl.play(p).unwrap();
    (ctl, mix, id)
}

#[test]
fn a_counted_loop_left_early_plays_its_pass_to_the_end_and_goes_on() {
    let (mut ctl, mut mix, id) = five_passes();
    // On the second pass.
    assert_eq!(played_frames(&mut mix, 6), [0, 1, 2, 3, 4, 2]);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 9), [3, 4, 5, 6, 7, 8, 9, 0, 0]);
    assert_eq!(notifications(&mut ctl), "LF", "the exit is reported like a vamp's");
    // At once, too.
    let (mut ctl, mut mix, id) = five_passes();
    assert_eq!(played_frames(&mut mix, 6), [0, 1, 2, 3, 4, 2]);
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 0 }, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 6), [5, 6, 7, 8, 9, 0]);
}

#[test]
fn leaving_a_counted_loop_on_its_last_pass_changes_nothing() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [LoopRegion { start: 2, end: 5, repeats: Some(1), delay: 0 }].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 6), [0, 1, 2, 3, 4, 2]);
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 0 }, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 10), [3, 4, 5, 6, 7, 8, 9, 0, 0, 0]);
    assert_eq!(notifications(&mut ctl), "F", "nothing was left");
}

#[test]
fn a_counted_loop_left_early_waits_for_near_end_until_its_last_pass() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [LoopRegion { start: 0, end: 10, repeats: Some(4), delay: 0 }].into();
    p.notify_before_end = Some(3);
    let id = ctl.play(p).unwrap();
    played_frames(&mut mix, 12);
    assert_eq!(notifications(&mut ctl), "");
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    // The second pass is now the last: near end three frames before its end.
    played_frames(&mut mix, 4);
    assert_eq!(notifications(&mut ctl), "");
    played_frames(&mut mix, 1);
    assert_eq!(notifications(&mut ctl), "N");
    played_frames(&mut mix, 10);
    assert_eq!(notifications(&mut ctl), "LF");
}

#[test]
fn a_rearming_seek_back_holds_a_counted_loop_left_early_for_its_passes_left() {
    let (mut ctl, mut mix, id) = five_passes();
    // Second pass, released, then back within the loop: passes 2–5 again.
    assert_eq!(played_frames(&mut mix, 6), [0, 1, 2, 3, 4, 2]);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    ctl.seek_rearming(id, 2, 0).unwrap();
    assert_eq!(
        played_frames(&mut mix, 16),
        [2, 3, 4, 2, 3, 4, 2, 3, 4, 2, 3, 4, 5, 6, 7, 8],
        "the pass stays, the count does not start again"
    );
    assert_eq!(notifications(&mut ctl), "", "no exit to report");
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

/// FNV-1a over the bits of every sample.
fn checksum(samples: &[f32]) -> u64 {
    samples
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |h, s| (h ^ u64::from(s.to_bits())).wrapping_mul(0x0000_0100_0000_01b3))
}

/// A voice through most of what the engine does at 100 %: loops, vamps,
/// marks, crossfades, fades, pan, trim, duck, pause, seeks and the end fade.
/// Its output must stay bit-identical while the voice is reworked.
#[test]
fn direct_playback_stays_bit_identical() {
    let (mut ctl, mut mix) = setup(4);
    let samples = (0..3000)
        .flat_map(|i| {
            let t = i as f32;
            [(t * 0.031).sin() * 0.6 + (t * 0.17).sin() * 0.2, (t * 0.023).cos() * 0.5]
        })
        .collect();
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    p.start = 50;
    p.end = Some(2900);
    p.loops =
        [LoopRegion { start: 200, end: 400, repeats: Some(2), delay: 0 }, vamp(700, 1000), vamp(1500, 1800)]
            .into();
    p.marks = [300, 800, 900, 1600, 1700].into();
    p.gain = 0.8;
    p.fade_in_frames = 120;
    (p.fade_in_curve, p.end_fade_curve) = (Curve::decibel(-60.0, Shape::S), Curve::decibel(-60.0, Shape::S));
    p.loop_crossfade_frames = 16;
    p.end_fade_frames = 300;
    p.pan = -0.3;
    p.out = VoiceOut::Direct(2);
    p.notify_before_end = Some(250);
    let id = ctl.play(p).unwrap();
    let mut out = Vec::new();
    let mut render = |mix: &mut Mixer, frames: usize| {
        let mut block = vec![0.0; frames * 4];
        mix.process(&mut block);
        out.extend_from_slice(&block);
    };
    render(&mut mix, 333);
    ctl.set_trim(id, 0.7).unwrap();
    render(&mut mix, 517);
    ctl.set_duck(id, 0.5, Duration::from_millis(40), Curve::S).unwrap();
    render(&mut mix, 211);
    ctl.exit_loop(id, LoopExit::AtNextMark { crossfade_frames: 12 }, false, false).unwrap();
    render(&mut mix, 300);
    ctl.pause(id).unwrap();
    render(&mut mix, 64);
    ctl.resume(id).unwrap();
    render(&mut mix, 129);
    ctl.pan_to(id, 0.6, Duration::from_millis(90), Curve::S).unwrap();
    render(&mut mix, 250);
    ctl.seek_rearming(id, 1200, 20).unwrap();
    render(&mut mix, 701);
    ctl.ramp(id, 0.3, Duration::from_millis(100), Curve::LINEAR, false).unwrap();
    render(&mut mix, 77);
    ctl.hold_fade(id, true).unwrap();
    render(&mut mix, 50);
    ctl.hold_fade(id, false).unwrap();
    render(&mut mix, 400);
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 8 }, true, false).unwrap();
    render(&mut mix, 1500);
    let events = notifications(&mut ctl);
    assert_eq!(events, "LLNF");
    // exp/powf/sin/cos are not bit-identical across platform math libraries,
    // so each platform keeps its own reference.
    let expected = if cfg!(windows) { 15_314_079_694_624_818_452 } else { 11_650_923_010_622_121_135 };
    assert_eq!(checksum(&out), expected);
}

// Rate and pitch: varispeed through the interpolation, everything else
// through a stretcher. At a real sample rate, with tolerances where the
// stretcher is involved.

const HZ: u32 = 48_000;

fn setup_hz(stretchers: usize) -> (Controller, Mixer) {
    engine(EngineConfig { stretchers, prime_ratio: 16, ..EngineConfig::new(HZ, 2) })
}

fn sine_buffer(freq: f32, secs: f32) -> Arc<AudioBuffer> {
    let frames = (secs * HZ as f32) as usize;
    let samples = (0..frames)
        .flat_map(|i| {
            let s = (std::f32::consts::TAU * freq * i as f32 / HZ as f32).sin() * 0.5;
            [s, s]
        })
        .collect();
    Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples))
}

/// Renders in callbacks of 256 frames until the voice ends (or `limit`
/// frames); the left channel and the frames until `Finished`.
fn render_until_finished(ctl: &mut Controller, mix: &mut Mixer, limit: usize) -> (Vec<f32>, Option<usize>) {
    let mut left = Vec::new();
    let mut end = None;
    while left.len() < limit && end.is_none() {
        let mut out = vec![0.0; 256 * 2];
        mix.process(&mut out);
        left.extend(out.chunks(2).map(|f| f[0]));
        if ctl.poll_events().any(|e| matches!(e, Event::Finished { .. })) {
            end = Some(left.len());
        }
    }
    (left, end)
}

/// Frequency from the rising zero crossings.
fn frequency_of(left: &[f32]) -> f32 {
    let crossings: Vec<usize> = (1..left.len()).filter(|&i| left[i - 1] < 0.0 && left[i] >= 0.0).collect();
    let (first, last) = (crossings[0], crossings[crossings.len() - 1]);
    (crossings.len() - 1) as f32 * HZ as f32 / (last - first) as f32
}

fn rms(s: &[f32]) -> f32 {
    (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
}

#[test]
fn speed_of_one_keeps_direct_playback() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(ramp_buffer(10))).unwrap();
    assert_eq!(played_frames(&mut mix, 3), [0, 1, 2]);
    ctl.speed_to(id, 1.0, 1.0, Duration::ZERO, Curve::LINEAR).unwrap();
    assert_eq!(played_frames(&mut mix, 8), [3, 4, 5, 6, 7, 8, 9, 0]);
}

#[test]
fn varispeed_takes_over_without_a_seam() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(ramp_buffer(400))).unwrap();
    assert_eq!(played_frames(&mut mix, 100)[99], 99);
    ctl.speed_to(id, 0.5, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    let mut out = vec![0.0; 6 * 2];
    mix.process(&mut out);
    let left: Vec<f32> = out.chunks(2).map(|f| f[0] * 1000.0).collect();
    // The next frame exactly, then half steps (a ramp interpolates to a ramp).
    assert_eq!(left[0], 100.0);
    for (i, got) in left.iter().enumerate() {
        assert!((got - (100.0 + i as f32 * 0.5)).abs() < 0.01, "{left:?}");
    }
}

#[test]
fn varispeed_changes_duration_and_pitch_together() {
    for rate in [0.5f32, 1.5] {
        let (mut ctl, mut mix) = setup_hz(0);
        let mut p = VoiceParams::new(sine_buffer(440.0, 1.0));
        p.rate = rate;
        p.pitch = rate;
        ctl.play(p).unwrap();
        let (left, end) = render_until_finished(&mut ctl, &mut mix, 3 * HZ as usize);
        let want = HZ as f32 / rate;
        let end = end.unwrap() as f32;
        assert!((end - want).abs() <= 256.0 + 100.0, "rate {rate}: ended after {end}");
        let f = frequency_of(&left[1000..(want as usize - 1000)]);
        assert!((f - 440.0 * rate).abs() < 440.0 * rate * 0.002, "rate {rate}: {f} Hz");
        assert!(ctl.poll_events().all(|e| !matches!(e, Event::NoStretcher(_))));
    }
}

#[test]
fn varispeed_level_stays_even() {
    let (mut ctl, mut mix) = setup_hz(0);
    let mut p = VoiceParams::new(sine_buffer(1000.0, 1.0));
    p.rate = 0.7;
    p.pitch = 0.7;
    ctl.play(p).unwrap();
    let (left, _) = render_until_finished(&mut ctl, &mut mix, HZ as usize);
    let level = rms(&left[2000..20_000]);
    assert!((level - 0.5 / 2f32.sqrt()).abs() < 0.005, "{level}");
}

#[test]
fn stretched_keeps_pitch_or_shifts_it_alone() {
    // Rate 1.5 keeping the pitch: shorter, still 440 Hz.
    let (mut ctl, mut mix) = setup_hz(2);
    let mut p = VoiceParams::new(sine_buffer(440.0, 1.5));
    p.rate = 1.5;
    p.pitch = 1.0;
    ctl.play(p).unwrap();
    let (left, end) = render_until_finished(&mut ctl, &mut mix, 3 * HZ as usize);
    let end = end.unwrap() as f32;
    assert!((end - HZ as f32).abs() < 0.05 * HZ as f32, "ended after {end}");
    let f = frequency_of(&left[5000..40_000]);
    assert!((f - 440.0).abs() < 4.0, "{f} Hz");

    // An octave up at the original rate: as long, 880 Hz.
    let (mut ctl, mut mix) = setup_hz(2);
    let mut p = VoiceParams::new(sine_buffer(440.0, 1.0));
    p.pitch = 2.0;
    ctl.play(p).unwrap();
    let (left, end) = render_until_finished(&mut ctl, &mut mix, 3 * HZ as usize);
    let end = end.unwrap() as f32;
    assert!((end - HZ as f32).abs() < 0.05 * HZ as f32, "ended after {end}");
    let f = frequency_of(&left[5000..40_000]);
    assert!((f - 880.0).abs() < 8.0, "{f} Hz");
}

#[test]
fn a_stretched_start_is_on_time() {
    // Silence, then a tone from 0.5 s: at rate 0.5 it is heard from 1 s.
    let (mut ctl, mut mix) = setup_hz(2);
    let half = HZ as usize / 2;
    let samples = (0..HZ as usize)
        .flat_map(|i| {
            let s = if i < half { 0.0 } else { (i as f32 * 0.05).sin() * 0.5 };
            [s, s]
        })
        .collect();
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples)));
    p.rate = 0.5;
    p.pitch = 1.0;
    ctl.play(p).unwrap();
    let mut left = Vec::new();
    let mut started_at = None;
    while left.len() < 2 * HZ as usize {
        let mut out = vec![0.0; 256 * 2];
        mix.process(&mut out);
        left.extend(out.chunks(2).map(|f| f[0]));
        if started_at.is_none() && ctl.poll_events().any(|e| matches!(e, Event::Started(_))) {
            started_at = Some(left.len());
        }
    }
    let started_at = started_at.unwrap();
    // Pre-roll delays the start by a few callbacks at most.
    assert!(started_at <= 4 * 256, "started after {started_at}");
    let onset = left.iter().position(|s| s.abs() > 0.25).unwrap() - (started_at - 256);
    let want = HZ as usize;
    assert!(onset.abs_diff(want) < HZ as usize / 50, "onset at {onset}, want {want}");
}

#[test]
fn switching_to_the_stretcher_lines_up() {
    let (mut ctl, mut mix) = setup_hz(2);
    let id = ctl.play(VoiceParams::new(sine_buffer(300.0, 2.0))).unwrap();
    let mut left = Vec::new();
    let render = |mix: &mut Mixer, frames: usize, left: &mut Vec<f32>| {
        let mut out = vec![0.0; frames * 2];
        mix.process(&mut out);
        left.extend(out.chunks(2).map(|f| f[0]));
    };
    render(&mut mix, 4800, &mut left);
    // Pitch apart from the rate: over to the stretcher, still at rate 1.
    ctl.speed_to(id, 1.0, 1.0001, Duration::ZERO, Curve::LINEAR).unwrap();
    for _ in 0..60 {
        render(&mut mix, 256, &mut left);
    }
    // No dip or comb while blending: every 10 ms stays at the tone's level.
    let want = 0.5 / 2f32.sqrt();
    for (i, w) in left.chunks(480).enumerate() {
        let level = rms(w);
        assert!((level / want).log10().abs() * 20.0 < 1.0, "10 ms window {i}: {level}");
    }
    // Lined up: after the switch the tone goes on in phase with the file.
    let tail = left.len() - 2000;
    let expected = |n: usize| (std::f32::consts::TAU * 300.0 * n as f32 / HZ as f32).sin() * 0.5;
    let diff: Vec<f32> = (tail..left.len()).map(|n| left[n] - expected(n)).collect();
    assert!(rms(&diff) < 0.02, "{}", rms(&diff));
}

#[test]
fn near_end_and_end_fade_count_in_real_time() {
    let (mut ctl, mut mix) = setup_hz(0);
    let mut p = VoiceParams::new(sine_buffer(440.0, 1.0));
    p.rate = 0.5;
    p.pitch = 0.5;
    p.notify_before_end = Some(HZ as usize / 2);
    p.end_fade_frames = HZ / 4;
    ctl.play(p).unwrap();
    let mut left = Vec::new();
    let (mut near, mut end) = (None, None);
    while end.is_none() && left.len() < 3 * HZ as usize {
        let mut out = vec![0.0; 256 * 2];
        mix.process(&mut out);
        left.extend(out.chunks(2).map(|f| f[0]));
        for e in ctl.poll_events() {
            match e {
                Event::NearEnd(_) => near = Some(left.len()),
                Event::Finished { .. } => end = Some(left.len()),
                _ => {}
            }
        }
    }
    let (near, end) = (near.unwrap(), end.unwrap());
    assert!((end - near).abs_diff(HZ as usize / 2) <= 512, "near end {near}, end {end}");
    // The end fade starts a quarter second (real time) before the end.
    let peak = |from: usize| left[from..from + 480].iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(peak(end - HZ as usize / 4 - 2000) > 0.45);
    assert!(peak(end - HZ as usize / 8 - 240) < 0.35);
}

#[test]
fn a_stretched_vamp_loops_and_is_left_when_heard() {
    let (mut ctl, mut mix) = setup_hz(2);
    let mut p = VoiceParams::new(sine_buffer(440.0, 2.0));
    p.loops = [vamp(HZ as usize / 2, HZ as usize)].into();
    p.rate = 0.8;
    p.pitch = 1.0;
    let id = ctl.play(p).unwrap();
    let mut frames = 0;
    let mut render = |mix: &mut Mixer, n: usize| {
        for _ in 0..n {
            let mut out = vec![0.0; 256 * 2];
            mix.process(&mut out);
            frames += 256;
        }
        frames
    };
    // Two seconds at 80 %: 1.6 s of file, looping in 0.5–1 s.
    render(&mut mix, 375);
    assert!(ctl.poll_events().all(|e| !matches!(e, Event::LoopExited { .. } | Event::Finished { .. })));
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    let mut exited = None;
    let mut position_before = None;
    for _ in 0..200 {
        let now = render(&mut mix, 1);
        for e in ctl.poll_events() {
            match e {
                Event::Position { frame, .. } if exited.is_none() => position_before = Some(frame),
                Event::LoopExited { .. } => exited = Some(now),
                _ => {}
            }
        }
        if exited.is_some() {
            break;
        }
    }
    assert!(exited.is_some());
    // Heard just before the exit: near the loop end.
    let before = position_before.unwrap();
    assert!(before > HZ as usize * 3 / 4 && before <= HZ as usize, "{before}");
}

#[test]
fn without_a_free_stretcher_the_voice_plays_varispeed() {
    let (mut ctl, mut mix) = setup_hz(1);
    let mut p = VoiceParams::new(sine_buffer(440.0, 1.0));
    p.rate = 1.2;
    p.pitch = 1.0;
    let first = ctl.play(p.clone()).unwrap();
    let second = ctl.play(p).unwrap();
    let mut out = vec![0.0; 256 * 2];
    mix.process(&mut out);
    let lacking: Vec<VoiceId> = ctl
        .poll_events()
        .filter_map(|e| match e {
            Event::NoStretcher(id) => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(lacking, [second]);
    assert_ne!(first, second);
    // The first gives its stretcher back when it ends; the next one gets it.
    let _ = render_until_finished(&mut ctl, &mut mix, 2 * HZ as usize);
    let (_, _) = render_until_finished(&mut ctl, &mut mix, 2 * HZ as usize);
    let mut p = VoiceParams::new(sine_buffer(440.0, 0.1));
    p.pitch = 1.5;
    ctl.play(p).unwrap();
    mix.process(&mut out);
    assert!(ctl.poll_events().all(|e| !matches!(e, Event::NoStretcher(_))));
}

#[test]
fn a_held_speed_move_stands_still() {
    let (mut ctl, mut mix) = setup_hz(0);
    let id = ctl.play(VoiceParams::new(sine_buffer(440.0, 2.0))).unwrap();
    ctl.speed_to(id, 0.5, 0.5, Duration::from_millis(500), Curve::LINEAR).unwrap();
    let mut out = vec![0.0; 12_000 * 2];
    mix.process(&mut out);
    ctl.hold_speed(id, true).unwrap();
    mix.process(&mut out);
    mix.process(&mut out);
    let rates: Vec<f32> = ctl
        .poll_events()
        .filter_map(|e| match e {
            Event::Position { rate, .. } => Some(rate),
            _ => None,
        })
        .collect();
    let last = *rates.last().unwrap();
    // A quarter of the way down after 250 ms, and held there.
    assert!((last - 0.75).abs() < 0.01, "{rates:?}");
    ctl.hold_speed(id, false).unwrap();
    mix.process(&mut out);
    mix.process(&mut out);
    let rate = ctl
        .poll_events()
        .filter_map(|e| match e {
            Event::Position { rate, .. } => Some(rate),
            _ => None,
        })
        .last()
        .unwrap();
    assert_eq!(rate, 0.5);
}

#[test]
fn a_paused_stretched_voice_goes_on_where_it_stood() {
    let (mut ctl, mut mix) = setup_hz(1);
    let mut p = VoiceParams::new(sine_buffer(440.0, 2.0));
    p.rate = 0.9;
    p.pitch = 1.0;
    let id = ctl.play(p).unwrap();
    let mut out = vec![0.0; 9_000 * 2];
    mix.process(&mut out);
    mix.process(&mut out);
    let before = ctl
        .poll_events()
        .filter_map(|e| match e {
            Event::Position { frame, .. } => Some(frame),
            _ => None,
        })
        .last()
        .unwrap();
    ctl.pause(id).unwrap();
    for _ in 0..5 {
        mix.process(&mut out);
    }
    let during: Vec<usize> = ctl
        .poll_events()
        .filter_map(|e| match e {
            Event::Position { frame, .. } => Some(frame),
            _ => None,
        })
        .collect();
    // The pause blend lets a few hundred frames through, then it stands.
    assert!(during.windows(2).all(|w| w[0] == w[1]), "{during:?}");
    assert!(during[0] - before < 1000, "{before} → {during:?}");
    ctl.resume(id).unwrap();
    let mut out = vec![0.0; 2400 * 2];
    mix.process(&mut out);
    // Plays on at once, at full level.
    let level = rms(&out.chunks(2).map(|f| f[0]).skip(960).collect::<Vec<_>>());
    assert!(level > 0.3, "{level}");
}

/// Plays `p` for a while, pauses it, sets `rate` and `pitch`, and resumes it
/// half a second later: where it stood and its left channel from then on.
/// `during_blend`: set while the pause still blends out.
fn changed_while_paused(p: VoiceParams, rate: f32, pitch: f32, during_blend: bool) -> (usize, Vec<f32>) {
    let (mut ctl, mut mix) = engine(EngineConfig {
        stretchers: 1,
        prime_ratio: 16,
        report_rate_hz: 1000,
        ..EngineConfig::new(HZ, 2)
    });
    let id = ctl.play(p).unwrap();
    left(&mut mix, 256 * 60);
    ctl.pause(id).unwrap();
    if !during_blend {
        left(&mut mix, 256 * 8);
    }
    ctl.speed_to(id, rate, pitch, Duration::from_secs(5), Curve::LINEAR).unwrap();
    left(&mut mix, 256 * 8);
    let _: Vec<_> = ctl.poll_events().collect();
    for _ in 0..86 {
        assert!(left(&mut mix, 256).iter().all(|&s| s == 0.0), "silent while paused");
    }
    let reports: Vec<(usize, f32, f32)> = ctl
        .poll_events()
        .filter_map(|e| match e {
            Event::Position { frame, rate, pitch, .. } => Some((frame, rate, pitch)),
            _ => None,
        })
        .collect();
    let (frame, ..) = reports[0];
    assert!(reports.iter().all(|&r| r == (frame, rate, pitch)), "set at once, and stands: {reports:?}");
    ctl.resume(id).unwrap();
    let mut got = Vec::new();
    for _ in 0..40 {
        got.extend(left(&mut mix, 256));
    }
    (frame, got)
}

#[test]
fn speed_set_while_paused_holds_from_the_first_frame_after_the_resume() {
    // Played straight, as varispeed and through the stretcher before.
    for (rate, pitch) in [(1.0, 1.0), (0.8, 0.8), (0.8, 1.0)] {
        for during_blend in [false, true] {
            let mut p = VoiceParams::new(sine_buffer(500.0, 3.0));
            (p.rate, p.pitch) = (rate, pitch);
            let (_, got) = changed_while_paused(p, 1.0, 2.0, during_blend);
            let what = format!("from {rate}, {pitch}, during the blend: {during_blend}");
            for (i, w) in got[960..].as_chunks::<960>().0.iter().enumerate() {
                let hz = frequency_of(w);
                assert!((hz - 1000.0).abs() < 30.0, "{what}: {hz} Hz in window {i}");
                let level = rms(w) / (0.5 / 2f32.sqrt());
                assert!(level.log10().abs() * 20.0 < 1.5, "{what}: level {level} in window {i}");
            }
        }
    }
}

#[test]
fn speed_set_while_paused_goes_on_at_the_frame_it_stood_at() {
    for (rate, pitch) in [(1.0, 1.0), (1.0, 0.9)] {
        let mut p = VoiceParams::new(sine_buffer(300.0, 3.0));
        (p.rate, p.pitch) = (rate, pitch);
        let (frame, got) = changed_while_paused(p, 1.0, 1.0001, false);
        let expected = |n: usize| (std::f32::consts::TAU * 300.0 * n as f32 / HZ as f32).sin() * 0.5;
        for at in (960..got.len() - 960).step_by(960) {
            let diff: Vec<f32> = (at..at + 960).map(|n| got[n] - expected(frame + n)).collect();
            assert!(rms(&diff) < 0.05, "from {rate}, {pitch}: {} at {at}", rms(&diff));
        }
    }
}

#[test]
fn speed_set_while_paused_near_a_loop_end_keeps_the_passes() {
    // Three passes of a second, paused around the end of the first: what the
    // stretcher is fed has jumped back before that is heard.
    for pause_after in (HZ as usize - 12_000..HZ as usize + 6_000).step_by(1500) {
        let (mut ctl, mut mix) = setup_hz(1);
        let mut p = counted_at(sine_buffer(300.0, 1.0), 3, 1.0, 0.9);
        p.loop_crossfade_frames = 480;
        let id = ctl.play(p).unwrap();
        left(&mut mix, pause_after);
        ctl.pause(id).unwrap();
        left(&mut mix, 2400);
        ctl.speed_to(id, 1.0, 1.1, Duration::ZERO, Curve::LINEAR).unwrap();
        left(&mut mix, 2400);
        ctl.resume(id).unwrap();
        let (_, end) = render_until_finished(&mut ctl, &mut mix, 4 * HZ as usize);
        let end = pause_after + end.unwrap();
        assert!(end.abs_diff(3 * HZ as usize) < 1500, "paused after {pause_after}: {end}");
    }
}

/// The left channel as (fractional) frame indices of [`ramp_buffer`].
fn played_at(mixer: &mut Mixer, frames: usize) -> Vec<f32> {
    left(mixer, frames).iter().map(|s| s * 1000.0).collect()
}

/// `got[from..to]` follows `first + i * step`.
fn follows(got: &[f32], from: usize, to: usize, first: f32, step: f32) -> bool {
    (from..to).all(|i| (got[i] - (first + (i - from) as f32 * step)).abs() < 0.01)
}

#[test]
fn a_varispeed_voice_sought_back_from_its_end_plays_on() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(200));
    p.rate = 0.5;
    p.pitch = 0.5;
    let id = ctl.play(p).unwrap();
    // At frame 150 the lookahead has run into the end (200) already.
    let got = played_at(&mut mix, 300);
    assert!(follows(&got, 40, 300, 20.0, 0.5), "{got:?}");
    ctl.seek(id, 100, 0).unwrap();
    // The lookahead (150–199) plays out, then from 100 on to the end.
    let got = played_at(&mut mix, 290);
    assert!(follows(&got, 0, 60, 150.0, 0.5), "{got:?}");
    assert!(follows(&got, 140, 260, 120.0, 0.5), "{got:?}");
    assert_eq!(mix.active_voices(), 1, "{got:?}");
    played_at(&mut mix, 20);
    assert_eq!(mix.active_voices(), 0);
}

#[test]
fn a_stretched_voice_sought_back_from_its_end_plays_on() {
    let (mut ctl, mut mix) = setup_hz(1);
    let mut p = VoiceParams::new(sine_buffer(440.0, 1.0));
    p.rate = 0.9;
    p.pitch = 1.0;
    let id = ctl.play(p).unwrap();
    // 1 s at 0.9 is heard for 53_333 frames; 50 ms before that, the
    // stretcher has been fed the end already.
    let mut out = vec![0.0; 256 * 2];
    for _ in 0..(53_333 - 2400) / 256 {
        mix.process(&mut out);
    }
    assert!(ctl.poll_events().all(|e| !matches!(e, Event::Finished { .. })));
    ctl.seek(id, 24_000, 480).unwrap();
    let (left, end) = render_until_finished(&mut ctl, &mut mix, 2 * HZ as usize);
    // Half a second at 0.9 more, after the stretcher's latency.
    let end = end.unwrap();
    assert!(end > 26_666 && end < 26_666 + 12_000, "ended after {end}");
    assert!(rms(&left[10_000..20_000]) > 0.3);
}

#[test]
fn a_seek_while_paused_on_varispeed_stands_at_the_target_and_plays_from_there() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: 1000, ..EngineConfig::new(RATE, 2) });
    let mut p = VoiceParams::new(ramp_buffer(600));
    p.rate = 0.5;
    p.pitch = 0.5;
    let id = ctl.play(p).unwrap();
    played_at(&mut mix, 100);
    ctl.pause(id).unwrap();
    played_at(&mut mix, 20);
    ctl.seek(id, 300, 5).unwrap();
    played_at(&mut mix, 10);
    let frame = ctl
        .poll_events()
        .filter_map(|e| match e {
            Event::Position { frame, .. } => Some(frame),
            _ => None,
        })
        .last();
    assert_eq!(frame, Some(300), "the position follows at once");
    ctl.resume(id).unwrap();
    // From 300 at once, nothing of the old place (55) first.
    let got = played_at(&mut mix, 100);
    assert!(follows(&got, 40, 100, 320.0, 0.5), "{got:?}");
}

#[test]
fn a_voice_started_paused_on_varispeed_reports_its_start() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: 1000, ..EngineConfig::new(RATE, 2) });
    let mut p = VoiceParams::new(ramp_buffer(600));
    p.start = 300;
    p.rate = 0.5;
    p.pitch = 0.5;
    p.paused = true;
    ctl.play(p).unwrap();
    played_at(&mut mix, 10);
    let frames: Vec<usize> = ctl
        .poll_events()
        .filter_map(|e| match e {
            Event::Position { frame, .. } => Some(frame),
            _ => None,
        })
        .collect();
    assert_eq!(frames, [300]);
}

#[test]
fn a_seek_while_paused_when_stretched_drops_what_the_stretcher_holds() {
    // A tone for 1 s, then silence.
    let (mut ctl, mut mix) = engine(EngineConfig {
        stretchers: 1,
        prime_ratio: 16,
        report_rate_hz: 1000,
        ..EngineConfig::new(HZ, 2)
    });
    let samples = (0..2 * HZ as usize)
        .flat_map(|i| {
            let s = if i < HZ as usize { (i as f32 * 0.05).sin() * 0.5 } else { 0.0 };
            [s, s]
        })
        .collect();
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples)));
    p.rate = 0.9;
    p.pitch = 1.0;
    let id = ctl.play(p).unwrap();
    let mut out = vec![0.0; 256 * 2];
    for _ in 0..60 {
        mix.process(&mut out);
    }
    ctl.pause(id).unwrap();
    for _ in 0..4 {
        mix.process(&mut out);
    }
    let _: Vec<_> = ctl.poll_events().collect();
    ctl.seek(id, 60_000, 480).unwrap();
    for _ in 0..4 {
        mix.process(&mut out);
    }
    let frames: Vec<usize> = ctl
        .poll_events()
        .filter_map(|e| match e {
            Event::Position { frame, .. } => Some(frame),
            _ => None,
        })
        .collect();
    assert!(frames.iter().all(|&f| f == 60_000), "stands at the target: {frames:?}");
    ctl.resume(id).unwrap();
    let mut out = vec![0.0; 9600 * 2];
    mix.process(&mut out);
    let level = rms(&out.chunks(2).map(|f| f[0]).collect::<Vec<_>>());
    assert!(level < 0.001, "the tone from before is not heard: {level}");
    let (_, end) = render_until_finished(&mut ctl, &mut mix, 2 * HZ as usize);
    let end = end.unwrap() + 9600;
    assert!(end.abs_diff(40_000) < 8_000, "ends after the rest at 0.9: {end}");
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
fn nan_samples_are_silence_at_the_output() {
    let (mut ctl, mut mix) = setup(2);
    let mut samples = vec![0.25; 8];
    samples[2] = f32::NAN;
    ctl.play(VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)))).unwrap();
    let mut out = vec![0.0; 4 * 2];
    mix.process(&mut out);
    assert_eq!(out, [0.25, 0.25, 0.0, 0.25, 0.25, 0.25, 0.25, 0.25]);
}

#[test]
fn a_full_event_queue_holds_finished_voices_until_there_is_room() {
    let (mut ctl, mut mix) = setup(2);
    let buf = constant_buffer(1000, 0.0);
    let looped = || {
        let mut p = VoiceParams::new(buf.clone());
        p.loops = [LoopRegion { start: 0, end: 1000, repeats: None, delay: 0 }].into();
        p
    };
    let first = ctl.play(looped()).unwrap();
    let mut out = vec![0.0; 16 * 2];
    // Every voice slot taken, then rejections until no event fits any more.
    for _ in 1..64 {
        ctl.play(looped()).unwrap();
    }
    mix.process(&mut out);
    for _ in 0..5 {
        for _ in 0..1000 {
            ctl.play(looped()).unwrap();
        }
        mix.process(&mut out);
    }
    ctl.stop(first).unwrap();
    for _ in 0..3 {
        mix.process(&mut out);
    }
    assert_eq!(mix.active_voices(), 64, "waits for room");
    let _: Vec<_> = ctl.poll_events().collect();
    mix.process(&mut out);
    assert_eq!(mix.active_voices(), 63);
    assert_eq!(finished(&mut ctl), [first]);
}

/// Counts allocations and frees of the current thread while armed.
pub mod counting {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    pub struct Counting;

    thread_local! {
        static ARMED: Cell<bool> = const { Cell::new(false) };
        static COUNT: Cell<usize> = const { Cell::new(0) };
    }

    fn count() {
        if ARMED.with(Cell::get) {
            COUNT.with(|c| c.set(c.get() + 1));
        }
    }

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count();
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            count();
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            count();
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    /// Allocations and frees `f` makes on this thread.
    pub fn allocations(f: impl FnOnce()) -> usize {
        COUNT.with(|c| c.set(0));
        ARMED.with(|a| a.set(true));
        f();
        ARMED.with(|a| a.set(false));
        COUNT.with(Cell::get)
    }
}

#[global_allocator]
static ALLOC: counting::Counting = counting::Counting;

#[test]
fn the_audio_thread_never_allocates() {
    let (mut ctl, mut mix) = setup_hz(2);
    let buffer = sine_buffer(440.0, 1.0);
    let mut out = vec![0.0; 256 * 2];
    let mut process = |mix: &mut Mixer, n: usize| {
        counting::allocations(|| {
            for _ in 0..n {
                mix.process(&mut out);
            }
        })
    };
    let mut p = VoiceParams::new(buffer.clone());
    p.loops = [vamp(10_000, 20_000)].into();
    p.end_fade_frames = 4800;
    p.notify_before_end = Some(4800);
    let direct = ctl.play(p.clone()).unwrap();
    let mut p2 = p.clone();
    p2.rate = 0.8;
    p2.pitch = 1.0;
    let stretched = ctl.play(p2).unwrap();
    let mut p3 = p.clone();
    p3.rate = 1.3;
    p3.pitch = 1.3;
    let varispeed = ctl.play(p3).unwrap();
    let mut total = process(&mut mix, 40);
    // Direct over to varispeed, varispeed over to the stretcher (no free
    // one left: plays on varispeed), moves, seeks, exits, pause, a change
    // during it.
    ctl.speed_to(direct, 0.9, 0.9, Duration::from_millis(100), Curve::S).unwrap();
    ctl.speed_to(varispeed, 1.1, 1.0, Duration::from_millis(100), Curve::LINEAR).unwrap();
    ctl.speed_to(stretched, 1.2, 0.8, Duration::from_millis(300), Curve::LINEAR).unwrap();
    total += process(&mut mix, 40);
    ctl.seek(stretched, 5000, 480).unwrap();
    ctl.exit_loop(direct, LoopExit::AtLoopEnd, false, false).unwrap();
    ctl.pause(varispeed).unwrap();
    total += process(&mut mix, 20);
    ctl.speed_to(varispeed, 1.1, 0.9, Duration::ZERO, Curve::LINEAR).unwrap();
    total += process(&mut mix, 20);
    ctl.resume(varispeed).unwrap();
    ctl.freeze(varispeed, Held::Speed).unwrap();
    ctl.exit_loop(stretched, LoopExit::Immediate { crossfade_frames: 480 }, true, true).unwrap();
    ctl.exit_loop(varispeed, LoopExit::AtLoopEnd, true, false).unwrap();
    total += process(&mut mix, 400);
    // Every voice ended; the stretchers are back in the pool.
    let ended = ctl.poll_events().filter(|e| matches!(e, Event::Finished { .. })).count();
    assert_eq!(ended, 3);
    let mut again = VoiceParams::new(buffer);
    again.pitch = 1.5;
    ctl.play(again).unwrap();
    total += process(&mut mix, 10);
    assert!(ctl.poll_events().all(|e| !matches!(e, Event::NoStretcher(_))));
    assert_eq!(total, 0);
}

#[test]
fn idle_stream_reader_is_woken_by_the_control_thread() {
    let (mut ctl, mut mixer) = setup(2);
    let (buf, data) = stream_buffer(4, &[0]);
    // Nothing changes: the wait runs out.
    let seen = data.changes();
    let start = std::time::Instant::now();
    data.wait_for_change(seen, Some(Duration::from_millis(30)));
    assert!(start.elapsed() >= Duration::from_millis(30));
    assert!(!data.has_voices());

    // A reader waiting without a timeout is woken by a new start point …
    let waiter = {
        let data = data.clone();
        std::thread::spawn(move || data.wait_for_change(seen, None))
    };
    std::thread::sleep(Duration::from_millis(20));
    data.set_hints(vec![0, stream::CHUNK_FRAMES * 2]);
    waiter.join().unwrap();

    // … and by a voice taking a slot, after which it follows the positions
    // by itself; its end wakes the reader again.
    let seen = data.changes();
    let id = ctl.play(VoiceParams::new(buf)).unwrap();
    assert!(data.changes() != seen && data.has_voices());
    let seen = data.changes();
    ctl.stop(id).unwrap();
    let mut out = vec![0.0; 2 * 64];
    for _ in 0..4 {
        mixer.process(&mut out);
    }
    let _: Vec<_> = ctl.poll_events().collect();
    assert!(data.changes() != seen && !data.has_voices());

    // Stopping (dropping the buffer) ends the wait, so the thread ends.
    let seen = data.changes();
    data.stop();
    data.wait_for_change(seen, None);
}

#[test]
fn long_stream_loops_pin_only_their_ends() {
    let (mut ctl, _mix) = setup(2);
    let chunk = stream::CHUNK_FRAMES;
    let (buf, data) = stream_buffer(40, &[]);
    let mut p = VoiceParams::new(buf);
    let (start, end) = (10, 38 * chunk);
    p.loops = [LoopRegion { start, end, repeats: None, delay: 0 }].into();
    ctl.play(p).unwrap();
    // RATE 1000 → 500 frames of margin.
    assert_eq!(data.pins(), vec![start..start + chunk + 500, end..end + 500]);
}

#[test]
fn overlapping_stream_loops_keep_the_overlap_loaded() {
    let (mut ctl, _mix) = setup(2);
    let chunk = stream::CHUNK_FRAMES;
    let (buf, data) = stream_buffer(40, &[]);
    let mut p = VoiceParams::new(buf);
    let (start, end) = (10, 38 * chunk);
    p.loops = [LoopRegion { start, end, repeats: None, delay: -(chunk as i64) }].into();
    ctl.play(p).unwrap();
    assert_eq!(data.pins(), vec![start..start + chunk + 500, end - chunk..end + 500]);
}

fn delayed(start: usize, end: usize, repeats: Option<u32>, delay: i64) -> LoopRegion {
    LoopRegion { start, end, repeats, delay }
}

#[test]
fn loop_delay_is_silence_between_passes() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [delayed(2, 5, Some(2), 2)].into();
    ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 20), [0, 1, 2, 3, 4, 0, 0, 2, 3, 4, 0, 0, 2, 3, 4, 5, 6, 7, 8, 9]);
}

#[test]
fn loop_delay_waits_at_the_end_of_the_file_too() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(4));
    p.loops = [delayed(0, 4, Some(1), 3)].into();
    ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 11), [0, 1, 2, 3, 0, 0, 0, 0, 1, 2, 3]);
    assert!(finished(&mut ctl).is_empty());
    played_frames(&mut mix, 1);
    assert_eq!(finished(&mut ctl).len(), 1);
}

#[test]
fn negative_loop_delay_overlaps_the_passes() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(12));
    p.loops = [delayed(2, 8, Some(1), -2)].into();
    ctl.play(p).unwrap();
    // At 6 the second pass starts at 2, while 6 and 7 play on under it.
    assert_eq!(played_frames(&mut mix, 17), [0, 1, 2, 3, 4, 5, 2 + 6, 3 + 7, 4, 5, 6, 7, 8, 9, 10, 11, 0]);
}

#[test]
fn loop_overlap_is_at_most_half_the_loop() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [delayed(2, 8, Some(2), -100)].into();
    ctl.play(p).unwrap();
    // Passes start every 3 frames; only two ever sound at once.
    assert_eq!(
        played_frames(&mut mix, 16),
        [0, 1, 2, 3, 4, 2 + 5, 3 + 6, 4 + 7, 2 + 5, 3 + 6, 4 + 7, 5, 6, 7, 8, 9]
    );
    let l = delayed(2, 8, None, -100);
    assert_eq!((l.overlap(0), l.overlap(2), l.shift(2)), (3, 2, -2));
    assert_eq!((delayed(2, 8, None, 5).overlap(0), delayed(2, 8, None, 5).shift(0)), (0, 5));
}

#[test]
fn overlapping_passes_fade_in_and_out_with_the_crossfade() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.loops = [delayed(10, 40, None, -6)].into();
    p.loop_crossfade_frames = 4;
    ctl.play(p).unwrap();
    let out = left(&mut mix, 50);
    // From 34 the next pass rises over 4 frames on top of the one before,
    // which plays 34–39 fully, then fades out over 4 frames.
    let expected: Vec<f32> = (0..50)
        .map(|i| match i {
            ..34 => 0.5,
            34..38 => 0.5 + 0.5 * (i - 34) as f32 / 4.0,
            38..41 => 1.0,
            41..44 => 0.5 + 0.5 * (44 - i) as f32 / 4.0,
            _ => 0.5,
        })
        .collect();
    assert!(out.iter().zip(&expected).all(|(a, b)| close(*a, *b)), "{out:?}");
}

#[test]
fn a_pass_end_fades_into_the_gap_and_the_next_pass_fades_in() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.loops = [delayed(10, 20, Some(1), 6)].into();
    p.loop_crossfade_frames = 4;
    ctl.play(p).unwrap();
    let out = left(&mut mix, 34);
    let expected: Vec<f32> = (0..34)
        .map(|i| match i {
            ..20 => 0.5,
            20..24 => 0.5 * (24 - i) as f32 / 4.0,
            24..26 => 0.0,
            26..30 => 0.5 * (i - 26) as f32 / 4.0,
            _ => 0.5,
        })
        .collect();
    assert!(out.iter().zip(&expected).all(|(a, b)| close(*a, *b)), "{out:?}");
}

#[test]
fn positions_report_the_silence_left_before_the_next_pass() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: 1000, ..EngineConfig::new(RATE, 2) });
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [delayed(2, 5, Some(1), 3)].into();
    ctl.play(p).unwrap();
    let gaps: Vec<Option<usize>> = (0..10)
        .flat_map(|_| {
            played_frames(&mut mix, 1);
            ctl.poll_events()
                .filter_map(|e| match e {
                    Event::Position { gap, .. } => Some(gap),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect();
    // After 0–4, three silent frames (each reporting what is left after
    // it), then the second pass from 2.
    assert_eq!(gaps, [None, None, None, None, None, Some(2), Some(1), Some(0), None, None]);
}

#[test]
fn an_exit_in_the_gap_plays_on_past_the_loop_end() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [delayed(2, 5, None, 4)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 7), [0, 1, 2, 3, 4, 0, 0]);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 6), [5, 6, 7, 8, 9, 0]);
    assert_eq!(notifications(&mut ctl), "LF");
}

#[test]
fn an_exit_in_the_gap_goes_on_from_the_fading_pass_end() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(40, 0.5));
    p.loops = [delayed(2, 10, None, 20)].into();
    p.loop_crossfade_frames = 4;
    let id = ctl.play(p).unwrap();
    // Two frames into the gap, the pass end fading out into it is at 2/4 …
    let out = left(&mut mix, 12);
    assert!(
        out[..10].iter().all(|x| close(*x, 0.5)) && close(out[10], 0.5) && close(out[11], 0.375),
        "{out:?}"
    );
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    // … and playback goes on from there, rising from that level.
    let out = left(&mut mix, 4);
    assert!(out.iter().zip([0.25, 0.375, 0.5, 0.5]).all(|(a, b)| close(*a, b)), "{out:?}");
}

#[test]
fn a_seek_in_the_gap_plays_from_there() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [delayed(2, 5, None, 100)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 7), [0, 1, 2, 3, 4, 0, 0]);
    ctl.seek(id, 3, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 3), [3, 4, 0]);
}

#[test]
fn an_immediate_exit_fades_out_a_pass_playing_under_the_next() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.loops = [delayed(10, 40, None, -10)].into();
    p.loop_crossfade_frames = 4;
    let id = ctl.play(p).unwrap();
    // Into the overlap (from 30), both passes at full level.
    let out = left(&mut mix, 36);
    assert!(close(out[35], 1.0), "{out:?}");
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 4 }, false, false).unwrap();
    let out = left(&mut mix, 8);
    // Both fade out over 4 frames while the end fades in: no jump in level.
    let expected = [1.0, 0.5 + 0.375, 0.5 + 0.25, 0.5 + 0.125, 0.5, 0.5, 0.5, 0.5];
    assert!(out.iter().zip(expected).all(|(a, b)| close(*a, b)), "{out:?}");
}

#[test]
fn loop_delay_holds_at_another_rate() {
    let (mut ctl, mut mix) = setup_hz(0);
    let mut p = VoiceParams::new(sine_buffer(1000.0, 0.1));
    let frames = p.buffer.frames();
    p.loops = [delayed(0, frames, Some(1), frames as i64)].into();
    p.rate = 0.5;
    p.pitch = 0.5;
    ctl.play(p).unwrap();
    // Two passes and a gap as long, at half speed.
    let (left, end) = render_until_finished(&mut ctl, &mut mix, HZ as usize);
    let end = end.unwrap();
    assert!(end.abs_diff(6 * frames) < 512, "{end}");
    let gap = &left[2 * frames + 200..4 * frames - 200];
    assert!(gap.iter().all(|x| x.abs() < 1e-4));
    assert!(rms(&left[4 * frames + 200..6 * frames - 400]) > 0.3);
}

/// A voice over all of `buffer` that plays it `passes` times at `rate` and `pitch`.
fn counted_at(buffer: Arc<AudioBuffer>, passes: u32, rate: f32, pitch: f32) -> VoiceParams {
    let end = buffer.frames();
    let mut p = VoiceParams::new(buffer);
    p.loops = [LoopRegion { start: 0, end, repeats: Some(passes - 1), delay: 0 }].into();
    (p.rate, p.pitch) = (rate, pitch);
    p
}

/// Level of every 5 ms of `left`.
fn levels(left: &[f32]) -> Vec<f32> {
    left.chunks(240).map(rms).collect()
}

#[test]
fn end_fade_and_blend_wait_for_the_last_pass_at_another_rate() {
    // Varispeed, then through the stretcher: what is computed ahead is on the
    // last pass while the end of the pass before is still heard.
    for pitch in [0.8, 1.0] {
        let (mut ctl, mut mix) = setup_hz(1);
        let mut p = counted_at(sine_buffer(1000.0, 0.5), 2, 0.8, pitch);
        p.end_blend_frames = 480;
        p.end_fade_frames = 4800;
        ctl.play(p).unwrap();
        let (left, end) = render_until_finished(&mut ctl, &mut mix, 2 * HZ as usize);
        let end = end.unwrap();
        assert!(end.abs_diff(60_000) < 2048, "two passes at 0.8, ended after {end}");
        let levels = levels(&left[4800..60_000 - 4800 - 480]);
        assert!(levels.iter().all(|&l| l > 0.25), "pitch {pitch}: {levels:?}");
    }
}

#[test]
fn near_end_waits_for_the_last_pass_at_another_rate() {
    for pitch in [0.8, 1.0] {
        let (mut ctl, mut mix) = setup_hz(1);
        let mut p = counted_at(sine_buffer(1000.0, 0.5), 2, 0.8, pitch);
        p.notify_before_end = Some(4800);
        ctl.play(p).unwrap();
        let mut out = vec![0.0; 256 * 2];
        let (mut near, mut end, mut now) = (None, None, 0);
        while end.is_none() && now < 2 * HZ as usize {
            mix.process(&mut out);
            now += 256;
            for e in ctl.poll_events() {
                match e {
                    Event::NearEnd(_) => near = Some(now),
                    Event::Finished { .. } => end = Some(now),
                    _ => {}
                }
            }
        }
        let lead = end.unwrap() - near.unwrap();
        assert!(lead.abs_diff(4800) <= 512, "pitch {pitch}: {lead} frames before the end");
    }
}

#[test]
fn a_stretched_voice_blends_out_evenly_and_ends_on_time() {
    let render = |end_blend| {
        let (mut ctl, mut mix) = setup_hz(1);
        let mut p = VoiceParams::new(sine_buffer(1000.0, 0.5));
        (p.rate, p.pitch) = (0.83, 1.0);
        p.end_blend_frames = end_blend;
        ctl.play(p).unwrap();
        left(&mut mix, HZ as usize)
    };
    let (hard, blended) = (render(0), render(4800));
    let want = (24_000.0f64 / 0.83) as usize;
    let last = hard.iter().rposition(|&s| s != 0.0).unwrap();
    assert!(last.abs_diff(want) <= 4, "last frame {last}, want {want}");
    // The blend falls frame by frame, not in the stretcher's blocks.
    for i in (want - 4800..want - 100).filter(|&i| hard[i].abs() > 0.05) {
        let (level, line) = (blended[i] / hard[i], (want - i) as f32 / 4800.0);
        assert!((level - line).abs() < 0.002, "{} before the end: {level}, want {line}", want - i);
    }
}

#[test]
fn a_stretched_voice_reports_the_pass_that_is_heard() {
    let (mut ctl, mut mix) = engine(EngineConfig {
        report_rate_hz: 1000,
        stretchers: 1,
        prime_ratio: 16,
        ..EngineConfig::new(HZ, 2)
    });
    ctl.play(counted_at(sine_buffer(440.0, 0.5), 3, 0.8, 1.0)).unwrap();
    let mut out = vec![0.0; 64 * 2];
    let mut reports = Vec::new();
    for _ in 0..1300 {
        mix.process(&mut out);
        reports.extend(ctl.poll_events().filter_map(|e| match e {
            Event::Position { frame, pass, .. } => Some((pass.map_or(0, |p| p.pass), frame)),
            _ => None,
        }));
    }
    assert_eq!(reports.last().unwrap().0, 3);
    // The pass counts up exactly where the position goes back to the start.
    for w in reports.windows(2) {
        assert_eq!(w[1].0 > w[0].0, w[1].1 < w[0].1, "{w:?}");
    }
}

#[test]
fn a_bad_sample_does_not_silence_the_stretcher() {
    for bad in [f32::NAN, f32::INFINITY, f32::MAX] {
        let (mut ctl, mut mix) = setup_hz(1);
        let mut samples = sine_buffer(440.0, 1.0).samples().to_vec();
        samples[2 * 4800] = bad;
        let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples)));
        p.pitch = 1.5;
        ctl.play(p.clone()).unwrap();
        let (left, _) = render_until_finished(&mut ctl, &mut mix, 2 * HZ as usize);
        let level = rms(&left[30_000..40_000]);
        assert!(level > 0.3, "{bad}: plays on after it: {level}");
        // The next voice gets the same stretcher.
        p.buffer = sine_buffer(440.0, 1.0);
        ctl.play(p).unwrap();
        let (left, _) = render_until_finished(&mut ctl, &mut mix, 2 * HZ as usize);
        assert!(rms(&left[30_000..40_000]) > 0.3, "{bad}: the next voice is heard");
    }
}

#[test]
fn a_hold_before_the_stretcher_takes_over_holds_the_speed_move() {
    let (mut ctl, mut mix) = setup_hz(1);
    let id = ctl.play(VoiceParams::new(sine_buffer(440.0, 2.0))).unwrap();
    let mut out = vec![0.0; 256 * 2];
    mix.process(&mut out);
    ctl.speed_to(id, 0.5, 1.0, Duration::from_millis(100), Curve::LINEAR).unwrap();
    mix.process(&mut out);
    ctl.hold_speed(id, true).unwrap();
    let rate = |ctl: &mut Controller, mix: &mut Mixer, out: &mut [f32]| {
        for _ in 0..100 {
            mix.process(out);
        }
        let rates = ctl.poll_events().filter_map(|e| match e {
            Event::Position { rate, .. } => Some(rate),
            _ => None,
        });
        rates.last().unwrap()
    };
    assert_eq!(rate(&mut ctl, &mut mix, &mut out), 1.0, "held");
    ctl.hold_speed(id, false).unwrap();
    assert_eq!(rate(&mut ctl, &mut mix, &mut out), 0.5, "goes on");
}

#[test]
fn a_seek_while_waiting_for_a_stream_waits_for_the_new_place() {
    let (mut ctl, mut mix) = setup(2);
    let (buf, data) = stream_buffer(4, &[]);
    let chunk = stream::CHUNK_FRAMES;
    let mut p = VoiceParams::new(buf);
    p.wait_frames = 1000;
    let id = ctl.play(p).unwrap();
    left(&mut mix, 10);
    ctl.seek(id, 2 * chunk + 7, 5).unwrap();
    left(&mut mix, 10);
    assert_eq!(data.positions().collect::<Vec<_>>(), [2 * chunk + 7], "the reader loads there");
    data.store(2, (2 * chunk..3 * chunk).flat_map(|i| [i as f32 / 1e6, 0.0]).collect());
    // Nothing was heard before, so there is nothing to crossfade from.
    assert_eq!(left(&mut mix, 2)[0], (2 * chunk + 7) as f32 / 1e6);
    assert_eq!(data.underruns(), 0);
}

#[test]
fn a_loop_to_the_end_of_a_stream_wraps_where_the_file_really_ends() {
    let frames = stream::CHUNK_FRAMES;
    for (delay, gap) in [(0, 0), (20, 20)] {
        let (mut ctl, mut mix) = setup(2);
        let (buf, data) = stream_buffer(1, &[0]);
        let mut p = VoiceParams::new(buf);
        p.start = frames - 50;
        p.loops = [delayed(frames - 100, frames, Some(1), delay)].into();
        p.end_blend_frames = 10;
        ctl.play(p).unwrap();
        left(&mut mix, 10);
        // The header promised 5 frames more than the file has.
        data.set_frames(frames - 5);
        let out = left(&mut mix, 35 + gap + 95);
        let again = 35 + gap;
        assert_eq!(out[again], (frames - 100) as f32 / 1e6, "the second pass: {out:?}");
        assert!(out[again + 94] > 0.0 && out[again + 94] < out[again + 80] * 0.2, "blends out: {out:?}");
        left(&mut mix, 1);
        assert_eq!(finished(&mut ctl).len(), 1);
    }
}

#[test]
fn a_stream_ending_within_a_gap_of_its_loop_still_ends() {
    let (mut ctl, mut mix) = setup(2);
    let (buf, data) = stream_buffer(1, &[0]);
    let mut p = VoiceParams::new(buf);
    p.start = 190;
    p.loops = [delayed(100, 200, Some(1), 20)].into();
    ctl.play(p).unwrap();
    left(&mut mix, 15);
    data.set_frames(50);
    left(&mut mix, 100);
    assert_eq!(finished(&mut ctl).len(), 1);
}

#[test]
fn a_seek_back_before_a_counted_loop_counts_it_from_the_start() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [delayed(2, 5, Some(2), 0)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 7), [0, 1, 2, 3, 4, 2, 3]);
    ctl.seek_rearming(id, 0, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 13), [0, 1, 2, 3, 4, 2, 3, 4, 2, 3, 4, 5, 6]);
}

#[test]
fn a_rejected_voice_waits_for_room_in_the_event_queue() {
    let (mut ctl, mut mix) = engine(EngineConfig { max_voices: 1, ..EngineConfig::new(RATE, 2) });
    let buf = constant_buffer(10_000, 0.0);
    ctl.play(VoiceParams::new(buf.clone())).unwrap();
    let mut out = vec![0.0; 2];
    let mut played = 1;
    // More rejections than the event queue holds, never polled.
    for _ in 0..5 {
        played += (0..1000).take_while(|_| ctl.play(VoiceParams::new(buf.clone())).is_ok()).count();
        let freed = counting::allocations(|| mix.process(&mut out));
        assert_eq!(freed, 0, "nothing is freed on the audio thread");
    }
    let mut rejected = ctl.poll_events().filter(|e| matches!(e, Event::Rejected { .. })).count();
    mix.process(&mut out);
    rejected += ctl.poll_events().filter(|e| matches!(e, Event::Rejected { .. })).count();
    assert_eq!(rejected, played - 1);
}

#[test]
fn a_mixer_outliving_its_controller_leaves_no_position_behind() {
    let (buf, data) = stream_buffer(2, &[0, 1]);
    let (mut ctl, mut mix) = setup(2);
    ctl.play(VoiceParams::new(buf)).unwrap();
    left(&mut mix, 10);
    drop(ctl);
    left(&mut mix, 10);
    assert_eq!(data.positions().count(), 0);
}

// Arrangements: a file played as pieces, in cue frames.

fn arranged(source: &Arc<AudioBuffer>, pieces: &[Piece]) -> Arc<AudioBuffer> {
    Arc::new(AudioBuffer::arranged(source.clone(), pieces))
}

/// The clamped fades of the pieces of `buffer`, as (before, after).
fn fades(buffer: &AudioBuffer) -> Vec<(u32, u32)> {
    buffer.arrangement().unwrap().pieces().map(|(_, p)| (p.before, p.after)).collect()
}

/// Renders `frames` frames and returns the left channel times 1000.
fn left_milli(mixer: &mut Mixer, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * mixer.channels()];
    mixer.process(&mut out);
    out.chunks(mixer.channels()).map(|f| f[0] * 1000.0).collect()
}

/// A cut where the file goes on at the same level changes nothing: not a
/// bit, whatever fade it was given.
#[test]
fn a_split_alone_plays_bit_identically() {
    let source = sine_buffer(440.0, 1.0);
    let plain = {
        let (mut ctl, mut mix) = setup_hz(0);
        ctl.play(VoiceParams::new(source.clone())).unwrap();
        render_until_finished(&mut ctl, &mut mix, 2 * HZ as usize)
    };
    let split = arranged(
        &source,
        &[
            Piece::file(0, 20_000),
            Piece { power: true, ..Piece::file(20_000, 13_000).with_fade(240, 240) },
            Piece::file(33_000, 15_000).with_fade(0, 480),
        ],
    );
    assert_eq!(fades(&split), [(0, 0); 3]);
    assert_eq!(split.frames(), source.frames());
    let (mut ctl, mut mix) = setup_hz(0);
    ctl.play(VoiceParams::new(split)).unwrap();
    let got = render_until_finished(&mut ctl, &mut mix, 2 * HZ as usize);
    assert!(plain.1.is_some());
    assert_eq!(got, plain);
}

#[test]
fn parts_play_moved_repeated_and_with_silence() {
    let source = ramp_buffer(20);
    let (mut ctl, mut mix) = setup(2);
    ctl.play(VoiceParams::new(arranged(&source, &[Piece::file(10, 5), Piece::file(0, 5)]))).unwrap();
    assert_eq!(played_frames(&mut mix, 12), [10, 11, 12, 13, 14, 0, 1, 2, 3, 4, 0, 0]);
    assert_eq!(mix.active_voices(), 0, "ends with the arrangement");

    let repeated = arranged(&source, &[Piece::file(2, 3), Piece::file(2, 3), Piece::file(5, 2)]);
    assert_eq!(repeated.arrangement().unwrap().pieces().map(|(at, _)| at).collect::<Vec<_>>(), [0, 3, 6]);
    ctl.play(VoiceParams::new(repeated)).unwrap();
    assert_eq!(played_frames(&mut mix, 9), [2, 3, 4, 2, 3, 4, 5, 6, 0]);

    let silence = arranged(&source, &[Piece::file(1, 3), Piece::silence(2), Piece::file(4, 2)]);
    ctl.play(VoiceParams::new(silence)).unwrap();
    assert_eq!(played_frames(&mut mix, 8), [1, 2, 3, 0, 0, 4, 5, 0]);
}

/// Where the file goes on at another level, the level fades evenly in dB,
/// before or after the split as it was placed.
#[test]
fn a_level_fade_on_a_continuous_join_is_even_in_db() {
    let source = constant_buffer(100, 1.0);
    for (before, after) in [(10, 0), (0, 10), (4, 6)] {
        let quieter = Piece::file(50, 50).with_gain(0.1).with_fade(before, after);
        let buffer = arranged(&source, &[Piece::file(0, 50), quieter]);
        assert_eq!(fades(&buffer), [(0, 0), (before, after)]);
        let (mut ctl, mut mix) = setup(2);
        ctl.play(VoiceParams::new(buffer)).unwrap();
        let left: Vec<f32> = left_milli(&mut mix, 100).iter().map(|v| v / 1000.0).collect();
        let start = 50 - before as usize;
        for (n, &got) in left.iter().enumerate() {
            // -20 dB over 10 frames: -2 dB a frame.
            let db = -2.0 * (n as f32 - start as f32).clamp(0.0, 10.0);
            let want = 10f32.powf(db / 20.0);
            assert!((got - want).abs() < 1e-5 * want.max(1.0), "{before}/{after} at {n}: {got} != {want}");
        }
    }
    // Going up, the same way.
    let buffer =
        arranged(&source, &[Piece::file(0, 50).with_gain(0.1), Piece::file(50, 50).with_fade(0, 10)]);
    let (mut ctl, mut mix) = setup(2);
    ctl.play(VoiceParams::new(buffer)).unwrap();
    let left = left_milli(&mut mix, 70);
    assert!((left[50] - 100.0).abs() < 1e-3 && (left[55] - 1000.0 * 0.1f32.sqrt()).abs() < 1e-2);
    assert!((left[60] - 1000.0).abs() < 1e-3, "{left:?}");
}

/// A jump crossfades: the outgoing piece reads on past its end, the
/// incoming one from before its start, wherever the window lies.
#[test]
fn a_jump_crossfades_before_around_or_after_the_split() {
    let source = ramp_buffer(100);
    for power in [false, true] {
        for (before, after) in [(4u32, 0u32), (2, 2), (0, 4)] {
            let next = Piece { power, ..Piece::file(60, 20).with_fade(before, after) };
            let buffer = arranged(&source, &[Piece::file(0, 20), next]);
            assert_eq!(fades(&buffer), [(0, 0), (before, after)]);
            let (mut ctl, mut mix) = setup(2);
            ctl.play(VoiceParams::new(buffer)).unwrap();
            let left = left_milli(&mut mix, 40);
            let start = 20 - before as usize;
            for (n, &got) in left.iter().enumerate() {
                let (outgoing, incoming) = (n as f32, (40 + n) as f32);
                let want = if n < start {
                    outgoing
                } else if n >= start + 4 {
                    incoming
                } else {
                    let t = (n - start) as f32 / 4.0;
                    let (wo, wi) = if power {
                        ((t * std::f32::consts::FRAC_PI_2).cos(), (t * std::f32::consts::FRAC_PI_2).sin())
                    } else {
                        (1.0 - t, t)
                    };
                    outgoing * wo + incoming * wi
                };
                assert!((got - want).abs() < 1e-3, "{power} {before}/{after} at {n}: {got} != {want}");
            }
        }
    }
}

#[test]
fn fades_are_clamped_to_half_a_piece_and_to_the_file() {
    let source = ramp_buffer(20);
    let fades_of = |pieces: &[Piece]| fades(&arranged(&source, pieces));
    // Half the previous piece before, half this piece after; the file's
    // start and end don't shrink a fade (it reads silence there).
    assert_eq!(fades_of(&[Piece::file(0, 10), Piece::file(2, 10).with_fade(50, 50)]), [(0, 0), (5, 5)]);
    assert_eq!(fades_of(&[Piece::file(10, 10), Piece::file(0, 10).with_fade(50, 50)]), [(0, 0), (5, 5)]);
    assert_eq!(fades_of(&[Piece::file(10, 10), Piece::silence(10).with_fade(8, 8)]), [(0, 0), (5, 5)]);
    assert_eq!(fades_of(&[Piece::silence(4), Piece::file(5, 10).with_fade(8, 8)]), [(0, 0), (2, 5)]);
    // A level fade reads nothing extra.
    let level = Piece::file(10, 10).with_gain(0.5).with_fade(8, 8);
    assert_eq!(fades_of(&[Piece::file(0, 10), level]), [(0, 0), (5, 5)]);
    // The same level goes on: no fade; nor into the first piece.
    assert_eq!(fades_of(&[Piece::file(0, 10), Piece::file(10, 10).with_fade(8, 8)]), [(0, 0), (0, 0)]);
    assert_eq!(fades_of(&[Piece::file(3, 4).with_fade(2, 2)]), [(0, 0)]);
    // Empty pieces are left out.
    let buffer = arranged(&source, &[Piece::file(0, 0), Piece::silence(0), Piece::file(0, 3)]);
    assert_eq!((fades(&buffer).len(), buffer.frames()), (1, 3));

    assert_eq!(join(&Piece::file(0, 10), &Piece::file(10, 5)), Join::Same);
    assert_eq!(join(&Piece::file(0, 10), &Piece::file(10, 5).with_gain(2.0)), Join::Level);
    assert_eq!(join(&Piece::file(0, 10), &Piece::file(11, 5)), Join::Jump);
    assert_eq!(join(&Piece::file(0, 10), &Piece::silence(5)), Join::Jump);
    assert_eq!(join(&Piece::silence(3), &Piece::silence(5).with_gain(0.5)), Join::Same);
}

#[test]
fn vamps_and_seeks_count_in_cue_frames_across_a_join() {
    let source = ramp_buffer(20);
    let buffer = arranged(&source, &[Piece::file(10, 5), Piece::file(0, 5)]);
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(buffer.clone());
    p.loops = [LoopRegion { start: 3, end: 7, repeats: Some(1), delay: 0 }].into();
    ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 15), [10, 11, 12, 13, 14, 0, 1, 13, 14, 0, 1, 2, 3, 4, 0]);

    let id = ctl.play(VoiceParams::new(buffer)).unwrap();
    assert_eq!(played_frames(&mut mix, 2), [10, 11]);
    ctl.seek(id, 4, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 4), [14, 0, 1, 2]);
    ctl.seek(id, 1, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 2), [11, 12]);
}

/// At another speed, with or without the stretcher, an arrangement plays on
/// over its joins, and positions are cue frames.
#[test]
fn an_arrangement_plays_at_another_speed_and_pitch() {
    // 440 Hz at 48 kHz: 12 000 and 24 000 frames are whole periods, so the
    // join is seamless and the crossfade blends the same wave.
    let source = sine_buffer(440.0, 1.0);
    let pieces = [Piece::file(0, 24_000), Piece::file(12_000, 24_000).with_fade(240, 0)];
    let buffer = arranged(&source, &pieces);
    assert_eq!((buffer.frames(), fades(&buffer)[1]), (48_000, (240, 0)));
    for (rate, pitch, stretchers) in [(0.5f32, 0.5f32, 0), (1.5, 1.0, 2)] {
        let (mut ctl, mut mix) = engine(EngineConfig {
            stretchers,
            prime_ratio: 16,
            report_rate_hz: 1000,
            ..EngineConfig::new(HZ, 2)
        });
        let mut p = VoiceParams::new(buffer.clone());
        (p.rate, p.pitch) = (rate, pitch);
        ctl.play(p).unwrap();
        let (mut left, mut end, mut last) = (Vec::new(), None, 0);
        while left.len() < 3 * HZ as usize && end.is_none() {
            let mut out = vec![0.0; 256 * 2];
            mix.process(&mut out);
            left.extend(out.chunks(2).map(|f| f[0]));
            for e in ctl.poll_events() {
                match e {
                    Event::Position { frame, .. } => last = last.max(frame),
                    Event::Finished { .. } => end = Some(left.len()),
                    Event::NoStretcher(_) => panic!("no stretcher"),
                    _ => {}
                }
            }
        }
        let (end, want) = (end.unwrap() as f32, 48_000.0 / rate);
        assert!((end - want).abs() < 0.05 * want, "rate {rate}: ended after {end}");
        assert!(last > 40_000 && last <= 48_000, "rate {rate}: last position {last}");
        let f = frequency_of(&left[5000..(want as usize - 5000)]);
        assert!((f - 440.0 * pitch).abs() < 4.0 * pitch, "rate {rate}: {f} Hz");
    }
}

/// A crossfade at the file's start or end keeps its length: the side that
/// lacks material reads silence there, so the outgoing piece fades out into
/// it or the incoming one fades in from it, never a hard cut.
#[test]
fn a_join_at_the_files_edge_fades_against_silence() {
    let source = ramp_buffer(20);
    // The incoming piece starts at the file's start, the fade before the
    // split: the outgoing one fades out, the incoming one reads silence.
    let buffer = arranged(&source, &[Piece::file(10, 10), Piece::file(0, 10).with_fade(4, 0)]);
    assert_eq!(fades(&buffer), [(0, 0), (4, 0)]);
    let (mut ctl, mut mix) = setup(2);
    ctl.play(VoiceParams::new(buffer.clone())).unwrap();
    let left = left_milli(&mut mix, 20);
    for (n, &got) in left.iter().enumerate() {
        let want = match n {
            ..6 => 10.0 + n as f32,
            6..10 => (10 + n) as f32 * (1.0 - (n - 6) as f32 / 4.0),
            _ => (n - 10) as f32,
        };
        assert!((got - want).abs() < 1e-3, "at {n}: {got} != {want}");
    }
    // The route reads nothing before the file's start.
    let route = buffer.arrangement().unwrap().route().clone();
    assert_eq!(route.file_ranges(0..20).collect::<Vec<_>>(), [10..20, 0..10]);

    // The outgoing piece ends at the file's end, the fade after the split:
    // it reads silence on, and the incoming one fades in.
    let buffer = arranged(&source, &[Piece::file(10, 10), Piece::file(4, 10).with_fade(0, 4)]);
    assert_eq!(fades(&buffer), [(0, 0), (0, 4)]);
    let (mut ctl, mut mix) = setup(2);
    ctl.play(VoiceParams::new(buffer.clone())).unwrap();
    let left = left_milli(&mut mix, 20);
    for (n, &got) in left.iter().enumerate() {
        let want = match n {
            ..10 => 10.0 + n as f32,
            10..14 => (n - 6) as f32 * (n - 10) as f32 / 4.0,
            _ => (n - 6) as f32,
        };
        assert!((got - want).abs() < 1e-3, "at {n}: {got} != {want}");
    }
    let route = buffer.arrangement().unwrap().route().clone();
    assert_eq!(route.file_ranges(0..20).collect::<Vec<_>>(), [10..20, 4..14]);
}

/// Reads past the file or the arrangement are silence, never a panic of the
/// buffer in memory below.
#[test]
fn an_arrangement_reads_silence_out_of_range() {
    let source = ramp_buffer(20);
    let buffer =
        arranged(&source, &[Piece::file(15, 10), Piece::file(30, 5), Piece::file(0, 10).with_fade(4, 4)]);
    let arrangement = buffer.arrangement().unwrap();
    let left: Vec<i32> = (0..30).map(|n| (buffer.frame(n).0 * 1000.0).round() as i32).collect();
    assert_eq!(left[..10], [15, 16, 17, 18, 19, 0, 0, 0, 0, 0]);
    assert_eq!(buffer.frame(usize::MAX), (0.0, 0.0));
    assert_eq!(buffer.frame(buffer.frames()), (0.0, 0.0));
    assert_eq!((arrangement.file_frame(2), arrangement.file_frame(6)), (Some(17), None));
    assert_eq!(arrangement.file_frame(17), Some(2));
    assert!(buffer.samples().is_empty() && buffer.stream().is_none());
    let (mut ctl, mut mix) = setup(2);
    ctl.play(VoiceParams::new(buffer)).unwrap();
    played_frames(&mut mix, 40);
    assert_eq!(finished(&mut ctl).len(), 1);
}

#[test]
fn an_arrangement_of_a_stream_is_ready_where_it_reads() {
    let chunk = stream::CHUNK_FRAMES;
    let (source, data) = stream_buffer(4, &[2]);
    let buffer = arranged(&source, &[Piece::file(2 * chunk, 10_000), Piece::file(0, 100)]);
    assert!(buffer.is_ready_at(0));
    assert!(!buffer.is_ready_at(9_990), "the next piece starts soon");
    assert!(!buffer.is_ready_at(10_000));
    assert!(buffer.is_ready_at(20_000), "out of range");
    assert!((buffer.frame(1).0 - (2 * chunk + 1) as f32 / 1e6).abs() < 1e-9);
    // Only the source's own drop stops its stream.
    drop(buffer);
    assert!(!data.is_stopped());
    drop(source);
    assert!(data.is_stopped());
}

#[test]
fn an_arrangement_never_allocates_on_the_audio_thread() {
    let source = sine_buffer(440.0, 1.0);
    let pieces = [
        Piece::file(0, 10_000),
        Piece::file(10_000, 10_000).with_gain(0.5).with_fade(4_000, 0),
        Piece { power: true, ..Piece::file(1_000, 10_000).with_fade(480, 480) },
        Piece::silence(2_000).with_fade(0, 240),
        Piece::file(40_000, 20_000).with_fade(240, 0),
    ];
    let buffer = arranged(&source, &pieces);
    let (mut ctl, mut mix) = setup_hz(1);
    let mut p = VoiceParams::new(buffer.clone());
    p.loops = [vamp(5_000, 25_000)].into();
    let looping = ctl.play(p).unwrap();
    let mut p = VoiceParams::new(buffer);
    (p.rate, p.pitch) = (1.2, 1.0);
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 256 * 2];
    let total = counting::allocations(|| {
        for _ in 0..200 {
            mix.process(&mut out);
        }
    });
    ctl.seek(looping, 30_000, 240).unwrap();
    let total = total
        + counting::allocations(|| {
            for _ in 0..200 {
                mix.process(&mut out);
            }
        });
    assert_eq!(total, 0);
}

/// A voice on an arrangement of a stream holds a slot in it: it reports cue
/// frames, gives the reader the arrangement's route and pins its loops where
/// they read the file; all of it goes with the voice.
#[test]
fn an_arrangement_of_a_stream_leads_its_reader() {
    let chunk = stream::CHUNK_FRAMES;
    let (source, data) = stream_buffer(4, &[0, 1, 2, 3]);
    let buffer = arranged(&source, &[Piece::file(2 * chunk, 1000), Piece::file(100, 1000)]);
    assert!(Arc::ptr_eq(buffer.stream().unwrap(), &data));
    let route = buffer.arrangement().unwrap().route().clone();
    assert_eq!(route.legs().len(), 2);

    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(buffer.clone());
    p.start = 200;
    // Cue 500..1500 across the join; pinned with the margin (500 frames) up
    // to cue 2000, the end of the arrangement.
    p.loops = [LoopRegion { start: 500, end: 1500, repeats: Some(1), delay: 0 }].into();
    ctl.play(p).unwrap();
    assert_eq!(data.pins(), vec![2 * chunk + 500..2 * chunk + 1000, 100..1100], "loop pinned in the file");
    let followed = data.followed();
    assert_eq!(followed.len(), 1);
    assert_eq!(followed[0].0, 200, "the start, in cue frames");
    assert!(followed[0].1.as_ref().is_some_and(|r| Arc::ptr_eq(r, &route)), "with the route");

    played_frames(&mut mix, 1000);
    assert_eq!(data.positions().collect::<Vec<_>>(), [1200], "cue frames, past the join");
    assert_eq!(data.underruns(), 0);
    played_frames(&mut mix, 3000);
    assert_eq!(finished(&mut ctl).len(), 1);
    assert!(data.pins().is_empty() && data.followed().is_empty(), "released with the voice");
    let slot = data.claim_slot(99).unwrap();
    data.report_position(slot, 0);
    assert!(data.followed()[0].1.is_none(), "the route went with the slot");
}

// Busses, sends and the matrix. At 1 kHz, PARAM_SMOOTHING is 20 frames.

/// A voice of `value` to `sends`.
fn sent(value: f32, sends: Sends) -> VoiceParams {
    let mut p = VoiceParams::new(constant_buffer(2000, value));
    p.out = VoiceOut::Busses(sends);
    p
}

fn point(slot: usize, side: Side, channel: usize, gain: f32) -> Crosspoint {
    Crosspoint { slot, side, channel, gain }
}

/// Each bus on a pair of its own, in the order of their slots.
fn pairs(busses: usize) -> Matrix {
    Matrix::new((0..busses).flat_map(|slot| Matrix::pair(slot, slot * 2)))
}

/// The samples of `channel` over the next `frames`.
fn channel(mixer: &mut Mixer, channel: usize, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * mixer.channels()];
    mixer.process(&mut out);
    out.chunks(mixer.channels()).map(|f| f[channel]).collect()
}

fn all_close(got: &[f32], want: impl Fn(usize) -> f32) -> bool {
    got.iter().enumerate().all(|(i, &g)| close(g, want(i)))
}

#[test]
fn a_voice_goes_to_each_bus_at_its_own_gain() {
    let (mut ctl, mut mix) = setup(6);
    ctl.set_matrix(pairs(3));
    let sends = Sends::to(0, 1.0).with(1, 0.5).with(2, 2.0);
    assert_eq!((sends.gain(1), sends.gain(5), sends.gain(MAX_BUSSES)), (0.5, 0.0, 0.0));
    ctl.play(sent(0.25, sends)).unwrap();
    ctl.play(sent(0.125, Sends::to(1, 1.0))).unwrap();
    let mut out = vec![0.0; 3 * 6];
    mix.process(&mut out);
    for frame in out.chunks(6) {
        assert_eq!(frame, [0.25, 0.25, 0.25, 0.25, 0.5, 0.5]);
    }
}

#[test]
fn nothing_is_heard_of_a_bus_before_there_is_a_matrix() {
    let (mut ctl, mut mix) = setup(2);
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    ctl.play(sent(0.5, Sends::NONE)).unwrap();
    assert!(left(&mut mix, 10).iter().all(|&s| s == 0.0));
    assert_eq!(mix.active_voices(), 2, "they play all the same");
}

/// The scenes of voices with fades, loops, pan and other rates, to one bus at 0 dB on channels 1/2 and straight there.
#[test]
fn a_bus_at_0_db_is_bit_identical_to_going_straight_to_the_device() {
    let render = |bus: bool| {
        let (mut ctl, mut mix) = setup_hz(2);
        ctl.set_matrix(Matrix::new(Matrix::pair(7, 0)));
        let mut ids = Vec::new();
        for (i, (rate, pitch)) in [(1.0, 1.0), (0.9, 0.9), (1.1, 1.0), (1.0, 1.0)].into_iter().enumerate() {
            let mut p = VoiceParams::new(sine_buffer(200.0 + 170.0 * i as f32, 1.0));
            p.out = if bus { VoiceOut::Busses(Sends::to(7, 1.0)) } else { VoiceOut::Direct(0) };
            (p.rate, p.pitch) = (rate, pitch);
            (p.gain, p.pan) = (0.3 + 0.1 * i as f32, i as f32 * 0.3 - 0.4);
            p.loops = [LoopRegion { start: 9000, end: 15_000, repeats: Some(1), delay: -700 }].into();
            p.loop_crossfade_frames = 240;
            p.fade_in_frames = 3000;
            (p.fade_in_curve, p.end_fade_curve) = (Curve::decibel(-60.0, Shape::S), Curve::S);
            p.end_fade_frames = 4000;
            ids.push(ctl.play(p).unwrap());
        }
        let mut out = Vec::new();
        for (i, frames) in [500, 64, 3000, 7001, 12_000, 40_000, 20_000].into_iter().enumerate() {
            let mut block = vec![0.0; frames * 2];
            mix.process(&mut block);
            out.extend(block);
            let id = ids[i % ids.len()];
            ctl.ramp(id, 0.2, Duration::from_millis(120), Curve::S, false).unwrap();
            ctl.set_pan(id, 0.5).unwrap();
        }
        assert_eq!(mix.active_voices(), 0);
        out
    };
    let (straight, bus) = (render(false), render(true));
    assert!(straight.iter().any(|s| s.abs() > 0.3));
    assert!(same(&straight, &bus));
}

#[test]
fn a_direct_voice_goes_past_busses_and_matrix() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(Matrix::new([0, 1, 2, 3].map(|c| point(0, Side::Left, c, 2.0))));
    ctl.set_bus(0, 0.1, Duration::ZERO, Curve::LINEAR).unwrap();
    ctl.mute_bus(0, true).unwrap();
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.out = VoiceOut::Direct(1);
    let id = ctl.play(p).unwrap();
    ctl.set_sends(id, Sends::to(0, 1.0)).unwrap();
    let mut out = vec![0.0; 4 * 4];
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.0, 0.5, 0.5, 0.0]), "{out:?}");
}

#[test]
fn a_louder_send_stops_at_the_voices_maximum() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let mut p = sent(0.25, Sends::to(0, 2.0).with(1, 0.5).with_max(1.5));
    p.gain = 0.5;
    let id = ctl.play(p).unwrap();
    // Up from 0.5 to 1.5: the send of ×2 counts in full up to a level of 0.75.
    ctl.ramp(id, 1.5, Duration::from_millis(100), Curve::LINEAR, false).unwrap();
    let mut out = vec![0.0; 120 * 4];
    mix.process(&mut out);
    for (i, frame) in out.chunks(4).enumerate() {
        let level = (0.5 + 0.01 * i as f32).min(1.5);
        assert!(close(frame[0], 0.25 * (level * 2.0).min(1.5)), "{i}: {frame:?}");
        assert!(close(frame[2], 0.25 * level * 0.5), "the other bus is not held back: {i}: {frame:?}");
    }
    // The trim belongs to the level; a duck lowers what is held back by its full amount.
    ctl.set_trim(id, 0.8).unwrap();
    let trimmed = left(&mut mix, 30);
    assert!(all_close(&trimmed, |_| 0.375), "1.2 × 2 is still above: {trimmed:?}");
    ctl.set_duck(id, 0.5, Duration::from_millis(10), Curve::LINEAR).unwrap();
    let ducked = left(&mut mix, 20);
    assert!(all_close(&ducked, |i| 0.375 * (1.0 - 0.05 * i as f32).max(0.5)), "{ducked:?}");
}

#[test]
fn the_maximum_holds_at_every_sample_while_level_send_and_maximum_move() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    let id = ctl.play(sent(1.0 / 32.0, Sends::to(0, 1.0).with_max(4.0))).unwrap();
    let (mut heard, mut ceiling) = (Vec::new(), Vec::new());
    for (gain, send, max) in [(4.0, 3.0, 4.0), (0.5, 16.0, 4.0), (16.0, 0.3, 4.0), (3.0, 2.0, 2.0)] {
        ctl.ramp(id, gain, Duration::from_millis(33), Curve::S, false).unwrap();
        ctl.set_trim(id, 2.0).unwrap();
        ctl.set_sends(id, Sends::to(0, send).with_max(max)).unwrap();
        let block = left(&mut mix, 50);
        let before = ceiling.last().copied().unwrap_or(4.0);
        ceiling.extend((0..50).map(|i| before + (max - before) * (i as f32 / 20.0).min(1.0)));
        heard.extend(block);
    }
    for (i, (s, max)) in heard.iter().zip(&ceiling).enumerate() {
        assert!(s * 32.0 <= max + 1e-5, "{i}: {} above {max}", s * 32.0);
    }
    assert!(close(heard[199] * 32.0, 2.0), "right at it: {}", heard[199] * 32.0);
}

#[test]
fn changed_sends_move_smoothly_from_where_they_are() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    channel(&mut mix, 0, 5);
    ctl.set_sends(id, Sends::to(1, 1.0)).unwrap();
    let mut out = vec![0.0; 10 * 4];
    mix.process(&mut out);
    for (i, f) in out.chunks(4).enumerate() {
        let done = i as f32 / 20.0;
        assert!(close(f[0], 0.5 * (1.0 - done)) && close(f[2], 0.5 * done), "{i}: {f:?}");
    }
    // Halfway, back again: from 0.5 each.
    ctl.set_sends(id, Sends::to(0, 1.0)).unwrap();
    let mut out = vec![0.0; 25 * 4];
    mix.process(&mut out);
    for (i, f) in out.chunks(4).enumerate() {
        let done = (i as f32 / 20.0).min(1.0);
        assert!(close(f[0], 0.25 + 0.25 * done) && close(f[2], 0.25 - 0.25 * done), "{i}: {f:?}");
    }
    assert_eq!(out[24 * 4..], [0.5, 0.5, 0.0, 0.0], "exactly there");
    // On a paused voice at once.
    ctl.pause(id).unwrap();
    channel(&mut mix, 0, 20);
    ctl.set_sends(id, Sends::to(1, 1.0)).unwrap();
    ctl.resume(id).unwrap();
    let mut out = vec![0.0; 12 * 4];
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f[0] == 0.0));
    assert_eq!(out[11 * 4 + 2], 0.5);
}

/// The next `frames` of the first `N` busses, each on a pair of its own (see [`pairs`]).
fn heard<const N: usize>(mixer: &mut Mixer, frames: usize) -> Vec<[f32; N]> {
    let mut out = vec![0.0; frames * mixer.channels()];
    mixer.process(&mut out);
    out.chunks(mixer.channels()).map(|f| std::array::from_fn(|bus| f[bus * 2])).collect()
}

/// Each frame of `got` is close to what `want` gives for it.
#[track_caller]
fn assert_heard<const N: usize>(got: &[[f32; N]], want: impl Fn(f32) -> [f32; N]) {
    for (i, got) in got.iter().enumerate() {
        let want = want(i as f32);
        assert!(got.iter().zip(want).all(|(&g, w)| close(g, w)), "{i}: {got:?}, not {want:?}");
    }
}

/// Slot and gain of the sends frozen, among the pending events.
fn frozen_sends(ctl: &mut Controller) -> Vec<(usize, f32)> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::Frozen { ramp: Held::Send(slot), send, .. } => Some((slot, send)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_send_moves_along_its_curve() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0).with(1, 0.5))).unwrap();
    // In dB down to the floor, then silence; over blocks of any length.
    ctl.send_to(id, 0, 0.0, Duration::from_millis(400), Curve::decibel(-60.0, Shape::Linear)).unwrap();
    let down = [heard::<2>(&mut mix, 100), heard(&mut mix, 310)].concat();
    assert_heard(&down, |i| [if i < 400.0 { 0.5 * 10f32.powf(-3.0 * i / 400.0) } else { 0.0 }, 0.25]);
    assert_eq!(down[400][0], 0.0, "silence exactly at the end");
    // Up again with a gentle start and end.
    ctl.send_to(id, 0, 2.0, Duration::from_millis(40), Curve::S).unwrap();
    let up = heard::<2>(&mut mix, 50);
    assert_heard(&up, |i| {
        let t = (i / 40.0).min(1.0);
        [t * t * (3.0 - 2.0 * t), 0.25]
    });
    assert_eq!(up[40], [1.0, 0.25], "exactly there");
}

/// One handed over part-way goes on from there on its own curve, sample for sample as the whole move, on a paused voice
/// once that plays on. It is on its way to its target meanwhile: the same gain set again changes nothing.
#[test]
fn a_send_part_way_through_a_move_goes_on_from_there() {
    let play = |paused| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_matrix(pairs(2));
        let mut p = sent(0.5, Sends::to(0, 1.0).with(1, 0.5));
        p.paused = paused;
        let id = ctl.play(p).unwrap();
        heard::<2>(&mut mix, 1);
        (ctl, mix, id)
    };
    for curve in [Curve::LINEAR, Curve::S, Curve::fader(-60.0, Shape::SlowTop)] {
        let (mut ctl, mut mix, id) = play(false);
        ctl.send_to(id, 0, 0.0, Duration::from_millis(100), curve).unwrap();
        let whole = heard::<2>(&mut mix, 150);
        let mut ramp = Ramp::constant(1.0);
        ramp.start(0.0, 100, curve);
        ramp.skip(40);

        let (mut ctl, mut mix, id) = play(false);
        ctl.set_send_ramp(id, 0, ramp).unwrap();
        // (No such slot.)
        ctl.set_send_ramp(id, crate::MAX_BUSSES, ramp).unwrap();
        assert_eq!(heard::<2>(&mut mix, 110), whole[40..], "{curve:?}");

        let (mut ctl, mut mix, id) = play(true);
        ctl.set_send_ramp(id, 0, ramp).unwrap();
        ctl.set_sends(id, Sends::to(0, 0.0).with(1, 0.25)).unwrap();
        assert_eq!(heard::<2>(&mut mix, 50), [[0.0; 2]; 50]);
        ctl.freeze(id, Held::Send(0)).unwrap();
        heard::<2>(&mut mix, 1);
        assert_eq!(frozen_sends(&mut ctl), [(0, ramp.value())], "still there");
        ctl.set_send_ramp(id, 0, ramp).unwrap();
        ctl.resume(id).unwrap();
        // Behind the short blend of the resume.
        let rest = heard::<2>(&mut mix, 110);
        assert_eq!(
            rest[30..].iter().map(|f| f[0]).collect::<Vec<_>>(),
            whole[70..].iter().map(|f| f[0]).collect::<Vec<_>>(),
            "{curve:?}"
        );
        assert_eq!(rest[109], [0.0, 0.125]);
    }
}

#[test]
fn two_sends_move_over_times_of_their_own() {
    let (mut ctl, mut mix) = setup(6);
    ctl.set_matrix(pairs(3));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0).with(2, 0.5))).unwrap();
    ctl.send_to(id, 0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    let first = heard::<3>(&mut mix, 5);
    assert_heard(&first, |i| [0.5 - 0.05 * i, 0.0, 0.25]);
    // To a bus it did not go to, begun later and longer.
    ctl.send_to(id, 1, 1.0, Duration::from_millis(20), Curve::LINEAR).unwrap();
    let both = heard::<3>(&mut mix, 30);
    assert_heard(&both, |i| [(0.25 - 0.05 * i).max(0.0), (0.025 * i).min(0.5), 0.25]);
}

#[test]
fn a_new_move_of_a_send_goes_on_from_where_it_is() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    ctl.send_to(id, 0, 0.0, Duration::from_millis(20), Curve::LINEAR).unwrap();
    left(&mut mix, 10);
    ctl.send_to(id, 0, 1.5, Duration::from_millis(10), Curve::LINEAR).unwrap();
    let up = left(&mut mix, 15);
    assert!(all_close(&up, |i| 0.25 + 0.05 * i.min(10) as f32), "{up:?}");
    // A changed send does as well, in its own short time.
    ctl.send_to(id, 0, 0.5, Duration::from_millis(20), Curve::LINEAR).unwrap();
    left(&mut mix, 10);
    ctl.set_sends(id, Sends::to(0, 0.0)).unwrap();
    let down = left(&mut mix, 25);
    assert!(all_close(&down, |i| 0.5 - 0.025 * i.min(20) as f32), "{down:?}");
}

#[test]
fn a_held_send_stands_still_until_it_is_let_go_or_moved() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0).with(1, 1.0))).unwrap();
    for slot in [0, 1] {
        ctl.send_to(id, slot, 0.0, Duration::from_millis(20), Curve::LINEAR).unwrap();
    }
    heard::<2>(&mut mix, 5);
    ctl.hold_send(id, 0, true).unwrap();
    let held = heard::<2>(&mut mix, 10);
    assert_heard(&held, |i| [0.375, 0.375 - 0.025 * i]);
    ctl.hold_send(id, 0, false).unwrap();
    let on = heard::<2>(&mut mix, 20);
    assert_heard(&on, |i| [(0.375 - 0.025 * i).max(0.0), (0.125 - 0.025 * i).max(0.0)]);
    // Held at the very start of its way up; a new move releases it.
    ctl.send_to(id, 0, 1.0, Duration::from_millis(20), Curve::LINEAR).unwrap();
    ctl.hold_send(id, 0, true).unwrap();
    assert_heard(&heard::<2>(&mut mix, 5), |_| [0.0, 0.0]);
    ctl.send_to(id, 0, 1.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    assert_heard(&heard::<2>(&mut mix, 15), |i| [(0.05 * i).min(0.5), 0.0]);
}

#[test]
fn a_frozen_send_stays_and_tells_its_gain() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let mut p = sent(0.5, Sends::to(0, 1.0).with(1, 1.0));
    p.gain = 0.5;
    let id = ctl.play(p).unwrap();
    for slot in [0, 1] {
        ctl.send_to(id, slot, 0.0, Duration::from_millis(20), Curve::LINEAR).unwrap();
    }
    heard::<2>(&mut mix, 5);
    ctl.freeze(id, Held::Send(0)).unwrap();
    assert_heard(&heard::<2>(&mut mix, 10), |i| [0.1875, 0.1875 - 0.0125 * i]);
    let told = frozen_sends(&mut ctl);
    assert!(matches!(told[..], [(0, gain)] if close(gain, 0.75)), "without the voice's level: {told:?}");
    // One that is held as well; nothing is left to go on.
    ctl.hold_send(id, 1, true).unwrap();
    ctl.freeze(id, Held::Send(1)).unwrap();
    ctl.hold_send(id, 1, false).unwrap();
    assert_heard(&heard::<2>(&mut mix, 30), |_| [0.1875, 0.0625]);
    let told = frozen_sends(&mut ctl);
    assert!(matches!(told[..], [(1, gain)] if close(gain, 0.25)), "{told:?}");
    // Of another move there is no send to tell of.
    ctl.freeze(id, Held::Pan).unwrap();
    heard::<2>(&mut mix, 1);
    let pan = ctl.poll_events().find_map(|e| match e {
        Event::Frozen { ramp: Held::Pan, send, .. } => Some(send),
        _ => None,
    });
    assert_eq!(pan, Some(0.0));
}

#[test]
fn a_changed_send_leaves_the_moves_of_the_others_alone() {
    let (mut ctl, mut mix) = setup(6);
    ctl.set_matrix(pairs(3));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0).with(1, 1.0).with(2, 1.0))).unwrap();
    for slot in [0, 2] {
        ctl.send_to(id, slot, 0.0, Duration::from_millis(100), Curve::LINEAR).unwrap();
    }
    heard::<3>(&mut mix, 10);
    ctl.hold_send(id, 2, true).unwrap();
    // The first and the last are on their way to silence already.
    ctl.set_sends(id, Sends::to(1, 0.5)).unwrap();
    let out = heard::<3>(&mut mix, 50);
    assert_heard(&out, |i| [0.45 - 0.005 * i, 0.5 - 0.0125 * i.min(20.0), 0.45]);
    // Another gain than they are on their way to: smoothly there, released.
    ctl.set_sends(id, Sends::to(0, 1.0).with(1, 0.5).with(2, 1.0)).unwrap();
    let out = heard::<3>(&mut mix, 30);
    assert_heard(&out, |i| {
        let done = (i / 20.0).min(1.0);
        [0.2 + 0.3 * done, 0.25, 0.45 + 0.05 * done]
    });
}

#[test]
fn a_paused_voices_send_is_moved_at_once() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0).with(1, 1.0))).unwrap();
    ctl.send_to(id, 1, 0.0, Duration::from_millis(100), Curve::LINEAR).unwrap();
    heard::<2>(&mut mix, 10);
    ctl.pause(id).unwrap();
    // 10 frames of blend, in which the voice still plays.
    heard::<2>(&mut mix, 30);
    ctl.send_to(id, 0, 0.5, Duration::from_millis(100), Curve::S).unwrap();
    heard::<2>(&mut mix, 30);
    ctl.resume(id).unwrap();
    let out = heard::<2>(&mut mix, 30);
    assert_heard(&out, |i| {
        let blend = (i / 10.0).min(1.0);
        [0.25 * blend, 0.5 * blend * (0.8 - 0.01 * i)]
    });
}

#[test]
fn the_maximum_holds_back_a_moving_send() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let sends = Sends::to(0, 1.0).with(1, 0.5);
    let id = ctl.play(sent(0.125, sends.with_max(2.0))).unwrap();
    ctl.send_to(id, 0, 4.0, Duration::from_millis(30), Curve::LINEAR).unwrap();
    ctl.ramp(id, 2.0, Duration::from_millis(20), Curve::LINEAR, false).unwrap();
    let out = heard::<2>(&mut mix, 15);
    let level = |i: f32| 1.0 + 0.05 * i.min(20.0);
    assert_heard(&out, |i| [0.125 * (level(i) * (1.0 + 0.1 * i)).min(2.0), 0.0625 * level(i)]);
    assert!(close(out[14][0], 0.25), "it was held back: {out:?}");
    // The maximum moves by itself, the send goes on.
    ctl.set_sends(id, sends.with(0, 4.0).with_max(6.0)).unwrap();
    let out = heard::<2>(&mut mix, 30);
    assert_heard(&out, |i| {
        let (send, max) = ((2.5 + 0.1 * i).min(4.0), (2.0 + 0.2 * i).min(6.0));
        let level = level(15.0 + i);
        [0.125 * (level * send).min(max), 0.0625 * level]
    });
}

/// A mute takes effect at once on a bus nothing goes to, which tells whether a voice still does.
#[test]
fn a_voice_goes_to_a_bus_until_its_send_has_reached_silence() {
    let muted_at_once = |frames: usize, held: bool| {
        let (mut ctl, mut mix) = setup(2);
        ctl.set_matrix(pairs(1));
        let id = ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
        ctl.send_to(id, 0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
        left(&mut mix, frames);
        ctl.hold_send(id, 0, held).unwrap();
        left(&mut mix, 1);
        ctl.mute_bus(0, true).unwrap();
        ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
        left(&mut mix, 1)[0] == 0.0
    };
    assert!(!muted_at_once(8, false) && !muted_at_once(9, true), "still on its way");
    assert!(!muted_at_once(9, false), "the last frame of the way");
    assert!(muted_at_once(10, false) && muted_at_once(10, true), "silent");
}

#[test]
fn a_send_that_cannot_move_is_ignored() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    let id = ctl.play(sent(0.25, Sends::to(0, 1.0))).unwrap();
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.out = VoiceOut::Direct(0);
    let direct = ctl.play(p).unwrap();
    for (id, slot) in [(id, MAX_BUSSES), (id, usize::MAX), (direct, 0)] {
        ctl.send_to(id, slot, 0.0, Duration::ZERO, Curve::LINEAR).unwrap();
        ctl.hold_send(id, slot, true).unwrap();
        ctl.freeze(id, Held::Send(slot)).unwrap();
    }
    assert_eq!(left(&mut mix, 10), [0.75; 10]);
    assert_eq!(frozen_sends(&mut ctl), []);
}

#[test]
fn fader_moves_and_a_new_one_goes_on_from_there() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    ctl.set_bus(0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    let down = left(&mut mix, 5);
    assert!(all_close(&down, |i| 0.5 - 0.05 * i as f32), "{down:?}");
    ctl.set_bus(0, 1.5, Duration::from_millis(4), Curve::LINEAR).unwrap();
    let up = left(&mut mix, 6);
    assert!(all_close(&up, |i| 0.25 + 0.125 * i.min(4) as f32), "{up:?}");
    // Along a curve in dB, over blocks of any length.
    ctl.set_bus(0, 0.015, Duration::from_millis(400), Curve::decibel(-60.0, Shape::Linear)).unwrap();
    let fall = [left(&mut mix, 100), left(&mut mix, 301)].concat();
    assert!(all_close(&fall, |i| 0.75 * 10f32.powf(-2.0 * i as f32 / 400.0)), "{fall:?}");
}

#[test]
fn a_fader_moves_on_time_while_its_bus_is_silent() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.set_bus(0, 0.0, Duration::from_millis(1000), Curve::LINEAR).unwrap();
    left(&mut mix, 500);
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    assert!(close(left(&mut mix, 1)[0], 0.25));
}

#[test]
fn a_mute_is_smooth_turns_around_and_leaves_the_fader_alone() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.play(sent(1.0, Sends::to(0, 1.0))).unwrap();
    ctl.set_bus(0, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    left(&mut mix, 1);
    ctl.mute_bus(0, true).unwrap();
    let down = left(&mut mix, 10);
    assert!(all_close(&down, |i| 0.5 - 0.025 * i as f32), "{down:?}");
    ctl.mute_bus(0, false).unwrap();
    let up = left(&mut mix, 25);
    assert!(all_close(&up, |i| 0.25 + 0.0125 * i.min(20) as f32), "{up:?}");
    ctl.mute_bus(0, true).unwrap();
    ctl.set_bus(0, 1.0, Duration::from_millis(30), Curve::LINEAR).unwrap();
    assert_eq!(left(&mut mix, 50)[20..], [0.0; 30]);
    ctl.mute_bus(0, false).unwrap();
    assert_eq!(left(&mut mix, 21)[20], 1.0, "the fader went on");
}

#[test]
fn a_mute_and_a_matrix_set_before_the_first_voice_hold_from_its_first_sample() {
    let (mut ctl, mut mix) = setup(4);
    left(&mut mix, 10);
    ctl.set_matrix(pairs(2));
    ctl.mute_bus(1, true).unwrap();
    ctl.play(sent(0.5, Sends::to(0, 1.0).with(1, 1.0))).unwrap();
    let mut out = vec![0.0; 3 * 4];
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.5, 0.5, 0.0, 0.0]), "{out:?}");
}

#[test]
fn the_matrix_has_gains_and_sums_to_mono() {
    let (mut ctl, mut mix) = setup(5);
    let samples = [0.5, 0.25].repeat(100);
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    p.out = VoiceOut::Busses(Sends::to(0, 1.0));
    ctl.set_matrix(Matrix::new([
        point(0, Side::Left, 0, 0.5),
        point(0, Side::Right, 0, 0.5),
        point(0, Side::Right, 2, 1.0),
        point(0, Side::Left, 3, 0.1),
        // Twice: the last counts. Without a gain, of no bus or on no channel: nothing.
        point(0, Side::Left, 3, 2.0),
        point(0, Side::Left, 4, f32::NAN),
        point(MAX_BUSSES, Side::Left, 4, 1.0),
        point(0, Side::Left, 5, 1.0),
        point(0, Side::Left, usize::MAX, 1.0),
    ]));
    ctl.play(p).unwrap();
    let mut out = vec![0.0; 300 * 5];
    mix.process(&mut out);
    assert!(out.chunks(5).take(100).all(|f| f == [0.375, 0.0, 0.25, 1.0, 0.0]), "{:?}", &out[..5]);
    assert!(out.chunks(5).skip(100).all(|f| f == [0.0; 5]));
}

#[test]
fn a_new_matrix_crossfades_and_leaves_what_both_have_alone() {
    let (mut ctl, mut mix) = setup(3);
    let first = [point(0, Side::Left, 0, 0.7), point(0, Side::Left, 1, 1.0)];
    ctl.set_matrix(Matrix::new(first));
    ctl.play(sent(0.3, Sends::to(0, 1.0))).unwrap();
    left(&mut mix, 3);
    let _ = ctl.poll_events().count();
    ctl.set_matrix(Matrix::new([first[0], point(0, Side::Left, 2, 0.5)]));
    let mut out = vec![0.0; 30 * 3];
    mix.process(&mut out);
    for (i, f) in out.chunks(3).enumerate() {
        let done = (i as f32 / 20.0).min(1.0);
        assert_eq!(f[0], 0.3 * 0.7, "bit for bit");
        assert!(close(f[1], 0.3 * (1.0 - done)) && close(f[2], 0.15 * done), "{i}: {f:?}");
    }
    assert_eq!(out[29 * 3 + 1..], [0.0, 0.3 * 0.5]);
}

/// A matrix waits for the crossfade before it; of those set meanwhile only the newest is taken.
#[test]
fn of_matrices_in_quick_succession_the_newest_wins() {
    let (mut ctl, mut mix) = setup(4);
    let on = |c: usize| Matrix::new([point(0, Side::Left, c, 1.0)]);
    ctl.set_matrix(on(0));
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    left(&mut mix, 1);
    assert_eq!(ctl.poll_events().count(), 1, "`Started`: the matrix before is no event");
    (1..4).for_each(|c| ctl.set_matrix(on(c)));
    let mut out = vec![0.0; 10 * 4];
    mix.process(&mut out);
    let _ = ctl.poll_events().count();
    assert!(!ctl.matrix_settled(), "crossfading, and another waits");
    // Halfway to channel 2, which goes on; no other is heard.
    mix.process(&mut out);
    for (i, f) in out.chunks(4).enumerate() {
        let done = 0.5 + i as f32 / 20.0;
        assert!(close(f[0], 0.5 * (1.0 - done)) && close(f[1], 0.5 * done), "{i}: {f:?}");
        assert_eq!(f[2..], [0.0, 0.0]);
    }
    // Over: the next one goes at once and passes over channel 3, still waiting; the newest after it waits for a poll.
    ctl.set_matrix(on(2));
    ctl.set_matrix(on(0));
    ctl.set_matrix(on(3));
    for _ in 0..2 {
        mix.process(&mut out);
        assert!(out.chunks(4).all(|f| f[0] == 0.0 && f[3] == 0.0), "{out:?}");
    }
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.0, 0.0, 0.5, 0.0]), "{out:?}");
    let _ = ctl.poll_events().count();
    for _ in 0..2 {
        mix.process(&mut out);
        assert!(out.chunks(4).all(|f| f[0] == 0.0 && f[1] == 0.0), "{out:?}");
    }
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.0, 0.0, 0.0, 0.5]), "{out:?}");
    // Back to the one in force while nothing is on its way: nothing to do.
    assert!(!ctl.matrix_settled(), "not known yet");
    let _ = ctl.poll_events().count();
    assert!(ctl.matrix_settled());
    ctl.set_matrix(on(3));
    assert!(ctl.matrix_settled());
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.0, 0.0, 0.0, 0.5]));
}

#[test]
fn a_matrix_is_not_lost_to_full_queues() {
    let (mut ctl, mut mix) = setup(4);
    let on = |c: usize| Matrix::new([point(0, Side::Left, c, 1.0)]);
    let id = ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    // No room for the command: sent by a later poll.
    while ctl.stop(VoiceId(0)).is_ok() {}
    ctl.set_matrix(on(0));
    let mut out = vec![0.0; 30 * 4];
    mix.process(&mut out);
    let _ = ctl.poll_events().count();
    mix.process(&mut out);
    mix.process(&mut out);
    assert!(out.chunks(4).all(|f| f == [0.5, 0.0, 0.0, 0.0]), "{out:?}");
    let _ = ctl.poll_events().count();
    // No room for events: rejected voices fill the queue while the matrix takes over, a frame per callback.
    for _ in 1..64 {
        ctl.play(sent(0.0, Sends::NONE)).unwrap();
    }
    ctl.set_matrix(on(1));
    mix.process(&mut out[..4]);
    let freed = (0..5).map(|_| {
        for _ in 0..1000 {
            ctl.play(sent(0.0, Sends::NONE)).unwrap();
        }
        counting::allocations(|| mix.process(&mut out[..4]))
    });
    assert_eq!(freed.sum::<usize>(), 0);
    ctl.stop(id).unwrap();
    let freed = counting::allocations(|| (0..3).for_each(|_| mix.process(&mut out)));
    assert_eq!(freed, 0, "neither matrix nor voice freed there");
    assert!(out.chunks(4).all(|f| f == [0.0, 0.5, 0.0, 0.0]), "it took over all the same: {out:?}");
    ctl.set_matrix(on(2));
    for _ in 0..6 {
        let _ = ctl.poll_events().count();
        mix.process(&mut out);
    }
    assert!(mix.active_voices() < 64 && finished(&mut ctl).is_empty(), "the stopped one ended");
    ctl.stop_all().unwrap();
    mix.process(&mut out);
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    mix.process(&mut out);
    assert_eq!(out[29 * 4..], [0.0, 0.0, 0.5, 0.0], "the newest matrix got through");
}

#[test]
fn slots_out_of_range_are_ignored() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(Matrix::new(
        [MAX_BUSSES - 1, MAX_BUSSES, usize::MAX].map(|s| point(s, Side::Left, 0, 1.0)),
    ));
    for slot in [MAX_BUSSES, usize::MAX] {
        ctl.set_bus(slot, 0.0, Duration::ZERO, Curve::LINEAR).unwrap();
        ctl.mute_bus(slot, true).unwrap();
        assert_eq!(Sends::to(slot, 1.0), Sends::NONE);
    }
    ctl.play(sent(0.5, Sends::to(MAX_BUSSES - 1, 1.0))).unwrap();
    assert_eq!(left(&mut mix, 3), [0.5; 3], "the last slot works");
}

#[test]
fn bad_samples_of_a_voice_leave_its_bus_and_the_others_alone() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    let mut samples = vec![0.0; 40];
    (samples[4], samples[8], samples[12]) = (f32::NAN, f32::INFINITY, f32::NEG_INFINITY);
    let mut bad = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    bad.out = VoiceOut::Busses(Sends::to(0, 1.0));
    let id = ctl.play(bad).unwrap();
    ctl.play(sent(0.25, Sends::to(0, 1.0).with(1, 1.0))).unwrap();
    // On its way to the other bus from a gain of 0: 0 × ∞ would be NaN.
    ctl.set_sends(id, Sends::to(0, 1.0).with(1, 1e-9)).unwrap();
    let mut out = vec![0.0; 20 * 4];
    mix.process(&mut out);
    for (i, f) in out.chunks(4).enumerate() {
        let want = [(4, 1.0), (6, -1.0)].into_iter().find(|w| w.0 == i).map_or(0.25, |w| w.1);
        assert_eq!(f[..2], [want, 0.25], "{i}");
        assert!(close(f[2], 0.25) && f[3] == 0.25, "{i}: {f:?}");
    }
}

/// Everything that moves, with voices at every rate, a pre-roll and events, in one long buffer and in one of the same
/// length per callback: long buffers are rendered in blocks, which must not be heard.
#[test]
fn long_buffers_give_the_samples_of_short_ones() {
    let render = |callback: usize| {
        let (mut ctl, mut mix) = setup(6);
        ctl.set_matrix(pairs(2));
        let mut ids = Vec::new();
        for rate in [1.0, 0.7] {
            let mut p = VoiceParams::new(ramp_buffer(3000));
            p.out = VoiceOut::Busses(Sends::to(0, 0.4).with(1, 0.2).with_max(0.3));
            p.rate = rate;
            p.pitch = rate;
            p.loops = [LoopRegion { start: 100, end: 350, repeats: Some(2), delay: 30 }].into();
            p.loop_crossfade_frames = 16;
            p.end_fade_frames = 200;
            p.gain = 0.3;
            ids.push(ctl.play(p).unwrap());
        }
        mix.process(&mut [0.0; 6 * 6]);
        ctl.set_bus(0, 0.2, Duration::from_millis(900), Curve::decibel(-60.0, Shape::S)).unwrap();
        ctl.mute_bus(1, true).unwrap();
        ctl.set_matrix(Matrix::new([point(0, Side::Left, 4, 0.8), point(1, Side::Right, 1, 1.0)]));
        ctl.set_sends(ids[0], Sends::to(1, 1.0)).unwrap();
        ctl.send_to(ids[1], 0, 1.0, Duration::from_millis(777), Curve::fader(-60.0, Shape::S)).unwrap();
        ctl.ramp(ids[1], 2.0, Duration::from_millis(700), Curve::S, false).unwrap();
        ctl.fade_out(ids[0], Duration::from_millis(1111), Curve::LINEAR).unwrap();
        let mut out = vec![0.0; 6 * 6000];
        out.chunks_mut(callback * 6).for_each(|block| mix.process(block));
        out
    };
    let whole = render(6000);
    assert!(whole.iter().any(|s| s.abs() > 0.1));
    for callback in [1, 7, 256, 257, 1000] {
        assert!(same(&whole, &render(callback)), "{callback}");
    }
}

#[test]
fn busses_never_allocate_on_the_audio_thread() {
    let (mut ctl, mut mix) = setup(8);
    let mut out = vec![0.0; 700 * 8];
    let mut total = 0;
    let all = (0..MAX_BUSSES).fold(Sends::NONE, |s, slot| s.with(slot, 0.1));
    let ids: Vec<_> = (0..8).map(|_| ctl.play(sent(0.1, all)).unwrap()).collect();
    for round in 0..12 {
        ctl.set_matrix(Matrix::new((0..MAX_BUSSES).flat_map(|b| Matrix::pair(b, (b + round) % 9))));
        for slot in 0..MAX_BUSSES {
            ctl.set_bus(slot, 0.1 * round as f32, Duration::from_millis(30), Curve::S).unwrap();
            ctl.mute_bus(slot, round % 2 == 0).unwrap();
        }
        ctl.set_sends(ids[round % 8], Sends::to(round, 3.0).with_max(0.2)).unwrap();
        for slot in 0..MAX_BUSSES {
            let (id, gain) = (ids[(round + 1) % 8], (slot % 3) as f32);
            ctl.send_to(id, slot, gain, Duration::from_millis(50), Curve::decibel(-60.0, Shape::S)).unwrap();
            ctl.hold_send(id, slot, slot % 4 == 0).unwrap();
            if slot % 5 == 0 {
                ctl.freeze(id, Held::Send(slot)).unwrap();
            }
        }
        for frames in [5, 700] {
            total += counting::allocations(|| mix.process(&mut out[..frames * 8]));
        }
        let _ = ctl.poll_events().count();
    }
    assert_eq!(total, 0);
}

/// The levels at which the busses' faders were frozen, among the pending events.
fn frozen_busses(ctl: &mut Controller) -> Vec<(usize, f32)> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::BusFrozen { slot, gain } => Some((slot, gain)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_held_fader_stands_still_and_goes_on_later() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    ctl.set_bus(0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    left(&mut mix, 4);
    ctl.hold_bus(0, true).unwrap();
    // Over more than a block.
    let held = left(&mut mix, 600);
    assert!(all_close(&held, |_| 0.3), "{held:?}");
    ctl.hold_bus(0, true).unwrap();
    assert!(all_close(&left(&mut mix, 5), |_| 0.3), "held twice is held");
    ctl.hold_bus(0, false).unwrap();
    let rest = left(&mut mix, 8);
    assert!(all_close(&rest, |i| 0.05 * 6usize.saturating_sub(i) as f32), "{rest:?}");
}

#[test]
fn a_new_move_releases_a_held_fader() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    ctl.set_bus(0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    left(&mut mix, 4);
    ctl.hold_bus(0, true).unwrap();
    left(&mut mix, 7);
    ctl.set_bus(0, 1.0, Duration::from_millis(4), Curve::LINEAR).unwrap();
    let up = left(&mut mix, 2);
    assert!(all_close(&up, |i| 0.3 + 0.05 * i as f32), "from where it was held: {up:?}");
    ctl.hold_bus(0, false).unwrap();
    let up = left(&mut mix, 4);
    assert!(all_close(&up, |i| 0.4 + 0.05 * i.min(2) as f32), "letting go later changes nothing: {up:?}");
    // Nothing to hold: the level stays, and the next move is not held either.
    ctl.hold_bus(0, true).unwrap();
    assert!(all_close(&left(&mut mix, 5), |_| 0.5));
    ctl.set_bus(0, 0.0, Duration::from_millis(5), Curve::LINEAR).unwrap();
    let down = left(&mut mix, 6);
    assert!(all_close(&down, |i| 0.5 - 0.1 * i as f32), "{down:?}");
}

#[test]
fn a_frozen_fader_stays_where_it_is_and_tells_its_level() {
    for held in [false, true] {
        let (mut ctl, mut mix) = setup(2);
        ctl.set_matrix(pairs(1));
        ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
        ctl.set_bus(0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
        left(&mut mix, 4);
        if held {
            ctl.hold_bus(0, true).unwrap();
            left(&mut mix, 9);
        }
        ctl.freeze_bus(0).unwrap();
        assert!(all_close(&left(&mut mix, 300), |_| 0.3), "held: {held}");
        assert!(matches!(frozen_busses(&mut ctl)[..], [(0, gain)] if close(gain, 0.6)), "held: {held}");
        // Nothing is left to go on, and a new move starts from there.
        ctl.hold_bus(0, false).unwrap();
        assert!(all_close(&left(&mut mix, 20), |_| 0.3), "held: {held}");
        ctl.set_bus(0, 1.0, Duration::from_millis(4), Curve::LINEAR).unwrap();
        assert!(all_close(&left(&mut mix, 6), |i| 0.3 + 0.05 * i.min(4) as f32), "held: {held}");
        assert!(frozen_busses(&mut ctl).is_empty(), "told once");
    }
}

#[test]
fn freezing_answers_for_a_fader_at_rest_but_not_for_one_moved_again() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_bus(3, 0.25, Duration::ZERO, Curve::LINEAR).unwrap();
    ctl.set_bus(4, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    for slot in [3, 4, MAX_BUSSES, usize::MAX] {
        ctl.freeze_bus(slot).unwrap();
        ctl.hold_bus(slot, false).unwrap();
    }
    ctl.set_bus(4, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    left(&mut mix, 1);
    assert_eq!(frozen_busses(&mut ctl), [(3, 0.25)]);
}

#[test]
fn a_mute_moves_while_the_fader_is_held() {
    let (mut ctl, mut mix) = setup(2);
    ctl.set_matrix(pairs(1));
    ctl.play(sent(1.0, Sends::to(0, 1.0))).unwrap();
    ctl.set_bus(0, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    left(&mut mix, 5);
    ctl.hold_bus(0, true).unwrap();
    ctl.mute_bus(0, true).unwrap();
    let down = left(&mut mix, 25);
    assert!(all_close(&down, |i| 0.5 - 0.025 * i.min(20) as f32), "{down:?}");
    ctl.mute_bus(0, false).unwrap();
    let up = left(&mut mix, 25);
    assert!(all_close(&up, |i| 0.025 * i.min(20) as f32), "{up:?}");
    // Muted, the fader goes on; frozen, it tells its own level.
    ctl.hold_bus(0, false).unwrap();
    ctl.mute_bus(0, true).unwrap();
    left(&mut mix, 2);
    ctl.freeze_bus(0).unwrap();
    left(&mut mix, 30);
    assert!(matches!(frozen_busses(&mut ctl)[..], [(0, gain)] if close(gain, 0.3)));
}

#[test]
fn a_silent_bus_is_held_and_frozen_like_one_that_sounds() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(2));
    for slot in [0, 1] {
        ctl.set_bus(slot, 0.0, Duration::from_millis(1000), Curve::LINEAR).unwrap();
    }
    left(&mut mix, 300);
    ctl.hold_bus(0, true).unwrap();
    ctl.freeze_bus(1).unwrap();
    left(&mut mix, 700);
    assert!(matches!(frozen_busses(&mut ctl)[..], [(1, gain)] if close(gain, 0.7)));
    ctl.hold_bus(0, false).unwrap();
    left(&mut mix, 200);
    ctl.play(sent(1.0, Sends::to(0, 1.0).with(1, 1.0))).unwrap();
    let mut out = [0.0; 4];
    mix.process(&mut out);
    assert!(close(out[0], 0.5) && close(out[2], 0.7), "{out:?}");
}

// Meters. A report every 10 frames unless said otherwise.

fn metered(max_voices: usize) -> (Controller, Mixer) {
    engine(EngineConfig { report_rate_hz: 100, max_voices, ..EngineConfig::new(RATE, 2) })
}

/// The peaks reported among the pending events.
fn peaks(ctl: &mut Controller) -> Vec<(usize, f32, f32)> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::BusPeak { slot, left, right } => Some((slot, left, right)),
            _ => None,
        })
        .collect()
}

/// A voice of silence but for `value` at these frames, on both sides.
fn clicks(frames: usize, at: &[(usize, f32)], sends: Sends) -> VoiceParams {
    let mut samples = vec![0.0; frames * 2];
    for &(frame, value) in at {
        samples[frame * 2..][..2].fill(value);
    }
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    p.out = VoiceOut::Busses(sends);
    p
}

#[test]
fn a_bus_reports_its_peak_behind_fader_and_mute_before_the_matrix() {
    let (mut ctl, mut mix) = metered(8);
    // No matrix: nothing is heard, the meter shows it all the same.
    let samples = [0.25, -0.5].repeat(500);
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    p.out = VoiceOut::Busses(Sends::to(2, 1.0).with(63, 4.0));
    ctl.play(p).unwrap();
    ctl.set_bus(2, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(left(&mut mix, 10).iter().all(|&s| s == 0.0));
    assert_eq!(peaks(&mut ctl), [(2, 0.125, 0.25), (63, 1.0, 2.0)], "also above full scale");
    left(&mut mix, 9);
    assert_eq!(peaks(&mut ctl), [], "only once per interval");
    ctl.mute_bus(63, true).unwrap();
    left(&mut mix, 11);
    assert_eq!(peaks(&mut ctl), [(2, 0.125, 0.25), (63, 1.0, 2.0)]);
    // Ten frames into the mute.
    left(&mut mix, 10);
    let got = peaks(&mut ctl);
    assert!(got[1].0 == 63 && close(got[1].1, 0.45) && close(got[1].2, 0.9), "{got:?}");
}

/// The device's channels are metered as they go out: behind the matrix, with what goes past the busses, before the
/// output is clipped.
#[test]
fn a_channel_reports_its_peak_behind_the_matrix() {
    let config = EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 4) };
    let (mut ctl, mut mix) = engine(config);
    let channels = |ctl: &mut Controller| -> Vec<(usize, f32)> {
        let peak = |e| match e {
            Event::ChannelPeak { channel, peak } => Some((channel, peak)),
            _ => None,
        };
        ctl.poll_events().filter_map(peak).collect()
    };
    let run = |mix: &mut Mixer, frames: usize| {
        let mut out = vec![0.0; frames * 4];
        mix.process(&mut out);
        out
    };
    ctl.set_matrix(Matrix::new([Crosspoint { slot: 0, side: Side::Left, channel: 2, gain: 4.0 }]));
    let bus = ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    let mut direct = VoiceParams::new(constant_buffer(1000, 0.25));
    direct.out = VoiceOut::Direct(0);
    let direct = ctl.play(direct).unwrap();
    let out = run(&mut mix, 10);
    assert_eq!(out[..4], [0.25, 0.25, 1.0, 0.0], "clipped");
    assert_eq!(channels(&mut ctl), [(0, 0.25), (1, 0.25), (2, 2.0)]);
    ctl.stop(bus).unwrap();
    ctl.stop(direct).unwrap();
    run(&mut mix, 100);
    channels(&mut ctl);
    run(&mut mix, 10);
    assert_eq!(channels(&mut ctl), [(0, 0.0), (1, 0.0), (2, 0.0)]);
    run(&mut mix, 10);
    assert_eq!(channels(&mut ctl), [], "at rest");
}

/// One loud sample is found wherever it lies: at any place of the vector, in any block, in a callback longer than
/// a block and than several intervals, and in the last of several callbacks of one interval.
#[test]
fn no_sample_escapes_the_meter() {
    for at in (0..12).chain(250..262).chain([511, 512, 998, 999]) {
        for value in [0.75, -0.75] {
            for callback in [1, 7, 256, 300, 1000] {
                let (mut ctl, mut mix) = setup(2);
                ctl.play(clicks(1000, &[(300, 0.25), (at, value)], Sends::to(0, 1.0))).unwrap();
                vec![0.0; 1000 * 2].chunks_mut(callback * 2).for_each(|out| mix.process(out));
                assert_eq!(peaks(&mut ctl), [(0, 0.75, 0.75)], "{at}, {callback}");
            }
        }
    }
    let (mut ctl, mut mix) = metered(8);
    ctl.play(clicks(800, &[(3, 0.75), (500, 0.5)], Sends::to(0, 1.0))).unwrap();
    left(&mut mix, 700);
    assert_eq!(peaks(&mut ctl), [(0, 0.75, 0.75)], "one report for many intervals");
}

#[test]
fn a_bus_that_falls_silent_reports_it_once() {
    let (mut ctl, mut mix) = metered(8);
    let mut run = |ctl: &mut Controller, reports: usize| {
        (0..reports).for_each(|_| drop(left(&mut mix, 10)));
        peaks(ctl).into_iter().map(|p| (p.0, p.1)).collect::<Vec<_>>()
    };
    // The voice ends.
    let mut p = sent(0.5, Sends::to(0, 1.0));
    p.end = Some(15);
    ctl.play(p.clone()).unwrap();
    assert_eq!(run(&mut ctl, 10), [(0, 0.5), (0, 0.5), (0, 0.0)]);
    // Digital silence is none at all, before a signal and after it.
    ctl.play(clicks(100, &[(35, 0.5)], Sends::to(1, 1.0))).unwrap();
    assert_eq!(run(&mut ctl, 20), [(1, 0.5), (1, 0.0)]);
    // Muted, or the fader down: silent until opened again.
    let id = ctl.play(sent(0.5, Sends::to(2, 1.0))).unwrap();
    ctl.set_bus(2, 0.0, Duration::ZERO, Curve::LINEAR).unwrap();
    assert_eq!(run(&mut ctl, 5), []);
    ctl.set_bus(2, 1.0, Duration::ZERO, Curve::LINEAR).unwrap();
    assert_eq!(run(&mut ctl, 1), [(2, 0.5)]);
    ctl.mute_bus(2, true).unwrap();
    assert_eq!(run(&mut ctl, 20).last(), Some(&(2, 0.0)));
    assert_eq!(run(&mut ctl, 20), []);
    ctl.mute_bus(2, false).unwrap();
    assert_eq!(run(&mut ctl, 4).last(), Some(&(2, 0.5)));
    ctl.stop(id).unwrap();
    assert_eq!(run(&mut ctl, 20).iter().filter(|p| p.1 == 0.0).count(), 1);
}

#[test]
fn voices_straight_to_the_device_have_no_meter() {
    let (mut ctl, mut mix) = metered(8);
    ctl.play(VoiceParams::new(constant_buffer(100, 0.5))).unwrap();
    left(&mut mix, 50);
    assert_eq!(peaks(&mut ctl), []);
}

#[test]
fn peaks_of_bad_samples_and_the_highest_levels_are_finite() {
    let (mut ctl, mut mix) = metered(64);
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX].into_iter().cycle().take(64) {
        let mut p = clicks(100, &[(2, value), (3, value)], Sends::to(0, 1e9).with(1, 1.0));
        p.gain = 1e9;
        ctl.play(p).unwrap();
    }
    ctl.set_bus(0, f32::INFINITY, Duration::ZERO, Curve::LINEAR).unwrap();
    ctl.set_bus(1, f32::NAN, Duration::ZERO, Curve::LINEAR).unwrap();
    left(&mut mix, 10);
    let got = peaks(&mut ctl);
    assert!(matches!(got[..], [(0, l, r)] if l > 1.0 && l.is_finite() && r.is_finite()), "{got:?}");
}

/// Fills the event queue of an engine with one voice, which plays, and two channels up to what is reserved for events that must not be
/// lost. The rejected ones make no sound.
fn fill_events(ctl: &mut Controller, mix: &mut Mixer) {
    for plays in [1000, 1000, 1000, 1000, 138] {
        for _ in 0..plays {
            ctl.play(sent(0.0, Sends::NONE)).unwrap();
        }
        mix.process(&mut [0.0; 2]);
    }
}

#[test]
fn a_full_queue_delays_peaks_the_final_zero_and_frozen_levels() {
    let (mut ctl, mut mix) = metered(1);
    let id = ctl.play(clicks(1000, &[(0, 0.25), (20, 0.75), (30, 0.5), (200, 0.125)], Sends::to(0, 1.0)));
    let id = id.unwrap();
    mix.process(&mut [0.0; 2]);
    fill_events(&mut ctl, &mut mix);
    ctl.set_bus(5, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    left(&mut mix, 5);
    ctl.freeze_bus(5).unwrap();
    left(&mut mix, 100);
    let events: Vec<_> = ctl.poll_events().collect();
    assert!(!events.iter().any(|e| matches!(e, Event::BusPeak { .. } | Event::BusFrozen { .. })));
    left(&mut mix, 1);
    let events: Vec<_> = ctl.poll_events().collect();
    assert!(events.iter().any(|e| matches!(e, Event::BusFrozen { slot: 5, gain } if close(*gain, 0.5))));
    let peak = events.iter().find_map(|e| match e {
        Event::BusPeak { slot, left, .. } => Some((*slot, *left)),
        _ => None,
    });
    assert_eq!(peak, Some((0, 0.75)), "the loudest of the whole time");
    // Silent while there is no room: the zero comes once there is.
    fill_events(&mut ctl, &mut mix);
    left(&mut mix, 30);
    ctl.stop(id).unwrap();
    left(&mut mix, 30);
    let events: Vec<_> = ctl.poll_events().collect();
    assert!(events.iter().any(|e| matches!(e, Event::Finished { id: i, .. } if *i == id)));
    assert!(!events.iter().any(|e| matches!(e, Event::BusPeak { .. })));
    (0..5).for_each(|_| drop(left(&mut mix, 10)));
    assert_eq!(peaks(&mut ctl), [(0, 0.0, 0.0)]);
}

#[test]
fn peaks_never_crowd_out_finished_buffers() {
    let (mut ctl, mut mix) = metered(64);
    let buffer = constant_buffer(1000, 0.01);
    let ids: Vec<_> = (0..64)
        .map(|slot| {
            let mut p = VoiceParams::new(buffer.clone());
            p.loops = [vamp(0, 1000)].into();
            p.out = VoiceOut::Busses(Sends::to(slot, 1.0));
            ctl.play(p).unwrap()
        })
        .collect();
    // Nobody polls for long.
    (0..200).for_each(|_| drop(left(&mut mix, 10)));
    ids.iter().for_each(|&id| ctl.stop(id).unwrap());
    let freed = counting::allocations(|| mix.process(&mut [0.0; 40]));
    assert_eq!((freed, mix.active_voices()), (0, 0));
    let (mut ended, mut reports) = (Vec::new(), 0);
    for e in ctl.poll_events() {
        match e {
            Event::Finished { id, .. } => ended.push(id),
            Event::BusPeak { .. } => reports += 1,
            _ => {}
        }
    }
    ended.sort();
    assert_eq!(ended, ids);
    assert!(reports >= 29 * 64, "at least as many reports as the queue is made for: {reports}");
    assert_eq!(Arc::strong_count(&buffer), 1);
    left(&mut mix, 10);
    let zeros: Vec<_> = (0..64).map(|slot| (slot, 0.0, 0.0)).collect();
    left(&mut mix, 10);
    let got = peaks(&mut ctl);
    assert_eq!(got[got.len() - 64..], zeros, "every bus says that it is silent");
}

#[test]
fn faders_held_and_meters_never_allocate_on_the_audio_thread() {
    let (mut ctl, mut mix) = metered(8);
    let all = (0..MAX_BUSSES).fold(Sends::NONE, |s, slot| s.with(slot, 0.1));
    ctl.play(sent(0.1, all)).unwrap();
    let mut out = vec![0.0; 700 * 2];
    let (mut total, mut reports, mut answers) = (0, 0, 0);
    for round in 0..12 {
        for slot in 0..MAX_BUSSES {
            ctl.set_bus(slot, 0.1 * round as f32, Duration::from_millis(100), Curve::S).unwrap();
            ctl.hold_bus(slot, true).unwrap();
            if slot % 2 == 0 {
                ctl.freeze_bus(slot).unwrap();
            }
            ctl.mute_bus(slot, round % 3 == 0).unwrap();
        }
        for frames in [5, 300] {
            total += counting::allocations(|| mix.process(&mut out[..frames * 2]));
        }
        for e in ctl.poll_events() {
            reports += usize::from(matches!(e, Event::BusPeak { .. }));
            answers += usize::from(matches!(e, Event::BusFrozen { .. }));
        }
    }
    assert!(reports > 0);
    assert_eq!((total, answers), (0, 12 * MAX_BUSSES / 2));
}

// Ducking by level. At 1 kHz a slot answers 256 frames after what it hears.

const DUCK_DELAY: usize = 256;

/// Down to `gain` at 0.5, in even steps: 100 frames down, 50 of hold, 200 back.
fn ducking(gain: f32) -> DuckSettings {
    DuckSettings {
        gain,
        threshold: 0.5,
        release_threshold: 0.5,
        hold_frames: 50,
        attack_frames: 100,
        attack_curve: Curve::LINEAR,
        release_frames: 200,
        release_curve: Curve::LINEAR,
        low_cut: false,
    }
}

/// A voice that feeds slots on the device's second pair: so many frames at each level.
fn feeding(feeds: u64, spans: &[(usize, f32)]) -> VoiceParams {
    let samples = spans.iter().flat_map(|&(frames, value)| vec![value; frames * 2]).collect();
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    p.out = VoiceOut::Direct(2);
    p.feeds = feeds;
    p
}

/// An endless voice at 1 on the first pair that obeys slots, so what is heard is their gain.
fn obeying(obeys: u64) -> VoiceParams {
    let mut p = VoiceParams::new(constant_buffer(1000, 1.0));
    p.loops = [vamp(0, 1000)].into();
    p.obeys = obeys;
    p
}

/// A gain that goes in straight lines from point to point.
fn lines<const N: usize>(points: [(usize, f32); N]) -> impl Fn(usize) -> f32 {
    move |at| {
        let next = points.iter().position(|p| p.0 > at).unwrap_or(points.len());
        let Some(&(from, a)) = next.checked_sub(1).and_then(|i| points.get(i)) else { return points[0].1 };
        let Some(&(to, b)) = points.get(next) else { return a };
        a + (b - a) * (at - from) as f32 / (to - from) as f32
    }
}

/// Level and whether it is down of each report of `slot`, and the slots that became free.
fn duck_events(ctl: &mut Controller, slot: usize) -> (Vec<(f32, bool)>, Vec<usize>) {
    let (mut levels, mut free) = (Vec::new(), Vec::new());
    for e in ctl.poll_events() {
        match e {
            Event::DuckLevel { slot: s, level, down } if s == slot => levels.push((level, down)),
            Event::DuckFree { slot } => free.push(slot),
            _ => {}
        }
    }
    (levels, free)
}

#[test]
fn a_slot_moves_exactly_with_what_it_hears_whatever_the_callbacks() {
    let render = |callback: usize| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_duck_slot(3, ducking(0.2)).unwrap();
        ctl.play(feeding(1 << 3, &[(300, 0.4), (100, 0.5), (900, 0.4)])).unwrap();
        ctl.play(obeying(1 << 3)).unwrap();
        let mut out = vec![0.0; 1300 * 4];
        out.chunks_mut(callback * 4).for_each(|block| mix.process(block));
        out
    };
    let whole = render(1300);
    let gain: Vec<f32> = whole.chunks(4).map(|f| f[0]).collect();
    // Loud from 300 to 399, so the way back begins 50 frames after 399.
    let (down, up) = (DUCK_DELAY + 300, DUCK_DELAY + 399 + 50);
    let want = lines([(down, 1.0), (down + 100, 0.2), (up, 0.2), (up + 200, 1.0)]);
    assert!(all_close(&gain, want), "{gain:?}");
    // At rest before and after, and what feeds it is not touched.
    assert!(gain[..=down].iter().chain(&gain[up + 200..]).all(|&g| g == 1.0));
    assert!(whole.chunks(4).take(300).all(|f| f[2] == 0.4));
    for callback in [1, 7, 100, 256, 257, 1000] {
        assert!(same(&whole, &render(callback)), "{callback}");
    }
}

#[test]
fn a_slot_turning_around_goes_on_from_where_it_is() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    // Open for the hold only: half of the way down, then half of the way from there up, then down for good.
    ctl.play(feeding(1, &[(1, 1.0), (149, 0.0), (800, 1.0)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    let d = DUCK_DELAY;
    let want = lines([(d, 1.0), (d + 50, 0.5), (d + 150, 0.75), (d + 250, 0.0)]);
    let got = left(&mut mix, 700);
    assert!(all_close(&got, want), "{got:?}");
}

#[test]
fn a_slot_follows_its_curves() {
    let (mut ctl, mut mix) = setup(4);
    let (attack_curve, release_curve) =
        (Curve::decibel(-60.0, Shape::S), Curve::decibel(-60.0, Shape::EaseOut));
    ctl.set_duck_slot(0, DuckSettings { attack_curve, release_curve, ..ducking(0.1) }).unwrap();
    ctl.play(feeding(1, &[(100, 1.0)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    let got = left(&mut mix, 900);
    let mut ramp = Ramp::constant(1.0);
    ramp.start(0.1, 100, attack_curve);
    let down: Vec<f32> = (0..149).map(|_| ramp.tick()).collect();
    ramp.start(1.0, 200, release_curve);
    let up: Vec<f32> = (0..300).map(|_| ramp.tick()).collect();
    assert_eq!(got[DUCK_DELAY..][..149], down);
    assert_eq!(got[DUCK_DELAY + 149..][..300], up);
}

#[test]
fn voices_feeding_one_slot_are_heard_together_in_any_order() {
    let render = |order: [usize; 3], second: f32| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_duck_slot(0, ducking(0.5)).unwrap();
        let mut resampled = obeying(1);
        (resampled.rate, resampled.pitch) = (0.7, 0.7);
        let voices = [feeding(1, &[(1000, 0.3)]), feeding(1, &[(20, 0.0), (980, second)]), resampled];
        for i in order {
            ctl.play(voices[i].clone()).unwrap();
        }
        // (The interpolation rings where the file begins.)
        left(&mut mix, 1000).split_off(30)
    };
    let ducked = render([0, 1, 2], 0.3);
    let down = DUCK_DELAY + 20 - 30;
    assert!(all_close(&ducked, lines([(down, 1.0), (down + 100, 0.5)])), "{ducked:?}");
    for order in [[2, 1, 0], [1, 2, 0], [0, 2, 1]] {
        assert!(same(&ducked, &render(order, 0.3)), "{order:?}");
    }
    assert!(all_close(&render([0, 1, 2], 0.1), |_| 1.0), "neither is loud enough, nor both");
}

#[test]
fn the_strongest_duck_counts() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, DuckSettings { attack_frames: 0, ..ducking(0.6) }).unwrap();
    ctl.set_duck_slot(63, DuckSettings { attack_frames: 0, ..ducking(0.4) }).unwrap();
    ctl.play(feeding(1, &[(3000, 1.0)])).unwrap();
    ctl.play(feeding(1 << 63, &[(200, 0.0), (300, 1.0), (2500, 0.0)])).unwrap();
    let id = ctl.play(obeying(1 | 1 << 63)).unwrap();
    let got = left(&mut mix, DUCK_DELAY + 300);
    assert!(all_close(&got, |i| match i {
        i if i < DUCK_DELAY => 1.0,
        i if i < DUCK_DELAY + 200 => 0.6,
        _ => 0.4,
    }));
    // Its own duck is one of them, whichever way they compare.
    ctl.set_duck(id, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(all_close(&left(&mut mix, 100), |_| 0.4));
    ctl.set_duck(id, 0.1, Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(all_close(&left(&mut mix, 100), |_| 0.1));
    ctl.set_duck(id, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    left(&mut mix, 1000);
    assert!(all_close(&left(&mut mix, 10), |_| 0.5), "the second slot is up again");
    ctl.set_duck(id, 1.0, Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(all_close(&left(&mut mix, 10), |_| 0.6));
}

#[test]
fn voices_ducking_each_other_do_not_pump() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    ctl.set_duck_slot(1, ducking(0.25)).unwrap();
    let mut a = obeying(1 << 1);
    a.feeds = 1;
    let mut b = obeying(1);
    (b.feeds, b.out) = (1 << 1, VoiceOut::Direct(2));
    ctl.play(a).unwrap();
    ctl.play(b).unwrap();
    let mut out = vec![0.0; 4 * 5000];
    mix.process(&mut out);
    let late = &out[4 * (DUCK_DELAY + 100)..];
    assert!(late.chunks(4).all(|f| close(f[0], 0.25) && f[2] == 0.0));
}

#[test]
fn the_low_cut_leaves_rumble_out() {
    let heard = |freq: f32, low_cut: bool| {
        let (mut ctl, mut mix) = setup_hz(0);
        let settings = DuckSettings { threshold: 0.01, release_threshold: 0.01, low_cut, ..ducking(0.0) };
        ctl.set_duck_slot(0, settings).unwrap();
        let mut p = VoiceParams::new(sine_buffer(freq, 2.0));
        // (Not cut off at its start or end, which is heard far above the rumble.)
        (p.fade_in_frames, p.fade_in_curve) = (24_000, Curve::S);
        p.feeds = 1;
        ctl.play(p).unwrap();
        left(&mut mix, 90_000);
        let levels = duck_events(&mut ctl, 0).0;
        (levels.iter().any(|l| l.1), levels.iter().map(|l| l.0).fold(0.0, f32::max))
    };
    let peak = |freq: f32| heard(freq, false).1;
    assert!(heard(30.0, false).0, "without it a rumble opens");
    let (opened, level) = heard(30.0, true);
    assert!(!opened && level < 0.01 * peak(30.0), "{level}");
    let (opened, level) = heard(300.0, true);
    assert!(opened && level > 0.97 * peak(300.0), "{level}");
}

#[test]
fn a_slot_stays_down_until_the_release_threshold() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, DuckSettings { release_threshold: 0.25, ..ducking(0.0) }).unwrap();
    ctl.play(feeding(1, &[(200, 0.4), (10, 0.6), (400, 0.4), (400, 0.2)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    let got = left(&mut mix, 1200);
    let (down, up) = (DUCK_DELAY + 200, DUCK_DELAY + 609 + 50);
    assert!(all_close(&got, lines([(down, 1.0), (down + 100, 0.0), (up, 0.0), (up + 200, 1.0)])), "{got:?}");
}

#[test]
fn the_hold_bridges_gaps_and_has_a_least_length() {
    let gain = |hold_frames: u32, gap: usize| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_duck_slot(0, DuckSettings { hold_frames, ..ducking(0.0) }).unwrap();
        ctl.play(feeding(1, &[(200, 1.0), (gap, 0.0), (400, 1.0)])).unwrap();
        ctl.play(obeying(1)).unwrap();
        left(&mut mix, DUCK_DELAY + 600)[DUCK_DELAY + 100..].to_vec()
    };
    // Back 50 frames after the last that was loud: 49 silent ones between two are not noticed, 50 are for one frame.
    assert!(gain(50, 49).iter().all(|&g| g == 0.0));
    let one = gain(50, 51);
    assert!(one[..150].iter().all(|&g| g == 0.0) && one[150] > 0.0, "{one:?}");
    // 25 ms at least.
    assert!(gain(0, 24).iter().all(|&g| g == 0.0));
    assert!(gain(0, 26).iter().any(|&g| g > 0.0));
}

#[test]
fn a_voice_that_is_not_heard_feeds_nothing() {
    // The pause and the stop blend out over 10 frames: the last above 0.55 is their fifth.
    let settings = DuckSettings { threshold: 0.55, release_threshold: 0.55, ..ducking(0.0) };
    let released = |act: &dyn Fn(&mut Controller, VoiceId), last: usize| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_duck_slot(0, settings).unwrap();
        let id = ctl.play(feeding(1, &[(400, 1.0)])).unwrap();
        ctl.play(obeying(1)).unwrap();
        let mut got = left(&mut mix, 300);
        act(&mut ctl, id);
        got.extend(left(&mut mix, 700));
        let up = DUCK_DELAY + last + 50;
        let want = lines([(DUCK_DELAY, 1.0), (DUCK_DELAY + 100, 0.0), (up, 0.0), (up + 200, 1.0)]);
        assert!(all_close(&got, want), "{last}: {got:?}");
        (ctl, mix, id)
    };
    released(&|ctl, id| ctl.stop(id).unwrap(), 304);
    released(&|_, _| {}, 399);
    let (mut ctl, mut mix, id) = released(&|ctl, id| ctl.pause(id).unwrap(), 304);
    // Resumed it is heard again, blending in: from its sixth frame on.
    ctl.resume(id).unwrap();
    let got = left(&mut mix, 400);
    assert!(all_close(&got[..DUCK_DELAY + 40], lines([(DUCK_DELAY + 6, 1.0), (DUCK_DELAY + 106, 0.0)])));
    // One that starts paused.
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, settings).unwrap();
    ctl.play(VoiceParams { paused: true, ..feeding(1, &[(400, 1.0)]) }).unwrap();
    ctl.play(obeying(1)).unwrap();
    assert!(left(&mut mix, 1000).iter().all(|&g| g == 1.0));
}

#[test]
fn a_slot_hears_level_and_fades_but_neither_pan_nor_duck() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 4) });
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    // Louder on the left, which the pan silences.
    let samples = [0.8, -0.4].repeat(1000);
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    (p.gain, p.trim, p.pan) = (0.5, 0.5, 1.0);
    (p.feeds, p.obeys) = (1, 1);
    let id = ctl.play(p).unwrap();
    ctl.set_duck(id, 0.1, Duration::ZERO, Curve::LINEAR).unwrap();
    let mut level = |ctl: &mut Controller| {
        left(&mut mix, 30);
        duck_events(ctl, 0).0.last().unwrap().0
    };
    assert!(close(level(&mut ctl), 0.2));
    ctl.ramp(id, 1.0, Duration::from_millis(10), Curve::LINEAR, false).unwrap();
    assert!(close(level(&mut ctl), 0.4));
}

#[test]
fn a_slot_in_use_can_be_changed_without_a_jump() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.5)).unwrap();
    ctl.play(feeding(1, &[(3000, 0.6)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    left(&mut mix, DUCK_DELAY + 200);
    // Down: over PARAM_SMOOTHING, both ways.
    ctl.set_duck_slot(0, ducking(0.1)).unwrap();
    let got = left(&mut mix, 50);
    assert!(all_close(&got, lines([(0, 0.5), (20, 0.1)])), "{got:?}");
    ctl.set_duck_slot(0, ducking(0.3)).unwrap();
    let got = left(&mut mix, 50);
    assert!(all_close(&got, lines([(0, 0.1), (20, 0.3)])), "{got:?}");
    // The same again changes nothing.
    ctl.set_duck_slot(0, ducking(0.3)).unwrap();
    assert!(left(&mut mix, 50).iter().all(|&g| g == 0.3));
    // A higher threshold lets it return, after the hold; a lower one takes it down again.
    let deaf = DuckSettings { threshold: 0.7, release_threshold: 0.7, release_frames: 70, ..ducking(0.3) };
    ctl.set_duck_slot(0, deaf).unwrap();
    let up = DUCK_DELAY + 49;
    let got = left(&mut mix, up + 100);
    assert!(all_close(&got, lines([(up, 0.3), (up + 70, 1.0)])), "{got:?}");
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    // On its way down: to the new gain in what is left of the attack.
    assert!(all_close(&left(&mut mix, DUCK_DELAY + 50), lines([(DUCK_DELAY, 1.0), (DUCK_DELAY + 100, 0.0)])));
    ctl.set_duck_slot(0, ducking(0.25)).unwrap();
    let got = left(&mut mix, 80);
    assert!(all_close(&got, lines([(0, 0.5), (50, 0.25)])), "{got:?}");
}

#[test]
fn a_voice_blends_to_other_slots_and_starts_at_their_level() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.5)).unwrap();
    ctl.set_duck_slot(1, ducking(0.1)).unwrap();
    ctl.play(feeding(0b11, &[(5000, 1.0)])).unwrap();
    left(&mut mix, DUCK_DELAY + 200);
    let id = ctl.play(obeying(0b01)).unwrap();
    assert!(left(&mut mix, 20).iter().all(|&g| g == 0.5), "from its first frame");
    ctl.set_duck_links(id, 0, 0b10).unwrap();
    let got = left(&mut mix, 10);
    assert!(all_close(&got, lines([(0, 0.5), (20, 0.1)])), "{got:?}");
    // Changed again on the way.
    ctl.set_duck_links(id, 0, 0).unwrap();
    let got = left(&mut mix, 40);
    assert!(all_close(&got, lines([(0, 0.3), (20, 1.0)])), "{got:?}");
    // The slots it obeys stay the same: nothing to blend.
    ctl.set_duck_links(id, 0b100, 0).unwrap();
    assert!(left(&mut mix, 30).iter().all(|&g| g == 1.0));
    // Nothing is heard yet, or no more: at once.
    ctl.pause(id).unwrap();
    left(&mut mix, 20);
    ctl.set_duck_links(id, 0, 0b10).unwrap();
    ctl.resume(id).unwrap();
    assert!(close(left(&mut mix, 20)[10], 0.1));
    ctl.stop(id).unwrap();
    left(&mut mix, 20);
    let id = ctl.play(obeying(0)).unwrap();
    ctl.set_duck_links(id, 0, 0b01).unwrap();
    assert!(left(&mut mix, 20).iter().all(|&g| g == 0.5));
}

#[test]
fn a_voice_can_begin_and_cease_to_feed_a_slot() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    let id = ctl.play(feeding(0, &[(5000, 1.0)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    let mut got = left(&mut mix, 100);
    ctl.set_duck_links(id, 1, 0).unwrap();
    got.extend(left(&mut mix, 200));
    ctl.set_duck_links(id, 0, 0).unwrap();
    got.extend(left(&mut mix, 700));
    let (down, up) = (DUCK_DELAY + 100, DUCK_DELAY + 299 + 50);
    assert!(all_close(&got, lines([(down, 1.0), (down + 100, 0.0), (up, 0.0), (up + 200, 1.0)])), "{got:?}");
}

#[test]
fn a_slot_let_go_returns_and_tells_when_it_is_free() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    ctl.set_duck_slot(1, ducking(0.0)).unwrap();
    // One nobody obeys, one at rest and one never used.
    ctl.play(feeding(0b11, &[(9000, 1.0)])).unwrap();
    let id = ctl.play(obeying(1)).unwrap();
    left(&mut mix, DUCK_DELAY + 200);
    ctl.set_duck_slot(2, ducking(0.0)).unwrap();
    for slot in 0..4 {
        ctl.release_duck_slot(slot).unwrap();
    }
    // At once, whatever still feeds it.
    let mut got = left(&mut mix, 150);
    assert_eq!(duck_events(&mut ctl, 0).1, [2]);
    got.extend(left(&mut mix, 49));
    assert_eq!(duck_events(&mut ctl, 0).1, []);
    got.extend(left(&mut mix, 101));
    assert_eq!(duck_events(&mut ctl, 0).1, [0, 1]);
    assert!(all_close(&got, lines([(0, 0.0), (200, 1.0)])), "{got:?}");
    // Used for something else, it has nothing to do with the voices from before.
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    let new = ctl.play(feeding(1, &[(5000, 0.3)])).unwrap();
    assert!(left(&mut mix, 1000).iter().all(|&g| g == 1.0), "the old ones do not feed it");
    ctl.set_trim(new, 2.0).unwrap();
    assert!(left(&mut mix, 1000).iter().all(|&g| g == 1.0), "nor obey it");
    ctl.set_duck_links(id, 0, 1).unwrap();
    assert_eq!(left(&mut mix, 30)[25], 0.0, "but it is down");
}

#[test]
fn a_slot_let_go_on_its_way_down_or_taken_back_does_not_jump() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    ctl.play(feeding(1, &[(9000, 1.0)])).unwrap();
    ctl.play(obeying(1)).unwrap();
    left(&mut mix, DUCK_DELAY + 50);
    ctl.release_duck_slot(0).unwrap();
    let got = left(&mut mix, 100);
    assert!(all_close(&got, lines([(0, 0.5), (200, 1.0)])), "{got:?}");
    ctl.set_duck_slot(0, ducking(0.0)).unwrap();
    let got = left(&mut mix, 400);
    let want = lines([(0, 0.75), (100, 1.0), (DUCK_DELAY, 1.0), (DUCK_DELAY + 100, 0.0)]);
    assert!(all_close(&got, want), "{got:?}");
    assert_eq!(duck_events(&mut ctl, 0).1, [], "in use all the time");
}

#[test]
fn a_full_queue_delays_the_end_of_a_slot() {
    let (mut ctl, mut mix) = metered(1);
    ctl.set_duck_slot(7, ducking(0.0)).unwrap();
    ctl.play(clicks(1000, &[(0, 1.0)], Sends::NONE)).unwrap();
    mix.process(&mut [0.0; 2]);
    fill_events(&mut ctl, &mut mix);
    ctl.release_duck_slot(7).unwrap();
    left(&mut mix, 300);
    assert_eq!(duck_events(&mut ctl, 7).1, []);
    left(&mut mix, 1);
    assert_eq!(duck_events(&mut ctl, 7).1, [7]);
}

#[test]
fn a_slot_reports_level_and_state_until_it_is_at_rest() {
    let (mut ctl, mut mix) = engine(EngineConfig { report_rate_hz: 10, ..EngineConfig::new(RATE, 4) });
    ctl.set_duck_slot(5, DuckSettings { attack_frames: 10, ..ducking(0.0) }).unwrap();
    let mut run = |ctl: &mut Controller, reports: usize| {
        (0..reports).for_each(|_| drop(left(&mut mix, 100)));
        duck_events(ctl, 5).0
    };
    assert_eq!(run(&mut ctl, 5), [], "nothing heard yet");
    // Loud from 50 to 249: down from 306 to 554.
    ctl.play(feeding(1 << 5, &[(50, 0.25), (150, 0.5), (50, 0.75), (300, 0.0)])).unwrap();
    let want = [(0.5, false), (0.5, false), (0.75, false), (0.0, true), (0.0, true), (0.0, false)];
    assert_eq!(run(&mut ctl, 15), want);
}

#[test]
fn bad_duck_settings_are_made_sane() {
    let (mut ctl, mut mix) = setup(4);
    let bad =
        DuckSettings { gain: f32::NAN, threshold: f32::NAN, release_threshold: f32::NAN, ..ducking(0.0) };
    let zero = DuckSettings { gain: -1.0, threshold: 0.0, release_threshold: 0.0, ..ducking(0.0) };
    let raising = DuckSettings { gain: 9.0, release_threshold: 9.0, ..ducking(0.0) };
    for (slot, settings) in [(0, bad), (1, zero), (2, raising), (MAX_DUCKS, zero), (usize::MAX, zero)] {
        ctl.set_duck_slot(slot, settings).unwrap();
    }
    ctl.release_duck_slot(MAX_DUCKS).unwrap();
    ctl.release_duck_slot(usize::MAX).unwrap();
    ctl.play(feeding(0b101, &[(300, 1.0), (300, f32::NAN), (300, f32::INFINITY)])).unwrap();
    ctl.play(feeding(0b010, &[(300, 0.0), (1, f32::NAN), (299, 0.0), (100, 1.0)])).unwrap();
    let ids: Vec<_> = (0..3).map(|slot| ctl.play(obeying(1 << slot)).unwrap()).collect();
    ids[1..].iter().for_each(|&id| ctl.set_trim(id, 0.0).unwrap());
    // Neither lowers nor raises.
    let got = left(&mut mix, 850);
    assert!(got[20..].iter().all(|&g| g == 1.0), "{got:?}");
    ctl.set_trim(ids[0], 0.0).unwrap();
    ctl.set_trim(ids[1], 1.0).unwrap();
    // Not opened by silence, but by a signal at 600; closed again by silence.
    let got = left(&mut mix, 700);
    let up = DUCK_DELAY + 699 + 50 - 850;
    assert!(got[106..up].iter().all(|&g| g == 0.0), "{got:?}");
    assert!(got[up + 200..].iter().all(|&g| g == 1.0), "{got:?}");
}

/// What a duck slot lowers comes off a send held back at the maximum in full, as with any duck.
#[test]
fn a_slot_lowers_a_send_held_back_at_the_maximum() {
    let (mut ctl, mut mix) = setup(4);
    ctl.set_matrix(pairs(1));
    ctl.set_duck_slot(0, ducking(0.5)).unwrap();
    ctl.play(feeding(1, &[(2000, 1.0)])).unwrap();
    let mut p = sent(0.25, Sends::to(0, 4.0).with_max(2.0));
    p.obeys = 1;
    let id = ctl.play(p).unwrap();
    let got = left(&mut mix, DUCK_DELAY + 200);
    assert!(all_close(&got, lines([(DUCK_DELAY, 0.5), (DUCK_DELAY + 100, 0.25)])), "{got:?}");
    // A duck that raises: from there, not up to 1.
    ctl.set_duck(id, 1.5, Duration::ZERO, Curve::LINEAR).unwrap();
    ctl.set_sends(id, Sends::to(0, 1.0)).unwrap();
    assert!(close(left(&mut mix, 50)[40], 0.25 * 1.5 * 0.5));
}

#[test]
fn slots_at_rest_leave_every_sample_as_it_is() {
    let render = |slots: bool| {
        let (mut ctl, mut mix) = setup(4);
        ctl.set_matrix(pairs(2));
        if slots {
            ctl.set_duck_slot(0, ducking(0.0)).unwrap();
            ctl.set_duck_slot(1, ducking(0.3)).unwrap();
        }
        let mut out = Vec::new();
        let mut ids = Vec::new();
        for (i, rate) in [1.0, 0.8, 1.0].into_iter().enumerate() {
            let mut p = VoiceParams::new(ramp_buffer(3000));
            p.out = VoiceOut::Busses(Sends::to(0, 0.05).with(1, 0.08).with_max(0.06));
            (p.rate, p.pitch, p.pan) = (rate, if i == 2 { 1.3 } else { rate }, 0.3);
            (p.gain, p.fade_in_frames, p.end_fade_frames) = (0.7, 300, 300);
            // Nothing is loud enough to open them.
            (p.feeds, p.obeys) = (1 << (i % 2), if i == 1 { 0b11 } else { 0 });
            p.trim = 0.05;
            ids.push(ctl.play(p).unwrap());
        }
        for (i, frames) in [500, 300, 700, 1, 2000].into_iter().enumerate() {
            let id = ids[i % 3];
            ctl.set_duck(id, 0.4 + 0.3 * i as f32, Duration::from_millis(90), Curve::S).unwrap();
            ctl.set_duck_links(id, 1, i as u64 & 3).unwrap();
            if i == 1 {
                ctl.pause(id).unwrap();
            } else {
                ctl.resume(id).unwrap();
            }
            let mut block = vec![0.0; frames * 4];
            mix.process(&mut block);
            out.extend(block);
        }
        out
    };
    let without = render(false);
    assert!(without.iter().any(|s| s.abs() > 0.005));
    assert!(same(&without, &render(true)));
}

#[test]
fn duck_slots_never_allocate_on_the_audio_thread() {
    let (mut ctl, mut mix) = metered(8);
    let (mut total, mut reports, mut free) = (0, 0, 0);
    let ids: Vec<_> = (0..8).map(|_| ctl.play(obeying(0)).unwrap()).collect();
    let mut out = vec![0.0; 700 * 2];
    for round in 0..12 {
        for slot in 0..MAX_DUCKS {
            let gain = 0.1 * (round % 5) as f32;
            ctl.set_duck_slot(slot, DuckSettings { low_cut: slot % 2 == 0, ..ducking(gain) }).unwrap();
            if slot % 3 == round % 3 {
                ctl.release_duck_slot(slot).unwrap();
            }
        }
        for (i, &id) in ids.iter().enumerate() {
            ctl.set_duck_links(id, u64::MAX >> i, u64::MAX << round).unwrap();
        }
        for frames in [5, 700] {
            total += counting::allocations(|| mix.process(&mut out[..frames * 2]));
        }
        for e in ctl.poll_events() {
            reports += usize::from(matches!(e, Event::DuckLevel { .. }));
            free += usize::from(matches!(e, Event::DuckFree { .. }));
        }
    }
    assert!(reports > 0 && free > 0);
    assert_eq!(total, 0);
}
