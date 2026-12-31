//! Rate and pitch: varispeed through the interpolation, everything else through a stretcher. At a real sample rate, with
//! tolerances where the stretcher is involved.

use super::*;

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

/// Whatever the callback's length, and between the stretcher's blocks as well.
#[test]
fn a_stretched_voice_tells_where_it_is_to_the_frame() {
    let config =
        EngineConfig { report_rate_hz: HZ, stretchers: 1, prime_ratio: 16, ..EngineConfig::new(HZ, 2) };
    let (mut ctl, mut mix) = engine(config);
    let mut voice = VoiceParams::new(sine_buffer(440.0, 1.0));
    (voice.rate, voice.pitch) = (1.25, 1.0);
    ctl.play(voice).unwrap();
    let mut out = vec![0.0; 7 * 2];
    let mut reports = Vec::new();
    for _ in 0..3000 {
        mix.process(&mut out);
        reports.extend(ctl.poll_events().filter_map(|e| match e {
            Event::Position { at, frame, .. } => Some((at as f64, frame as f64)),
            _ => None,
        }));
    }
    let (from, first) = reports[1000];
    for (at, frame) in &reports[1000..] {
        let expected = first + (at - from) * 1.25;
        assert!((frame - expected).abs() <= 2.0, "at {at}: {frame} instead of {expected}");
    }
}

/// What the stretcher holds is heard first: until then the reports are of the old place, and say so.
#[test]
fn positions_tell_when_a_seek_is_heard() {
    for (rate, pitch) in [(1.0, 1.0), (0.5, 0.5), (0.5, 1.0), (1.5, 1.0)] {
        let (mut ctl, mut mix) = setup(2);
        let mut p = VoiceParams::new(ramp_buffer(200_000));
        (p.rate, p.pitch) = (rate, pitch);
        let id = ctl.play(p).unwrap();
        let mut out = vec![0.0; 480 * 2];
        (0..60).for_each(|_| mix.process(&mut out));
        ctl.poll_events().for_each(drop);
        let mut heard = Vec::new();
        for target in [150_000, 100_000] {
            ctl.seek(id, target, 100).unwrap();
            for _ in 0..60 {
                mix.process(&mut out);
                heard.extend(ctl.poll_events().filter_map(|e| match e {
                    Event::Position { frame, seeks, .. } => Some((seeks, frame)),
                    _ => None,
                }));
            }
        }
        for (seeks, frame) in &heard {
            let from = [0, 150_000, 100_000][*seeks as usize];
            assert!((from..from + 49_000).contains(frame), "rate {rate}: {frame} after {seeks} seeks");
        }
        assert!(heard.is_sorted_by_key(|(seeks, _)| *seeks));
        assert_eq!(heard.last().map(|(seeks, _)| *seeks), Some(2), "rate {rate}");
    }
}
