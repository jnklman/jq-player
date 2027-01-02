//! Voices of all kinds (short and long, looped, arranged, streamed, live, at any rate) while whatever can be done to them is
//! done in any order, in callbacks of any length: what must hold whatever happens.

use super::effects::Dice;
use super::*;

/// Voices at a time, each on a pair of channels of its own.
const VOICES: usize = 8;
/// What every sound is, so that whatever is heard but this is the engine's.
const LEVEL: f32 = 0.5;
/// The most the level may change from one frame to the next: the shortest blend is 5 ms, and a few may meet.
const STEP: f32 = 0.02;

/// Loops and what is played are at least so long where clicks count: within a blend another one has no room.
const LONG: usize = 3000;

fn frames(dice: &mut Dice) -> usize {
    match dice.roll(6) {
        0 => dice.roll(4) as usize,
        1 => dice.roll(600) as usize,
        _ => 600 + dice.roll(30_000) as usize,
    }
}

fn buffer(dice: &mut Dice, least: usize) -> Arc<AudioBuffer> {
    let frames = frames(dice).max(2 * least);
    let memory = |frames: usize| Arc::new(AudioBuffer::from_interleaved_stereo(HZ, vec![LEVEL; frames * 2]));
    match dice.roll(5) {
        0 => {
            let data = Arc::new(stream::StreamData::with_chunk_frames(frames, 1024));
            for chunk in 0..data.chunk_count() {
                data.store(chunk, vec![LEVEL; 2048]);
            }
            Arc::new(AudioBuffer::streamed(HZ, data))
        }
        1 => {
            let file = memory(frames);
            let pieces: Vec<Piece> = (0..dice.roll(5))
                .map(|_| {
                    let from = dice.roll(frames as u32 + 1) as usize;
                    if dice.roll(3) == 0 {
                        return Piece::backwards(from, dice.roll(from as u32 + 2) as usize);
                    }
                    Piece::file(from, dice.roll((frames - from) as u32 + 1) as usize)
                })
                .collect();
            Arc::new(AudioBuffer::arranged(file, &pieces))
        }
        _ => memory(frames),
    }
}

fn loops(dice: &mut Dice, end: usize, frames: usize, least: usize) -> Vec<LoopRegion> {
    let mut points: Vec<usize> =
        (0..dice.roll(4) * 2).map(|_| dice.roll(end as u32 + 1) as usize).chain([0, end]).collect();
    points.sort_unstable();
    points
        .as_chunks::<2>()
        .0
        .iter()
        .filter(|ends| ends[0] + least.max(1) <= ends[1])
        .map(|ends| {
            // (Before a silence a pass fades out on what follows it. Of two that overlap where clicks count, a jump
            // shortly before the next one cuts off the first.)
            let delay = if ends[1] + 240 > frames {
                0
            } else {
                [0, 0, 700, -500][dice.roll(if least > 0 { 3 } else { 4 }) as usize]
            };
            let repeats = (dice.roll(2) == 0).then(|| dice.roll(4));
            LoopRegion { start: ends[0], end: ends[1], repeats, delay }
        })
        .collect()
}

/// Anywhere, some only on a few passes.
fn triggers(dice: &mut Dice, frames: usize) -> Vec<Trigger> {
    let mut all: Vec<Trigger> = (0..dice.roll(12))
        .map(|_| {
            let passes = (dice.roll(3) == 0).then(|| (1..5).filter(|_| dice.roll(2) == 0).collect());
            Trigger { at: dice.roll(frames as u32 + 1) as usize, passes }
        })
        .collect();
    all.sort_by_key(|trigger| trigger.at);
    all
}

fn voice(dice: &mut Dice, stretched: bool, least: usize) -> VoiceParams {
    let mut p = VoiceParams::new(buffer(dice, least));
    let frames = p.buffer.frames();
    let end =
        if dice.roll(2) == 0 { frames } else { least.max(dice.roll(frames as u32 + 1) as usize).min(frames) };
    p.end = Some(end);
    p.start = if dice.roll(2) == 0 { 0 } else { dice.roll((end - least.min(end)) as u32 + 1) as usize };
    p.loops = loops(dice, end, frames, least).into();
    let mut marks: Vec<usize> = (0..dice.roll(6)).map(|_| dice.roll(end as u32 + 1) as usize).collect();
    marks.sort_unstable();
    p.marks = marks.into();
    (p.fade_in_at, p.fade_in_frames) = (p.start, 960);
    (p.loop_crossfade_frames, p.end_blend_frames) = (240, 480);
    p.end_fade_frames = dice.roll(2) * 3000;
    p.notify_before_end = (dice.roll(2) == 0).then(|| dice.roll(5000) as usize);
    p.paused = dice.roll(8) == 0;
    (p.rate, p.pitch) = speed(dice, stretched);
    p
}

fn speed(dice: &mut Dice, stretched: bool) -> (f32, f32) {
    let mut any = || [1.0, 1.0, 0.5, 0.93, 1.1, 1.5][dice.roll(6) as usize];
    let rate = any();
    (rate, if stretched { any() } else { rate })
}

/// Does something to the voice `id`.
fn meddle(dice: &mut Dice, ctl: &mut Controller, id: VoiceId, stretched: bool, steady: bool) {
    let time = Duration::from_millis(u64::from(10 + dice.roll(100)));
    let gain = dice.roll(3) as f32 * 0.5;
    let (all, stop) = (dice.roll(3) == 0, dice.roll(3) == 0);
    let held = [Held::Gain, Held::Pan, Held::Speed][dice.roll(3) as usize];
    let to = frames(dice);
    match dice.roll(22) {
        0 => ctl.pause(id),
        1..=3 => ctl.resume(id),
        4 | 5 => ctl.seek(id, to, 960),
        6 | 7 => ctl.seek_rearming(id, to, 960),
        8 => ctl.exit_loop(id, LoopExit::AtLoopEnd, all, stop),
        9 | 10 => ctl.exit_loop(id, LoopExit::Immediate { crossfade_frames: 2400 }, all, stop),
        11 => ctl.exit_loop(id, LoopExit::AtNextMark { crossfade_frames: 240 }, all, stop),
        12 => ctl.ramp(id, gain, time, Curve::S, false),
        13 => ctl.set_trim(id, gain),
        14 => ctl.pan_to(id, gain - 0.5, time, Curve::S),
        // (In the last moments the blend at the end would come nearer at a jump.)
        15 | 16 if !steady => {
            let (rate, pitch) = speed(dice, stretched);
            ctl.speed_to(id, rate, pitch, time, Curve::LINEAR)
        }
        17 => match dice.roll(3) {
            0 => ctl.hold_fade(id, stop),
            1 => ctl.hold_pan(id, stop),
            _ => ctl.hold_speed(id, stop),
        },
        18 => ctl.freeze(id, held),
        19 => ctl.set_correction(id, 0.0015 * (gain * 2.0 - 1.0), time),
        20 => ctl.shift(id, i64::from(dice.roll(9000)) - 4500, Duration::from_millis(15)),
        _ if all => ctl.stop(id),
        _ if stop => ctl.fade_out(id, time, Curve::S),
        _ => ctl.set_duck(id, gain, time, Curve::S),
    }
    .unwrap();
}

/// A voice in its place, what it plays and the frame it is to begin on.
type Placed = (VoiceId, Arc<AudioBuffer>, Option<u64>);

fn storm(seed: u32, stretched: bool, steady: bool) {
    // (Apart, so that what is done stays the same whatever is added to it.)
    let (mut dice, mut own) = (Dice(seed * 7919), Dice(seed * 15_485));
    let config = EngineConfig { stretchers: 3, max_voices: VOICES, ..EngineConfig::new(HZ, VOICES * 2) };
    let (mut ctl, mut mix) = engine(config);
    let mut places: [Option<Placed>; VOICES] = std::array::from_fn(|_| None);
    let mut last = [[0.0_f32; 2]; VOICES];
    let (mut started, mut told) = (0, 0);
    let mut clock = 0;
    for step in 0..400 {
        let over = step > 300;
        for (place, taken) in places.iter_mut().enumerate() {
            if taken.is_none() && !over && dice.roll(4) == 0 {
                let mut p = voice(&mut dice, stretched, if steady { LONG } else { 0 });
                p.out = VoiceOut::Direct(place * 2);
                p.begin_at = (own.roll(3) == 0).then(|| clock + u64::from(own.roll(3000)));
                p.triggers = triggers(&mut own, p.buffer.frames());

                let buffer = p.buffer.clone();
                let begins = p.begin_at;
                *taken = Some((ctl.play(p).unwrap(), buffer, begins));
                started += 1;
            }
            // (Moved to another place before its first frame is heard, it begins there at once, as if started there.)
            if let Some((id, _, begins)) = taken
                && (!steady || begins.is_none_or(|begins| begins < clock))
                && dice.roll(4) == 0
            {
                meddle(&mut dice, &mut ctl, *id, stretched, steady);
            }
        }
        if step == 350 {
            ctl.stop_all().unwrap();
        }
        let length = [1, 63, 64, 65, 255, 256, 257, 480, 1024, 4096][dice.roll(10) as usize];
        let mut out = vec![0.0; length * VOICES * 2];
        let allocations = counting::allocations(|| mix.process(&mut out));
        assert_eq!(allocations, 0, "storm {seed}");
        for (i, frame) in out.chunks(VOICES * 2).enumerate() {
            for (place, last) in last.iter_mut().enumerate() {
                let now = [frame[place * 2], frame[place * 2 + 1]];
                let jumps = (0..2).any(|side| (now[side] - last[side]).abs() > STEP);
                assert!(
                    !steady || !jumps,
                    "storm {seed}, step {step}, voice {place}: {last:?} to {now:?} at {i}"
                );
                *last = now;
            }
        }
        let until = clock + 2 * length as u64 + 480;
        clock += length as u64;
        for event in ctl.poll_events() {
            if let Event::TriggerAhead { id, at, .. } = event {
                let known = places.iter().flatten().any(|(of, ..)| *of == id);
                assert!(known && at < until, "storm {seed}, step {step}: {at}, not before {until}");
                told += 1;
            }
            let (Event::Finished { id, .. } | Event::Rejected { id, .. }) = &event else { continue };
            let place = places.iter_mut().find(|place| place.as_ref().is_some_and(|(of, ..)| of == id));
            let (_, buffer, _) = place.and_then(Option::take).expect("each voice ends once");
            drop(event);
            assert_eq!(Arc::strong_count(&buffer), 1, "the buffer is back");
            if let Some(stream) = buffer.stream() {
                assert!(!stream.has_voices());
            }
        }
    }
    assert!(
        started > VOICES && told > 0 && places.iter().all(Option::is_none) && mix.active_voices() == 0,
        "storm {seed}"
    );
}

/// What is heard while anything is done to voices, with their triggers or without.
fn with_triggers(seed: u32, triggered: bool) -> (Vec<f32>, usize) {
    let mut dice = Dice(seed * 7919);
    let config = EngineConfig { max_voices: VOICES, ..EngineConfig::new(HZ, VOICES * 2) };
    let (mut ctl, mut mix) = engine(config);
    let voices: Vec<VoiceId> = (0..VOICES)
        .map(|place| {
            let mut p = voice(&mut dice, false, 0);
            p.out = VoiceOut::Direct(place * 2);
            p.begin_at = Some(u64::from(dice.roll(3000)));
            let triggers = triggers(&mut dice, p.buffer.frames());
            p.triggers = if triggered { triggers } else { Vec::new() };
            ctl.play(p).unwrap()
        })
        .collect();
    let (mut heard, mut told) = (Vec::new(), 0);
    for _ in 0..150 {
        for id in &voices {
            if dice.roll(8) == 0 {
                meddle(&mut dice, &mut ctl, *id, false, false);
            }
        }
        let length = [1, 64, 255, 256, 480, 1024][dice.roll(6) as usize];
        let mut out = vec![0.0; length * VOICES * 2];
        mix.process(&mut out);
        heard.extend(out);
        told += ctl.poll_events().filter(|e| matches!(e, Event::TriggerAhead { .. })).count();
    }
    (heard, told)
}

#[test]
fn triggers_change_nothing_that_is_heard() {
    let same = |with: &[f32], without: &[f32]| {
        with.len() == without.len() && with.iter().zip(without).all(|(a, b)| a.to_bits() == b.to_bits())
    };
    let mut all = 0;
    for seed in 1..30 {
        let ((with, told), (without, none)) = (with_triggers(seed, true), with_triggers(seed, false));
        assert_eq!(none, 0);
        all += told;
        assert!(same(&with, &without), "storm {seed}");
    }
    assert!(all > 300, "{all}");
    // (Slowed down to half, a stretcher does something else each time by itself.)
    for (rate, pitch) in [(0.8, 1.0), (1.25, 1.0), (1.0, 1.1)] {
        let play = |triggers: Vec<Trigger>| {
            let (mut ctl, mut mix) = setup_hz(1);
            let mut p = VoiceParams::new(sine_buffer(300.0, 1.0));
            p.loops = [LoopRegion { repeats: Some(2), ..vamp(10_000, 20_000) }].into();
            (p.rate, p.pitch, p.triggers) = (rate, pitch, triggers);
            ctl.play(p).unwrap();
            render_until_finished(&mut ctl, &mut mix, 200_000).0
        };
        let at = (0..48_000).step_by(3000).map(Trigger::new).collect();
        assert!(same(&play(at), &play(Vec::new())), "{rate} {pitch}");
    }
}

#[test]
fn whatever_is_done_to_voices_never_clicks() {
    for seed in 1..25 {
        storm(seed, false, true);
        storm(seed, false, false);
    }
}

#[test]
fn whatever_is_done_to_stretched_voices_they_all_end() {
    for seed in 1..8 {
        storm(seed, true, false);
    }
}

/// Long, for changes to how voices jump, end and blend: whatever clicks in it gets a test of its own.
#[test]
#[ignore = "takes a minute"]
fn whatever_is_done_to_voices_for_long_never_clicks() {
    let seeds = std::sync::atomic::AtomicU32::new(25);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                while let seed = seeds.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    && seed <= 4000
                {
                    storm(seed, false, true);
                }
            });
        }
    });
}
