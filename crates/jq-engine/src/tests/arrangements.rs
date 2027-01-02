//! Arrangements: a file played as pieces, in cue frames.

use super::*;

fn arranged(source: &Arc<AudioBuffer>, pieces: &[Piece]) -> Arc<AudioBuffer> {
    Arc::new(AudioBuffer::arranged(source.clone(), pieces))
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

/// A reversed piece reads the file from its first frame down, with its loops, seeks and joins in cue frames like any other.
#[test]
fn a_piece_plays_backwards() {
    let source = ramp_buffer(20);
    let (mut ctl, mut mix) = setup(2);
    ctl.play(VoiceParams::new(arranged(&source, &[Piece::backwards(19, 20)]))).unwrap();
    assert_eq!(played_frames(&mut mix, 21), (0..20).rev().chain([0]).collect::<Vec<_>>());

    // A part of it, between others that play forwards.
    let pieces = [Piece::file(0, 3), Piece::backwards(9, 4), Piece::file(12, 2)];
    let buffer = arranged(&source, &pieces);
    ctl.play(VoiceParams::new(buffer.clone())).unwrap();
    assert_eq!(played_frames(&mut mix, 10), [0, 1, 2, 9, 8, 7, 6, 12, 13, 0]);
    let mut p = VoiceParams::new(buffer);
    p.loops = [LoopRegion { start: 2, end: 5, repeats: Some(1), delay: 0 }].into();
    ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 13), [0, 1, 2, 9, 8, 2, 9, 8, 7, 6, 12, 13, 0]);

    // Split, it goes on without a fade; the way back is a jump.
    let (a, b) = (Piece::backwards(19, 5), Piece::backwards(14, 15).with_fade(2, 2));
    assert_eq!(join(&a, &b), Join::Same);
    assert_eq!(join(&a, &b.with_gain(0.5)), Join::Level);
    assert_eq!(join(&a, &Piece::file(14, 5)), Join::Jump);
    assert_eq!(join(&Piece::file(0, 10), &Piece::backwards(10, 5)), Join::Jump);
    ctl.play(VoiceParams::new(arranged(&source, &[a, b]))).unwrap();
    assert_eq!(played_frames(&mut mix, 20), (0..20).rev().collect::<Vec<_>>());
}

/// In a crossfade a reversed piece is read on below its end, and from above its start; past the file it is silent.
#[test]
fn a_reversed_piece_crossfades_with_what_lies_beside_it() {
    let source = ramp_buffer(100);
    let pieces = [Piece::backwards(79, 20), Piece::backwards(39, 20).with_fade(2, 2)];
    let buffer = arranged(&source, &pieces);
    let route = buffer.arrangement().unwrap().route().clone();
    assert_eq!(route.file_ranges(0..40).collect::<Vec<_>>(), [58..80, 20..42]);
    let (mut ctl, mut mix) = setup(2);
    ctl.play(VoiceParams::new(buffer)).unwrap();
    for (n, got) in left_milli(&mut mix, 40).into_iter().enumerate() {
        let (outgoing, incoming) = (79.0 - n as f32, 59.0 - n as f32);
        let t = ((n as f32 - 18.0) / 4.0).clamp(0.0, 1.0);
        let want = outgoing * (1.0 - t) + incoming * t;
        assert!((got - want).abs() < 1e-3, "at {n}: {got} != {want}");
    }
    // At the file's end and start there is nothing to read on.
    let edges =
        [Piece::file(50, 10), Piece::backwards(99, 100).with_fade(4, 0), Piece::file(5, 9).with_fade(0, 4)];
    let route = arranged(&source, &edges).arrangement().unwrap().route().clone();
    assert_eq!(route.file_ranges(0..119).collect::<Vec<_>>(), [50..60, 0..100, 5..14]);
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
fn fades_never_meet_in_a_piece() {
    let source = ramp_buffer(20);
    let fades_of = |pieces: &[Piece]| fades(&arranged(&source, pieces));
    // Without another fade in the pieces it may take all of them; the file's
    // start and end don't shrink a fade (it reads silence there).
    assert_eq!(fades_of(&[Piece::file(0, 10), Piece::file(2, 10).with_fade(50, 50)]), [(0, 0), (10, 10)]);
    assert_eq!(fades_of(&[Piece::file(10, 10), Piece::file(0, 10).with_fade(50, 50)]), [(0, 0), (10, 10)]);
    assert_eq!(fades_of(&[Piece::file(10, 10), Piece::silence(10).with_fade(8, 8)]), [(0, 0), (8, 8)]);
    assert_eq!(fades_of(&[Piece::silence(4), Piece::file(5, 10).with_fade(8, 8)]), [(0, 0), (4, 8)]);
    // Two in one piece: the short one is kept and the other gets the rest;
    // two that take more than half get half each.
    let two = |after: u32, before: u32| {
        let middle = Piece::file(5, 10).with_fade(0, after);
        fades_of(&[Piece::file(0, 10), middle, Piece::file(2, 10).with_fade(before, 0)])
    };
    assert_eq!(two(3, 9), [(0, 0), (0, 3), (7, 0)]);
    assert_eq!(two(9, 3), [(0, 0), (0, 7), (3, 0)]);
    assert_eq!(two(9, 8), [(0, 0), (0, 5), (5, 0)]);
    assert_eq!(two(4, 6), [(0, 0), (0, 4), (6, 0)]);
    // A level fade reads nothing extra.
    let level = Piece::file(10, 10).with_gain(0.5).with_fade(8, 8);
    assert_eq!(fades_of(&[Piece::file(0, 10), level]), [(0, 0), (8, 8)]);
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
