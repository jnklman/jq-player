//! Voices as such: they play, end, are refused and report where they are, bit for bit and without allocating.

use super::*;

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
