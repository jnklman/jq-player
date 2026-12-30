//! Loops, vamps and the ways out of them, the silence between passes, seeking within them.

use super::*;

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
fn an_exit_taken_back_lets_the_loop_go_on_while_playback_is_in_it() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [vamp(2, 5), vamp(6, 8)].into();
    p.marks = [4].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 4), [0, 1, 2, 3]);
    for exit in [LoopExit::AtLoopEnd, LoopExit::AtNextMark { crossfade_frames: 0 }] {
        ctl.exit_loop(id, exit, true, true).unwrap();
        ctl.hold_loops(id, 0).unwrap();
        assert_eq!(played_frames(&mut mix, 6), [4, 2, 3, 4, 2, 3]);
    }
    // Only one that is still to be left: the first stays released, the second holds.
    ctl.exit_loop(id, LoopExit::AtLoopEnd, true, false).unwrap();
    ctl.hold_loops(id, 1).unwrap();
    assert_eq!(played_frames(&mut mix, 7), [4, 5, 6, 7, 6, 7, 6]);
    // Too late for the first, and nothing happens where nothing was released.
    ctl.hold_loops(id, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 3), [7, 6, 7]);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 3), [8, 9, 0]);
}

#[test]
fn a_counted_loop_left_early_holds_for_the_passes_it_had_left() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(6));
    p.loops = [LoopRegion { start: 1, end: 3, repeats: Some(2), delay: 0 }].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 2), [0, 1]);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    ctl.hold_loops(id, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 5), [2, 1, 2, 1, 2]);
    ctl.hold_loops(id, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 4), [3, 4, 5, 0]);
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

/// A voice started in the silence after a pass is silent for the rest of it, then plays the next one, as the one whose
/// place it takes.
#[test]
fn a_voice_can_start_in_the_gap() {
    for crossfade in [0, 2] {
        let whole = |start: usize, pass: u32, gap: usize, repeats: u32| {
            let mut p = VoiceParams::new(ramp_buffer(12));
            p.loops = [delayed(2, 6, Some(repeats), 5)].into();
            (p.start, p.pass, p.gap, p.loop_crossfade_frames) = (start, pass, gap, crossfade);
            let (mut ctl, mix) = setup(2);
            let id = ctl.play(p).unwrap();
            (ctl, mix, id)
        };
        let (_first, mut played, _) = whole(0, 1, 0, 3);
        // Six frames, two of the silence, in which the pass's end is over.
        left(&mut played, 8);
        let (mut ctl, mut taken_over, id) = whole(2, 1, 3, 3);
        let frames = left(&mut played, 40);
        assert_eq!(frames[..3], [0.0; 3]);
        assert_eq!(left(&mut taken_over, 40), frames, "{crossfade}");
        assert_eq!(finished(&mut ctl), [id]);
    }
    // Left in it, it plays on past the loop; and a gap where there is none, or no loop, is none.
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(8));
    (p.loops, p.start, p.gap) = ([delayed(2, 5, None, 9)].into(), 3, 7);
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 2), [0, 0]);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    assert_eq!(played_frames(&mut mix, 4), [5, 6, 7, 0]);
    for region in [vec![], vec![delayed(2, 5, None, 0)], vec![delayed(4, 6, None, 9)]] {
        let (mut ctl, mut mix) = setup(2);
        let mut p = VoiceParams::new(ramp_buffer(8));
        (p.loops, p.start, p.gap) = (region.into(), 3, 7);
        ctl.play(p).unwrap();
        assert_eq!(played_frames(&mut mix, 2), [3, 4]);
    }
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
fn a_seek_back_before_a_counted_loop_counts_it_from_the_start() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(10));
    p.loops = [delayed(2, 5, Some(2), 0)].into();
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 7), [0, 1, 2, 3, 4, 2, 3]);
    ctl.seek_rearming(id, 0, 0).unwrap();
    assert_eq!(played_frames(&mut mix, 13), [0, 1, 2, 3, 4, 2, 3, 4, 2, 3, 4, 5, 6]);
}

/// The most a level changes from one frame to the next.
fn largest_step(levels: &[f32]) -> f32 {
    levels.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max)
}

#[test]
fn a_loop_of_the_whole_file_has_no_dip_where_it_wraps() {
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.loops = [vamp(0, 100)].into();
    p.loop_crossfade_frames = 8;
    for rate in [1.0, 1.25] {
        let (mut ctl, mut mix) = setup(2);
        (p.rate, p.pitch) = (rate, rate);
        ctl.play(p.clone()).unwrap();
        let out = left(&mut mix, 400);
        assert!(out[40..].iter().all(|x| (x - 0.5).abs() < 1e-3), "{out:?}");
    }
}

#[test]
fn a_jump_to_the_end_blends_out() {
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.loops = [vamp(10, 100)].into();
    p.marks = [41].into();
    p.end_blend_frames = 10;
    let exits = [
        ("exit", Some(LoopExit::Immediate { crossfade_frames: 50 })),
        ("mark", Some(LoopExit::AtNextMark { crossfade_frames: 5 })),
        ("seek", None),
    ];
    for (kind, exit) in exits {
        let (mut ctl, mut mix) = setup(2);
        let id = ctl.play(p.clone()).unwrap();
        let mut out = left(&mut mix, 40);
        match exit {
            Some(exit) => ctl.exit_loop(id, exit, false, false),
            None => ctl.seek(id, 100, 20),
        }
        .unwrap();
        out.extend(left(&mut mix, 9));
        assert!(!notifications(&mut ctl).contains('F'));
        out.extend(left(&mut mix, 4));
        assert_eq!((notifications(&mut ctl), out[52]), ("F".into(), 0.0), "{kind}: {out:?}");
        assert!(largest_step(&out) < 0.06, "{kind}: {out:?}");
    }
}

#[test]
fn a_loop_left_within_the_blend_at_the_end_blends_out_from_there() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.loops = [vamp(0, 100)].into();
    p.end_blend_frames = 20;
    let id = ctl.play(p).unwrap();
    let mut out = left(&mut mix, 90);
    ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
    out.extend(left(&mut mix, 12));
    assert!(largest_step(&out) < 0.06, "{out:?}");
}

/// Right before the end there is hardly a frame left to blend with: what is heard goes on with the loop's next pass, or
/// what follows it, for as long as the blend takes.
#[test]
fn whatever_is_done_right_before_the_end_blends_in_full() {
    let exit = |exit| move |ctl: &mut Controller, id| ctl.exit_loop(id, exit, false, false).unwrap();
    let seek = |to| move |ctl: &mut Controller, id| ctl.seek(id, to, 20).unwrap();
    type Act = Box<dyn Fn(&mut Controller, VoiceId)>;
    let acts: [(&str, Act, bool); 5] = [
        ("exit", Box::new(exit(LoopExit::Immediate { crossfade_frames: 20 })), true),
        ("exit at the end", Box::new(exit(LoopExit::AtLoopEnd)), true),
        ("exit at a mark", Box::new(exit(LoopExit::AtNextMark { crossfade_frames: 20 })), true),
        ("seek to the end", Box::new(seek(100)), true),
        ("seek back", Box::new(seek(30)), false),
    ];
    // The file ends with the loop, soon after it, or long after it; the mark is the third frame before the end.
    for (kind, act, ends) in &acts {
        let cases = [(100, 0), (104, 0), (200, 0), (200, 30)];
        for (frames, delay, played) in
            cases.into_iter().flat_map(|(frames, delay)| (94..=99).map(move |played| (frames, delay, played)))
        {
            let mut p = VoiceParams::new(constant_buffer(frames, 0.5));
            p.end = Some(100);
            p.loops = [delayed(10, 100, None, delay)].into();
            p.marks = [97].into();
            (p.loop_crossfade_frames, p.end_blend_frames) = (10, 20);
            let (mut ctl, mut mix) = setup(2);
            let id = ctl.play(p).unwrap();
            let mut out = left(&mut mix, played);
            act(&mut ctl, id);
            out.extend(left(&mut mix, 30));
            let what = format!("{kind}, {frames} frames, after {played}: {:?}", &out[90..]);
            // (Into a gap the pass fades out by itself as well.)
            let step = if delay == 0 { 0.051 } else { 0.076 };
            assert!(largest_step(&out) < step, "{what}");
            assert_eq!(notifications(&mut ctl).contains('F'), *ends, "{what}");
        }
    }
}

/// To the frame: what fades out is what the loop would have played.
#[test]
fn a_seek_right_before_the_end_of_a_loop_fades_out_its_next_pass() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(ramp_buffer(100));
    p.loops = [vamp(20, 100)].into();
    let id = ctl.play(p).unwrap();
    left(&mut mix, 98);
    ctl.seek(id, 50, 10).unwrap();
    let out = left(&mut mix, 12);
    let before = [98, 99, 20, 21, 22, 23, 24, 25, 26, 27, 0, 0];
    for (i, sample) in out.iter().enumerate() {
        let w = 1.0 - i.min(10) as f32 / 10.0;
        let wanted = (before[i] as f32 * w + (50 + i) as f32 * (1.0 - w)) / 1000.0;
        assert!(close(*sample, wanted), "{i}: {sample}, not {wanted}");
    }
}

/// In the gap after a loop: a seek there from the last frames of the file, and an exit near the voice's end.
#[test]
fn jumps_around_a_gap_near_the_end_do_not_click() {
    // The last frames of the file, then back to right before the gap, while that jump still fades.
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(200, 0.5));
    p.loops = [delayed(0, 100, None, 60)].into();
    (p.loop_crossfade_frames, p.start) = (20, 150);
    let id = ctl.play(p).unwrap();
    let mut out = left(&mut mix, 45);
    ctl.seek_rearming(id, 95, 40).unwrap();
    out.extend(left(&mut mix, 60));
    assert!(largest_step(&out) < 0.04, "{out:?}");

    // Left in the gap at another rate, where the pass's end has faded for a while: the blend at the end begins there.
    let (mut ctl, mut mix) = setup_hz(0);
    let hz = |frames: usize| Arc::new(AudioBuffer::from_interleaved_stereo(HZ, vec![0.5; frames * 2]));
    let mut p = VoiceParams::new(hz(6000));
    p.loops = [delayed(0, 5608, None, 700)].into();
    (p.start, p.rate, p.pitch) = (5000, 0.93, 0.93);
    (p.loop_crossfade_frames, p.end_blend_frames) = (240, 480);
    let id = ctl.play(p).unwrap();
    let mut out = left(&mut mix, 760);
    ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 2400 }, false, false).unwrap();
    out.extend(left(&mut mix, 1000));
    assert!(largest_step(&out[100..]) < 0.01, "{}", largest_step(&out[100..]));
}

/// Left in its gap while the crossfade of a seek still sounds, a loop goes on from the pass end that fades there at the
/// level it is heard at beside that crossfade.
#[test]
fn a_loop_left_in_its_gap_within_a_crossfade_does_not_click() {
    let play = |buffer, waits: usize| {
        let (mut ctl, mut mix) = setup(2);
        let mut p = VoiceParams::new(buffer);
        p.loops = [delayed(0, 100, None, 60)].into();
        p.loop_crossfade_frames = 20;
        let id = ctl.play(p).unwrap();
        let mut out = left(&mut mix, 50);
        // Ten frames later the gap begins.
        ctl.seek(id, 90, 40).unwrap();
        out.extend(left(&mut mix, 10 + waits));
        ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
        out.extend(left(&mut mix, 60));
        out
    };
    for waits in 1..=19 {
        let out = play(constant_buffer(300, 0.5), waits);
        assert!(largest_step(&out) < 0.03, "after {waits}: {out:?}");
        // On from where the pass's end was, without a frame left out or repeated.
        let out = play(ramp_buffer(300), waits);
        assert!(close(out[109 + waits], (149 + waits) as f32 / 1000.0), "after {waits}: {out:?}");
    }
}

/// Out of a gap to right before the loop's end, so that the next gap begins while the pass end before it still fades.
#[test]
fn a_seek_from_a_gap_to_right_before_the_next_cuts_nothing_off() {
    for to in 90..=99 {
        let (mut ctl, mut mix) = setup(2);
        let mut p = VoiceParams::new(constant_buffer(300, 0.5));
        p.loops = [delayed(0, 100, None, 60)].into();
        p.loop_crossfade_frames = 20;
        let id = ctl.play(p).unwrap();
        let mut out = left(&mut mix, 103);
        // (Several times, so that several fade at once.)
        for _ in 0..3 {
            ctl.seek_rearming(id, to, 40).unwrap();
            out.extend(left(&mut mix, 102 - to));
        }
        out.extend(left(&mut mix, 60));
        assert!(largest_step(&out) < 0.04, "to {to}: {out:?}");
    }
}

/// What a jump crossfades from goes on fading when another one, of a loop or by hand, comes before that is done.
#[test]
fn a_jump_within_the_crossfade_of_another_does_not_cut_it_off() {
    // 0.8 up to frame 200, then 0.2.
    let samples = (0..400).flat_map(|i| [if i < 200 { 0.8 } else { 0.2 }; 2]).collect();
    let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples));
    for by_hand in [false, true] {
        let (mut ctl, mut mix) = setup(2);
        let mut p = VoiceParams::new(buffer.clone());
        p.loops = [vamp(250, 350)].into();
        p.loop_crossfade_frames = 5;
        let id = ctl.play(p).unwrap();
        let mut out = left(&mut mix, 50);
        ctl.seek(id, 330, 100).unwrap();
        out.extend(left(&mut mix, 20));
        if by_hand {
            ctl.seek(id, 260, 10).unwrap();
        }
        out.extend(left(&mut mix, 100));
        assert!(largest_step(&out) < 0.01, "{by_hand}: {out:?}");
        assert!(close(out[100], 0.5), "halfway: {out:?}");
        assert!(close(out[169], 0.2), "{out:?}");
    }
}

#[test]
fn a_jump_while_a_pass_comes_in_goes_on_from_its_level() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams::new(constant_buffer(100, 0.5));
    p.loops = [delayed(10, 30, None, 20)].into();
    p.loop_crossfade_frames = 10;
    let id = ctl.play(p).unwrap();
    let mut out = left(&mut mix, 53);
    ctl.seek(id, 50, 10).unwrap();
    out.extend(left(&mut mix, 20));
    assert!(largest_step(&out) < 0.06 && close(out[70], 0.5), "{out:?}");
}

/// A fade-in longer than its loop goes on through the passes, with every kind of jump back, and behind the loop.
#[test]
fn a_fade_in_goes_on_through_the_passes_of_a_loop() {
    for (crossfade, delay) in [(0, 0), (10, 0), (10, -20)] {
        let (mut ctl, mut mix) = setup(2);
        let mut p = VoiceParams::new(constant_buffer(600, 0.5));
        p.fade_in_frames = 400;
        p.loops = [LoopRegion { delay, ..vamp(50, 100) }].into();
        p.loop_crossfade_frames = crossfade;
        let id = ctl.play(p).unwrap();
        let mut out = left(&mut mix, 160);
        ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap();
        out.extend(left(&mut mix, 300));
        // (Under an overlap two passes are heard at once.)
        let single = |i: &usize| delay == 0 || *i < 80;
        for i in (0..460).filter(single) {
            let wanted = 0.5 * (i as f32 / 400.0).min(1.0);
            assert!((out[i] - wanted).abs() < 0.003, "{crossfade} {delay} at {i}: {}, not {wanted}", out[i]);
        }
        assert!(close(out[455], 0.5), "{crossfade} {delay}: {}", out[455]);
    }
}
