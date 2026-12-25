//! What a voice reports ahead of its end and when it leaves a loop.

use super::*;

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
