//! Triggers: which places are told, on which passes, and that the frame told is the one they are heard at.

use super::effects::Dice;
use super::*;

/// Of a trigger: which, on which pass, heard when.
type Told = (usize, u32, u64);

const LENGTHS: [usize; 6] = [1, 7, 64, 100, 256, 1000];

fn triggers(at: &[usize]) -> Vec<Trigger> {
    at.iter().copied().map(Trigger::new).collect()
}

fn on_passes(at: usize, passes: &[u32]) -> Trigger {
    Trigger { at, passes: Some(passes.into()) }
}

/// Reports after every callback, so that with callbacks of a frame each frame is known.
fn reporting() -> (Controller, Mixer) {
    engine(EngineConfig { report_rate_hz: RATE, ..EngineConfig::new(RATE, 2) })
}

fn told(ctl: &mut Controller) -> Vec<Told> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::TriggerAhead { index, pass, at, .. } => Some((index, pass, at)),
            _ => None,
        })
        .collect()
}

/// Something done to the voice at a frame of the output.
type Step<'a> = (usize, &'a dyn Fn(&mut Controller, VoiceId));

/// What a voice tells in `frames`, in callbacks of `length` but for where a step falls between two.
fn play(p: &VoiceParams, frames: usize, length: usize, steps: &[Step]) -> Vec<Told> {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(p.clone()).unwrap();
    let mut heard = Vec::new();
    let mut at = 0;
    while at < frames {
        steps.iter().filter(|(when, _)| *when == at).for_each(|(_, step)| step(&mut ctl, id));
        let next = steps.iter().map(|(when, _)| *when).filter(|when| *when > at).min().unwrap_or(frames);
        let run = length.min(next.min(frames) - at);
        mix.process(&mut vec![0.0; run * 2]);
        let lead = 2 * run as u64 + 10;
        for (index, pass, when) in told(&mut ctl) {
            assert!(when < at as u64 + lead, "{index} is told {when} at {at}, too early");
            heard.push((index, pass, when));
        }
        at += run;
    }
    heard
}

fn ramp(frames: usize, at: &[usize]) -> VoiceParams {
    VoiceParams { triggers: triggers(at), ..VoiceParams::new(ramp_buffer(frames)) }
}

/// The same at all lengths of a callback.
fn always(p: &VoiceParams, frames: usize, steps: &[Step], wanted: &[Told]) {
    for length in LENGTHS {
        assert_eq!(play(p, frames, length, steps), wanted, "callbacks of {length}");
    }
}

#[test]
fn a_trigger_is_told_with_the_frame_it_is_heard_at() {
    always(
        &ramp(900, &[0, 1, 300, 300, 899]),
        1000,
        &[],
        &[(0, 1, 0), (1, 1, 1), (2, 1, 300), (3, 1, 300), (4, 1, 899)],
    );
}

#[test]
fn it_is_told_two_callbacks_and_the_lead_ahead() {
    for length in LENGTHS {
        let (mut ctl, mut mix) = setup(2);
        ctl.play(ramp(5000, &[3000])).unwrap();
        let at = (0..5000 / length).find(|_| {
            mix.process(&mut vec![0.0; length * 2]);
            !told(&mut ctl).is_empty()
        });
        let begun = at.unwrap() * length;
        let ahead = 3000 - begun;
        assert!((length + 10..2 * length + 10).contains(&ahead) || ahead == length + 10, "{length}: {ahead}");
    }
}

#[test]
fn what_is_not_heard_is_not_told() {
    // Before the start, at the end and past it.
    let mut p = ramp(900, &[100, 199, 200, 600, 700]);
    (p.start, p.end) = (200, Some(600));
    always(&p, 1000, &[], &[(2, 1, 0)]);
}

#[test]
fn in_a_loop_each_pass_is_told() {
    // One before it, one on its start, one within, one on its end.
    let mut p = ramp(900, &[50, 100, 150, 200]);
    p.loops = [LoopRegion { repeats: Some(2), ..vamp(100, 200) }].into();
    let wanted = [
        (0, 1, 50),
        (1, 1, 100),
        (2, 1, 150),
        (1, 2, 200),
        (2, 2, 250),
        (1, 3, 300),
        (2, 3, 350),
        (3, 1, 400),
    ];
    always(&p, 900, &[], &wanted);
    p.loop_crossfade_frames = 20;
    always(&p, 900, &[], &wanted);
}

#[test]
fn only_the_passes_asked_for_are_told() {
    let mut p = ramp(900, &[]);
    p.loops = [vamp(100, 200)].into();
    // (In no loop the passes do not count.)
    p.triggers =
        [on_passes(50, &[7]), on_passes(120, &[2, 5]), on_passes(150, &[1, 3]), on_passes(300, &[2])].into();
    let release: Step = (550, &|ctl, id| ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap());
    let wanted = [(0, 1, 50), (2, 1, 150), (1, 2, 220), (2, 3, 350), (1, 5, 520), (3, 1, 700)];
    always(&p, 1000, &[release], &wanted);
}

#[test]
fn a_gap_puts_the_next_pass_off() {
    let mut p = ramp(900, &[100, 199, 200]);
    p.loops = [delayed(100, 200, Some(1), 30)].into();
    let wanted = [(0, 1, 100), (1, 1, 199), (0, 2, 230), (1, 2, 329), (2, 1, 330)];
    always(&p, 900, &[], &wanted);
    p.loop_crossfade_frames = 10;
    always(&p, 900, &[], &wanted);
    // Released in the gap, it goes on from the end.
    p.loop_crossfade_frames = 0;
    let release: Step = (215, &|ctl, id| ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap());
    let one = play(&p, 900, 1, &[release]);
    assert_eq!(one, [(0, 1, 100), (1, 1, 199), (2, 1, 215)]);
}

#[test]
fn where_passes_overlap_the_one_that_ends_counts() {
    let mut p = ramp(900, &[100, 110, 165, 170, 190, 200]);
    p.loops = [delayed(100, 200, Some(2), -40)].into();
    // The passes begin at 100, 160 and 220, and the last one ends at 320.
    let wanted = [
        (0, 1, 100),
        (1, 1, 110),
        (0, 2, 160),
        (2, 1, 165),
        // (Both at once: first the pass that ends.)
        (3, 1, 170),
        (1, 2, 170),
        (4, 1, 190),
        (0, 3, 220),
        (2, 2, 225),
        (3, 2, 230),
        (1, 3, 230),
        (4, 2, 250),
        (2, 3, 285),
        (3, 3, 290),
        (4, 3, 310),
        (5, 1, 320),
    ];
    // (More than eight in a callback of 1000.)
    always(&p, 3000, &[], &wanted);
    p.triggers = [on_passes(110, &[2]), on_passes(190, &[1, 3])].into();
    always(&p, 900, &[], &[(0, 2, 170), (1, 1, 190), (1, 3, 310)]);
}

/// Released once the next pass was told already: the rest of this one still comes, and once.
#[test]
fn a_loop_released_shortly_before_its_overlap_plays_on() {
    let mut p = ramp(900, &[165, 190, 210]);
    p.loops = [delayed(100, 200, None, -40)].into();
    let release: Step = (155, &|ctl, id| ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap());
    for length in [1, 7, 20] {
        let heard = play(&p, 900, length, &[release]);
        assert_eq!(heard, [(0, 1, 165), (1, 1, 190), (2, 1, 210)], "{length}");
    }
}

#[test]
fn a_vamp_left_at_once_or_at_a_mark_leaves_out_the_rest() {
    let mut p = ramp(900, &[130, 180, 200, 250]);
    p.loops = [vamp(100, 200)].into();
    p.marks = [160].into();
    let at_once: Step = (340, &|ctl, id| {
        ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 10 }, false, false).unwrap();
    });
    let at_mark: Step = (340, &|ctl, id| {
        ctl.exit_loop(id, LoopExit::AtNextMark { crossfade_frames: 10 }, false, false).unwrap();
    });
    let before = [(0, 1, 130), (1, 1, 180), (0, 2, 230), (1, 2, 280), (0, 3, 330)];
    // (What was told ahead stays told, so only callbacks that end before that.)
    for length in [1, 7] {
        let left = play(&p, 900, length, &[at_once]);
        assert_eq!(left, [&before[..], &[(2, 1, 340), (3, 1, 390)]].concat(), "{length}");
        let left = play(&p, 900, length, &[at_mark]);
        assert_eq!(left, [&before[..], &[(2, 1, 360), (3, 1, 410)]].concat(), "{length}");
    }
}

#[test]
fn a_loop_left_with_a_stop_tells_nothing_behind_it() {
    let mut p = ramp(900, &[150, 200, 205]);
    p.loops = [vamp(100, 200)].into();
    let stop: Step = (120, &|ctl, id| ctl.exit_loop(id, LoopExit::AtLoopEnd, false, true).unwrap());
    always(&p, 900, &[stop], &[(0, 1, 150)]);
}

/// The place behind the loop was told ahead when the release is taken back.
#[test]
fn loops_that_hold_again_tell_their_passes() {
    let mut p = ramp(900, &[110, 190, 200]);
    p.loops = [vamp(100, 200)].into();
    let steps: [Step; 3] = [
        (150, &|ctl, id| ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap()),
        (195, &|ctl, id| ctl.hold_loops(id, 0).unwrap()),
        (450, &|ctl, id| ctl.exit_loop(id, LoopExit::AtLoopEnd, false, false).unwrap()),
    ];
    let wanted = [
        (0, 1, 110),
        (1, 1, 190),
        (2, 1, 200),
        (0, 2, 210),
        (1, 2, 290),
        (0, 3, 310),
        (1, 3, 390),
        (0, 4, 410),
        (1, 4, 490),
        (2, 1, 500),
    ];
    for length in [1, 7, 20] {
        assert_eq!(play(&p, 900, length, &steps), wanted, "{length}");
    }
}

#[test]
fn a_seek_leaves_out_what_it_jumps_over_and_tells_again_what_it_goes_back_to() {
    let p = ramp(900, &[100, 200, 300, 400]);
    let steps: [Step; 2] =
        [(150, &|ctl, id| ctl.seek(id, 300, 10).unwrap()), (220, &|ctl, id| ctl.seek(id, 199, 0).unwrap())];
    let wanted = [(0, 1, 100), (2, 1, 150), (1, 1, 221), (2, 1, 321), (3, 1, 421)];
    for length in [1, 7, 20] {
        assert_eq!(play(&p, 900, length, &steps), wanted, "{length}");
    }
}

#[test]
fn what_was_told_ahead_counts_as_passed() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(ramp(900, &[105])).unwrap();
    left(&mut mix, 100);
    assert_eq!(told(&mut ctl), [(0, 1, 105)]);
    ctl.seek(id, 300, 0).unwrap();
    left(&mut mix, 100);
    assert_eq!(told(&mut ctl), []);
    // Back before it, it comes again.
    ctl.seek(id, 100, 0).unwrap();
    left(&mut mix, 100);
    assert_eq!(told(&mut ctl), [(0, 1, 205)]);
}

#[test]
fn a_paused_voice_tells_nothing() {
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(ramp(900, &[104, 200])).unwrap();
    left(&mut mix, 40);
    ctl.pause(id).unwrap();
    left(&mut mix, 100);
    left(&mut mix, 1000);
    assert_eq!(told(&mut ctl), []);
    ctl.resume(id).unwrap();
    left(&mut mix, 100);
    // (It stood at 50.)
    assert_eq!(told(&mut ctl), [(0, 1, 1194), (1, 1, 1290)]);
    // One in the blend of the pause comes with the resume.
    let (mut ctl, mut mix) = setup(2);
    let id = ctl.play(ramp(900, &[55])).unwrap();
    left(&mut mix, 10);
    left(&mut mix, 5);
    left(&mut mix, 5);
    ctl.seek(id, 50, 0).unwrap();
    ctl.pause(id).unwrap();
    left(&mut mix, 100);
    assert_eq!(told(&mut ctl), []);
    ctl.resume(id).unwrap();
    left(&mut mix, 10);
    assert_eq!(told(&mut ctl).len(), 1);
}

#[test]
fn a_voice_on_its_way_to_a_stop_tells_nothing_more() {
    let second = Duration::from_secs(1);
    let p = ramp(900, &[50, 300, 600]);
    let fade: Step = (100, &|ctl, id| ctl.fade_out(id, second, Curve::LINEAR).unwrap());
    let stop: Step = (100, &|ctl, id| ctl.stop(id).unwrap());
    for length in [1, 7, 64] {
        assert_eq!(play(&p, 1000, length, &[fade]), [(0, 1, 50)]);
        assert_eq!(play(&p, 1000, length, &[stop]), [(0, 1, 50)]);
        // One that is ended where it is goes on with those still to come.
        let frozen: Step = (400, &|ctl, id| ctl.freeze(id, Held::Gain).unwrap());
        assert_eq!(play(&p, 1000, length, &[fade, frozen]), [(0, 1, 50), (2, 1, 600)]);
    }
}

#[test]
fn a_small_shift_neither_repeats_nor_loses_one() {
    let p = ramp(900, &[200, 330, 420]);
    let back: Step = (210, &|ctl, id| ctl.shift(id, -50, Duration::from_millis(5)).unwrap());
    let on: Step = (350, &|ctl, id| ctl.shift(id, 40, Duration::from_millis(5)).unwrap());
    for length in [1, 7, 20] {
        // 300 is heard at 350, so 330 is jumped over: late, but told.
        let heard = play(&p, 900, length, &[back, on]);
        assert_eq!(heard, [(0, 1, 200), (1, 1, 350), (2, 1, 430)], "{length}");
    }
}

#[test]
fn more_than_eight_at_once_are_told_one_callback_after_the_other() {
    let (mut ctl, mut mix) = setup(2);
    ctl.play(ramp(40, &[5; 30])).unwrap();
    let mut counts = Vec::new();
    for _ in 0..5 {
        left(&mut mix, 100);
        let events: Vec<Event> = ctl.poll_events().collect();
        let of = events.iter().filter(|e| matches!(e, Event::TriggerAhead { at: 5, .. })).count();
        let over = events.iter().any(|e| matches!(e, Event::Finished { .. }));
        counts.push((of, over));
    }
    // It is not gone before all are told.
    assert_eq!(counts, [(8, false), (8, false), (8, false), (6, true), (0, false)]);
}

#[test]
fn a_full_queue_loses_none() {
    let (mut ctl, mut mix) = engine(EngineConfig { max_voices: 1, ..EngineConfig::new(RATE, 2) });
    ctl.play(ramp(20_000, &[30, 31, 32])).unwrap();
    for _ in 0..5 {
        while ctl.room() > 0 {
            ctl.play(sent(0.0, Sends::NONE)).unwrap();
        }
        mix.process(&mut [0.0; 2]);
    }
    for _ in 0..5 {
        left(&mut mix, 10);
    }
    assert_eq!(told(&mut ctl), []);
    left(&mut mix, 10);
    assert_eq!(told(&mut ctl), [(0, 1, 30), (1, 1, 31), (2, 1, 32)]);
}

#[test]
fn unsorted_triggers_are_refused() {
    let (mut ctl, _mix) = setup(2);
    assert!(matches!(ctl.play(ramp(900, &[2, 1])), Err(EngineError::InvalidRegion(_))));
}

/// When a voice comes to a place in the file, without triggers or loops, by what it says itself; from where it starts, as
/// a stretcher takes a while.
struct Places(Vec<(f64, f64)>);

impl Places {
    /// Of `frames`, in callbacks of `length`, between which it runs on evenly.
    fn of(p: &VoiceParams, frames: usize, length: usize, steps: &[Step]) -> Self {
        let rate = p.buffer.sample_rate();
        let (mut ctl, mut mix) =
            engine(EngineConfig { report_rate_hz: rate, prime_ratio: 16, ..EngineConfig::new(rate, 2) });
        let id = ctl.play(VoiceParams { loops: [].into(), triggers: Vec::new(), ..p.clone() }).unwrap();
        let (mut places, mut started) = (Vec::new(), 0);
        for begun in (0..frames).step_by(length) {
            steps.iter().filter(|(when, _)| *when == begun).for_each(|(_, step)| step(&mut ctl, id));
            mix.process(&mut vec![0.0; length * 2]);
            for event in ctl.poll_events() {
                match event {
                    Event::Position { at, frame, .. } => places.push((at as f64, frame as f64)),
                    Event::Started(_) => {
                        started = begun;
                        places = vec![(begun as f64, p.start as f64)];
                    }
                    _ => {}
                }
            }
        }
        Self(places.into_iter().map(|(at, frame)| (at - started as f64, frame)).collect())
    }

    fn come_to(&self, place: usize) -> u64 {
        let place = place as f64;
        let i = self.0.iter().position(|(_, frame)| *frame >= place).unwrap();
        let (to, there) = self.0[i];
        let Some((from, before)) = i.checked_sub(1).map(|i| self.0[i]).filter(|(from, _)| to - from > 1.0)
        else {
            return to as u64;
        };
        (from + (to - from) * (place - before) / (there - before)).ceil() as u64
    }
}

/// A loop of three passes, and where its triggers come on the way of a voice that has none, with their passes.
fn looped(buffer: Arc<AudioBuffer>, at: [usize; 4]) -> (VoiceParams, Vec<(usize, u32, usize)>) {
    let mut p = VoiceParams::new(buffer);
    let [before, start, within, end] = at;
    p.triggers = triggers(&at);
    p.loops = [LoopRegion { repeats: Some(2), ..vamp(start, end) }].into();
    let length = end - start;
    let mut wanted = vec![(0, 1, before)];
    for pass in 0..3 {
        wanted.push((1, pass as u32 + 1, start + pass * length));
        wanted.push((2, pass as u32 + 1, within + pass * length));
    }
    wanted.push((3, 1, end + 2 * length));
    (p, wanted)
}

#[test]
fn at_any_rate_the_frame_is_the_first_at_or_past_the_place() {
    let buffer = || constant_buffer(6000, 0.5);
    let faster: Step = (300, &|ctl, id| {
        ctl.speed_to(id, 1.7, 1.7, Duration::from_millis(400), Curve::S).unwrap();
    });
    let corrected: Step =
        (500, &|ctl, id| ctl.set_correction(id, 0.0015, Duration::from_millis(100)).unwrap());
    for rate in [0.25, 0.5, 0.93, 1.0, 1.1, 1.5, 4.0] {
        for steps in [&[][..], &[faster], &[corrected], &[faster, corrected]] {
            let (mut p, wanted) = looped(buffer(), [80, 201, 333, 455]);
            (p.rate, p.pitch) = (rate, rate);
            let places = Places::of(&p, 4500, 1, steps);
            for length in [1, 10, 20, 50, 100] {
                let heard = play(&p, 4000, length, steps);
                assert_eq!(heard.len(), wanted.len(), "{rate}, {length}: {heard:?}");
                for ((index, pass, at), (of, on, place)) in heard.iter().zip(&wanted) {
                    let there = places.come_to(*place);
                    // (Told ahead of a move of the rate that only began then.)
                    let known = steps.iter().all(|(when, _)| there < *when as u64)
                        || steps.iter().all(|(when, _)| there > (when + 2 * length + 10) as u64);
                    let off = at.abs_diff(there);
                    assert!((index, pass) == (of, on), "{rate}, {length}: {heard:?}");
                    assert!(off == 0 || !known && off < 90, "{rate}, {length}: {index} {at}, not {there}");
                }
            }
        }
    }
}

/// In a stretched voice, however far its head is ahead: also from the way over to the stretcher on.
#[test]
fn a_stretched_voice_tells_where_it_is_heard() {
    let slower: Step =
        (20_480, &|ctl, id| ctl.speed_to(id, 0.8, 1.1, Duration::ZERO, Curve::LINEAR).unwrap());
    let place = |frames: usize| [4000, 15_000, 21_000, 24_000 + frames];
    for (rate, pitch, steps) in
        [(0.8, 1.0, &[][..]), (1.25, 1.0, &[]), (1.0, 1.2, &[]), (1.0, 1.0, &[slower])]
    {
        let (mut p, wanted) = looped(sine_buffer(300.0, 4.0), place(0));
        (p.rate, p.pitch) = (rate, pitch);
        // (What is reported at the ends of long callbacks does not say when within one the rate changes.)
        let lengths: &[usize] = if steps.is_empty() { &[64, 256, 1024, 4096, 10_240] } else { &[64, 256] };
        for &length in lengths {
            let places = Places::of(&p, 80_000, length, steps);
            let (mut ctl, mut mix) = setup_hz(1);
            let id = ctl.play(p.clone()).unwrap();
            let (mut heard, mut started) = (Vec::new(), None);
            for callback in 0..80_000 / length {
                steps
                    .iter()
                    .filter(|(when, _)| *when == callback * length)
                    .for_each(|(_, step)| step(&mut ctl, id));
                mix.process(&mut vec![0.0; length * 2]);
                let begun = (callback * length) as u64;
                for event in ctl.poll_events() {
                    started = started.or(matches!(event, Event::Started(_)).then_some(begun));
                    let Event::TriggerAhead { index, pass, at, .. } = event else { continue };
                    assert!(at < begun + 2 * length as u64 + 480, "{length}: {at} at {begun}");
                    // In time for the callback after the next (the first ones come at once).
                    assert!(callback == 0 || at + 1 >= begun + length as u64, "{length}: {at} at {begun}");
                    heard.push((index, pass, at));
                }
            }
            assert_eq!(heard.len(), wanted.len(), "{rate} {pitch}, {length}: {heard:?}");
            for ((index, pass, at), (of, on, place)) in heard.iter().zip(&wanted) {
                let there = started.unwrap() + places.come_to(*place);
                assert!(
                    (index, pass) == (of, on) && at.abs_diff(there) <= 3,
                    "{rate} {pitch}, {length}: {index} on {pass} {at}, not {there}"
                );
            }
        }
    }
}

/// A seek in a stretched voice is heard later: what still plays of the old place is told, and nothing behind it.
#[test]
fn a_stretched_voice_tells_what_is_still_heard_before_a_seek() {
    let (mut ctl, mut mix) = setup_hz(1);
    let mut p = VoiceParams::new(sine_buffer(300.0, 4.0));
    (p.pitch, p.triggers) = (1.1, triggers(&[20_000, 23_000, 40_000, 101_000]));
    let id = ctl.play(p).unwrap();
    for _ in 0..70 {
        left(&mut mix, 256);
    }
    // 17920 is heard, and about 24000 read.
    let mut started = None;
    for event in ctl.poll_events() {
        match event {
            // (For the stretcher's sake it starts some callbacks late.)
            Event::Position { at, frame, .. } => started = Some(at - frame as u64),
            Event::TriggerAhead { .. } => panic!("too early"),
            _ => {}
        }
    }
    let started = started.unwrap();
    ctl.seek(id, 100_000, 240).unwrap();
    left(&mut mix, 256);
    assert_eq!(told(&mut ctl), []);
    let mut heard = Vec::new();
    for _ in 0..100 {
        left(&mut mix, 256);
        heard.extend(told(&mut ctl));
    }
    let which: Vec<usize> = heard.iter().map(|(index, ..)| *index).collect();
    assert_eq!(which, [0, 1, 3], "{heard:?}");
    assert!(heard[0].2.abs_diff(started + 20_000) < 4 && heard[1].2.abs_diff(started + 23_000) < 4);
    // While nothing is heard it is there at once.
    ctl.pause(id).unwrap();
    left(&mut mix, 960);
    ctl.seek(id, 19_000, 240).unwrap();
    left(&mut mix, 4096);
    left(&mut mix, 4096);
    told(&mut ctl);
    ctl.resume(id).unwrap();
    let begun = 256 * 171 + 960 + 2 * 4096;
    left(&mut mix, 2048);
    let heard = told(&mut ctl);
    assert!(heard.len() == 2 && heard[0].2.abs_diff(begun + 1000) < 4, "{heard:?}, from {begun}");
}

/// As a computer that takes over, or an oops: a second voice begins where the first is and has told what that has.
#[test]
fn another_voice_goes_on_where_one_has_got_to() {
    let mut p = ramp(3000, &[100, 105, 150, 190, 200, 210, 260]);
    for (delay, crossfade) in [(0, 0), (30, 0), (-40, 0)] {
        p.loops = [delayed(100, 200, Some(3), delay)].into();
        p.loop_crossfade_frames = crossfade;
        let whole = play(&p, 900, 10, &[]);
        for taken in (10..600).step_by(10) {
            let (mut ctl, mut mix) = reporting();
            ctl.play(p.clone()).unwrap();
            let mut heard = Vec::new();
            let mut place = None;
            for _ in 0..taken / 10 {
                left(&mut mix, 10);
                for event in ctl.poll_events() {
                    match event {
                        Event::TriggerAhead { index, pass, at, .. } => heard.push((index, pass, at)),
                        Event::Position { frame, pass, gap, triggers, .. } => {
                            place = Some((frame, pass, gap, triggers));
                        }
                        _ => {}
                    }
                }
            }
            let (frame, pass, gap, from) = place.unwrap();
            let (given, pass) = (pass, pass.map_or(1, |pass| pass.pass));
            // (At its end the jump back or the silence is still to come.)
            let ends = frame == 200 && pass < 4 && given.is_some();
            let gap = gap.unwrap_or(if ends && delay > 0 { 30 } else { 0 });
            let (frame, pass) = match gap {
                0 if ends => (100, pass + 1),
                0 => (frame, pass),
                _ => (199, pass),
            };
            let on = VoiceParams {
                start: frame,
                pass,
                gap,
                loops: [delayed(100, 200, Some(4 - pass), delay)].into(),
                triggers_from: from,
                ..p.clone()
            };
            assert!(from.is_some());
            let rest = play(&on, 900 - taken, 10, &[]);
            heard.extend(rest.into_iter().map(|(index, pass, at)| (index, pass, at + taken as u64)));
            // (The pass before does not go on under the one it begins in.)
            let in_overlap =
                |at: u64| delay < 0 && [160, 220, 280].iter().any(|from| (*from..from + 40).contains(&at));
            let lost = whole.iter().filter(|told| !heard.contains(told)).count();
            assert!(lost == 0 || in_overlap(taken as u64), "{delay}, at {taken}: {heard:?}, not {whole:?}");
            assert_eq!(heard.len() + lost, whole.len(), "{delay}, at {taken}: {heard:?}");
        }
    }
}

/// What is told says itself how far that is, and when: the same as the next report does.
#[test]
fn each_is_told_with_where_the_telling_has_got_to() {
    let mut p = ramp(900, &[100, 105, 150, 190, 200, 210, 260]);
    p.loops = [delayed(100, 200, Some(3), -40)].into();
    let (mut ctl, mut mix) = reporting();
    let id = ctl.play(p).unwrap();
    let mut count = 0;
    for callback in 0..90 {
        if callback == 40 {
            ctl.seek(id, 95, 20).unwrap();
        }
        left(&mut mix, 10);
        let mut last = None;
        for event in ctl.poll_events() {
            match event {
                Event::TriggerAhead { given_out, told, .. } => {
                    last = Some((given_out, Some(told)));
                    count += 1;
                }
                Event::Position { at, triggers, .. } => {
                    assert!(last.is_none_or(|last| last == (at, triggers)), "{last:?}, not {triggers:?}");
                }
                _ => {}
            }
        }
    }
    assert!(count > 15, "{count}");
}

#[test]
fn a_nonsense_cursor_does_no_harm() {
    let mut dice = Dice(5);
    for _ in 0..500 {
        let mut p = ramp(300, &[10, 150, 250]);
        p.loops = [LoopRegion { repeats: Some(1), ..vamp(100, 200) }].into();
        let mut any = || [0, 1, 2, 3, usize::MAX][dice.roll(5) as usize];
        p.triggers_from = Some(TriggerCursor { part: any(), pass: any() as u32, next: any(), before: any() });
        play(&p, 500, 64, &[]);
    }
}

/// What a cue started by a trigger does: a click begins on the very frame of the place it belongs to.
#[test]
fn a_voice_started_by_a_trigger_begins_on_its_frame() {
    for length in [16, 64, 100, 256, 1024, 4096] {
        // The music clicks where its triggers are, in a loop.
        let marks = [9000, 12_345, 20_001];
        let mut samples = vec![0.0; 60_000 * 2];
        marks.iter().for_each(|at| samples[at * 2] = 1.0);
        let music = Arc::new(AudioBuffer::from_interleaved_stereo(HZ, samples));
        let click = Arc::new(AudioBuffer::from_interleaved_stereo(HZ, vec![0.0, 1.0]));
        let (mut ctl, mut mix) = setup_hz(0);
        let mut p = VoiceParams::new(music);
        p.triggers = triggers(&marks);
        p.loops = [LoopRegion { repeats: Some(3), ..vamp(10_000, 21_000) }].into();
        ctl.play(p).unwrap();
        let (mut clicks, mut own) = (Vec::new(), Vec::new());
        for callback in 0..80_000 / length {
            let mut out = vec![0.0; length * 2];
            mix.process(&mut out);
            for (i, frame) in out.chunks(2).enumerate() {
                clicks.extend((frame[0] > 0.5).then_some(callback * length + i));
                own.extend((frame[1] > 0.5).then_some(callback * length + i));
            }
            for (_, _, at) in told(&mut ctl) {
                ctl.play(VoiceParams { begin_at: Some(at), ..VoiceParams::new(click.clone()) }).unwrap();
            }
        }
        assert_eq!(clicks, own, "{length}");
        assert_eq!(clicks.len(), 9, "{length}");
    }
}
