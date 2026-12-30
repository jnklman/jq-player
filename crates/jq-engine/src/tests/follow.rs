//! Following another clock: reading a little faster or slower than at a voice's rate, and quiet shifts.

use super::*;

/// Every frame is another one.
fn noise(frames: usize) -> Arc<AudioBuffer> {
    let mut dice = effects::Dice(77);
    let samples = (0..frames * 2).map(|_| dice.roll(20_000) as f32 / 20_000.0 - 0.5).collect();
    Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples))
}

/// Where the voice is and the engine's clock, by the newest report.
fn place(ctl: &mut Controller) -> (u64, usize, Option<LoopPass>) {
    let reports = ctl.poll_events().filter_map(|e| match e {
        Event::Position { at, frame, pass, .. } => Some((at, frame, pass)),
        _ => None,
    });
    reports.last().expect("a report")
}

fn reporting(stretchers: usize) -> (Controller, Mixer) {
    let config =
        EngineConfig { stretchers, prime_ratio: 16, report_rate_hz: 1000, ..EngineConfig::new(HZ, 2) };
    engine(config)
}

fn second() -> Duration {
    Duration::from_secs(1)
}

const GLIDE: Duration = Duration::from_millis(250);

#[test]
fn a_correction_of_nothing_changes_nothing() {
    let buffer = noise(5000);
    let (mut ctl, mut mix) = setup_hz(0);
    let id = ctl.play(VoiceParams::new(buffer.clone())).unwrap();
    ctl.set_correction(id, 0.0, Duration::ZERO).unwrap();
    let heard = left(&mut mix, 2000);
    ctl.set_correction(id, 0.0, GLIDE).unwrap();
    let on = left(&mut mix, 2000);
    assert!(heard.iter().chain(&on).enumerate().all(|(i, sample)| *sample == buffer.frame(i).0));
}

#[test]
fn after_a_correction_every_frame_is_one_of_the_file_again() {
    for share in [0.0015, 0.0004, -0.0004, -0.0015] {
        for glide in [Duration::ZERO, GLIDE] {
            let buffer = noise(4 * HZ as usize);
            let (mut ctl, mut mix) = reporting(0);
            let id = ctl.play(VoiceParams::new(buffer.clone())).unwrap();
            assert!(left(&mut mix, 1000).iter().enumerate().all(|(i, sample)| *sample == buffer.frame(i).0));
            ctl.set_correction(id, share, glide).unwrap();
            left(&mut mix, HZ as usize);
            ctl.set_correction(id, 0.0, glide).unwrap();
            left(&mut mix, (0.55 * f64::from(HZ)) as usize);
            let (at, from, _) = place(&mut ctl);
            let ahead = from as f64 - at as f64;
            let wanted = f64::from(share) * f64::from(HZ);
            assert!((ahead - wanted).abs() < 3.0, "{share}: {ahead}, not {wanted}");
            let heard = left(&mut mix, 20_000);
            let same = heard.iter().enumerate().all(|(i, sample)| *sample == buffer.frame(from + i).0);
            assert!(same, "{share} {glide:?}");
        }
    }
}

/// Nothing is heard of it but the pitch: the tone stays as loud and without a step.
#[test]
fn a_correction_glides() {
    let (mut ctl, mut mix) = setup_hz(0);
    let step = std::f64::consts::TAU * 1000.0 / f64::from(HZ);
    let tone = (0..5 * HZ).flat_map(|i| [(f64::from(i) * step).sin() as f32 * 0.5; 2]).collect();
    let tone = Arc::new(AudioBuffer::from_interleaved_stereo(HZ, tone));
    let id = ctl.play(VoiceParams::new(tone)).unwrap();
    let mut heard = left(&mut mix, 1000);
    for share in [0.0015, -0.0015, 0.0007, 0.0] {
        ctl.set_correction(id, share, GLIDE).unwrap();
        heard.extend(left(&mut mix, 24_000));
    }
    // (What a sine leaves of this is 0; a step in place or level is not.)
    let turn = 2.0 * step.cos();
    let left_over = heard
        .windows(3)
        .map(|frames| (f64::from(frames[0]) + f64::from(frames[2]) - turn * f64::from(frames[1])).abs())
        .fold(0.0, f64::max);
    assert!(left_over < 5e-5, "{left_over}");
}

#[test]
fn no_more_than_the_most_is_taken() {
    let (mut ctl, mut mix) = reporting(0);
    let id = ctl.play(VoiceParams::new(noise(3 * HZ as usize))).unwrap();
    ctl.set_correction(id, 1.0, Duration::ZERO).unwrap();
    left(&mut mix, 2 * HZ as usize);
    let (at, frame, _) = place(&mut ctl);
    let ahead = frame as f64 - at as f64;
    assert!((ahead - 144.0).abs() < 2.0, "{ahead}");
    ctl.set_correction(id, f32::NAN, Duration::ZERO).unwrap();
    left(&mut mix, HZ as usize / 2);
    let (at, frame, _) = place(&mut ctl);
    assert!((frame as f64 - at as f64 - ahead).abs() < 3.0);
}

/// Beside a rate and its ramp, and in a stretched voice.
#[test]
fn a_correction_goes_with_the_rate() {
    for (rate, pitch) in [(1.25, 1.25), (0.8, 0.8), (0.8, 1.0), (1.0, 1.2), (1.25, 1.0)] {
        for share in [0.0015, -0.0015] {
            let run = |share: f32| {
                let (mut ctl, mut mix) = reporting(1);
                let mut p = VoiceParams::new(sine_buffer(300.0, 9.0));
                (p.rate, p.pitch) = (rate, pitch);
                let id = ctl.play(p).unwrap();
                left(&mut mix, 4800);
                ctl.set_correction(id, share, Duration::ZERO).unwrap();
                ctl.speed_to(id, rate * 1.1, pitch * 1.1, second(), Curve::LINEAR).unwrap();
                let heard = left(&mut mix, 4 * HZ as usize);
                let peak = heard[HZ as usize..].iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
                assert!((0.3..0.7).contains(&peak), "{rate} {pitch}: {peak}");
                place(&mut ctl).1 as f64
            };
            let (plain, corrected) = (run(0.0), run(share));
            let gained = (corrected - plain) / (plain - 4800.0 * f64::from(rate));
            assert!((gained - f64::from(share)).abs() < 8e-5, "{rate} {pitch} {share}: {gained}");
        }
    }
}

/// How the correction ends beside a move of the rate or the way over to a stretcher.
#[test]
fn a_correction_ends_whatever_the_rate_does() {
    for (rate, pitch) in [(1.2, 1.2), (1.0, 1.1)] {
        let (mut ctl, mut mix) = reporting(1);
        let id = ctl.play(VoiceParams::new(sine_buffer(300.0, 9.0))).unwrap();
        ctl.set_correction(id, -0.0015, Duration::ZERO).unwrap();
        left(&mut mix, 9600);
        ctl.set_correction(id, 0.0, GLIDE).unwrap();
        left(&mut mix, 2400);
        ctl.speed_to(id, rate, pitch, GLIDE, Curve::LINEAR).unwrap();
        left(&mut mix, HZ as usize);
        let from = place(&mut ctl);
        left(&mut mix, 2 * HZ as usize);
        let to = place(&mut ctl);
        let speed = (to.1 - from.1) as f64 / (to.0 - from.0) as f64;
        assert!((speed - f64::from(rate)).abs() < 8e-4, "{rate} {pitch}: {speed}");
    }
}

/// Passes, exits and the end come where they are in the file, by so much sooner or later.
#[test]
fn loops_exits_and_the_end_come_at_their_places() {
    let run = |share: f32| {
        let (mut ctl, mut mix) = setup_hz(0);
        let mut p = VoiceParams::new(noise(3 * HZ as usize));
        p.loops = [LoopRegion { repeats: Some(1), ..vamp(10_000, 40_000) }, vamp(60_000, 100_000)].into();
        (p.loop_crossfade_frames, p.end_blend_frames, p.notify_before_end) = (240, 480, Some(9600));
        let id = ctl.play(p).unwrap();
        ctl.set_correction(id, share, Duration::ZERO).unwrap();
        let (mut told, mut passes) = (Vec::new(), Vec::new());
        for block in 0..4000 {
            if block == 2600 {
                ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
            }
            left(&mut mix, 100);
            for event in ctl.poll_events() {
                match event {
                    Event::Position { pass: Some(pass), .. } if passes.last() != Some(&pass) => {
                        passes.push(pass);
                    }
                    Event::LoopExited { .. } => told.push(("left", block)),
                    Event::NearEnd(_) => told.push(("near", block)),
                    Event::Finished { .. } => told.push(("over", block)),
                    _ => {}
                }
            }
        }
        (told, passes)
    };
    let (plain, passes) = run(0.0);
    assert_eq!(plain.iter().map(|(what, _)| *what).collect::<Vec<_>>(), ["left", "near", "over"]);
    for share in [0.0015, -0.0015] {
        let (told, same) = run(share);
        assert_eq!(same, passes);
        for ((what, block), (plain, there)) in told.iter().zip(&plain) {
            let wanted = f64::from(*there) / (1.0 + f64::from(share));
            assert!(what == plain && (f64::from(*block) - wanted).abs() < 2.0, "{what} {block} {there}");
        }
    }
}

/// The head is ahead of what is heard where it is read faster or slower. A report is of one place all the same, also around
/// a loop's jump back and in the silence between its passes.
#[test]
fn pass_and_silence_are_told_of_the_frame_that_is_heard() {
    let (start, length) = (500, 200);
    for gap in [0, 90] {
        let round = length + gap;
        for (rate, share) in [(1.0, 0.0015), (1.0, -0.0015), (1.25, 0.0)] {
            let config = EngineConfig { report_rate_hz: 4000, ..EngineConfig::new(HZ, 2) };
            let (mut ctl, mut mix) = engine(config);
            let mut p = VoiceParams::new(noise(2000));
            p.loops = [delayed(start, start + length, None, gap as i64)].into();
            (p.rate, p.pitch) = (rate, rate);
            let id = ctl.play(p).unwrap();
            ctl.set_correction(id, share, Duration::ZERO).unwrap();
            let (mut reports, mut silent) = (0, 0);
            for _ in 0..4000 {
                left(&mut mix, 7);
                for event in ctl.poll_events() {
                    let Event::Position { at, frame, pass: Some(pass), gap: rest, .. } = event else {
                        continue;
                    };
                    let done =
                        (pass.pass as usize - 1) * round + frame - start + rest.map_or(0, |rest| gap - rest);
                    let wanted = at as f64 * f64::from(rate) * (1.0 + f64::from(share)) - start as f64;
                    assert!(
                        (done as f64 - wanted).abs() < 3.0,
                        "{rate} {share}: {done}, not {wanted}: {event:?}"
                    );
                    reports += 1;
                    silent += usize::from(rest.is_some());
                }
            }
            assert!(reports > 1000 && (silent > 100) == (gap > 0), "{reports} {silent}");
        }
    }
}

/// While nothing is heard it holds at once.
#[test]
fn a_voice_that_stands_takes_a_correction_at_once() {
    let buffer = noise(2 * HZ as usize);
    let (mut ctl, mut mix) = reporting(0);
    let mut p = VoiceParams::new(buffer.clone());
    p.paused = true;
    let id = ctl.play(p).unwrap();
    ctl.set_correction(id, 0.001, GLIDE).unwrap();
    left(&mut mix, 480);
    ctl.resume(id).unwrap();
    let from = place(&mut ctl);
    left(&mut mix, 48_000);
    let to = place(&mut ctl);
    assert!((to.1 - from.1).abs_diff(48_048) <= 1, "{from:?} {to:?}");
    ctl.pause(id).unwrap();
    left(&mut mix, 960);
    ctl.set_correction(id, 0.0, GLIDE).unwrap();
    ctl.resume(id).unwrap();
    left(&mut mix, 960);
    let (_, from, _) = place(&mut ctl);
    let heard = left(&mut mix, 1000);
    assert!(heard.iter().enumerate().all(|(i, sample)| *sample == buffer.frame(from + i).0));
}

/// A voice of 1000 Hz whose frames tell where they are, after `frames`.
fn playing(frames: usize, edit: impl FnOnce(&mut VoiceParams)) -> (Controller, Mixer, VoiceId) {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(1000));
    edit(&mut p);
    let id = ctl.play(p).unwrap();
    played_frames(&mut mix, frames);
    (ctl, mix, id)
}

const SHORT: Duration = Duration::from_millis(10);

#[test]
fn a_shift_crossfades_to_its_place() {
    for by in [40, -40] {
        let (mut ctl, mut mix, id) = playing(100, |_| {});
        ctl.shift(id, by, SHORT).unwrap();
        let heard = left(&mut mix, 100);
        for (i, sample) in heard.iter().enumerate() {
            let there = (100 + i as i64 + by) as f32 / 1000.0;
            let before = (100 + i) as f32 / 1000.0;
            let weight = (1.0 - i as f32 / 10.0).max(0.0);
            assert!(close(*sample, there * (1.0 - weight) + before * weight), "{by} {i}: {sample}");
        }
    }
}

#[test]
fn a_shift_keeps_the_pass_and_the_exit_of_a_loop() {
    let counted = |p: &mut VoiceParams| {
        p.loops = [LoopRegion { repeats: Some(2), ..vamp(50, 150) }, vamp(300, 400)].into();
    };
    // On the second pass, at 100.
    let (mut ctl, mut mix, id) = playing(200, counted);
    ctl.shift(id, -20, SHORT).unwrap();
    assert_eq!(
        played_frames(&mut mix, 171)[10..],
        [(90..150).collect::<Vec<_>>(), (50..151).collect()].concat()
    );
    // In a vamp that is released, which holds no longer.
    let (mut ctl, mut mix, id) = playing(200, |p| p.loops = [vamp(50, 150)].into());
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    ctl.shift(id, -30, SHORT).unwrap();
    assert_eq!(played_frames(&mut mix, 200)[10..], (80..270).collect::<Vec<_>>());
    assert_eq!(notifications(&mut ctl), "L");
}

/// Where the simple way is not free it stays where it is.
#[test]
fn a_shift_that_would_change_anything_is_left_out() {
    let vamped = |p: &mut VoiceParams| p.loops = [vamp(50, 150)].into();
    let stays = |frames: usize,
                 by: i64,
                 edit: &dyn Fn(&mut VoiceParams),
                 first: &dyn Fn(&mut Controller, VoiceId)| {
        let run = |by: i64| {
            let (mut ctl, mut mix, id) = playing(frames, edit);
            first(&mut ctl, id);
            ctl.shift(id, by, SHORT).unwrap();
            played_frames(&mut mix, 300)
        };
        assert_eq!(run(by), run(0), "{frames} {by}");
    };
    let nothing = |_: &mut Controller, _: VoiceId| {};
    // Over a loop's end, over its start on a later pass, before the file, past the end.
    stays(130, 15, &vamped, &nothing);
    stays(160, -20, &vamped, &nothing);
    stays(10, -20, &|_| {}, &nothing);
    stays(970, 25, &|_| {}, &nothing);
    // A mark that is waited for.
    let marked = |p: &mut VoiceParams| {
        p.loops = [vamp(50, 150)].into();
        p.marks = [110].into();
    };
    let exit = |ctl: &mut Controller, id: VoiceId| {
        ctl.exit_loop(id, LoopExit::AtNextMark { crossfade_frames: 0 }, false, false).unwrap();
    };
    stays(90, 30, &marked, &exit);
    stays(90, 12, &marked, &exit);
    // Not heard.
    stays(90, 30, &|_| {}, &|ctl, id| ctl.pause(id).unwrap());
    stays(90, 30, &|_| {}, &|ctl, id| ctl.stop(id).unwrap());
    // Within another crossfade.
    stays(90, 30, &|_| {}, &|ctl, id| ctl.seek(id, 200, 20).unwrap());
}

#[test]
fn a_shift_waits_for_no_file() {
    let chunk = stream::CHUNK_FRAMES;
    let (buffer, _data) = stream_buffer(3, &[0]);
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(VoiceParams::new(buffer)).unwrap();
    left(&mut mix, chunk - 200);
    ctl.shift(id, 400, SHORT).unwrap();
    let heard = left(&mut mix, 100);
    assert!((0..100).all(|i| close(heard[i], (chunk - 200 + i) as f32 / 1e6)));
}

/// In a resampled and a stretched voice it is heard later, by as much as they are ahead.
#[test]
fn a_shift_reaches_every_kind_of_voice() {
    for (rate, pitch) in [(1.0, 1.0), (1.1, 1.1), (1.0, 1.1), (0.9, 1.0)] {
        let run = |by: i64| {
            let (mut ctl, mut mix) = reporting(1);
            let mut p = VoiceParams::new(sine_buffer(300.0, 5.0));
            (p.rate, p.pitch) = (rate, pitch);
            let id = ctl.play(p).unwrap();
            left(&mut mix, 24_000);
            ctl.shift(id, by, Duration::from_millis(15)).unwrap();
            left(&mut mix, 24_000);
            place(&mut ctl).1 as i64
        };
        for by in [3000, -3000] {
            assert!((run(by) - run(0) - by).abs() <= 1, "{rate} {pitch} {by}");
        }
    }
}
