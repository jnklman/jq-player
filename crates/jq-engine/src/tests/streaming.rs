//! Buffers still being read from a file: waiting for them, gaps, and what a reader is asked to keep.

use super::*;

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
